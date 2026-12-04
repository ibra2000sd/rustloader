//! The little of HTTP/1.1 the stream server speaks: one `GET` or `HEAD` per
//! connection, an optional single byte range, and a reply head.

use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

/// A request head longer than this is refused.
const MAX_HEAD_BYTES: usize = 8 * 1024;

/// What the server needs of a request.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Head {
    /// `GET`; otherwise `HEAD`.
    pub get: bool,
    /// The first part of the path.
    pub token: String,
    pub host: Option<String>,
    /// Sent by a web page that is not this server's own.
    pub cross_origin: bool,
    pub range: Option<String>,
}

/// Read one request head. The error is the status to refuse with.
pub(super) async fn read_head(socket: &mut TcpStream) -> Result<Head, u16> {
    let mut head = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            return parse_head(std::str::from_utf8(&head[..end]).map_err(|_| 400u16)?);
        }
        if head.len() > MAX_HEAD_BYTES {
            return Err(431);
        }
        match socket.read(&mut chunk).await {
            Ok(n) if n > 0 => head.extend_from_slice(&chunk[..n]),
            _ => return Err(400),
        }
    }
}

pub(super) fn parse_head(head: &str) -> Result<Head, u16> {
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) = (
        request.next(),
        request.next(),
        request.next(),
        request.next(),
    ) else {
        return Err(400);
    };
    if !version.starts_with("HTTP/1.") {
        return Err(400);
    }
    let get = match method {
        "GET" => true,
        "HEAD" => false,
        _ => return Err(405),
    };
    // The token is all of the address that is read: what follows it is a
    // file name for the player's benefit and names nothing on disk.
    let path = target.split(['?', '#']).next().unwrap_or_default();
    let token = path
        .strip_prefix('/')
        .ok_or(400u16)?
        .split('/')
        .next()
        .unwrap_or_default();
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if token.len() != 32 || !token.bytes().all(hex) {
        return Err(404);
    }

    let mut out = Head {
        get,
        token: token.to_string(),
        host: None,
        cross_origin: false,
        range: None,
    };
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            // Twice is a request two readers could understand differently.
            "host" if out.host.is_some() => return Err(400),
            "range" if out.range.is_some() => return Err(400),
            "host" => out.host = Some(value.to_string()),
            "range" => out.range = Some(value.to_string()),
            "origin" => out.cross_origin = true,
            "sec-fetch-site" if value != "none" && value != "same-origin" => {
                out.cross_origin = true;
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The first and last byte a `Range` header asks for, of a file of `len`
/// bytes. `None`: not one satisfiable range (several ranges are not served).
pub(super) fn parse_range(header: &str, len: u64) -> Option<(u64, u64)> {
    let number = |text: &str| -> Option<u64> {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    };
    let (first, last) = header.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (first, last) = (first.trim(), last.trim());
    if len == 0 {
        return None;
    }
    if first.is_empty() {
        // The last `n` bytes.
        let n = number(last)?;
        return (n > 0).then(|| (len.saturating_sub(n), len - 1));
    }
    let first = number(first)?;
    let last = if last.is_empty() {
        len - 1
    } else {
        number(last)?.min(len - 1)
    };
    (first <= last).then_some((first, last))
}

/// A reply head. Every reply closes the connection, is never cached, and
/// carries no header that would let a web page read it.
pub(super) fn head(status: u16, lines: &[String]) -> String {
    let reason = match status {
        200 => "OK",
        206 => "Partial Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        416 => "Range Not Satisfiable",
        431 => "Request Header Fields Too Large",
        _ => "Service Unavailable",
    };
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nCross-Origin-Resource-Policy: same-origin\r\n"
    );
    for line in lines {
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out
}

/// A reply with no body.
pub(super) fn refusal(status: u16) -> String {
    let mut lines = vec!["Content-Length: 0".to_string()];
    match status {
        405 => lines.push("Allow: GET, HEAD".to_string()),
        503 => lines.push("Retry-After: 1".to_string()),
        _ => {}
    }
    head(status, &lines)
}

/// The media type of a file a player may be handed, by its name. `None`:
/// not a video or audio file Rustloader offers to play.
pub fn media_type(name: &str) -> Option<&'static str> {
    let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match extension.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "m4a" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "aif" | "aiff" => "audio/aiff",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "ts" => "video/mp2t",
        "ogv" => "video/ogg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        _ => return None,
    })
}

/// Whether macOS's own player (AVFoundation) reads this kind of file.
pub fn plays_in_quicktime(name: &str) -> bool {
    matches!(
        media_type(name),
        Some(
            "video/mp4"
                | "video/quicktime"
                | "audio/mp4"
                | "audio/mpeg"
                | "audio/aac"
                | "audio/wav"
                | "audio/aiff"
        )
    )
}

/// `name` as one part of an address.
pub(super) fn encode(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn a_range_is_one_span_inside_the_file_or_nothing() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=0-", 1000), Some((0, 999)));
        assert_eq!(parse_range("bytes=990-5000", 1000), Some((990, 999)));
        assert_eq!(parse_range("bytes=-10", 1000), Some((990, 999)));
        assert_eq!(parse_range("bytes=-5000", 1000), Some((0, 999)));
        assert_eq!(parse_range(" bytes=5-5 ", 1000), Some((5, 5)));
        for bad in [
            "bytes=1000-",
            "bytes=5-4",
            "bytes=-0",
            "bytes=-",
            "bytes=0-1,5-6",
            "bytes=+1-2",
            "bytes=1-2x",
            "bytes=-1-2",
            "bytes=0x10-",
            "bytes=99999999999999999999-",
            "items=0-1",
            "0-1",
            "",
        ] {
            assert_eq!(parse_range(bad, 1000), None, "{bad:?}");
        }
        assert_eq!(parse_range("bytes=0-", 0), None);
        assert_eq!(parse_range("bytes=-1", 0), None);
    }

    #[test]
    fn a_request_is_a_get_or_head_for_a_token_and_nothing_else() {
        let head = parse_head(&format!(
            "GET /{TOKEN}/A%20film.mp4?x=1 HTTP/1.1\r\nHost: 127.0.0.1:5\r\nrange: bytes=0-1"
        ))
        .expect("a request");
        assert_eq!(
            head,
            Head {
                get: true,
                token: TOKEN.to_string(),
                host: Some("127.0.0.1:5".to_string()),
                cross_origin: false,
                range: Some("bytes=0-1".to_string()),
            }
        );
        assert!(
            !parse_head(&format!("HEAD /{TOKEN} HTTP/1.0"))
                .expect("head")
                .get
        );
        // What follows the token is never a path: this asks for the token's file.
        assert_eq!(
            parse_head(&format!("GET /{TOKEN}/../../etc/passwd HTTP/1.1"))
                .expect("token")
                .token,
            TOKEN
        );

        for (request, status) in [
            (format!("POST /{TOKEN} HTTP/1.1"), 405),
            (format!("OPTIONS /{TOKEN} HTTP/1.1"), 405),
            (format!("GET /{TOKEN} HTTP/2"), 400),
            (format!("GET /{TOKEN}"), 400),
            (format!("GET  /{TOKEN} HTTP/1.1"), 400),
            (format!("GET {TOKEN} HTTP/1.1"), 400),
            ("GET / HTTP/1.1".to_string(), 404),
            ("GET /../../etc/passwd HTTP/1.1".to_string(), 404),
            (format!("GET /{} HTTP/1.1", TOKEN.to_uppercase()), 404),
            (format!("GET /{TOKEN}0 HTTP/1.1"), 404),
            (format!("GET /{TOKEN} HTTP/1.1\r\nHost: a\r\nHost: b"), 400),
            (
                format!("GET /{TOKEN} HTTP/1.1\r\nRange: bytes=0-1\r\nRange: bytes=2-3"),
                400,
            ),
            (format!("GET /{TOKEN} HTTP/1.1\r\nno colon"), 400),
        ] {
            assert_eq!(parse_head(&request), Err(status), "{request:?}");
        }
    }

    #[test]
    fn a_request_from_another_sites_page_is_marked() {
        let from = |header: &str| {
            parse_head(&format!("GET /{TOKEN} HTTP/1.1\r\n{header}"))
                .expect("a request")
                .cross_origin
        };
        assert!(from("Origin: https://example.com"));
        assert!(from("origin: null"));
        assert!(from("Sec-Fetch-Site: cross-site"));
        assert!(from("Sec-Fetch-Site: same-site"));
        assert!(!from("Sec-Fetch-Site: none"));
        assert!(!from("User-Agent: AppleCoreMedia/1.0"));
    }

    #[test]
    fn a_reply_lets_no_page_read_it() {
        let reply = head(206, &["Content-Length: 2".to_string()]);
        assert!(reply.starts_with("HTTP/1.1 206 Partial Content\r\n"));
        assert!(reply.ends_with("Content-Length: 2\r\n\r\n"));
        assert!(reply.contains("Cross-Origin-Resource-Policy: same-origin\r\n"));
        assert!(!reply.to_ascii_lowercase().contains("access-control"));
        assert!(refusal(405).contains("Allow: GET, HEAD\r\n"));
    }

    #[test]
    fn media_files_are_known_by_name() {
        assert_eq!(media_type("A Film.MP4"), Some("video/mp4"));
        assert_eq!(media_type("sub/talk.mkv"), Some("video/x-matroska"));
        assert_eq!(media_type("notes.txt"), None);
        assert_eq!(media_type("mp4"), None);
        assert!(plays_in_quicktime("a.mov") && plays_in_quicktime("a.mp3"));
        assert!(!plays_in_quicktime("a.mkv") && !plays_in_quicktime("a.txt"));
        assert_eq!(encode("A film (1).mp4"), "A%20film%20%281%29.mp4");
        assert_eq!(encode("é/?#.mp4"), "%C3%A9%2F%3F%23.mp4");
    }
}
