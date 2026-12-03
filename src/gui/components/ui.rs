//! Building blocks for the screens: buttons with icons, status pills, icon
//! tiles, small labelled facts and dividers, all in the theme's colours.

use crate::gui::app::Message;
use crate::gui::icons::{icon, Icon};
use crate::gui::theme;
use iced::widget::{button, container, row, text, Space};
use iced::{Alignment, Color, Element, Length};

#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// A button with an icon before its label; no message disables it.
pub fn action(
    glyph: Icon,
    label: &str,
    kind: Kind,
    on_press: Option<Message>,
) -> button::Button<'static, Message> {
    labelled_button(glyph, label, kind, on_press, 13.0).padding([7, 12])
}

/// `action`, smaller: for rows in a list.
pub fn small_action(
    glyph: Icon,
    label: &str,
    kind: Kind,
    on_press: Option<Message>,
) -> button::Button<'static, Message> {
    labelled_button(glyph, label, kind, on_press, 12.0).padding([5, 10])
}

fn labelled_button(
    glyph: Icon,
    label: &str,
    kind: Kind,
    on_press: Option<Message>,
    size: f32,
) -> button::Button<'static, Message> {
    let (fg, style): (Color, Box<dyn button::StyleSheet<Style = iced::Theme>>) = match kind {
        Kind::Primary => (theme::fg_on_accent(), Box::new(theme::PrimaryButton)),
        Kind::Secondary => (theme::fg_1(), Box::new(theme::SecondaryButton)),
        Kind::Ghost => (theme::fg_2(), Box::new(theme::IconButton)),
        Kind::Danger => (theme::danger_400(), Box::new(theme::DestructiveButton)),
    };
    button(
        row![
            icon(glyph, size + 2.0, fg),
            text(label.to_string()).size(size)
        ]
        .spacing(6)
        .align_items(Alignment::Center),
    )
    .style(iced::theme::Button::Custom(style))
    .on_press_maybe(on_press)
}

/// What kind of file a link is, from its name: video unless it names a
/// file that isn't one.
pub fn kind_icon(url: &str) -> Icon {
    let name = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("");
    let ext = match name.rsplit_once('.') {
        Some((_, ext)) if (1..=5).contains(&ext.len()) => ext.to_ascii_lowercase(),
        _ => return Icon::Video,
    };
    match ext.as_str() {
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => Icon::Video,
        "mp3" | "m4a" | "flac" | "wav" | "ogg" | "opus" | "aac" => Icon::Audio,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" => Icon::Image,
        "zip" | "rar" | "7z" | "gz" | "tar" | "dmg" | "iso" | "xz" => Icon::Archive,
        _ => Icon::File,
    }
}

/// A picture frame: the thumbnail when there is one, otherwise `glyph`.
pub fn media_frame(
    thumbnail: Option<iced::widget::image::Handle>,
    glyph: Icon,
    width: f32,
    height: f32,
) -> Element<'static, Message> {
    let inside: Element<'static, Message> = match thumbnail {
        Some(handle) => iced::widget::image(handle)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            // 16:9 like the frame (`thumbnail::decode`): fills it, nothing to clip.
            .content_fit(iced::ContentFit::Fill)
            .into(),
        None => icon(glyph, height.min(width) * 0.4, theme::fg_3()),
    };
    container(inside)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .center_x()
        .center_y()
        .style(iced::theme::Container::Custom(Box::new(
            theme::ThumbnailFrame,
        )))
        .into()
}

/// A short status word on a tinted rounded background.
pub fn pill(label: &str, tone: Color) -> Element<'static, Message> {
    container(
        text(label.to_string())
            .size(11)
            .font(theme::FONT_UI_SEMIBOLD)
            .style(tone),
    )
    .padding([2, 8])
    .style(iced::theme::Container::Custom(Box::new(theme::Pill(
        theme::tint(tone, 0.14),
    ))))
    .into()
}

/// A large icon centred on a tinted rounded square.
pub fn tile(glyph: Icon, side: f32, tone: Color) -> Element<'static, Message> {
    container(icon(glyph, side * 0.45, tone))
        .width(Length::Fixed(side))
        .height(Length::Fixed(side))
        .center_x()
        .center_y()
        .style(iced::theme::Container::Custom(Box::new(theme::Tile(
            theme::tint(tone, 0.14),
        ))))
        .into()
}

/// A small fact with its icon: "3:33", "YouTube", a channel name.
pub fn fact(glyph: Icon, label: String) -> Element<'static, Message> {
    row![
        icon(glyph, 13.0, theme::fg_3()),
        text(label)
            .size(12)
            .shaping(theme::SHAPING_CONTENT)
            .style(theme::fg_2()),
    ]
    .spacing(5)
    .align_items(Alignment::Center)
    .into()
}

pub fn divider() -> Element<'static, Message> {
    container(Space::with_height(Length::Fixed(1.0)))
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(iced::theme::Container::Custom(Box::new(theme::Divider)))
        .into()
}

/// An icon and a small heading over a section.
pub fn heading(glyph: Icon, label: &str) -> Element<'static, Message> {
    row![
        icon(glyph, 16.0, theme::fg_2()),
        text(label.to_string())
            .size(14)
            .font(theme::FONT_UI_SEMIBOLD)
            .style(theme::fg_1()),
    ]
    .spacing(8)
    .align_items(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_icon_reads_the_file_name_only() {
        assert_eq!(
            kind_icon("https://www.youtube.com/watch?v=abc"),
            Icon::Video
        );
        assert_eq!(kind_icon("https://example.com/a/song.MP3?x=1"), Icon::Audio);
        assert_eq!(
            kind_icon("https://example.com/files/setup.dmg"),
            Icon::Archive
        );
        assert_eq!(
            kind_icon("https://example.com/report.pdf#page=2"),
            Icon::File
        );
        // A dot in the host or folder is not an extension.
        assert_eq!(kind_icon("https://vimeo.com/12345"), Icon::Video);
        assert_eq!(kind_icon("https://example.com/v1.2/clip"), Icon::Video);
    }
}
