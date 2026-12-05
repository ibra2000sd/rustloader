//! A torrent's files as a list to tick: on New Download before it starts,
//! and in its Queue row while it is unfinished.

use crate::gui::app::{breakable, Message};
use crate::gui::components::ui::{small_action, Kind};
use crate::gui::icons::{icon, Icon};
use crate::gui::theme;
use crate::torrent::TorrentPreview;
use iced::widget::{checkbox, column, row, text, Space};
use iced::{Alignment, Element, Length};
use std::collections::BTreeSet;

/// The most rows drawn: iced lays out every row of a list on every frame.
// shortcut: files past this are not listed one by one; they still follow
// their folders' boxes and Select all. A list that draws only what is on
// screen is the upgrade, if torrents this large turn out to matter.
const MAX_ROWS: usize = 200;

/// A size in the unit a person would say it in.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} B"),
        _ if value >= 100.0 => format!("{value:.0} {}", UNITS[unit]),
        _ => format!("{value:.1} {}", UNITS[unit]),
    }
}

/// "3 of 12 files · 1.2 GB of 3.4 GB".
pub fn selection_summary(preview: &TorrentPreview, selected: &BTreeSet<usize>) -> String {
    let bytes: u64 = preview
        .files
        .iter()
        .filter(|file| selected.contains(&file.index))
        .map(|file| file.length)
        .sum();
    let files = preview.files.len();
    format!(
        "{} of {files} file{} · {} of {}",
        selected.len(),
        if files == 1 { "" } else { "s" },
        size(bytes),
        size(preview.total_bytes),
    )
}

/// The list. `task` names the Queue row it belongs to (`None`: the New
/// Download card); `done` is the verified bytes of each file, by its place
/// in the torrent, once the engine has reported them. `watch` is the files
/// a running torrent downloads: the video and audio among them can be played.
pub fn torrent_files(
    preview: &TorrentPreview,
    selected: &BTreeSet<usize>,
    done: Option<&[u64]>,
    task: Option<&str>,
    watch: Option<&BTreeSet<usize>>,
) -> Element<'static, Message> {
    let task = task.map(str::to_string);
    let all = |on: bool| Message::TorrentFilesToggled {
        task: task.clone(),
        folder: String::new(),
        on,
    };
    let header = row![
        text(selection_summary(preview, selected))
            .size(12)
            .style(theme::fg_2())
            .width(Length::Fill),
        small_action(Icon::Check, "Select all", Kind::Ghost, Some(all(true))),
        small_action(Icon::Clear, "Select none", Kind::Ghost, Some(all(false))),
    ]
    .spacing(6)
    .align_items(Alignment::Center);

    let tick = |label: &str, on: bool, depth: usize, message: Box<dyn Fn(bool) -> Message>| {
        row![
            Space::with_width(Length::Fixed(depth as f32 * 18.0)),
            checkbox(breakable(label), on)
                .on_toggle(message)
                .text_size(13)
                .size(15)
                .spacing(8)
                .width(Length::Fill)
                .text_shaping(theme::SHAPING_CONTENT)
                .style(theme::checkbox_style()),
        ]
    };

    let mut list = column![header].spacing(6);
    let mut open: Vec<&str> = Vec::new();
    let mut rows = 0;
    let mut listed = 0;
    for file in &preview.files {
        if rows >= MAX_ROWS {
            break;
        }
        let mut folders: Vec<&str> = file.path.split('/').collect();
        let name = folders.pop().unwrap_or_default();
        let shared = open
            .iter()
            .zip(&folders)
            .take_while(|(was, is)| was == is)
            .count();
        for depth in shared..folders.len() {
            let prefix = format!("{}/", folders[..=depth].join("/"));
            let on = preview
                .files
                .iter()
                .filter(|file| file.path.starts_with(&prefix))
                .all(|file| selected.contains(&file.index));
            let task = task.clone();
            list = list.push(
                row![
                    Space::with_width(Length::Fixed(depth as f32 * 18.0)),
                    icon(Icon::OpenFolder, 13.0, theme::fg_3()),
                    tick(
                        folders[depth],
                        on,
                        0,
                        Box::new(move |on| Message::TorrentFilesToggled {
                            task: task.clone(),
                            folder: prefix.clone(),
                            on,
                        }),
                    ),
                ]
                .spacing(6)
                .align_items(Alignment::Center),
            );
            rows += 1;
        }
        let on = selected.contains(&file.index);
        let amount = match done.and_then(|done| done.get(file.index)) {
            Some(done) if on && file.length > 0 => format!(
                "{}% of {}",
                (*done as f64 * 100.0 / file.length as f64)
                    .floor()
                    .min(100.0),
                size(file.length)
            ),
            _ => size(file.length),
        };
        let (task, index) = (task.clone(), file.index);
        let play = task
            .clone()
            .filter(|_| watch.is_some_and(|downloading| downloading.contains(&index)))
            .filter(|_| crate::stream::media_type(&file.path).is_some())
            .map(|task| {
                let message = Message::WatchTorrent { task, file: index };
                small_action(Icon::Video, "Watch", Kind::Ghost, Some(message))
            });
        list = list.push(
            tick(
                name,
                on,
                folders.len(),
                Box::new(move |on| Message::TorrentFileToggled {
                    task: task.clone(),
                    index,
                    on,
                }),
            )
            .push(
                text(amount)
                    .size(12)
                    .font(theme::FONT_MONO)
                    .style(theme::fg_3()),
            )
            .push_maybe(play)
            .spacing(8)
            .align_items(Alignment::Center),
        );
        open = folders;
        rows += 1;
        listed += 1;
    }
    let unlisted = preview.files.len() - listed;
    if unlisted > 0 {
        list = list.push(
            text(format!(
                "{unlisted} more file{} not listed here. Their folders' boxes, Select all and \
                 Select none apply to them too.",
                if unlisted == 1 { " is" } else { "s are" }
            ))
            .size(12)
            .style(theme::fg_3()),
        );
    }
    list.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_the_way_a_person_says_them() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1024), "1.0 KB");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(150 * 1024 * 1024), "150 MB");
        assert_eq!(size(5 * 1024 * 1024 * 1024 / 2), "2.5 GB");
        assert_eq!(size(u64::MAX), "16777216 TB");
    }
}
