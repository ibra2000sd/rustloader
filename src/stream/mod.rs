//! Watch while downloading: a server on this Mac that hands a media player
//! the verified bytes of one file of a torrent that is still downloading.
//!
//! What it does not do, and its tests hold it to:
//! - listen anywhere but `127.0.0.1`, or answer a request whose `Host` is
//!   another name (a page that points its own name at this Mac);
//! - answer without the session's token: 128 random bits in the address,
//!   made for one file of one task and gone when the session closes;
//! - read any file but that one: nothing in a request names a path;
//! - answer a web page: a request sent by another site's page is refused,
//!   and no reply carries a header that would let a page read it;
//! - give bytes of a piece that has not been verified: a read waits for the
//!   piece (the engine's reader), and the engine fetches from there first;
//! - stay open after use: a session closes when its download stops, or ten
//!   minutes after the last read once the download has finished, and the
//!   port closes with the last session.

mod http;

pub use http::{media_type, plays_in_quicktime};

use crate::bridge::{constant_time_eq, generate_token, host_is_loopback};
use crate::torrent::{TorrentEngine, TorrentError};
use std::collections::HashMap;
use std::io::SeekFrom;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Mutex, Semaphore};

/// Connections served at once. Each holds one of the engine's eight permits
/// for blocking work as long as it is open (librqbit 9.1.0, `FileStream`),
/// and the engine needs the rest to upload. A player uses one or two.
const MAX_CONNECTIONS: usize = 4;
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the engine may take to give a reader: it first finishes
/// checking what is on disk.
const OPEN_WAIT: Duration = Duration::from_secs(30);
/// How long one read waits for a piece. The player asks again after it.
const PIECE_WAIT: Duration = Duration::from_secs(60);
/// How long a write waits for a player that stopped reading.
const WRITE_WAIT: Duration = Duration::from_secs(120);
/// A session whose download has finished closes after this long unused.
const IDLE_CLOSE: Duration = Duration::from_secs(600);
/// How long a request waits for a torrent that is not in the session: one
/// that is starting, or one that has just finished and whose files are on
/// their way to the library ([`StreamServer::finished`]).
const HANDOVER_WAIT: Duration = Duration::from_secs(5);
/// A read that took longer than this made the player wait for the swarm.
const A_WAIT: Duration = Duration::from_millis(250);

/// What a session has served, for the measurements in `docs/engineering/m2`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StreamStats {
    pub served_bytes: u64,
    /// From the session's start to the first byte sent.
    pub first_byte: Option<Duration>,
    /// Reads that waited for a piece, and for how long in all.
    pub waits: u32,
    pub waited: Duration,
}

enum Source {
    /// A torrent in the engine's session.
    Torrent(String),
    /// The file in the library, once the download has finished.
    File(PathBuf),
}

struct Session {
    task_id: String,
    file: usize,
    /// The file's path inside the torrent, as the preview checked it (I-16).
    path: String,
    len: u64,
    source: StdMutex<Source>,
    opened: Instant,
    used: StdMutex<Used>,
    /// Set when the session closes: its connections end there.
    closed: watch::Sender<bool>,
}

struct Used {
    connections: usize,
    last: Instant,
    stats: StreamStats,
}

/// One connection's hold on its session.
struct Hold(Arc<Session>);

impl Hold {
    fn new(session: Arc<Session>) -> Self {
        session.used().connections += 1;
        Self(session)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut used = self.0.used();
        used.connections -= 1;
        used.last = Instant::now();
    }
}

impl Session {
    fn used(&self) -> std::sync::MutexGuard<'_, Used> {
        self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn source(&self) -> std::sync::MutexGuard<'_, Source> {
        self.source.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Its download has finished: it reads the library's file.
    fn finished(&self) -> bool {
        matches!(*self.source(), Source::File(_))
    }

    /// Finished, and no player has read from it for `limit`.
    fn idle_for(&self, limit: Duration) -> bool {
        let finished = self.finished();
        let used = self.used();
        finished && used.connections == 0 && used.last.elapsed() >= limit
    }
}

struct Running {
    port: u16,
    accept: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct State {
    /// By token.
    sessions: HashMap<String, Arc<Session>>,
    running: Option<Running>,
}

pub struct StreamServer {
    torrents: Arc<TorrentEngine>,
    state: Mutex<State>,
}

trait Bytes: AsyncRead + AsyncSeek + Send + Unpin {}
impl<T: AsyncRead + AsyncSeek + Send + Unpin> Bytes for T {}

impl StreamServer {
    /// Nothing listens until the first session opens.
    pub fn new(torrents: Arc<TorrentEngine>) -> Arc<Self> {
        Arc::new(Self {
            torrents,
            state: Mutex::default(),
        })
    }

    /// The address a player on this Mac can read one file of a downloading
    /// torrent from. `path` and `len` are the file's, from the torrent's
    /// checked description. Asked again for the same file, it is the same
    /// address.
    pub async fn open(
        self: &Arc<Self>,
        task_id: &str,
        info_hash: &str,
        file: usize,
        path: &str,
        len: u64,
    ) -> std::io::Result<String> {
        let mut state = self.state.lock().await;
        let port = match &state.running {
            Some(running) => running.port,
            None => {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
                let port = listener.local_addr()?.port();
                let accept = tokio::spawn(Arc::clone(self).serve(listener, port));
                state.running = Some(Running { port, accept });
                port
            }
        };
        let known = state
            .sessions
            .iter()
            .find(|(_, session)| session.task_id == task_id && session.file == file)
            .map(|(token, _)| token.clone());
        let token = known.unwrap_or_else(|| {
            let token = generate_token();
            let now = Instant::now();
            state.sessions.insert(
                token.clone(),
                Arc::new(Session {
                    task_id: task_id.to_string(),
                    file,
                    path: path.to_string(),
                    len,
                    source: StdMutex::new(Source::Torrent(info_hash.to_string())),
                    opened: now,
                    used: StdMutex::new(Used {
                        connections: 0,
                        last: now,
                        stats: StreamStats::default(),
                    }),
                    closed: watch::channel(false).0,
                }),
            );
            token
        });
        let name = path.rsplit('/').next().unwrap_or_default();
        Ok(format!(
            "http://127.0.0.1:{port}/{token}/{}",
            http::encode(name)
        ))
    }

    /// The task finished and its files are at `placed`, in the library: its
    /// sessions go on from there, so a player in mid-film keeps playing.
    /// `placed` is the file of a single-file torrent, or the folder.
    pub async fn finished(&self, task_id: &str, placed: &Path) {
        let single = tokio::fs::metadata(placed)
            .await
            .is_ok_and(|meta| meta.is_file());
        let state = self.state.lock().await;
        for session in state.sessions.values().filter(|s| s.task_id == task_id) {
            let file = if single {
                placed.to_path_buf()
            } else {
                placed.join(&session.path)
            };
            *session.source() = Source::File(file);
            session.used().last = Instant::now();
        }
    }

    /// The task is no longer downloading (paused, failed, cancelled, or
    /// removed before it finished): its addresses stop working, and the port
    /// closes if no other session is open. A session of a finished download
    /// is left to its player ([`IDLE_CLOSE`]).
    pub async fn stopped(&self, task_id: &str) {
        self.close(|session| session.task_id == task_id && !session.finished())
            .await;
    }

    /// Close the sessions `gone` names, and the port after the last one.
    async fn close(&self, gone: impl Fn(&Session) -> bool) {
        let mut state = self.state.lock().await;
        state.sessions.retain(|_, session| {
            let gone = gone(session);
            if gone {
                session.closed.send_replace(true);
            }
            !gone
        });
        if state.sessions.is_empty() {
            if let Some(running) = state.running.take() {
                running.accept.abort();
            }
        }
    }

    /// What the task's sessions have served so far.
    pub async fn stats(&self, task_id: &str) -> Vec<StreamStats> {
        let state = self.state.lock().await;
        state
            .sessions
            .values()
            .filter(|session| session.task_id == task_id)
            .map(|session| session.used().stats.clone())
            .collect()
    }

    /// The port, while a session is open.
    pub async fn port(&self) -> Option<u16> {
        self.state.lock().await.running.as_ref().map(|r| r.port)
    }

    async fn serve(self: Arc<Self>, listener: TcpListener, port: u16) {
        let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let mut reap = tokio::time::interval(Duration::from_secs(30));
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let Ok((mut socket, peer)) = accepted else {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    };
                    // The listener is on 127.0.0.1 alone; this is the same rule again.
                    if !peer.ip().is_loopback() {
                        continue;
                    }
                    let permit = Arc::clone(&connections).try_acquire_owned();
                    let server = Arc::clone(&self);
                    tokio::spawn(async move {
                        match permit {
                            Ok(_permit) => server.connection(&mut socket, port).await,
                            Err(_) => send(&mut socket, http::refusal(503)).await,
                        }
                        let _ = socket.shutdown().await;
                    });
                }
                _ = reap.tick() => self.close(|session| session.idle_for(IDLE_CLOSE)).await,
            }
        }
    }

    async fn connection(&self, socket: &mut TcpStream, port: u16) {
        let head = match tokio::time::timeout(HEAD_TIMEOUT, http::read_head(socket)).await {
            Ok(Ok(head)) => head,
            Ok(Err(status)) => return send(socket, http::refusal(status)).await,
            Err(_) => return send(socket, http::refusal(408)).await,
        };
        let on_this_mac = head
            .host
            .as_deref()
            .is_some_and(|host| host_is_loopback(host, port));
        if !on_this_mac || head.cross_origin {
            return send(socket, http::refusal(403)).await;
        }
        let Some(session) = self.session(&head.token).await else {
            return send(socket, http::refusal(404)).await;
        };
        let hold = Hold::new(session);
        let session = &hold.0;

        let len = session.len;
        let (status, first, last) = match &head.range {
            None => (200, 0, len.saturating_sub(1)),
            Some(range) => match http::parse_range(range, len) {
                Some((first, last)) => (206, first, last),
                None => {
                    let lines = [
                        "Content-Length: 0".to_string(),
                        format!("Content-Range: bytes */{len}"),
                    ];
                    return send(socket, http::head(416, &lines)).await;
                }
            },
        };
        let left = if len == 0 { 0 } else { last + 1 - first };
        let mut lines = vec![
            format!("Content-Length: {left}"),
            "Accept-Ranges: bytes".to_string(),
            format!(
                "Content-Type: {}",
                media_type(&session.path).unwrap_or("application/octet-stream")
            ),
        ];
        if status == 206 {
            lines.push(format!("Content-Range: bytes {first}-{last}/{len}"));
        }
        let reply = http::head(status, &lines);
        if !head.get || left == 0 {
            return send(socket, reply).await;
        }
        let mut closed = session.closed.subscribe();
        tokio::select! {
            // The download stopped: nothing more is read for this player.
            _ = closed.wait_for(|closed| *closed) => {}
            () = self.body(socket, session, reply, first, left) => {}
        }
    }

    /// Send `head` and `left` bytes of the session's file from `first`.
    async fn body(
        &self,
        socket: &mut TcpStream,
        session: &Session,
        head: String,
        first: u64,
        mut left: u64,
    ) {
        let Some(mut reader) = self.reader(session).await else {
            return send(socket, http::refusal(503)).await;
        };
        if reader.seek(SeekFrom::Start(first)).await.is_err()
            || socket.write_all(head.as_bytes()).await.is_err()
        {
            return;
        }
        let mut buffer = vec![0u8; 64 * 1024];
        while left > 0 {
            let want = buffer
                .len()
                .min(usize::try_from(left).unwrap_or(usize::MAX));
            let asked = Instant::now();
            let got = tokio::time::timeout(PIECE_WAIT, reader.read(&mut buffer[..want])).await;
            let Ok(Ok(n @ 1..)) = got else {
                return;
            };
            let sent = tokio::time::timeout(WRITE_WAIT, socket.write_all(&buffer[..n])).await;
            if !matches!(sent, Ok(Ok(()))) {
                return;
            }
            left -= n as u64;
            let mut used = session.used();
            let waited = asked.elapsed();
            if waited > A_WAIT {
                used.stats.waits += 1;
                used.stats.waited += waited;
            }
            used.stats
                .first_byte
                .get_or_insert(session.opened.elapsed());
            used.stats.served_bytes += n as u64;
        }
    }

    async fn session(&self, token: &str) -> Option<Arc<Session>> {
        let state = self.state.lock().await;
        state
            .sessions
            .iter()
            .find(|(known, _)| constant_time_eq(known, token))
            .map(|(_, session)| Arc::clone(session))
    }

    async fn reader(&self, session: &Session) -> Option<Box<dyn Bytes>> {
        let asked = Instant::now();
        loop {
            let torrent = match &*session.source() {
                Source::Torrent(info_hash) => Ok(info_hash.clone()),
                Source::File(path) => Err(path.clone()),
            };
            let path = match torrent {
                Err(path) => path,
                Ok(info_hash) => {
                    let reader = self.torrents.stream(&info_hash, session.file);
                    match tokio::time::timeout(OPEN_WAIT, reader).await.ok()? {
                        Ok(reader) => return Some(Box::new(reader)),
                        Err(TorrentError::NotRunning) if asked.elapsed() < HANDOVER_WAIT => {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                        Err(_) => return None,
                    }
                }
            };
            // The library's own file, whole and verified: not a link put in
            // its place, and not something longer or shorter.
            let meta = tokio::fs::symlink_metadata(&path).await.ok()?;
            if !meta.is_file() || meta.len() != session.len {
                return None;
            }
            let file = tokio::fs::File::open(&path).await.ok()?;
            // The file opened is the one looked at, not one swapped in between.
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let held = file.metadata().await.ok()?;
                if (held.dev(), held.ino()) != (meta.dev(), meta.ino()) {
                    return None;
                }
            }
            return Some(Box::new(file));
        }
    }
}

async fn send(socket: &mut TcpStream, reply: String) {
    let write = socket.write_all(reply.as_bytes());
    let _ = tokio::time::timeout(HEAD_TIMEOUT, write).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::torrent::engine::tests::{spec, Seed};
    use tokio::sync::mpsc;

    /// One request, as a player or anything else on this Mac would send it:
    /// the reply's status, head and body.
    async fn ask(port: u16, request: &str) -> (u16, String, Vec<u8>) {
        let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .expect("connect");
        socket.write_all(request.as_bytes()).await.expect("send");
        let mut reply = Vec::new();
        tokio::time::timeout(Duration::from_secs(60), socket.read_to_end(&mut reply))
            .await
            .expect("a reply within a minute")
            .expect("read");
        let end = reply
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("a reply head");
        let head = String::from_utf8_lossy(&reply[..end]).to_string();
        let status = head[9..12].parse().expect("a status");
        (status, head, reply[end + 4..].to_vec())
    }

    fn get(path: &str, port: u16, more: &str) -> String {
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{more}\r\n")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_player_reads_its_file_while_the_torrent_downloads_and_nobody_else_reads_anything() {
        // Slow enough that the big first file is far from done when the
        // small last one has been played whole.
        let seed = Seed::new(Some(1024 * 1024)).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        let wanted = spec(&preview, Some(&["video.bin", "sub/extra.bin"]));
        let folder = root.path().join("Temp").join("task-1").join("swarm");
        let (tx, mut rx) = mpsc::channel(1000);
        let download = tokio::spawn({
            let (engine, folder) = (Arc::clone(&engine), folder.clone());
            async move { engine.download(&wanted, &folder, tx).await }
        });
        // A row offers Watch once its torrent reports: it is in the session.
        tokio::time::timeout(Duration::from_secs(30), rx.recv())
            .await
            .expect("a first report")
            .expect("the download runs");

        let server = StreamServer::new(Arc::clone(&engine));
        assert_eq!(
            server.port().await,
            None,
            "nothing listens before a session"
        );
        let file = preview
            .files
            .iter()
            .find(|file| file.path == "sub/extra.bin")
            .expect("the file");
        let open = || {
            server.open(
                "task-1",
                &preview.info_hash,
                file.index,
                &file.path,
                file.length,
            )
        };
        let url = open().await.expect("open");
        assert_eq!(open().await.expect("again"), url, "one address per file");
        let port = server.port().await.expect("listening");
        let path = url
            .strip_prefix(&format!("http://127.0.0.1:{port}"))
            .expect("an address on this Mac");
        assert!(path.ends_with("/extra.bin"), "{path}");
        let token = &path[1..33];
        let theirs = std::fs::read(seed.path("sub/extra.bin")).expect("the seed's file");

        // The whole file, and a part of it, before the torrent is done.
        let (status, head, body) = ask(port, &get(path, port, "")).await;
        assert_eq!((status, body.len()), (200, theirs.len()), "{head}");
        assert!(body == theirs, "the bytes are the file's");
        assert!(head.contains("Accept-Ranges: bytes"), "{head}");
        assert!(
            !head.to_ascii_lowercase().contains("access-control"),
            "{head}"
        );
        let (status, head, body) = ask(port, &get(path, port, "Range: bytes=100-299\r\n")).await;
        assert_eq!(status, 206, "{head}");
        assert!(head.contains(&format!("Content-Range: bytes 100-299/{}", theirs.len())));
        assert!(body == theirs[100..300]);
        let (status, head, body) = ask(
            port,
            &format!("HEAD {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"),
        )
        .await;
        assert_eq!((status, body.len()), (200, 0), "{head}");
        assert!(head.contains(&format!("Content-Length: {}", theirs.len())));
        assert!(!download.is_finished(), "played before the download ended");
        let stats = server.stats("task-1").await;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].served_bytes, theirs.len() as u64 + 200);
        assert!(stats[0].first_byte.is_some());

        // Everything else is refused, and nothing names a path.
        let other = "f".repeat(32);
        for (request, expected) in [
            (get(&format!("/{other}/extra.bin"), port, ""), 404),
            (get("/extra.bin", port, ""), 404),
            (get("/", port, ""), 404),
            (get(&format!("/{}", &token[..31]), port, ""), 404),
            (get(path, port, "Range: bytes=99999999-\r\n"), 416),
            (get(path, port, "Range: bytes=0-1,4-5\r\n"), 416),
            (get(path, port, "Origin: https://example.com\r\n"), 403),
            (get(path, port, "Sec-Fetch-Site: cross-site\r\n"), 403),
            (
                format!("GET {path} HTTP/1.1\r\nHost: example.com\r\n\r\n"),
                403,
            ),
            (format!("GET {path} HTTP/1.1\r\n\r\n"), 403),
            (
                format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
                405,
            ),
            (
                format!("OPTIONS {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
                405,
            ),
        ] {
            let (status, head, body) = ask(port, &request).await;
            assert_eq!(status, expected, "{request:?}: {head}");
            assert!(body.is_empty(), "{request:?}");
        }
        let (status, _, body) = ask(
            port,
            &get(&format!("/{token}/../../../../etc/passwd"), port, ""),
        )
        .await;
        assert!(
            status == 200 && body == theirs,
            "the token's file, whatever follows it"
        );

        // A file that was not chosen is not readable through a session.
        let notes = preview
            .files
            .iter()
            .find(|file| file.path == "notes.txt")
            .expect("notes");
        let hidden = server
            .open(
                "task-1",
                &preview.info_hash,
                notes.index,
                &notes.path,
                notes.length,
            )
            .await
            .expect("an address");
        let hidden = hidden
            .strip_prefix(&format!("http://127.0.0.1:{port}"))
            .expect("same port");
        assert_eq!(ask(port, &get(hidden, port, "")).await.0, 503);

        // A player in mid-film when the download stops is cut off there.
        let big = preview
            .files
            .iter()
            .find(|file| file.path == "video.bin")
            .expect("the big file");
        let film = server
            .open(
                "task-1",
                &preview.info_hash,
                big.index,
                &big.path,
                big.length,
            )
            .await
            .expect("an address");
        let reading = tokio::spawn({
            let film = film
                .strip_prefix(&format!("http://127.0.0.1:{port}"))
                .expect("same port");
            let request = get(film, port, "");
            async move { ask(port, &request).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!reading.is_finished(), "the big file is still arriving");

        // Stopped: the address is gone, and so is the port.
        download.abort();
        let _ = download.await;
        server.stopped("task-1").await;
        let (_, _, part) = tokio::time::timeout(Duration::from_secs(5), reading)
            .await
            .expect("cut off at once")
            .expect("the request");
        assert!((part.len() as u64) < big.length, "not the whole film");
        assert_eq!(server.port().await, None);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .is_err(),
            "the port is closed"
        );
        engine.shutdown().await;
        seed.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_finished_download_goes_on_playing_from_the_library_and_only_its_own_file() {
        let root = tempfile::tempdir().expect("tempdir");
        let engine =
            TorrentEngine::new(crate::torrent::EngineConfig::new(root.path().join("state")));
        let library = root.path().join("Torrents").join("swarm");
        std::fs::create_dir_all(library.join("sub")).expect("mkdir");
        std::fs::write(library.join("sub/film.mp4"), b"0123456789").expect("write");
        std::fs::write(root.path().join("secret.txt"), b"secret").expect("write");

        let server = StreamServer::new(engine);
        let url = server
            .open("task-1", &"a".repeat(40), 0, "sub/film.mp4", 10)
            .await
            .expect("open");
        let port = server.port().await.expect("listening");
        let path = url
            .strip_prefix(&format!("http://127.0.0.1:{port}"))
            .expect("address")
            .to_string();
        // A player asks in the moment between the torrent leaving the
        // session and its files reaching the library: it is kept waiting,
        // and answered from the library.
        let asking = tokio::spawn({
            let request = get(&path, port, "Range: bytes=-4\r\n");
            async move { ask(port, &request).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!asking.is_finished(), "kept waiting");
        server.finished("task-1", &library).await;
        let (status, head, body) = asking.await.expect("the request");
        assert_eq!((status, body.as_slice()), (206, &b"6789"[..]), "{head}");
        assert!(head.contains("Content-Type: video/mp4"), "{head}");
        assert!(head.contains("Content-Range: bytes 6-9/10"), "{head}");

        // A file that is not the size the torrent gave, or a link put in
        // its place, is not served.
        std::fs::write(library.join("sub/film.mp4"), b"0123456789 and more").expect("write");
        assert_eq!(ask(port, &get(&path, port, "")).await.0, 503);
        std::fs::remove_file(library.join("sub/film.mp4")).expect("remove");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                root.path().join("secret.txt"),
                library.join("sub/film.mp4"),
            )
            .expect("symlink");
            assert_eq!(ask(port, &get(&path, port, "")).await.0, 503);
        }

        // Removing the finished row leaves the player its film; the session
        // closes once nobody has read from it for a while.
        server.stopped("task-1").await;
        assert!(server.port().await.is_some());
        server
            .close(|session| session.idle_for(Duration::ZERO))
            .await;
        assert_eq!(server.port().await, None);
    }
}
