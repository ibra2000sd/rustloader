//! New Download: paste a link, see what it is, choose only what applies,
//! download. Advanced options stay folded away until asked for.

use crate::backend::actor::DIRECT_FORMAT_ID;
use crate::extractor::VideoInfo;
use crate::gui::app::{breakable, quality_choices, Analysis, Message, TorrentSummary};
use crate::gui::components::clip;
use crate::gui::components::ui::{self, action, Kind};
use crate::gui::icons::{icon, Icon};
use crate::gui::theme;
use crate::utils::ErrorKind;
use iced::widget::{
    button, checkbox, column, container, image, pick_list, row, scrollable, slider, text,
    text_input, Space,
};
use iced::{Alignment, Element, Length};

/// What New Download draws; all of it is app state.
pub struct MainProps<'a> {
    pub url: &'a str,
    pub url_error: Option<&'a str>,
    pub analysis: &'a Analysis,
    pub starting: bool,
    pub show_advanced: bool,
    pub show_error_details: bool,
    pub quality: String,
    pub output_format: &'a str,
    pub segments: usize,
    pub download_location: &'a str,
    pub detected_url: Option<&'a str>,
    pub update_available: Option<&'a str>,
    /// The download-compatibility update, while New Download shows it.
    pub component_update: Option<ComponentUpdate>,
    /// The checked video's thumbnail, once it has arrived.
    pub thumbnail: Option<image::Handle>,
}

/// Where a download-compatibility update stands, in words for anyone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentUpdate {
    Available,
    Updating,
    Done,
    /// Why it failed; nothing was changed.
    Failed(String),
}

/// The widest the page grows; wider windows centre it.
const PAGE_WIDTH: f32 = 720.0;
/// The preview's thumbnail, 16:9.
const THUMB: (f32, f32) = (208.0, 117.0);

pub fn main_view(p: MainProps<'_>) -> Element<'static, Message> {
    let header = column![
        text("New Download")
            .size(24)
            .font(theme::FONT_UI_SEMIBOLD)
            .style(theme::fg_1()),
        text("Paste a link to a video or a file.")
            .size(13)
            .style(theme::fg_3()),
    ]
    .spacing(4);

    let mut page = column![header, link_card(&p)].spacing(16);
    if let Some(error) = p.url_error {
        page = page.push(
            row![
                icon(Icon::Warning, 15.0, theme::danger_400()),
                text(error.to_string())
                    .size(13)
                    .shaping(theme::SHAPING_CONTENT)
                    .style(theme::danger_400()),
            ]
            .spacing(8)
            .align_items(Alignment::Center),
        );
    }

    // Notices first, under the link bar, so none falls below the fold.
    if let Some(url) = p.detected_url {
        page = page.push(card(
            row![
                ui::tile(Icon::Paste, 40.0, theme::accent()),
                column![
                    text("Download the link you copied?")
                        .size(14)
                        .font(theme::FONT_UI_SEMIBOLD)
                        .style(theme::fg_1()),
                    text(breakable(url))
                        .size(12)
                        .font(theme::FONT_MONO)
                        .shaping(theme::SHAPING_CONTENT)
                        .style(theme::fg_3()),
                ]
                .spacing(4)
                .width(Length::Fill),
                action(
                    Icon::Check,
                    "Check it",
                    Kind::Primary,
                    Some(Message::ConfirmDetectedUrl)
                ),
                action(
                    Icon::Clear,
                    "No thanks",
                    Kind::Ghost,
                    Some(Message::DismissDetectedUrl)
                ),
            ]
            .spacing(12)
            .align_items(Alignment::Center),
        ));
    }

    if p.update_available.is_some() {
        page = page.push(banner(
            Icon::Updates,
            "Update available",
            "A newer version of Rustloader is available.",
            vec![
                action(
                    Icon::Download,
                    "Download Update",
                    Kind::Primary,
                    Some(Message::DownloadUpdate),
                ),
                action(
                    Icon::Clock,
                    "Later",
                    Kind::Ghost,
                    Some(Message::DismissUpdateBanner),
                ),
            ],
        ));
    }

    if let Some(state) = &p.component_update {
        let later = || {
            action(
                Icon::Clock,
                "Later",
                Kind::Ghost,
                Some(Message::DismissEngineBanner),
            )
        };
        page = page.push(match state {
            ComponentUpdate::Available => banner(
                Icon::Sparkles,
                "Update available",
                "An update is available to improve download compatibility.",
                vec![
                    action(
                        Icon::Download,
                        "Update Now",
                        Kind::Primary,
                        Some(Message::InstallEngineUpdate),
                    ),
                    later(),
                ],
            ),
            ComponentUpdate::Updating => banner(
                Icon::Updates,
                "Updating…",
                "Downloading and verifying the update. You can keep using Rustloader.",
                Vec::new(),
            ),
            ComponentUpdate::Done => banner(
                Icon::Success,
                "Update complete",
                "It takes effect the next time you open Rustloader.",
                vec![action(
                    Icon::Check,
                    "OK",
                    Kind::Secondary,
                    Some(Message::DismissEngineBanner),
                )],
            ),
            ComponentUpdate::Failed(reason) => banner(
                Icon::Warning,
                "Unable to update",
                &format!(
                    "{}. Nothing was changed.",
                    sentence(&crate::gui::app::plain_update_reason(reason, true))
                ),
                vec![
                    action(
                        Icon::Retry,
                        "Try Again",
                        Kind::Secondary,
                        Some(Message::InstallEngineUpdate),
                    ),
                    later(),
                ],
            ),
        });
    }

    page = page.push(match p.analysis {
        Analysis::Idle => empty_state(),
        Analysis::Checking(_) => checking_card(),
        Analysis::Ready(_, info, insecure_tls) => {
            if is_direct(info) {
                file_card(info, *insecure_tls, &p)
            } else {
                media_card(info, *insecure_tls, &p)
            }
        }
        Analysis::Failed { kind, detail } => failure_card(*kind, detail, p.show_error_details),
        Analysis::Torrent(summary) => torrent_card(summary),
    });

    // One scrolling page: nothing is squeezed to zero height at 900x600.
    scrollable(
        container(container(page).max_width(PAGE_WIDTH))
            .width(Length::Fill)
            .padding([12, 12, 20, 12])
            .center_x(),
    )
    .height(Length::Fill)
    .style(iced::theme::Scrollable::Custom(Box::new(
        theme::ScrollableStyle,
    )))
    .into()
}

/// The link field, Clear, Paste, and the one button that checks and
/// downloads, on one line.
fn link_card(p: &MainProps<'_>) -> Element<'static, Message> {
    let failed = p.url_error.is_some() || matches!(p.analysis, Analysis::Failed { .. });
    let mut bar = row![clip(
        text_input("Paste a link here", p.url)
            .on_input(Message::UrlInputChanged)
            .on_submit(Message::DownloadButtonPressed)
            .font(theme::FONT_MONO)
            .size(14)
            .padding(12)
            .width(Length::Fill)
            .style(if failed {
                iced::theme::TextInput::Custom(Box::new(theme::InputErrorStyle))
            } else {
                iced::theme::TextInput::Custom(Box::new(theme::InputStyle))
            })
    )]
    .spacing(8)
    .align_items(Alignment::Center);
    if !p.url.is_empty() {
        bar = bar.push(action(
            Icon::Clear,
            "Clear",
            Kind::Ghost,
            Some(Message::ClearUrlInput),
        ));
    }
    bar = bar.push(action(
        Icon::Paste,
        "Paste",
        Kind::Secondary,
        Some(Message::PasteFromClipboard),
    ));

    let checking = matches!(p.analysis, Analysis::Checking(_));
    let torrent = matches!(p.analysis, Analysis::Torrent(_));
    let label = if checking {
        "Checking…"
    } else if p.starting {
        "Starting…"
    } else {
        "Download"
    };
    bar = bar.push(
        action(
            Icon::Download,
            label,
            Kind::Primary,
            (!p.url.is_empty() && !checking && !p.starting && !torrent)
                .then_some(Message::DownloadButtonPressed),
        )
        .padding([11, 18]),
    );
    container(bar)
        .width(Length::Fill)
        .padding(14)
        .style(iced::theme::Container::Custom(Box::new(
            theme::GlassContainer,
        )))
        .into()
}

/// Before any link: what Rustloader does, in three facts.
fn empty_state() -> Element<'static, Message> {
    let chip = |glyph: Icon, label: &str| -> Element<'static, Message> {
        container(
            row![
                icon(glyph, 14.0, theme::accent()),
                text(label.to_string()).size(12).style(theme::fg_2()),
            ]
            .spacing(6)
            .align_items(Alignment::Center),
        )
        .padding([6, 12])
        .style(iced::theme::Container::Custom(Box::new(
            theme::SegmentTrack,
        )))
        .into()
    };
    container(
        column![
            ui::tile(Icon::Cloud, 64.0, theme::accent()),
            text("Paste a link to get started")
                .size(17)
                .font(theme::FONT_UI_SEMIBOLD)
                .style(theme::fg_1()),
            text("A video page or a file's address. Downloads continue where they stopped if interrupted.")
                .size(13)
                .horizontal_alignment(iced::alignment::Horizontal::Center)
                .style(theme::fg_3()),
            row![
                chip(Icon::Video, "Video sites"),
                chip(Icon::File, "Direct files"),
                chip(Icon::Retry, "Resumes"),
            ]
            .spacing(8),
        ]
        .spacing(12)
        .align_items(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([36, 24])
    .center_x()
    .style(iced::theme::Container::Custom(Box::new(theme::QuietCard)))
    .into()
}

/// While the link is checked: the shape of the card to come.
fn checking_card() -> Element<'static, Message> {
    let bar = |width: f32| -> Element<'static, Message> {
        container(Space::new(Length::Fixed(width), Length::Fixed(12.0)))
            .style(iced::theme::Container::Custom(Box::new(
                theme::ThumbnailFrame,
            )))
            .into()
    };
    card(
        row![
            container(icon(Icon::Clock, 28.0, theme::fg_3()))
                .width(Length::Fixed(THUMB.0))
                .height(Length::Fixed(THUMB.1))
                .center_x()
                .center_y()
                .style(iced::theme::Container::Custom(Box::new(
                    theme::ThumbnailFrame
                ))),
            column![
                text("Checking your link…").size(14).style(theme::fg_2()),
                bar(260.0),
                bar(180.0),
                bar(120.0),
            ]
            .spacing(12),
        ]
        .spacing(18),
    )
}

/// A notice card: a tile, a title and one line, then its buttons.
fn banner(
    glyph: Icon,
    title: &str,
    body: &str,
    actions: Vec<iced::widget::Button<'static, Message>>,
) -> Element<'static, Message> {
    let mut buttons = row![].spacing(8).align_items(Alignment::Center);
    for button in actions {
        buttons = buttons.push(button);
    }
    card(
        row![
            ui::tile(glyph, 40.0, theme::accent()),
            column![
                text(title.to_string())
                    .size(14)
                    .font(theme::FONT_UI_SEMIBOLD)
                    .style(theme::fg_1()),
                text(body.to_string())
                    .size(12)
                    .shaping(theme::SHAPING_CONTENT)
                    .style(theme::fg_3()),
            ]
            .spacing(2)
            .width(Length::Fill),
            buttons,
        ]
        .spacing(12)
        .align_items(Alignment::Center),
    )
}

/// A reason as the start of a sentence: "no internet" -> "No internet".
fn sentence(reason: &str) -> String {
    let mut chars = reason.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn card<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding(18)
        .style(iced::theme::Container::Custom(Box::new(
            theme::GlassContainer,
        )))
        .into()
}

fn is_direct(info: &VideoInfo) -> bool {
    info.formats.len() == 1 && info.formats[0].format_id == DIRECT_FORMAT_ID
}

fn host(info: &VideoInfo) -> String {
    reqwest::Url::parse(&info.url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
        .unwrap_or_default()
}

/// A site's own name for the well-known ones, otherwise its host.
fn site_name(info: &VideoInfo) -> String {
    let host = host(info);
    let known = [
        ("youtube.com", "YouTube"),
        ("youtu.be", "YouTube"),
        ("vimeo.com", "Vimeo"),
        ("tiktok.com", "TikTok"),
        ("twitter.com", "X"),
        ("x.com", "X"),
        ("instagram.com", "Instagram"),
        ("soundcloud.com", "SoundCloud"),
        ("twitch.tv", "Twitch"),
        ("dailymotion.com", "Dailymotion"),
    ];
    known
        .iter()
        .find(|(domain, _)| host == *domain || host.ends_with(&format!(".{domain}")))
        .map(|(_, name)| name.to_string())
        .unwrap_or(host)
}

fn duration(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// A video the site described: its picture, what it is, and the choices.
fn media_card(
    info: &VideoInfo,
    insecure_tls: bool,
    p: &MainProps<'_>,
) -> Element<'static, Message> {
    let thumbnail = ui::media_frame(p.thumbnail.clone(), Icon::Video, THUMB.0, THUMB.1);

    let mut facts = row![ui::pill(&site_name(info), theme::accent())]
        .spacing(12)
        .align_items(Alignment::Center);
    if let Some(secs) = info.duration.filter(|s| *s > 0) {
        facts = facts.push(ui::fact(Icon::Clock, duration(secs)));
    }
    if let Some(uploader) = info.uploader.as_deref().filter(|u| !u.is_empty()) {
        let short: String = uploader.chars().take(32).collect();
        facts = facts.push(ui::fact(Icon::User, short));
    }

    let formats: Vec<String> = crate::utils::OutputFormat::ALL
        .iter()
        .map(|f| f.label().to_string())
        .collect();
    let mut body = column![
        row![
            thumbnail,
            column![
                text(breakable(&info.title))
                    .size(17)
                    .font(theme::FONT_UI_SEMIBOLD)
                    .shaping(theme::SHAPING_CONTENT)
                    .style(theme::fg_1()),
                facts,
            ]
            .spacing(10)
            .width(Length::Fill),
        ]
        .spacing(18),
        ui::divider(),
        row![
            labelled(
                "Quality",
                pick_list(
                    quality_choices(info),
                    Some(p.quality.clone()),
                    Message::QualityChanged
                )
                .text_size(13)
                .padding([8, 12])
                .width(Length::Fill)
                .style(theme::pick_list_style())
                .into(),
            ),
            labelled(
                "Format",
                pick_list(
                    formats,
                    Some(p.output_format.to_string()),
                    Message::OutputFormatChanged
                )
                .text_size(13)
                .padding([8, 12])
                .width(Length::Fill)
                .style(theme::pick_list_style())
                .into(),
            ),
        ]
        .spacing(16),
        destination(p),
    ]
    .spacing(14);
    body = advanced(body, false, insecure_tls, p);
    card(body)
}

/// A file served as is: its kind, name and host.
fn file_card(info: &VideoInfo, insecure_tls: bool, p: &MainProps<'_>) -> Element<'static, Message> {
    let mut body = column![
        row![
            ui::tile(ui::kind_icon(&info.url), 56.0, theme::accent()),
            column![
                text(breakable(&info.title))
                    .size(17)
                    .font(theme::FONT_UI_SEMIBOLD)
                    .shaping(theme::SHAPING_CONTENT)
                    .style(theme::fg_1()),
                row![
                    ui::pill("Direct file", theme::accent()),
                    ui::fact(Icon::Globe, host(info)),
                ]
                .spacing(12)
                .align_items(Alignment::Center),
            ]
            .spacing(10)
            .width(Length::Fill),
        ]
        .spacing(18)
        .align_items(Alignment::Center),
        ui::divider(),
        destination(p),
    ]
    .spacing(14);
    body = advanced(body, true, insecure_tls, p);
    card(body)
}

/// Where it will be saved, and Change….
fn destination(p: &MainProps<'_>) -> Element<'static, Message> {
    row![
        icon(Icon::FolderDown, 18.0, theme::fg_3()),
        column![
            text("Save to").size(12).style(theme::fg_3()),
            text(breakable(p.download_location))
                .size(12)
                .font(theme::FONT_MONO)
                .shaping(theme::SHAPING_CONTENT)
                .style(theme::fg_2()),
        ]
        .spacing(2)
        .width(Length::Fill),
        action(
            Icon::OpenFolder,
            "Change…",
            Kind::Secondary,
            Some(Message::BrowseDownloadLocation)
        ),
    ]
    .spacing(12)
    .align_items(Alignment::Center)
    .into()
}

/// The folded advanced options under a card's body.
fn advanced<'a>(
    body: iced::widget::Column<'a, Message>,
    direct: bool,
    insecure_tls: bool,
    p: &MainProps<'_>,
) -> iced::widget::Column<'a, Message> {
    let toggle = button(
        row![
            icon(
                if p.show_advanced {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                14.0,
                theme::fg_2()
            ),
            text("Advanced options").size(13),
        ]
        .spacing(6)
        .align_items(Alignment::Center),
    )
    .on_press(Message::ToggleAdvancedOptions)
    .padding([6, 8])
    .style(iced::theme::Button::Custom(Box::new(theme::IconButton)));
    let mut body = body.push(toggle);
    if p.show_advanced {
        let mut options = column![].spacing(14);
        if direct {
            options = options.push(
                column![
                    row![
                        text("Connections for this file")
                            .size(13)
                            .style(theme::fg_2()),
                        Space::with_width(Length::Fill),
                        text(p.segments.to_string())
                            .size(13)
                            .font(theme::FONT_MONO)
                            .style(theme::fg_1()),
                    ],
                    slider(4..=32, p.segments as u8, |v| Message::SegmentsChanged(
                        v as usize
                    ))
                    .on_release(Message::ApplyLimits)
                    .style(theme::slider_style()),
                    text("An upper limit; small files use fewer.")
                        .size(12)
                        .style(theme::fg_3()),
                ]
                .spacing(6),
            );
        }
        options = options.push(
            checkbox(
                "Ignore certificate errors (unsafe, this download only)",
                insecure_tls,
            )
            .on_toggle(Message::InsecureTlsToggled)
            .text_size(13)
            .size(16)
            .spacing(8)
            .style(theme::checkbox_style()),
        );
        body = body.push(container(options).padding([0, 8]));
    }
    body
}

fn labelled<'a>(label: &str, control: Element<'a, Message>) -> Element<'a, Message> {
    column![
        text(label.to_string()).size(12).style(theme::fg_3()),
        control
    ]
    .spacing(6)
    .width(Length::Fill)
    .into()
}

/// A torrent, summarised from its link: Rustloader doesn't download these.
fn torrent_card(summary: &TorrentSummary) -> Element<'static, Message> {
    let title = summary
        .name
        .clone()
        .unwrap_or_else(|| "Torrent".to_string());
    let mut facts = row![ui::pill("Torrent", theme::warning())]
        .spacing(12)
        .align_items(Alignment::Center);
    if let Some(hash) = &summary.hash {
        let short: String = hash.chars().take(12).collect();
        facts = facts.push(ui::fact(Icon::Info, format!("{short}…")));
    }
    if summary.trackers > 0 {
        facts = facts.push(ui::fact(
            Icon::Globe,
            match summary.trackers {
                1 => "1 tracker".to_string(),
                n => format!("{n} trackers"),
            },
        ));
    }
    card(
        row![
            ui::tile(Icon::Torrent, 56.0, theme::warning()),
            column![
                text(breakable(&title))
                    .size(17)
                    .font(theme::FONT_UI_SEMIBOLD)
                    .shaping(theme::SHAPING_CONTENT)
                    .style(theme::fg_1()),
                facts,
                text("Rustloader can't download torrents yet. Open this link in a torrent app.")
                    .size(13)
                    .style(theme::fg_2()),
            ]
            .spacing(10)
            .width(Length::Fill),
        ]
        .spacing(18)
        .align_items(Alignment::Center),
    )
}

/// Short title for each kind of failure; the message says what to do.
fn failure_title(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::SignInRequired => "This site needs you to sign in",
        ErrorKind::Network => "Can't reach the internet",
        ErrorKind::Unavailable | ErrorKind::Private | ErrorKind::Region | ErrorKind::Copyright => {
            "This video isn't available"
        }
        ErrorKind::AgeRestricted => "This video is age-restricted",
        ErrorKind::Unsupported => "This site isn't supported",
        ErrorKind::Playlist => "This is a playlist",
        ErrorKind::IncompleteUrl | ErrorKind::InvalidUrl => "This doesn't look like a link",
        ErrorKind::NoFormats | ErrorKind::Blocked | ErrorKind::Unknown => {
            "Couldn't prepare this link"
        }
        ErrorKind::DiskFull => "Not enough free space",
        ErrorKind::CannotWrite => "Can't save to this folder",
        ErrorKind::NotMedia => "This link didn't give a file",
        ErrorKind::ServerBusy => "The site is busy",
    }
}

fn failure_card(kind: ErrorKind, detail: &str, show_details: bool) -> Element<'static, Message> {
    let mut actions = row![].spacing(8).align_items(Alignment::Center);
    if kind.retry_helps() {
        actions = actions.push(action(
            Icon::Retry,
            "Try Again",
            Kind::Secondary,
            Some(Message::DownloadButtonPressed),
        ));
    }
    if kind.needs_sign_in() {
        actions = actions.push(action(
            Icon::Privacy,
            "Sign-in settings",
            Kind::Secondary,
            Some(Message::OpenSignInSettings),
        ));
    }
    actions = actions.push(Space::with_width(Length::Fill)).push(action(
        Icon::Info,
        if show_details {
            "Hide details"
        } else {
            "Details"
        },
        Kind::Ghost,
        Some(Message::ToggleErrorDetails),
    ));

    let mut body = column![
        text(failure_title(kind))
            .size(15)
            .font(theme::FONT_UI_SEMIBOLD)
            .style(theme::fg_1()),
        text(kind.message())
            .size(13)
            .shaping(theme::SHAPING_CONTENT)
            .style(theme::fg_2()),
        actions,
    ]
    .spacing(8)
    .width(Length::Fill);
    if show_details {
        body = body.push(
            text(breakable(detail))
                .size(11)
                .font(theme::FONT_MONO)
                .shaping(theme::SHAPING_CONTENT)
                .style(theme::fg_3()),
        );
    }
    card(
        row![ui::tile(Icon::Error, 44.0, theme::danger_400()), body]
            .spacing(16)
            .align_items(Alignment::Start),
    )
}
