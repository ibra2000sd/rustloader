//! The update notification in the real app, in a real window, against mocked
//! GitHub release metadata: nothing is published and the real endpoint is not
//! touched. A local server answers like `releases/latest` for each case; the
//! app's own check (`update_check::check_if_enabled`) asks it, and the answer
//! goes to the app as the launch check's would. Each state is captured from
//! the app's own frames (no Screen Recording permission needed).
//!
//! Cases: a newer stable release; the same version (first answer, then a
//! `304` for its ETag); an older release; no connection; a server error; a
//! rate limit; a skipped version; and a later release after the skip. Download Update is pressed once, for
//! real: it opens the release file's address in the default browser (the
//! mocked release doesn't exist, so GitHub answers 404), and the `open`
//! command it ran is printed.
//!
//! Everything runs under a temporary `HOME`, deleted at the end:
//! `cargo run --example update_shots -- <out-dir>`. Unix only.

use iced::{window, Application, Command, Element, Size, Subscription, Theme};
use rustloader::gui::app::SettingsSection;
use rustloader::gui::{Message, RustloaderApp};
use rustloader::utils::update_check;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RELEASES: &str = "https://github.com/ibra2000sd/rustloader/releases";
const SAME_ETAG: &str = "W/\"same-release\"";

fn main() -> iced::Result {
    if !cfg!(unix) {
        eprintln!("update_shots: unix only (the data folder must follow HOME)");
        std::process::exit(2);
    }
    let Some(out) = std::env::args().nth(1) else {
        eprintln!("usage: update_shots <out-dir>");
        std::process::exit(2);
    };

    // Before any thread exists: the data folder follows HOME.
    let home = tempfile::tempdir().expect("temporary HOME");
    std::env::set_var("HOME", home.path());
    for var in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_DOWNLOAD_DIR"] {
        std::env::remove_var(var);
    }
    let data = rustloader::utils::get_database_path();
    assert!(
        data.starts_with(home.path()),
        "refusing to run: the database would be {data:?}, outside the temporary home"
    );
    rustloader::utils::check_app_data_ready().expect("data folder");
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).expect("output folder");

    let result = Shots::run(iced::Settings {
        flags: (out, mock_github()),
        window: window::Settings {
            size: Size::new(900.0, 600.0),
            min_size: Some(Size::new(800.0, 500.0)),
            decorations: true,
            transparent: false,
            icon: rustloader::gui::icon::load_icon(),
            #[cfg(target_os = "macos")]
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
    drop(home);
    result
}

/// A local stand-in for `api.github.com/.../releases/latest`, one path per
/// case. Returns its base address.
fn mock_github() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut request = Vec::new();
            let mut buf = [0u8; 2048];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let request = String::from_utf8_lossy(&request).to_lowercase();
            let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
            let response = match path.as_str() {
                "/newer" => release("v0.12.0", "W/\"newer-release\""),
                "/newest" => release("v0.12.1", "W/\"newest-release\""),
                "/same"
                    if request
                        .contains(&format!("if-none-match: {}", SAME_ETAG.to_lowercase())) =>
                {
                    "HTTP/1.1 304 Not Modified\r\ncontent-length: 0\r\n\r\n".to_string()
                }
                "/same" => release("v0.11.0", SAME_ETAG),
                "/older" => release("v0.10.0", "W/\"older-release\""),
                "/error" => {
                    "HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\n\r\n".to_string()
                }
                "/limited" => "HTTP/1.1 403 Forbidden\r\nx-ratelimit-remaining: 0\r\n\
                               x-ratelimit-reset: 1893456000\r\ncontent-length: 0\r\n\r\n"
                    .to_string(),
                _ => "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n".to_string(),
            };
            let _ = stream.write_all(response.as_bytes());
        }
    });
    base
}

/// A `200` like GitHub's for a published release, with its usual files.
fn release(tag: &str, etag: &str) -> String {
    let version = tag.trim_start_matches('v');
    let asset = |name: &str| {
        format!(
            r#"{{"name": "{name}", "browser_download_url": "{RELEASES}/download/{tag}/{name}"}}"#
        )
    };
    let body = format!(
        r#"{{"tag_name": "{tag}", "html_url": "{RELEASES}/tag/{tag}", "draft": false, "prerelease": false,
            "assets": [{}, {}, {}, {}]}}"#,
        asset(&format!("Rustloader-{version}.dmg")),
        asset("rustloader-windows-x86_64.zip"),
        asset("rustloader-linux-x86_64.tar.gz"),
        asset("SHA256SUMS.txt"),
    );
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\netag: {etag}\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
}

enum Step {
    Wait(Duration),
    /// The app's update check against a mock case, with an ETag to send.
    Check(&'static str, Option<&'static str>),
    /// Until every check's answer has reached the app.
    Applied,
    Send(Message),
    /// Record every `/usr/bin/open` command line for the next two seconds.
    WatchOpen,
    Shot(&'static str),
    Resize(f32, f32),
    Close,
}

struct Shots {
    app: RustloaderApp,
    out: PathBuf,
    github: String,
    steps: VecDeque<Step>,
    started: Instant,
    opened: Arc<Mutex<Vec<String>>>,
    /// Checks whose answer hasn't reached the app yet.
    pending: usize,
}

#[derive(Debug, Clone)]
enum Msg {
    App(Message),
    Tick,
    Saved(&'static str, window::Screenshot),
}

fn script() -> VecDeque<Step> {
    use Step::*;
    let settle = || Wait(Duration::from_millis(900));
    let updates = || {
        [
            Send(Message::SwitchToSettings),
            Send(Message::SettingsSectionSelected(SettingsSection::Updates)),
            settle(),
        ]
    };
    let mut s = vec![Wait(Duration::from_secs(2))];
    // A newer stable release: the banner, and Settings.
    s.extend([
        Check("/newer", None),
        Applied,
        settle(),
        Shot("01-newer-banner"),
    ]);
    s.extend(updates());
    s.extend([
        Shot("02-newer-settings"),
        Send(Message::SwitchToMain),
        settle(),
    ]);
    // Download Update, for real.
    s.extend([
        WatchOpen,
        Send(Message::DownloadUpdate),
        Wait(Duration::from_secs(3)),
        Shot("03-after-download-update"),
    ]);
    // Later hides it for now.
    s.extend([
        Send(Message::DismissUpdateBanner),
        settle(),
        Shot("04-later"),
    ]);
    // The same version, then the same answer again by ETag (304).
    s.extend(updates());
    s.extend([
        Check("/same", None),
        Applied,
        settle(),
        Shot("05-same-version"),
    ]);
    s.extend([
        Check("/same", Some(SAME_ETAG)),
        Applied,
        settle(),
        Shot("06-same-version-304"),
    ]);
    // An older release, no connection, a server error, a rate limit.
    s.extend([
        Check("/older", None),
        Applied,
        settle(),
        Shot("07-older-release"),
    ]);
    s.extend([
        Check("offline", None),
        Applied,
        settle(),
        Shot("08-offline"),
    ]);
    s.extend([
        Check("/error", None),
        Applied,
        settle(),
        Shot("09-server-error"),
    ]);
    s.extend([
        Check("/limited", None),
        Applied,
        settle(),
        Shot("10-rate-limited"),
    ]);
    // Offered again by a later check, then skipped in Settings: not offered.
    s.extend([
        Send(Message::SwitchToMain),
        Check("/newer", None),
        Applied,
        settle(),
        Shot("11-newer-again"),
    ]);
    s.extend(updates());
    s.extend([
        Send(Message::SkipUpdateVersion),
        settle(),
        Shot("12-skipped-settings"),
    ]);
    s.extend([
        Send(Message::SwitchToMain),
        Check("/newer", None),
        Applied,
        settle(),
        Shot("13-skipped-no-banner"),
    ]);
    // A release that isn't skipped: the banner in Light, then the smallest window.
    s.extend([
        Send(Message::AppearanceChanged(true)),
        Check("/newest", None),
        Applied,
        settle(),
        Shot("14-newest-banner-light"),
        Resize(800.0, 500.0),
        Wait(Duration::from_millis(1500)),
        Shot("15-newest-banner-light-800x500"),
    ]);
    s.extend(updates());
    s.extend([
        Shot("16-settings-light-800x500"),
        Wait(Duration::from_secs(1)),
        Close,
    ]);
    s.into()
}

impl Application for Shots {
    type Executor = iced::executor::Default;
    type Message = Msg;
    type Theme = Theme;
    type Flags = (PathBuf, String);

    fn new((out, github): Self::Flags) -> (Self, Command<Msg>) {
        // The returned command is the launch checks against the real
        // endpoints: not wanted here.
        let (app, _launch_checks) = RustloaderApp::new(Vec::new());
        let shots = Shots {
            app,
            out,
            github,
            steps: script(),
            started: Instant::now(),
            opened: Arc::new(Mutex::new(Vec::new())),
            pending: 0,
        };
        (shots, Command::none())
    }

    fn title(&self) -> String {
        self.app.title()
    }

    fn update(&mut self, message: Msg) -> Command<Msg> {
        match message {
            Msg::App(message) => {
                if matches!(message, Message::UpdateCheckCompleted(_)) {
                    self.pending = self.pending.saturating_sub(1);
                }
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
                .expect("write screenshot");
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
            iced::time::every(Duration::from_millis(200)).map(|_| Msg::Tick),
        ])
    }
}

impl Shots {
    /// Run steps until one has to wait.
    fn advance(&mut self) -> Command<Msg> {
        let mut commands = Vec::new();
        while let Some(step) = self.steps.front() {
            match step {
                Step::Wait(time) if self.started.elapsed() < *time => break,
                Step::Applied if self.pending > 0 => break,
                _ => {}
            }
            match self.steps.pop_front().expect("a step") {
                Step::Check(case, etag) => {
                    // A closed port stands for no connection.
                    let url = match case {
                        "offline" => {
                            let port = TcpListener::bind("127.0.0.1:0")
                                .and_then(|l| l.local_addr())
                                .map(|a| a.port())
                                .expect("free port");
                            format!("http://127.0.0.1:{port}/")
                        }
                        path => format!("{}{path}", self.github),
                    };
                    println!("check: {case} (If-None-Match: {etag:?})");
                    self.pending += 1;
                    commands.push(Command::perform(
                        async move {
                            update_check::check_if_enabled(
                                true,
                                &url,
                                env!("CARGO_PKG_VERSION"),
                                etag.map(str::to_string),
                            )
                            .await
                            .expect("checks are on")
                            .map(|outcome| outcome.update)
                        },
                        |result| {
                            println!("  answer: {result:?}");
                            Msg::App(Message::UpdateCheckCompleted(result))
                        },
                    ));
                }
                Step::Send(message) => commands.push(self.update(Msg::App(message))),
                Step::WatchOpen => {
                    let opened = Arc::clone(&self.opened);
                    std::thread::spawn(move || {
                        let until = Instant::now() + Duration::from_secs(2);
                        while Instant::now() < until {
                            if let Ok(ps) = std::process::Command::new("ps")
                                .args(["-axo", "args="])
                                .output()
                            {
                                for line in String::from_utf8_lossy(&ps.stdout).lines() {
                                    let mut seen = opened.lock().expect("lock");
                                    if line.starts_with("/usr/bin/open ")
                                        && !seen.iter().any(|s| s == line)
                                    {
                                        println!("opened: {line}");
                                        seen.push(line.to_string());
                                    }
                                }
                            }
                        }
                    });
                }
                Step::Shot(name) => commands.push(window::screenshot(window::Id::MAIN, move |s| {
                    Msg::Saved(name, s)
                })),
                Step::Resize(w, h) => {
                    commands.push(window::resize(window::Id::MAIN, Size::new(w, h)))
                }
                Step::Close => commands.push(window::close(window::Id::MAIN)),
                Step::Wait(_) | Step::Applied => {}
            }
            self.started = Instant::now();
        }
        Command::batch(commands)
    }
}
