//! Rustloader's own player, checked in the real app in a real window: a seed
//! on loopback uploads a film at a set rate, the app downloads it as a
//! torrent, Watch is pressed (as a message), and the film plays in the
//! player window while it arrives. The check reads the player (AVKit's own
//! account of playback), photographs both windows, seeks ahead of the
//! download, closes the window as its red button does, opens it again, and
//! pauses the download under it.
//!
//! With `unplayable` as a fourth word the file is one the player can't read,
//! and the check is that the window closes and the address goes to another
//! app. The other app is a stand-in that writes the address down, in both
//! kinds of run.
//!
//! Everything runs under a temporary `HOME`; nothing touches the network or
//! the user's folders. It needs a desktop session, and yt-dlp on `PATH`
//! (the app's download service does not start without one).
//!
//! `cargo run --example watch_window -- <film.mp4> <bytes per second> <out-dir> [unplayable]`
//!
//! Prints one line per second of playback and a summary, and exits 0 only if
//! every step held. macOS only.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("watch_window: macOS only");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() -> iced::Result {
    macos::main()
}

#[cfg(target_os = "macos")]
mod macos {
    use iced::{window, Application, Command, Element, Size, Subscription, Theme};
    use objc2::rc::Id;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{msg_send, msg_send_id, Encode, Encoding, RefEncode};
    use rustloader::gui::player::Phase;
    use rustloader::gui::{Message, RustloaderApp};
    use std::num::NonZeroU32;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// What real torrents of films use, give or take.
    const PIECE: u32 = 256 * 1024;
    static PASSED: AtomicBool = AtomicBool::new(false);
    /// The stage the check was in last: a window that goes away before the
    /// check is done leaves no other word of where.
    static STAGE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    /// Where the stand-in for another app writes the address it was given.
    const HANDED_OVER: &str = "handed-over.txt";

    pub fn main() -> iced::Result {
        let mut args = std::env::args().skip(1);
        let (Some(film), Some(rate), Some(out)) = (
            args.next().map(PathBuf::from),
            args.next().and_then(|rate| rate.parse::<NonZeroU32>().ok()),
            args.next().map(PathBuf::from),
        ) else {
            eprintln!("usage: watch_window <film.mp4> <bytes per second> <out-dir> [unplayable]");
            std::process::exit(2);
        };
        let unplayable = args.next().as_deref() == Some("unplayable");
        let film = std::fs::canonicalize(film).expect("the film");
        std::fs::create_dir_all(&out).expect("output folder");
        let out = std::fs::canonicalize(out).expect("output folder");
        // In place of QuickTime Player: it writes down the address it is given.
        let other_app = out.join("other-app.sh");
        let _ = std::fs::remove_file(out.join(HANDED_OVER));
        std::fs::write(
            &other_app,
            format!(
                "#!/bin/sh\nprintf '%s' \"$1\" > '{}'\n",
                out.join(HANDED_OVER).display()
            ),
        )
        .expect("write the stand-in");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&other_app, std::fs::Permissions::from_mode(0o755))
                .expect("make the stand-in runnable");
        }
        std::env::set_var("RUSTLOADER_WATCH_WITH", &other_app);

        // Before any thread exists: the data folder and Downloads follow HOME.
        let home = tempfile::tempdir().expect("temporary HOME");
        std::env::set_var("HOME", home.path());
        for var in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_DOWNLOAD_DIR"] {
            std::env::remove_var(var);
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|free| free.local_addr())
            .expect("a free port")
            .port();
        // The app's torrents get one peer, on this Mac, and no public network.
        std::env::set_var("RUSTLOADER_TORRENT_PEERS", format!("127.0.0.1:{port}"));
        let data = rustloader::utils::get_database_path();
        assert!(
            data.starts_with(home.path()),
            "refusing to run: the database would be {data:?}, outside the temporary home"
        );
        rustloader::utils::check_app_data_ready().expect("data folder");

        let swarm = tokio::runtime::Runtime::new().expect("the seed's runtime");
        let (_seed, torrent) = swarm.block_on(seed(home.path(), &film, rate, port));
        println!(
            "seeding {} ({} bytes) at {rate} B/s",
            film.display(),
            std::fs::metadata(&film).map(|m| m.len()).unwrap_or(0)
        );

        let result = Check::run(iced::Settings {
            flags: (torrent, out, unplayable),
            window: window::Settings {
                size: Size::new(900.0, 600.0),
                min_size: Some(Size::new(800.0, 500.0)),
                icon: rustloader::gui::icon::load_icon(),
                platform_specific: window::settings::PlatformSpecific {
                    title_hidden: true,
                    titlebar_transparent: true,
                    fullsize_content_view: true,
                },
                ..Default::default()
            },
            fonts: rustloader::gui::theme::font_bytes(),
            default_font: rustloader::gui::theme::FONT_UI,
            antialiasing: true,
            ..Default::default()
        });
        drop(swarm);
        drop(home);
        if let Err(why) = &result {
            println!("the window ended with an error: {why}");
        }
        if !PASSED.load(Ordering::SeqCst) {
            let stage = STAGE.lock().map(|stage| stage.clone()).unwrap_or_default();
            println!("the window was gone in stage {stage}");
            println!("RESULT FAIL");
            std::process::exit(1);
        }
        println!("RESULT PASS");
        result
    }

    /// A session that has the whole film and uploads it at `rate`, and the
    /// film's `.torrent` file.
    async fn seed(
        root: &Path,
        film: &Path,
        rate: NonZeroU32,
        port: u16,
    ) -> (std::sync::Arc<librqbit::Session>, PathBuf) {
        use librqbit::{
            create_torrent, limits::LimitsConfig, spawn_utils::BlockingSpawner, AddTorrent,
            AddTorrentOptions, CreateTorrentOptions, ListenerMode, ListenerOptions, Session,
            SessionOptions,
        };
        let seeded = root.join("seed");
        std::fs::create_dir_all(&seeded).expect("mkdir");
        let name = film.file_name().expect("a file's name");
        std::fs::copy(film, seeded.join(name)).expect("copy the film");
        let created = create_torrent(
            &seeded.join(name),
            CreateTorrentOptions {
                piece_length: Some(PIECE),
                ..Default::default()
            },
            &BlockingSpawner::new(1),
        )
        .await
        .expect("create the torrent");
        let torrent = created.as_bytes().expect("bytes").to_vec();
        let torrent_file = root.join("film.torrent");
        std::fs::write(&torrent_file, &torrent).expect("write");
        let session = Session::new_with_opts(
            seeded.clone(),
            SessionOptions {
                dht: None,
                disable_trackers: true,
                disable_local_service_discovery: true,
                persistence: None,
                listen: Some(ListenerOptions {
                    mode: ListenerMode::TcpOnly,
                    listen_addr: (std::net::Ipv4Addr::LOCALHOST, port).into(),
                    ..Default::default()
                }),
                ratelimits: LimitsConfig {
                    upload_bps: Some(rate),
                    download_bps: None,
                },
                ..Default::default()
            },
        )
        .await
        .expect("the seed's session");
        let seeding = session
            .add_torrent(
                AddTorrent::from_bytes(torrent),
                Some(AddTorrentOptions {
                    overwrite: true,
                    output_folder: Some(seeded.to_string_lossy().to_string()),
                    ..Default::default()
                }),
            )
            .await
            .expect("add to the seed")
            .into_handle()
            .expect("the seed's handle");
        seeding
            .wait_until_initialized()
            .await
            .expect("the seed's check");
        // The limiter starts with a second's allowance saved up; spent here.
        session
            .ratelimits
            .prepare_for_upload(rate)
            .await
            .expect("the limiter");
        (session, torrent_file)
    }

    #[derive(Debug)]
    enum Stage {
        Start,
        /// The torrent's file list is being read.
        Inspecting,
        /// Download was pressed.
        Starting,
        /// Watch was pressed.
        Opening,
        /// The film plays from its start.
        Playing,
        /// A jump ahead of the download: the point asked for, and where the
        /// player stood right after it.
        Seeking(f64, Option<f64>),
        /// The window was closed as its red button does; the player was let
        /// go at this moment.
        Closed(Option<Instant>),
        /// Watch was pressed again.
        Reopening,
        /// The download was paused under the open player.
        Paused,
        Done,
    }

    struct Check {
        app: RustloaderApp,
        out: PathBuf,
        torrent: PathBuf,
        /// The file is not a film: the player is to give it to another app.
        unplayable: bool,
        stage: Stage,
        /// When the stage began.
        since: Instant,
        /// Every app message, as Debug text.
        seen: Vec<String>,
        task: Option<String>,
        /// When Watch was pressed.
        watch_pressed: Instant,
        first_frame: Option<Duration>,
        /// How often, and for how long, the player waited for the download
        /// after its first frame.
        waits: u32,
        /// How many of them began before the jump ahead.
        waits_at_seek: u32,
        waited: Duration,
        waiting_since: Option<Instant>,
        last_line: Instant,
        failures: Vec<String>,
        /// Open files with the download running: before Watch, while the
        /// film played, and three seconds after its window was closed.
        files: [usize; 3],
        photographed_waiting: bool,
        /// The player window is in the Dock (true), or back from it.
        docked: Option<bool>,
        /// The film is in full screen (true), or back from it.
        full_screen: Option<bool>,
    }

    #[derive(Debug, Clone)]
    enum Msg {
        App(Message),
        Tick,
        Saved(&'static str, window::Screenshot),
    }

    impl Application for Check {
        type Executor = iced::executor::Default;
        type Message = Msg;
        type Theme = Theme;
        type Flags = (PathBuf, PathBuf, bool);

        fn new((torrent, out, unplayable): Self::Flags) -> (Self, Command<Msg>) {
            // The returned command is the launch update check: not wanted here.
            let (app, _update_check) = RustloaderApp::new(Vec::new());
            let now = Instant::now();
            let check = Check {
                app,
                out,
                torrent,
                unplayable,
                stage: Stage::Start,
                since: now,
                seen: Vec::new(),
                task: None,
                watch_pressed: now,
                first_frame: None,
                waits: 0,
                waits_at_seek: 0,
                waited: Duration::ZERO,
                waiting_since: None,
                last_line: now,
                failures: Vec::new(),
                files: [0; 3],
                photographed_waiting: false,
                docked: None,
                full_screen: None,
            };
            (check, Command::none())
        }

        fn title(&self) -> String {
            self.app.title()
        }

        fn update(&mut self, message: Msg) -> Command<Msg> {
            match message {
                Msg::App(message) => {
                    let mut line = format!("{message:?}");
                    line.truncate(400);
                    self.seen.push(line);
                    self.app.update(message).map(Msg::App)
                }
                Msg::Saved(name, shot) => {
                    let path = self.out.join(format!("{name}.png"));
                    image::save_buffer(
                        &path,
                        &shot.bytes,
                        shot.size.width,
                        shot.size.height,
                        image::ColorType::Rgba8,
                    )
                    .expect("write the screenshot");
                    println!("saved {}", path.display());
                    Command::none()
                }
                Msg::Tick => self.advance(),
            }
        }

        fn view(&self) -> Element<'_, Msg> {
            self.app.view().map(Msg::App)
        }

        fn theme(&self) -> Theme {
            self.app.theme()
        }

        fn subscription(&self) -> Subscription<Msg> {
            Subscription::batch([
                self.app.subscription().map(Msg::App),
                iced::time::every(Duration::from_millis(100)).map(|_| Msg::Tick),
            ])
        }
    }

    impl Check {
        fn send(&mut self, message: Message) -> Command<Msg> {
            self.update(Msg::App(message))
        }

        fn saw(&self, text: &str) -> bool {
            self.seen.iter().any(|line| line.contains(text))
        }

        fn to(&mut self, stage: Stage) {
            println!(
                "[{:6.1?}] {:?} -> {stage:?}",
                self.since.elapsed(),
                self.stage
            );
            if let Ok(mut last) = STAGE.lock() {
                *last = format!("{stage:?}");
            }
            self.stage = stage;
            self.since = Instant::now();
        }

        /// Give up on the stage: say why, and end the run as failed.
        fn fail(&mut self, why: &str) -> Command<Msg> {
            println!("FAIL in {:?}: {why}", self.stage);
            for line in self.seen.iter().rev().take(12).rev() {
                println!("    {line}");
            }
            self.failures.push(why.to_string());
            self.to(Stage::Done);
            window::close(window::Id::MAIN)
        }

        fn main_shot(name: &'static str) -> Command<Msg> {
            window::screenshot(window::Id::MAIN, move |shot| Msg::Saved(name, shot))
        }

        fn advance(&mut self) -> Command<Msg> {
            let waited = self.since.elapsed();
            let late = |limit: u64| waited > Duration::from_secs(limit);
            match self.stage {
                Stage::Start => {
                    if waited < Duration::from_secs(2) {
                        return Command::none();
                    }
                    let link = self.torrent.to_string_lossy().into_owned();
                    self.to(Stage::Inspecting);
                    Command::batch([
                        self.send(Message::UrlInputChanged(link)),
                        self.send(Message::DownloadButtonPressed),
                    ])
                }
                Stage::Inspecting => {
                    if self.saw("TorrentInspected") {
                        self.to(Stage::Starting);
                        self.send(Message::DownloadButtonPressed)
                    } else if late(60) {
                        self.fail("the torrent was not read (is yt-dlp on PATH?)")
                    } else {
                        Command::none()
                    }
                }
                Stage::Starting => {
                    let started = self
                        .seen
                        .iter()
                        .find(|line| line.contains("DownloadStarted"));
                    let task = started.and_then(|line| {
                        let from = line.find("task_id: \"")? + "task_id: \"".len();
                        let to = line[from..].find('"')?;
                        Some(line[from..from + to].to_string())
                    });
                    match task {
                        Some(task) => {
                            self.task = Some(task.clone());
                            self.files[0] = open_files();
                            self.watch_pressed = Instant::now();
                            self.to(Stage::Opening);
                            Command::batch([
                                self.send(Message::SwitchToQueue),
                                self.send(Message::WatchTorrent { task, file: 0 }),
                            ])
                        }
                        None if late(60) => self.fail("the download did not start"),
                        None => Command::none(),
                    }
                }
                Stage::Opening => {
                    // Watch is answered with no address until the torrent
                    // has been added to the engine: asked again, as a second
                    // click would.
                    let refused = self
                        .seen
                        .iter()
                        .rposition(|line| line.contains("WatchReady"));
                    let handed = self.out.join(HANDED_OVER).exists();
                    if let Some(at) = refused.filter(|_| self.app.watching().is_none() && !handed) {
                        println!("Watch was answered: {}", self.seen[at]);
                        self.seen[at] = String::new();
                        let task = self.task.clone().expect("a task");
                        return Command::perform(
                            async { tokio::time::sleep(Duration::from_millis(500)).await },
                            move |()| Msg::App(Message::WatchTorrent { task, file: 0 }),
                        );
                    }
                    if self.app.watching().is_some() {
                        println!(
                            "the player window opened {:.2?} after Watch",
                            self.watch_pressed.elapsed()
                        );
                        self.to(Stage::Playing);
                        Command::none()
                    } else if handed {
                        self.fail(
                            "the file went to another app and Rustloader's player never opened",
                        )
                    } else if late(30) {
                        self.fail("Rustloader's player did not open")
                    } else {
                        Command::none()
                    }
                }
                Stage::Playing if self.unplayable => {
                    // The stand-in makes its file before it writes to it.
                    let handed = std::fs::read_to_string(self.out.join(HANDED_OVER))
                        .ok()
                        .filter(|address| address.starts_with("http://127.0.0.1:"));
                    match handed.filter(|_| self.app.watching().is_none()) {
                        Some(address) => {
                            println!(
                                "the player gave the file up {waited:.1?} after its window opened, \
                                 and the other app was given {address}"
                            );
                            self.to(Stage::Done);
                            Command::none()
                        }
                        None if late(60) => {
                            self.fail("a file the player can't read was not given to another app")
                        }
                        None => {
                            self.follow();
                            Command::none()
                        }
                    }
                }
                Stage::Playing => {
                    let Some(state) = self.follow() else {
                        return self.fail("the player closed by itself");
                    };
                    if let Phase::Failed(why) = &state.phase {
                        let why = format!("the player failed: {why}");
                        return self.fail(&why);
                    }
                    // Into the Dock and back while it plays: a window out of
                    // sight is not a closed one, and the film goes on.
                    let number = self
                        .app
                        .watching()
                        .map(|(player, _)| player.window_number());
                    match (self.docked, number) {
                        (None, Some(number)) if state.position >= 3.0 => {
                            if !press(number, Press::ToDock) {
                                return self.fail("the player window was not found to minimise it");
                            }
                            self.docked = Some(true);
                        }
                        (Some(true), Some(number)) if state.position >= 5.5 => {
                            press(number, Press::FromDock);
                            println!("the film went on with its window in the Dock");
                            self.docked = Some(false);
                        }
                        _ => {}
                    }
                    // Into full screen and back, as the window's green button
                    // does: a film in full screen is not a closed window
                    // either.
                    match (self.docked, self.full_screen, number) {
                        (Some(false), None, Some(number)) if state.position >= 7.0 => {
                            press(number, Press::FullScreen);
                            self.full_screen = Some(true);
                        }
                        (_, Some(true), Some(number)) if state.position >= 9.5 => {
                            let all = windows(number);
                            // Behind a locked screen, or with the display
                            // asleep, macOS takes no window to full screen:
                            // then this step has shown nothing, and says so.
                            if all.contains("(the player's), full screen") {
                                println!("full screen: the film went on in it; this app's windows: {all}");
                                press(number, Press::FullScreen);
                            } else {
                                println!("full screen: not checked, the window did not go there; this app's windows: {all}");
                            }
                            self.full_screen = Some(false);
                        }
                        _ => {}
                    }
                    if state.position >= 12.0 && state.showing && self.full_screen == Some(false) {
                        let Some(duration) = state.duration else {
                            return self.fail("the film's length is not known after 12 s");
                        };
                        self.photograph("player-playing");
                        self.files[1] = open_files();
                        // Well past what has arrived at the seed's rate.
                        let target = (duration * 0.6).floor();
                        if let Some((player, _)) = self.app.watching() {
                            player.seek(target);
                        }
                        println!("seek to {target:.0} s of {duration:.1} s");
                        // A wait from here on is one after the jump.
                        if let Some(since) = self.waiting_since.take() {
                            self.waited += since.elapsed();
                        }
                        self.waits_at_seek = self.waits;
                        self.to(Stage::Seeking(target, None));
                        return Self::main_shot("main-window-while-playing");
                    }
                    if late(120) {
                        return self.fail("12 seconds of the film did not play in 2 minutes");
                    }
                    Command::none()
                }
                Stage::Seeking(target, landed) => {
                    let Some(state) = self.follow() else {
                        return self.fail("the player closed by itself");
                    };
                    if let Phase::Failed(why) = &state.phase {
                        let why = format!("the player failed after the seek: {why}");
                        return self.fail(&why);
                    }
                    // The player lands on a frame it can start from, near
                    // the point asked for; playing on from there needs
                    // pieces the download had not reached. Ten seconds is
                    // too short for the film to get there by playing.
                    let Some(landed) = landed else {
                        if state.position >= target - 5.0 {
                            println!("the player landed at {:.1} s", state.position);
                            self.stage = Stage::Seeking(target, Some(state.position));
                        } else if late(10) {
                            return self.fail("the player did not move to the seek point");
                        }
                        return Command::none();
                    };
                    let there = state.position >= landed + 3.0
                        && state.phase == Phase::Playing
                        && state.showing;
                    if there {
                        if self.waits == self.waits_at_seek {
                            return self.fail(
                                "after the jump the app never said the film was waiting for the download",
                            );
                        }
                        println!(
                            "3 s of film played from the seek point, {:.1?} after the seek",
                            self.since.elapsed()
                        );
                        self.photograph("player-after-seek");
                        let number = self
                            .app
                            .watching()
                            .map_or(0, |(player, _)| player.window_number());
                        if !press(number, Press::Close) {
                            return self.fail("the player window was not found to close it");
                        }
                        self.to(Stage::Closed(None));
                    } else if late(180) {
                        return self
                            .fail("playback did not go on from the seek point in 3 minutes");
                    }
                    Command::none()
                }
                Stage::Closed(None) => {
                    if self.app.watching().is_none() {
                        println!("closed: the app let go of the player {waited:.2?} later");
                        self.stage = Stage::Closed(Some(Instant::now()));
                    } else if late(5) {
                        return self.fail("the app kept a player whose window was closed");
                    }
                    Command::none()
                }
                Stage::Closed(Some(let_go)) => {
                    if let_go.elapsed() < Duration::from_secs(3) {
                        return Command::none();
                    }
                    self.files[2] = open_files();
                    let task = self.task.clone().expect("a task");
                    self.watch_pressed = Instant::now();
                    self.to(Stage::Reopening);
                    self.send(Message::WatchTorrent { task, file: 0 })
                }
                Stage::Reopening => {
                    let playing = self.follow().is_some_and(|state| {
                        state.showing && state.phase == Phase::Playing && state.position > 1.0
                    });
                    if playing {
                        println!("opened again and playing after {waited:.1?}");
                        let task = self.task.clone().expect("a task");
                        self.to(Stage::Paused);
                        self.send(Message::PauseDownload(task))
                    } else if late(60) {
                        self.fail("the film did not play when opened again")
                    } else {
                        Command::none()
                    }
                }
                Stage::Paused => {
                    if self.app.watching().is_none() {
                        println!("the player closed {waited:.2?} after the download was paused");
                        self.summary();
                        self.to(Stage::Done);
                        return Command::batch([
                            Self::main_shot("main-window-after"),
                            Command::perform(
                                async { tokio::time::sleep(Duration::from_secs(1)).await },
                                |()| Msg::Tick,
                            ),
                        ]);
                    }
                    if late(15) {
                        return self.fail("the player stayed open over a paused download");
                    }
                    Command::none()
                }
                Stage::Done => {
                    if waited < Duration::from_secs(2) {
                        return Command::none();
                    }
                    PASSED.store(self.failures.is_empty(), Ordering::SeqCst);
                    window::close(window::Id::MAIN)
                }
            }
        }

        /// Read the player, count its waits, and print a line a second.
        fn follow(&mut self) -> Option<rustloader::gui::player::PlayerState> {
            // The player's own account, and what the app tells the user.
            let (state, told) = self
                .app
                .watching()
                .map(|(player, told)| (player.state(), told.clone()))?;
            if self.first_frame.is_none() && state.showing && state.position > 0.0 {
                let after = self.watch_pressed.elapsed();
                println!("first frame {after:.2?} after Watch");
                self.first_frame = Some(after);
            }
            let waiting = self.first_frame.is_some() && told == Phase::Waiting;
            match (waiting, self.waiting_since) {
                (true, None) => {
                    self.waits += 1;
                    self.waiting_since = Some(Instant::now());
                    println!(
                        "  the player waits for the download at {:.1} s",
                        state.position
                    );
                }
                (false, Some(since)) => {
                    self.waited += since.elapsed();
                    self.waiting_since = None;
                }
                _ => {}
            }
            // The window's title says so while it waits (set by the app's own
            // tick, so a moment after the phase).
            if !self.photographed_waiting
                && self
                    .waiting_since
                    .is_some_and(|since| since.elapsed() > Duration::from_millis(1200))
            {
                self.photographed_waiting = true;
                self.photograph("player-waiting");
            }
            if self.last_line.elapsed() >= Duration::from_secs(1) {
                self.last_line = Instant::now();
                let (cpu, memory) = process_load();
                println!(
                    "  {:?} at {:5.1} s of {:?}, frame shown: {}, cpu {cpu}%, memory {memory} MB, open files {}",
                    told,
                    state.position,
                    state.duration.map(|d| (d * 10.0).round() / 10.0),
                    state.showing,
                    open_files()
                );
            }
            Some(state)
        }

        fn photograph(&self, name: &str) {
            let Some((player, _)) = self.app.watching() else {
                return;
            };
            let path = self.out.join(format!("{name}.png"));
            match photograph(player.window_number(), &path) {
                Ok(()) => println!("saved {}", path.display()),
                Err(why) => println!("no photograph of the player window: {why}"),
            }
        }

        fn summary(&mut self) {
            if let Some(since) = self.waiting_since.take() {
                self.waited += since.elapsed();
            }
            let (cpu, memory) = process_load();
            println!(
                "summary: first frame {:.2?} after Watch; {} wait(s) for the download after it, {:.1?} in all; \
                 open files with the download running: {} before Watch, {} while playing, {} three seconds \
                 after the window was closed; cpu {cpu}%, memory {memory} MB at the end",
                self.first_frame.unwrap_or_default(),
                self.waits,
                self.waited,
                self.files[0],
                self.files[1],
                self.files[2]
            );
            if self.files[2] >= self.files[1] {
                self.failures
                    .push("closing the player released none of its open files".to_string());
            }
            if self.first_frame.is_none() {
                self.failures.push("no frame was shown".to_string());
            }
        }
    }

    /// This process's CPU share and resident memory, as `ps` gives them.
    fn process_load() -> (String, u64) {
        let out = std::process::Command::new("/bin/ps")
            .args(["-o", "%cpu=,rss=", "-p", &std::process::id().to_string()])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default();
        let mut fields = out.split_whitespace();
        let cpu = fields.next().unwrap_or("?").to_string();
        let memory = fields
            .next()
            .and_then(|kb| kb.parse::<u64>().ok())
            .unwrap_or(0)
            / 1024;
        (cpu, memory)
    }

    /// How many file descriptors this process has open.
    fn open_files() -> usize {
        std::fs::read_dir("/dev/fd").map_or(0, Iterator::count)
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect([f64; 4]);
    // SAFETY: four doubles, as CGRect is on 64-bit macOS.
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct(
            "CGRect",
            &[
                Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]),
                Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]),
            ],
        );
    }
    #[repr(C)]
    struct CGImage([u8; 0]);
    // SAFETY: only ever used behind a pointer, as `CGImageRef`.
    unsafe impl RefEncode for CGImage {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        static CGRectNull: Rect;
        fn CGWindowListCreateImage(
            bounds: Rect,
            list: u32,
            window: u32,
            image: u32,
        ) -> *mut CGImage;
        fn CGImageRelease(image: *mut CGImage);
    }

    /// A picture of one of this process's own windows, as the window server
    /// draws it, saved as PNG. (macOS asks for no permission for one's own
    /// windows.)
    fn photograph(window_number: isize, to: &Path) -> Result<(), String> {
        // kCGWindowListOptionIncludingWindow, kCGWindowImageBoundsIgnoreFraming.
        const ONLY_THIS_WINDOW: u32 = 1 << 3;
        const NO_SHADOW: u32 = 1 << 0;
        // NSBitmapImageFileTypePNG.
        const PNG: usize = 4;
        // SAFETY: Core Graphics is called with its own constants and a
        // window number; the image is released; each message is sent with the
        // types AppKit declares (checked by objc2 in a debug build).
        unsafe {
            let image = CGWindowListCreateImage(
                CGRectNull,
                ONLY_THIS_WINDOW,
                window_number as u32,
                NO_SHADOW,
            );
            if image.is_null() {
                return Err("the window server gave no image".to_string());
            }
            let class = AnyClass::get("NSBitmapImageRep").ok_or("no NSBitmapImageRep")?;
            let bitmap: Option<Id<AnyObject>> =
                msg_send_id![msg_send_id![class, alloc], initWithCGImage: image];
            CGImageRelease(image);
            let bitmap = bitmap.ok_or("no bitmap")?;
            let none: Id<AnyObject> = msg_send_id![
                AnyClass::get("NSDictionary").ok_or("no NSDictionary")?,
                dictionary
            ];
            let png: Option<Id<AnyObject>> =
                msg_send_id![&bitmap, representationUsingType: PNG, properties: &*none];
            let png = png.ok_or("no PNG")?;
            let bytes: *const std::ffi::c_void = msg_send![&png, bytes];
            let length: usize = msg_send![&png, length];
            if bytes.is_null() || length == 0 {
                return Err("an empty PNG".to_string());
            }
            let bytes = std::slice::from_raw_parts(bytes.cast::<u8>(), length);
            std::fs::write(to, bytes).map_err(|e| e.to_string())
        }
    }

    // NSWindowStyleMaskFullScreen.
    const IN_FULL_SCREEN: usize = 1 << 14;

    /// This app's windows as AppKit has them: number, class, on screen or
    /// not, the player's own marked, in full screen or not.
    fn windows(player: isize) -> String {
        // SAFETY: as in `press`.
        unsafe {
            let Some(application) = AnyClass::get("NSApplication") else {
                return String::new();
            };
            let app: *mut AnyObject = msg_send![application, sharedApplication];
            let all: *mut AnyObject = msg_send![app, windows];
            let count: usize = msg_send![all, count];
            let mut lines = Vec::new();
            for at in 0..count {
                let window: *mut AnyObject = msg_send![all, objectAtIndex: at];
                let number: isize = msg_send![window, windowNumber];
                let visible: bool = msg_send![window, isVisible];
                let style: usize = msg_send![window, styleMask];
                let state = if visible {
                    "on screen"
                } else {
                    "not on screen"
                };
                let whose = if number == player {
                    " (the player's)"
                } else {
                    ""
                };
                let full = if style & IN_FULL_SCREEN != 0 {
                    ", full screen"
                } else {
                    ""
                };
                let class = (*window).class().name();
                lines.push(format!("{number} {class} {state}{whose}{full}"));
            }
            lines.join("; ")
        }
    }

    /// A button of a window's title bar.
    enum Press {
        Close,
        ToDock,
        FromDock,
        /// The green button: into full screen, or out of it.
        FullScreen,
    }

    /// Do to the window what a click on that button does.
    fn press(window_number: isize, button: Press) -> bool {
        // SAFETY: on the main thread (an Iced update); `NSApp` exists while
        // the window does; each message has the types AppKit declares.
        unsafe {
            let Some(application) = AnyClass::get("NSApplication") else {
                return false;
            };
            let app: *mut AnyObject = msg_send![application, sharedApplication];
            let window: *mut AnyObject = msg_send![app, windowWithWindowNumber: window_number];
            if window.is_null() {
                return false;
            }
            let nobody: *const AnyObject = std::ptr::null();
            let _: () = match button {
                Press::Close => msg_send![window, performClose: nobody],
                Press::ToDock => msg_send![window, miniaturize: nobody],
                Press::FromDock => msg_send![window, deminiaturize: nobody],
                Press::FullScreen => msg_send![window, toggleFullScreen: nobody],
            };
            true
        }
    }
}
