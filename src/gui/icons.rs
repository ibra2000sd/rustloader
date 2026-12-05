//! Lucide icons (ISC, `assets/icons/ui`), embedded and drawn in a theme
//! colour: the app's one icon language (design-system Icon).

use iced::widget::svg;
use iced::{Color, Element, Length, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    NewDownload,
    Queue,
    History,
    Settings,
    General,
    Paste,
    Clear,
    Download,
    Retry,
    StartOver,
    OpenFile,
    Play,
    Pause,
    OpenFolder,
    FolderDown,
    Remove,
    Updates,
    ExternalLink,
    Copy,
    ChevronDown,
    ChevronRight,
    Check,
    Info,
    Privacy,
    Advanced,
    Diagnostics,
    Appearance,
    Video,
    Audio,
    Image,
    Archive,
    File,
    Torrent,
    Globe,
    Link,
    Success,
    Error,
    Warning,
    Clock,
    Size,
    User,
    Empty,
    Cloud,
    Sun,
    Moon,
    Sparkles,
    Search,
}

impl Icon {
    fn svg(self) -> &'static [u8] {
        macro_rules! ui {
            ($name:literal) => {
                include_bytes!(concat!("../../assets/icons/ui/", $name, ".svg"))
            };
        }
        match self {
            Icon::NewDownload => ui!("circle-plus"),
            Icon::Queue => ui!("layers"),
            Icon::History => ui!("history"),
            Icon::Settings => ui!("settings"),
            Icon::General => ui!("settings-2"),
            Icon::Paste => ui!("clipboard-paste"),
            Icon::Clear => ui!("x"),
            Icon::Download => ui!("download"),
            Icon::Retry => ui!("rotate-cw"),
            Icon::StartOver => ui!("rotate-ccw"),
            Icon::OpenFile => ui!("circle-play"),
            Icon::Play => ui!("play"),
            Icon::Pause => ui!("pause"),
            Icon::OpenFolder => ui!("folder-open"),
            Icon::FolderDown => ui!("folder-down"),
            Icon::Remove => ui!("trash-2"),
            Icon::Updates => ui!("refresh-cw"),
            Icon::ExternalLink => ui!("external-link"),
            Icon::Copy => ui!("copy"),
            Icon::ChevronDown => ui!("chevron-down"),
            Icon::ChevronRight => ui!("chevron-right"),
            Icon::Check => ui!("check"),
            Icon::Info => ui!("info"),
            Icon::Privacy => ui!("shield"),
            Icon::Advanced => ui!("sliders-horizontal"),
            Icon::Diagnostics => ui!("activity"),
            Icon::Appearance => ui!("palette"),
            Icon::Video => ui!("film"),
            Icon::Audio => ui!("music"),
            Icon::Image => ui!("image"),
            Icon::Archive => ui!("file-archive"),
            Icon::File => ui!("file"),
            Icon::Torrent => ui!("magnet"),
            Icon::Globe => ui!("globe"),
            Icon::Link => ui!("link"),
            Icon::Success => ui!("circle-check"),
            Icon::Error => ui!("circle-alert"),
            Icon::Warning => ui!("triangle-alert"),
            Icon::Clock => ui!("clock"),
            Icon::Size => ui!("hard-drive"),
            Icon::User => ui!("user"),
            Icon::Empty => ui!("inbox"),
            Icon::Cloud => ui!("cloud-download"),
            Icon::Sun => ui!("sun"),
            Icon::Moon => ui!("moon"),
            Icon::Sparkles => ui!("sparkles"),
            Icon::Search => ui!("search"),
        }
    }
}

/// `icon` at `size` points, in `color`.
pub fn icon<'a, Message: 'a>(icon: Icon, size: f32, color: Color) -> Element<'a, Message> {
    svg(svg::Handle::from_memory(icon.svg()))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(iced::theme::Svg::Custom(Box::new(Tint(color))))
        .into()
}

/// Draws a stroke icon in one colour: Lucide paths use `currentColor`.
struct Tint(Color);

impl svg::StyleSheet for Tint {
    type Style = Theme;

    fn appearance(&self, _style: &Self::Style) -> svg::Appearance {
        svg::Appearance {
            color: Some(self.0),
        }
    }
}
