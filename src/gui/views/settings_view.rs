//! Settings, in sections: one shown at a time, chosen from the tabs.
//! Technical choices live under Advanced.

use crate::gui::app::{EngineStatus, Message, SettingsSection, UpdateStatus};
use crate::gui::components::ui::{action, Kind};
use crate::gui::icons::{icon, Icon};
use crate::gui::theme;
use iced::widget::{
    button, column, container, pick_list, radio, row, scrollable, slider, text, text_input,
    toggler, Column, Space,
};
use iced::{Alignment, Element, Length};

/// The widest the page grows; wider windows centre it.
const PAGE_WIDTH: f32 = 720.0;

/// What Settings draws; all of it is app state.
pub struct SettingsProps<'a> {
    pub section: SettingsSection,
    pub show_advanced: bool,
    pub light: bool,
    pub download_location: &'a str,
    pub location_error: Option<&'a str>,
    pub max_concurrent: usize,
    pub segments: usize,
    pub quality: &'a str,
    pub cookies_from_browser: &'a str,
    pub detected_browsers: &'a [String],
    pub clipboard_monitoring: bool,
    pub seeding: crate::torrent::SeedingRules,
    pub check_updates_on_launch: bool,
    pub browser_bridge: bool,
    pub bridge_token: Option<&'a str>,
    pub bridge_port: Option<u16>,
    pub bridge_error: Option<&'a str>,
    pub pairing_status: crate::bridge::PairingStatus,
    pub update_status: &'a UpdateStatus,
    /// The available version is one the user skipped.
    pub update_skipped: bool,
    pub diagnostics: Option<&'a str>,
    pub diagnostics_running: bool,
    pub engine_status: &'a EngineStatus,
    pub engine_update_in_use: Option<&'a str>,
}

pub fn settings_view(p: SettingsProps<'_>) -> Element<'static, Message> {
    let header = column![
        text("Settings")
            .size(24)
            .font(theme::FONT_UI_SEMIBOLD)
            .style(theme::fg_1()),
        text("How Rustloader downloads, looks and keeps you informed.")
            .size(13)
            .style(theme::fg_3()),
    ]
    .spacing(4);

    // Labels only: with icons the six tabs overflow an 800-point window, and
    // each card below has its own icon heading.
    let mut tabs = row![].spacing(2);
    for section in SettingsSection::ALL {
        tabs = tabs.push(
            button(text(section.label()).size(13))
                .on_press(Message::SettingsSectionSelected(section))
                .padding([6, 12])
                .style(iced::theme::Button::Custom(Box::new(
                    if section == p.section {
                        theme::SegmentButton::Selected
                    } else {
                        theme::SegmentButton::Unselected
                    },
                ))),
        );
    }
    let tabs = container(tabs)
        .padding(3)
        .style(iced::theme::Container::Custom(Box::new(
            theme::SegmentTrack,
        )));

    let content = match p.section {
        SettingsSection::General => general(&p),
        SettingsSection::Downloads => downloads(&p),
        SettingsSection::Appearance => appearance(&p),
        SettingsSection::Updates => updates(&p),
        SettingsSection::Privacy => privacy(&p),
        SettingsSection::Advanced => advanced(&p),
    };

    // Saving is one quiet line under the cards, not a banner.
    let save_bar = row![
        note("Switches and sliders apply at once; Save Settings keeps everything for next launch.")
            .width(Length::Fill),
        action(
            Icon::Check,
            "Save Settings",
            Kind::Primary,
            Some(Message::SaveSettings)
        ),
    ]
    .spacing(12)
    .align_items(Alignment::Center);

    // The tabs and Save stay in view; only the section scrolls.
    let page = column![
        header,
        tabs,
        scrollable(container(content.spacing(12)).padding([0, 12, 0, 0]))
            .height(Length::Fill)
            .style(iced::theme::Scrollable::Custom(Box::new(
                theme::ScrollableStyle
            ))),
        save_bar,
    ]
    .spacing(16)
    .height(Length::Fill);

    container(container(page).max_width(PAGE_WIDTH).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([12, 12])
        .center_x()
        .into()
}

/// "Stop sharing a torrent": how many times its size it uploads first.
pub const RATIOS: [(&str, Option<f32>); 5] = [
    ("When I stop it", None),
    ("After uploading half its size", Some(0.5)),
    ("After uploading its size once", Some(1.0)),
    ("After uploading its size twice", Some(2.0)),
    ("After uploading its size three times", Some(3.0)),
];

/// "Upload speed": bytes per second for all torrents together.
pub const UPLOAD_LIMITS: [(&str, Option<u32>); 7] = [
    ("No limit", None),
    ("50 KB/s", Some(50 * 1024)),
    ("100 KB/s", Some(100 * 1024)),
    ("250 KB/s", Some(250 * 1024)),
    ("500 KB/s", Some(500 * 1024)),
    ("1 MB/s", Some(1024 * 1024)),
    ("5 MB/s", Some(5 * 1024 * 1024)),
];

/// One group of settings on its own card.
fn group(content: Column<'static, Message>) -> Element<'static, Message> {
    container(content.spacing(10))
        .padding(18)
        .width(Length::Fill)
        .style(iced::theme::Container::Custom(Box::new(
            theme::GlassContainer,
        )))
        .into()
}

fn heading(glyph: Icon, label: &str) -> Element<'static, Message> {
    row![
        icon(glyph, 16.0, theme::accent()),
        text(label.to_string())
            .size(15)
            .font(theme::FONT_UI_SEMIBOLD)
            .style(theme::fg_1()),
    ]
    .spacing(8)
    .align_items(Alignment::Center)
    .into()
}

fn note(label: &str) -> iced::widget::Text<'static> {
    text(label.to_string()).size(12).style(theme::fg_3())
}

/// A labelled switch spanning the card: the label left, the switch right.
fn switch(
    label: &str,
    on: bool,
    message: impl Fn(bool) -> Message + 'static,
) -> iced::widget::Toggler<'static, Message> {
    toggler(Some(label.to_string()), on, message)
        .width(Length::Fill)
        .text_size(14)
        .spacing(12)
        .style(theme::toggler_style())
}

fn general(p: &SettingsProps<'_>) -> Column<'static, Message> {
    // Owned strings: the selection comes from the live setting.
    let quality_options: Vec<String> = ["Best Available", "1080p", "720p", "480p"]
        .iter()
        .map(|option| option.to_string())
        .collect();
    column![
        group(column![
            heading(Icon::Video, "Video quality"),
            note("Used for new downloads; New Download offers the qualities each video has."),
            pick_list(
                quality_options,
                Some(p.quality.to_string()),
                Message::QualityChanged
            )
            .width(Length::Fill)
            .text_size(14)
            .padding([9, 12])
            .style(theme::pick_list_style()),
        ]),
        group(column![
            heading(Icon::Advanced, "Advanced options"),
            note(
                "Shows extra choices: connections and the certificate option on New \
                 Download, and Start Over for failed downloads in the Queue. Remembered \
                 right away."
            ),
            switch("Show advanced options", p.show_advanced, |_| {
                Message::ToggleAdvancedOptions
            }),
        ]),
    ]
}

fn downloads(p: &SettingsProps<'_>) -> Column<'static, Message> {
    let location = column![
        heading(Icon::FolderDown, "Save downloads to"),
        row![
            crate::gui::components::clip(
                text_input("", p.download_location)
                    .on_input(Message::DownloadLocationChanged)
                    .font(theme::FONT_MONO) // paths are data
                    .padding(12)
                    .width(Length::Fill)
                    .style(iced::theme::TextInput::Custom(Box::new(theme::InputStyle)))
            ),
            action(
                Icon::OpenFolder,
                "Browse…",
                Kind::Secondary,
                Some(Message::BrowseDownloadLocation)
            )
            .padding([10, 14]),
        ]
        .spacing(10)
        .align_items(Alignment::Center),
        note("Each download goes into a Rustloader folder inside it, sorted by type and month."),
    ]
    .push_maybe(p.location_error.map(|reason| {
        text(reason.to_string())
            .size(12)
            .style(iced::theme::Text::Color(theme::danger()))
    }));

    let limit = column![
        row![
            text("Max concurrent downloads")
                .size(14)
                .style(iced::theme::Text::Color(theme::fg_2())),
            Space::with_width(Length::Fill),
            text(format!("{}", p.max_concurrent))
                .size(14)
                .font(theme::FONT_MONO)
                .style(iced::theme::Text::Color(theme::fg_1())),
        ],
        slider(1..=10, p.max_concurrent as u8, |v| {
            Message::MaxConcurrentChanged(v as usize)
        })
        .on_release(Message::ApplyLimits)
        .width(Length::Fill)
        .style(theme::slider_style()),
        note("Applies to the queue when you let go; Save Settings keeps it for next launch."),
    ];

    // Off unless asked for: sharing uploads, and shows this Mac's address
    // to the peers it uploads to.
    fn labels<T>(options: &[(&str, T)]) -> Vec<String> {
        options.iter().map(|(label, _)| label.to_string()).collect()
    }
    let ratio = RATIOS.iter().find(|(_, ratio)| *ratio == p.seeding.ratio);
    let upload = UPLOAD_LIMITS
        .iter()
        .find(|(_, limit)| *limit == p.seeding.upload_limit);
    let choice = |label: &str, list: iced::widget::PickList<'static, _, _, _, _, _>| {
        row![
            text(label.to_string())
                .size(14)
                .style(iced::theme::Text::Color(theme::fg_2()))
                .width(Length::Fill),
            list.text_size(14)
                .padding([9, 12])
                .style(theme::pick_list_style()),
        ]
        .spacing(12)
        .align_items(Alignment::Center)
    };
    let sharing = column![
        heading(Icon::Torrent, "Sharing finished torrents"),
        text(
            "A torrent's files come from other people's computers. Sharing gives the \
             files you downloaded to others who ask for them, from where they are in \
             your library. The peers a shared torrent uploads to can see this Mac's \
             network address. A finished torrent's row in the Queue starts or stops \
             its sharing at any time."
        )
        .size(13)
        .style(iced::theme::Text::Color(theme::fg_2())),
        switch(
            "Share a torrent when its download finishes",
            p.seeding.after_download,
            Message::SeedAfterDownloadToggled,
        ),
        choice(
            "Stop sharing a torrent",
            pick_list(
                labels(&RATIOS),
                ratio.map(|(label, _)| label.to_string()),
                Message::SeedRatioChanged
            )
        ),
        choice(
            "Upload speed, all torrents together",
            pick_list(
                labels(&UPLOAD_LIMITS),
                upload.map(|(label, _)| label.to_string()),
                Message::UploadLimitChanged
            )
        ),
        note("Takes effect immediately; Save Settings keeps it for next launch."),
    ];

    column![
        group(location),
        group(column![limit.spacing(8)]),
        group(sharing)
    ]
}

fn appearance(p: &SettingsProps<'_>) -> Column<'static, Message> {
    column![group(column![
        heading(Icon::Appearance, "Theme"),
        note("Applies at once and is remembered."),
        row![
            icon(Icon::Moon, 15.0, theme::fg_2()),
            radio("Dark", false, Some(p.light), Message::AppearanceChanged)
                .size(16)
                .spacing(8)
                .style(theme::radio_style()),
            Space::with_width(Length::Fixed(16.0)),
            icon(Icon::Sun, 15.0, theme::fg_2()),
            radio("Light", true, Some(p.light), Message::AppearanceChanged)
                .size(16)
                .spacing(8)
                .style(theme::radio_style()),
        ]
        .spacing(8)
        .align_items(Alignment::Center),
    ])]
}

fn updates(p: &SettingsProps<'_>) -> Column<'static, Message> {
    column![
        group(rustloader_updates(p)),
        group(compatibility(p)),
        group(column![
            heading(Icon::Clock, "Automatic checks"),
            switch(
                "Check for updates on launch",
                p.check_updates_on_launch,
                Message::CheckUpdatesToggled,
            ),
            // Say exactly what leaves the machine and what never happens.
            text(
                "A check asks GitHub whether newer releases exist: one request for \
                 Rustloader and one for its download component, to api.github.com, so \
                 GitHub can see your IP address. Nothing else is shared, and nothing \
                 installs until you choose Update Now."
            )
            .size(13)
            .style(theme::fg_2()),
            note(
                "When off, nothing is requested at launch. The choice applies from the \
                 next launch."
            ),
        ]),
    ]
}

/// Rustloader itself: notify only; installing is the user's step.
fn rustloader_updates(p: &SettingsProps<'_>) -> Column<'static, Message> {
    // Only what the last check really found.
    let status = match p.update_status {
        UpdateStatus::NotChecked => "Not checked yet.".to_string(),
        UpdateStatus::Checking => "Checking for updates…".to_string(),
        UpdateStatus::UpToDate { at } => format!("Up to date (checked at {at})."),
        UpdateStatus::Available { version, at, .. } if p.update_skipped => {
            format!(
                "Rustloader {version} is available (checked at {at}). You skipped this version."
            )
        }
        UpdateStatus::Available { version, at, .. } => {
            format!("Rustloader {version} is available (checked at {at}).")
        }
        UpdateStatus::Failed { reason, at } => format!("Unable to check at {at}: {reason}."),
    };
    let checking =
        *p.update_status == UpdateStatus::Checking || *p.engine_status == EngineStatus::Checking;
    let mut actions = row![action(
        Icon::Updates,
        "Check Now",
        Kind::Secondary,
        (!checking).then_some(Message::CheckForUpdatesNow)
    )]
    .spacing(8);
    if matches!(p.update_status, UpdateStatus::Available { .. }) {
        actions = actions.push(action(
            Icon::ExternalLink,
            "View Update",
            Kind::Primary,
            Some(Message::OpenUpdateDownloadPage),
        ));
        if !p.update_skipped {
            actions = actions.push(action(
                Icon::Clear,
                "Skip This Version",
                Kind::Ghost,
                Some(Message::SkipUpdateVersion),
            ));
        }
    }
    column![
        heading(Icon::Updates, "Rustloader"),
        text(format!(
            "This is Rustloader {}.",
            crate::utils::version::describe()
        ))
        .size(14)
        .style(theme::fg_1()),
        text(status).size(14).style(theme::fg_2()),
        actions,
        note(
            "Rustloader doesn't install itself. When a new version is found, Download \
             Update on New Download has your browser download it from GitHub, and you \
             install it as before; View Update opens its release page."
        ),
    ]
}

/// The download component, in words for anyone: no names, no versions
/// (those are in Settings › Advanced › Diagnostics).
fn compatibility(p: &SettingsProps<'_>) -> Column<'static, Message> {
    let mut section = column![heading(Icon::Globe, "Download compatibility")];
    if !cfg!(target_os = "macos") {
        return section.push(note(
            "On this system it is updated together with Rustloader.",
        ));
    }
    let status = match p.engine_status {
        EngineStatus::Idle => "Not checked yet.".to_string(),
        EngineStatus::Checking => "Checking for updates…".to_string(),
        EngineStatus::UpToDate { .. } => "Up to date.".to_string(),
        EngineStatus::Available { .. } => {
            "An update is available to improve download compatibility.".to_string()
        }
        EngineStatus::Installing { .. } => "Updating…".to_string(),
        EngineStatus::Installed { .. } => {
            "Update complete. It takes effect the next time you open Rustloader.".to_string()
        }
        EngineStatus::IncludedNextLaunch => {
            "Rustloader goes back to its included version the next time it opens.".to_string()
        }
        EngineStatus::Failed { reason, retry } => format!(
            "Unable to update: {}.",
            crate::gui::app::plain_update_reason(reason, retry.is_some())
        ),
    };
    section = section.push(text(status).size(14).style(theme::fg_2()));
    match p.engine_status {
        EngineStatus::Available { .. } => {
            section = section.push(action(
                Icon::Download,
                "Update Now",
                Kind::Primary,
                Some(Message::InstallEngineUpdate),
            ));
        }
        EngineStatus::Failed { retry: Some(_), .. } => {
            section = section.push(action(
                Icon::Retry,
                "Try Again",
                Kind::Secondary,
                Some(Message::InstallEngineUpdate),
            ));
        }
        _ => {}
    }
    section.push(note(
        "Sites change often; an update can fix downloads that stopped working. Updates \
         come only from the official source, and each is used only after its signature \
         and checksum are verified. The included version stays, so you can go back to it \
         in Settings › Advanced.",
    ))
}

fn privacy(p: &SettingsProps<'_>) -> Column<'static, Message> {
    // Opt-in (default off): it reads everything the user copies.
    let clipboard = column![
        heading(Icon::Paste, "Copied links"),
        text(
            "While Rustloader is running, offer to download a web link (http/https) or a \
             magnet link when you copy one. Nothing downloads automatically, and clipboard \
             contents are never stored or sent anywhere."
        )
        .size(13)
        .style(iced::theme::Text::Color(theme::fg_2())),
        switch(
            "Offer to download links I copy",
            p.clipboard_monitoring,
            Message::ClipboardMonitoringToggled,
        ),
        note("Takes effect immediately; Save Settings keeps it for next launch."),
    ];

    // A list of detected browsers (plus None), so the value is always valid.
    const NONE_LABEL: &str = "None";
    let mut options: Vec<String> = vec![NONE_LABEL.to_string()];
    options.extend(p.detected_browsers.iter().cloned());
    // A saved browser stays selectable even if detection missed it.
    if !p.cookies_from_browser.is_empty() && !options.iter().any(|o| o == p.cookies_from_browser) {
        options.push(p.cookies_from_browser.to_string());
    }
    let selected = if p.cookies_from_browser.is_empty() {
        NONE_LABEL.to_string()
    } else {
        p.cookies_from_browser.to_string()
    };
    let detected = if p.detected_browsers.is_empty() {
        "No browsers found on this computer.".to_string()
    } else {
        format!("Found: {}.", p.detected_browsers.join(", "))
    };
    let sign_in = column![
        heading(Icon::Privacy, "Sign in through a browser"),
        text(
            "Some sites only allow a download when you're signed in. Choose a browser you \
             are signed in with, and Rustloader will use that browser's cookies for those \
             sites when it checks or downloads a link. With None, it never reads them. \
             Applies from the next launch."
        )
        .size(13)
        .style(iced::theme::Text::Color(theme::fg_2())),
        pick_list(options, Some(selected), |choice| {
            Message::CookiesFromBrowserChanged(if choice == NONE_LABEL {
                String::new()
            } else {
                choice
            })
        })
        .width(Length::Fill)
        .text_size(14)
        .padding([9, 12])
        .style(theme::pick_list_style()),
        note(&detected),
    ];

    column![group(clipboard), group(sign_in)]
}

fn advanced(p: &SettingsProps<'_>) -> Column<'static, Message> {
    let connections = column![
        row![
            text("Connections per download")
                .size(14)
                .style(iced::theme::Text::Color(theme::fg_2())),
            Space::with_width(Length::Fill),
            text(format!("{}", p.segments))
                .size(14)
                .font(theme::FONT_MONO)
                .style(iced::theme::Text::Color(theme::fg_1())),
        ],
        slider(4..=32, p.segments as u8, |v| Message::SegmentsChanged(
            v as usize
        ))
        .on_release(Message::ApplyLimits)
        .width(Length::Fill)
        .style(theme::slider_style()),
        // B-DOC-003: size-capped, direct files only, not quality.
        note(
            "Parallel connections for a direct file download. An upper limit: small files \
             use fewer, and the full value applies only above 500 MB. Video-site downloads \
             don't use it, and it doesn't change video quality. Applies when you let go; \
             Save Settings keeps it for next launch."
        ),
    ];

    // Say exactly what runs and who can reach it.
    let status: Element<'static, Message> = if p.browser_bridge {
        if let Some(err) = p.bridge_error {
            note(&format!("Couldn't start: {err}")).into()
        } else if let Some(port) = p.bridge_port {
            text(format!("Listening on 127.0.0.1:{port}"))
                .size(12)
                .font(theme::FONT_MONO)
                .style(theme::fg_3())
                .into()
        } else {
            note("Starting…").into()
        }
    } else {
        note("Off: nothing is listening.").into()
    };
    let mut bridge = column![
        heading(Icon::ExternalLink, "Browser extension"),
        text(
            "Let the Rustloader browser extension send downloads here. This runs a local \
             server on this computer only (127.0.0.1, never reachable from the network), \
             and only an extension paired with the token below can use it. Nothing is \
             sent anywhere."
        )
        .size(13)
        .style(iced::theme::Text::Color(theme::fg_2())),
        switch(
            "Browser integration (local bridge)",
            p.browser_bridge,
            Message::BrowserBridgeToggled,
        ),
        status,
    ];
    if p.browser_bridge {
        if let Some(token) = p.bridge_token {
            // Pair opens a single-use 120 s window in which the extension's
            // "Pair automatically" fetches the token once; copying it by hand
            // stays the fallback.
            let pairing = match p.pairing_status {
                crate::bridge::PairingStatus::Armed { seconds_left } => format!(
                    "Pairing window open: {seconds_left}s left. Click “Pair automatically” in \
                     the extension's options page."
                ),
                crate::bridge::PairingStatus::Delivered => {
                    "Token delivered to the extension. Use its “Test connection” to confirm."
                        .to_string()
                }
                crate::bridge::PairingStatus::Idle => {
                    "Pair opens a 120-second one-time window the extension can fetch the token in."
                        .to_string()
                }
            };
            bridge = bridge.push(
                column![
                    text("Pairing token, to paste into the extension's options page:")
                        .size(13)
                        .style(iced::theme::Text::Color(theme::fg_2())),
                    row![
                        text(crate::gui::app::breakable(token))
                            .size(14)
                            .font(theme::FONT_MONO)
                            .shaping(theme::SHAPING_CONTENT)
                            .width(Length::Fill)
                            .style(iced::theme::Text::Color(theme::fg_1())),
                        action(
                            Icon::Copy,
                            "Copy",
                            Kind::Secondary,
                            Some(Message::CopyBridgeToken)
                        ),
                        action(
                            Icon::Link,
                            "Pair",
                            Kind::Secondary,
                            Some(Message::ArmBridgePairing)
                        ),
                    ]
                    .spacing(12)
                    .align_items(Alignment::Center),
                    note(&pairing),
                ]
                .spacing(8),
            );
        }
    }
    let bridge = bridge.push(note(
        "Takes effect immediately; Save Settings keeps it (and the token) for next launch.",
    ));

    let mut diagnostics = column![
        heading(Icon::Diagnostics, "Diagnostics"),
        text(match (p.engine_update_in_use, p.engine_status) {
            (_, EngineStatus::Installed { version }) => format!(
                "Video engine: yt-dlp {version} is installed and checked; it is used from the next launch."
            ),
            (_, EngineStatus::IncludedNextLaunch) => {
                "Video engine: the included yt-dlp is used from the next launch.".to_string()
            }
            (Some(version), _) => {
                format!("Video engine: yt-dlp {version}, updated from its official release.")
            }
            (None, _) => "Video engine: the yt-dlp included with Rustloader.".to_string(),
        })
        .size(13)
        .shaping(theme::SHAPING_CONTENT)
        .style(theme::fg_2()),
        text(match p.engine_status {
            EngineStatus::Failed { reason, .. } => format!("Last update attempt: {reason}."),
            _ => String::new(),
        })
        .size(13)
        .shaping(theme::SHAPING_CONTENT)
        .style(theme::fg_2()),
        note(
            "The tools Rustloader runs, where they are and the versions they report. \
             Nothing is sent anywhere."
        ),
    ];
    let mut run = row![action(
        Icon::Diagnostics,
        if p.diagnostics_running {
            "Running…"
        } else {
            "Run diagnostics"
        },
        Kind::Secondary,
        (!p.diagnostics_running).then_some(Message::RunDiagnostics)
    )]
    .spacing(8);
    if p.diagnostics.is_some() {
        run = run.push(action(
            Icon::Copy,
            "Copy",
            Kind::Secondary,
            Some(Message::CopyDiagnostics),
        ));
    }
    // The way back from an engine update: the included version stays.
    let updated = p.engine_update_in_use.is_some()
        || matches!(p.engine_status, EngineStatus::Installed { .. });
    if cfg!(target_os = "macos")
        && updated
        && !matches!(
            p.engine_status,
            EngineStatus::Installing { .. } | EngineStatus::IncludedNextLaunch
        )
    {
        run = run.push(action(
            Icon::StartOver,
            "Use the included version",
            Kind::Ghost,
            Some(Message::UseIncludedEngine),
        ));
    }
    diagnostics = diagnostics.push(run);
    if let Some(report) = p.diagnostics {
        diagnostics = diagnostics.push(
            text(crate::gui::app::breakable(report))
                .size(12)
                .font(theme::FONT_MONO)
                .shaping(theme::SHAPING_CONTENT)
                .style(theme::fg_2()),
        );
    }

    column![
        group(column![connections.spacing(8)]),
        group(bridge),
        group(diagnostics)
    ]
}
