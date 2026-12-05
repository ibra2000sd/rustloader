//! Screenshots of the real app in a real window: `RustloaderApp` with the
//! window settings `main.rs` uses, drawn by the GPU renderer and captured by
//! iced from its own frames, so no Screen Recording permission is needed.
//! It walks New Download, a real video's preview, the Queue, History and
//! Settings, in Dark and Light, at several window sizes.
//!
//! Everything runs under a temporary `HOME` (deleted at the end): the user's
//! own data folder and Downloads are never touched. The video is checked and
//! downloaded once, with the tools in `RUSTLOADER_REAL_TOOLS`:
//!
//! `RUSTLOADER_REAL_TOOLS=<app>/Contents/Resources/bin \
//!  cargo run --example window_shots -- <out-dir> <video-url> [slow-file-url]`
//!
//! The video is short and finishes before its row can be captured in
//! progress. With `slow-file-url` (a file served slowly, for instance by
//! `tools/local-ci/http_fixture.py --cap`), that file is queued last and its
//! row is captured while it downloads, in both themes.
//!
//! With a `.torrent` file in the video's place, it walks that torrent's
//! preview, its Queue row and the Search page instead (Search asks its
//! sources on the network). Set `RUSTLOADER_TORRENT_PEERS=127.0.0.1:9` so
//! the torrent looks for no peer: the row is captured as it waits.
//!
//! Unix only: on Windows the data folder doesn't follow `HOME`.

use iced::{window, Application, Command, Element, Size, Subscription, Theme};
use rustloader::gui::app::SettingsSection;
use rustloader::gui::{Message, RustloaderApp};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() -> iced::Result {
    if !cfg!(unix) {
        eprintln!("window_shots: unix only (the data folder must follow HOME)");
        std::process::exit(2);
    }
    let mut args = std::env::args().skip(1);
    let (Some(out), Some(url)) = (args.next(), args.next()) else {
        eprintln!("usage: window_shots <out-dir> <video-url> [slow-file-url]");
        std::process::exit(2);
    };
    let slow = args.next();
    let tools = std::env::var("RUSTLOADER_REAL_TOOLS")
        .ok()
        .and_then(|t| std::fs::canonicalize(t).ok())
        .filter(|t| t.join("yt-dlp").exists())
        .expect("RUSTLOADER_REAL_TOOLS: a folder holding yt-dlp, deno and ffmpeg");

    // Before any thread exists: the data folder and Downloads follow HOME.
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
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", tools.display()));
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).expect("output folder");

    let result = Shots::run(iced::Settings {
        flags: (out, url, slow),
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

enum Step {
    Wait(Duration),
    /// Until an app message containing the text arrives (or the time is up).
    Until(&'static str, Duration),
    Send(Message),
    Shot(&'static str),
    Resize(f32, f32),
    Close,
}

struct Shots {
    app: RustloaderApp,
    out: PathBuf,
    steps: VecDeque<Step>,
    /// Every app message, as Debug text, for `Until`.
    seen: Vec<String>,
    /// When the current step started.
    started: Instant,
    /// Where in `seen` the last `Send` was: `Until` looks from there, so an
    /// answer that arrives before the wait begins still counts.
    last_send: usize,
}

#[derive(Debug, Clone)]
enum Msg {
    App(Message),
    Tick,
    Saved(&'static str, window::Screenshot),
}

/// A torrent's preview, its Queue row and the Search page.
fn torrent_script(file: &str) -> VecDeque<Step> {
    use Step::*;
    let settle = || Wait(Duration::from_millis(1500));
    let first_file = |on| {
        Send(Message::TorrentFileToggled {
            task: None,
            index: 0,
            on,
        })
    };
    VecDeque::from([
        Wait(Duration::from_secs(2)),
        Send(Message::TorrentFileChosen(Some(file.into()))),
        Until("TorrentInspected", Duration::from_secs(30)),
        settle(),
        Shot("t01-torrent-preview-dark"),
        first_file(false),
        settle(),
        Shot("t02-torrent-one-file-left-out-dark"),
        first_file(true),
        Resize(1280.0, 800.0),
        settle(),
        Shot("t03-torrent-preview-dark-1280x800"),
        Resize(800.0, 500.0),
        Send(Message::AppearanceChanged(true)),
        settle(),
        Shot("t04-torrent-preview-light-800x500"),
        Resize(900.0, 600.0),
        Send(Message::DownloadButtonPressed),
        Until("DownloadStarted", Duration::from_secs(20)),
        Send(Message::SwitchToQueue),
        Wait(Duration::from_secs(3)),
        Shot("t05-queue-torrent-light"),
        Send(Message::AppearanceChanged(false)),
        settle(),
        Shot("t06-queue-torrent-dark"),
        Send(Message::SwitchToSearch),
        settle(),
        Shot("t07-search-dark"),
        Send(Message::SearchWordsChanged("debian".to_string())),
        Send(Message::SearchSubmitted),
        Until("SearchAnswered", Duration::from_secs(60)),
        // The other sources answer in their own time.
        Wait(Duration::from_secs(8)),
        Shot("t08-search-results-dark"),
        Send(Message::AppearanceChanged(true)),
        settle(),
        Shot("t09-search-results-light"),
        Resize(1440.0, 900.0),
        settle(),
        Shot("t10-search-results-light-1440x900"),
        Resize(800.0, 500.0),
        settle(),
        Shot("t11-search-results-light-800x500"),
        Resize(900.0, 600.0),
        Send(Message::SwitchToSettings),
        Send(Message::SettingsSectionSelected(SettingsSection::Downloads)),
        settle(),
        Shot("t12-settings-downloads-light"),
        Wait(Duration::from_secs(1)),
        Close,
    ])
}

fn script(url: &str, slow: Option<&str>) -> VecDeque<Step> {
    use Step::*;
    if url.ends_with(".torrent") {
        return torrent_script(url);
    }
    let check = |url: &str| {
        [
            Send(Message::UrlInputChanged(url.to_string())),
            Send(Message::DownloadButtonPressed),
        ]
    };
    let settle = || Wait(Duration::from_millis(900));
    let mut s = vec![Wait(Duration::from_secs(2)), Shot("01-new-download-dark")];
    s.extend(check(url));
    s.extend([
        Until("Some(Handle", Duration::from_secs(180)),
        settle(),
        Shot("02-video-preview-dark"),
        Send(Message::ToggleAdvancedOptions),
        settle(),
        Shot("03-video-preview-advanced-dark"),
        Send(Message::ToggleAdvancedOptions),
        Send(Message::DownloadButtonPressed),
        Until("DownloadStarted", Duration::from_secs(60)),
        Send(Message::SwitchToQueue),
        Wait(Duration::from_millis(2500)),
        Shot("04-queue-active-dark"),
        Until("DownloadCompleted", Duration::from_secs(240)),
        settle(),
        Shot("05-queue-done-dark"),
        Send(Message::SwitchToHistory),
        Wait(Duration::from_secs(2)),
        Shot("06-history-dark"),
        Send(Message::SwitchToSettings),
        settle(),
        Shot("07-settings-general-dark"),
        Send(Message::SettingsSectionSelected(SettingsSection::Updates)),
        settle(),
        Shot("08-settings-updates-dark"),
        Send(Message::SettingsSectionSelected(SettingsSection::Advanced)),
        settle(),
        Shot("09-settings-advanced-dark"),
        Send(Message::SettingsSectionSelected(
            SettingsSection::Appearance,
        )),
        Send(Message::AppearanceChanged(true)),
        settle(),
        Shot("10-settings-appearance-light"),
        Send(Message::SwitchToMain),
        settle(),
        Shot("11-new-download-light"),
    ]);
    s.extend(check(url));
    s.extend([
        Until("ExtractionCompleted", Duration::from_secs(180)),
        Wait(Duration::from_millis(1500)),
        Shot("12-video-preview-light"),
        Send(Message::SwitchToQueue),
        settle(),
        Shot("13-queue-light"),
        Send(Message::SwitchToHistory),
        Wait(Duration::from_secs(2)),
        Shot("14-history-light"),
        Send(Message::SwitchToSettings),
        Send(Message::SettingsSectionSelected(SettingsSection::Privacy)),
        settle(),
        Shot("15-settings-privacy-light"),
        Send(Message::SwitchToMain),
        Resize(1280.0, 800.0),
        Wait(Duration::from_millis(1500)),
        Shot("16-video-preview-light-1280x800"),
        Resize(1440.0, 900.0),
        Wait(Duration::from_millis(1500)),
        Shot("17-video-preview-light-1440x900"),
        Send(Message::SwitchToQueue),
        settle(),
        Shot("18-queue-light-1440x900"),
        Resize(800.0, 500.0),
        Send(Message::AppearanceChanged(false)),
        Send(Message::SwitchToMain),
        Wait(Duration::from_millis(1500)),
        Shot("19-video-preview-dark-800x500"),
        Send(Message::SwitchToQueue),
        settle(),
        Shot("20-queue-dark-800x500"),
        Send(Message::SwitchToSettings),
        Send(Message::SettingsSectionSelected(SettingsSection::General)),
        settle(),
        Shot("21-settings-dark-800x500"),
        // Both update notices, handed in (no download): how they look on the GPU.
        Resize(900.0, 600.0),
        Send(Message::SwitchToMain),
        Send(Message::ClearUrlInput),
        Send(Message::UpdateCheckCompleted(Ok(Some(
            rustloader::utils::update_check::UpdateInfo {
                version: "9.9.9".to_string(),
                html_url: "https://github.com/ibra2000sd/rustloader/releases/tag/v9.9.9"
                    .to_string(),
                asset_urls: Vec::new(),
            },
        )))),
        Send(Message::EngineChecked(Ok((
            "2026.11.01".to_string(),
            "2099.01.02".to_string(),
        )))),
        Wait(Duration::from_millis(1500)),
        Shot("22-update-notices-dark"),
        Send(Message::SwitchToSettings),
        Send(Message::SettingsSectionSelected(SettingsSection::Updates)),
        settle(),
        Shot("23-settings-updates-available-dark"),
        Wait(Duration::from_secs(1)),
    ]);
    if let Some(slow) = slow {
        s.extend([Send(Message::SwitchToMain), Send(Message::ClearUrlInput)]);
        s.extend(check(slow));
        s.extend([
            Until("ExtractionCompleted", Duration::from_secs(60)),
            settle(),
            Send(Message::DownloadButtonPressed),
            Until("DownloadStarted", Duration::from_secs(60)),
            Send(Message::SwitchToQueue),
            Wait(Duration::from_secs(4)),
            Shot("24-queue-downloading-dark"),
            Send(Message::AppearanceChanged(true)),
            Wait(Duration::from_secs(3)),
            Shot("25-queue-downloading-light"),
            Resize(800.0, 500.0),
            Wait(Duration::from_secs(2)),
            Shot("26-queue-downloading-light-800x500"),
            Wait(Duration::from_secs(1)),
        ]);
    }
    s.push(Close);
    s.into()
}

impl Application for Shots {
    type Executor = iced::executor::Default;
    type Message = Msg;
    type Theme = Theme;
    type Flags = (PathBuf, String, Option<String>);

    fn new((out, url, slow): Self::Flags) -> (Self, Command<Msg>) {
        // The returned command is the launch update check: not wanted here.
        let (app, _update_check) = RustloaderApp::new(Vec::new());
        let shots = Shots {
            app,
            out,
            steps: script(&url, slow.as_deref()),
            seen: Vec::new(),
            started: Instant::now(),
            last_send: 0,
        };
        (shots, Command::none())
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
                let size = shot.size;
                image::save_buffer(
                    &path,
                    &shot.bytes,
                    size.width,
                    size.height,
                    image::ColorType::Rgba8,
                )
                .expect("write screenshot");
                println!("saved {} ({}x{})", path.display(), size.width, size.height);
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
            let elapsed = self.started.elapsed();
            match step {
                Step::Wait(time) if elapsed < *time => break,
                Step::Until(text, limit) => {
                    let arrived = self.seen[self.last_send..].iter().any(|m| m.contains(text));
                    if !arrived && elapsed < *limit {
                        break;
                    }
                    if !arrived {
                        println!("gave up waiting for {text:?} after {limit:?}");
                    }
                }
                _ => {}
            }
            match self.steps.pop_front().expect("a step") {
                Step::Send(message) => {
                    self.last_send = self.seen.len();
                    commands.push(self.update(Msg::App(message)));
                }
                Step::Shot(name) => commands.push(window::screenshot(window::Id::MAIN, move |s| {
                    Msg::Saved(name, s)
                })),
                Step::Resize(w, h) => {
                    commands.push(window::resize(window::Id::MAIN, Size::new(w, h)))
                }
                Step::Close => commands.push(window::close(window::Id::MAIN)),
                Step::Wait(_) | Step::Until(..) => {}
            }
            self.started = Instant::now();
        }
        Command::batch(commands)
    }
}
