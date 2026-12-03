//! Download-history row component (Shape-3 PR-2)

use crate::database::DownloadRecord;
use crate::gui::app::Message;
use iced::widget::{column, container, row, text};
use iced::{Alignment, Element, Length};

/// Row title: the download's title, falling back to its URL when the title
/// is empty (e.g. a record saved before extraction resolved a real title).
pub fn history_row_title(record: &DownloadRecord) -> String {
    if record.title.is_empty() {
        record.url.clone()
    } else {
        record.title.clone()
    }
}

/// Human-readable file size, or an explicit "unknown" label rather than a
/// misleading "0.0 MB" when the size was never recorded.
pub fn history_row_size_text(file_size: Option<u64>) -> String {
    file_size
        .map(|bytes| format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)))
        .unwrap_or_else(|| "Unknown size".to_string())
}

/// The timestamp shown on a row: prefer `completed_at` (when the download
/// actually finished) over `created_at` (when it was queued) — that's the
/// more useful date for a history list, and it's what most rows will have
/// once they reach a terminal state. Shown in `tz`: the app passes the
/// computer's own zone (`chrono::Local`); the database stores UTC.
pub fn history_row_timestamp<Tz: chrono::TimeZone>(record: &DownloadRecord, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    record
        .completed_at
        .unwrap_or(record.created_at)
        .with_timezone(tz)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

/// Create a single row for a persisted download-history record.
pub fn history_item(record: &DownloadRecord) -> Element<'static, Message> {
    use crate::gui::components::ui::{self, small_action, Kind};
    use crate::gui::icons::Icon;
    use crate::gui::theme;

    let tone = match record.status.as_str() {
        "Completed" => theme::success(),
        "Failed" => theme::danger_400(),
        "Downloading" => theme::accent(),
        "Paused" | "Queued" => theme::warning(),
        _ => theme::fg_2(),
    };

    let title = history_row_title(record);
    let mut body = column![row![
        // The title falls back to the link, which may have no spaces.
        text(crate::gui::app::breakable(&title))
            .size(14)
            .font(theme::FONT_UI_SEMIBOLD)
            .shaping(theme::SHAPING_CONTENT)
            .width(Length::Fill)
            .style(theme::fg_1()),
        ui::pill(&record.status, tone),
    ]
    .spacing(10)
    .align_items(Alignment::Center)]
    .spacing(6)
    .width(Length::Fill);

    if let Some(error) = &record.error_message {
        body = body.push(
            text(crate::utils::classify_error(error).message())
                .size(12)
                .shaping(theme::SHAPING_CONTENT)
                .style(theme::danger_400()),
        );
    }

    body = body
        .push(
            // Paths are data: Geist Mono; filenames keep the title's script.
            text(crate::gui::app::breakable(
                &record.output_path.display().to_string(),
            ))
            .size(11)
            .font(theme::FONT_MONO)
            .shaping(theme::SHAPING_CONTENT)
            .style(theme::fg_3()),
        )
        .push(
            row![
                row![
                    ui::fact(Icon::Size, history_row_size_text(record.file_size)),
                    ui::fact(Icon::Clock, history_row_timestamp(record, &chrono::Local)),
                ]
                .spacing(14)
                .width(Length::Fill),
                small_action(
                    Icon::OpenFolder,
                    "Show in Folder",
                    Kind::Secondary,
                    Some(Message::OpenHistoryFolder(record.id.clone())),
                ),
                small_action(
                    Icon::Remove,
                    "Remove",
                    Kind::Ghost,
                    Some(Message::RemoveFromHistory(record.id.clone())),
                ),
            ]
            .spacing(6)
            .align_items(Alignment::Center),
        );

    container(
        row![
            ui::tile(
                ui::kind_icon(&record.output_path.to_string_lossy()),
                40.0,
                tone
            ),
            body
        ]
        .spacing(14)
        .align_items(Alignment::Start),
    )
    .padding(14)
    .width(Length::Fill)
    .style(iced::theme::Container::Custom(Box::new(
        theme::GlassContainer,
    )))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::path::PathBuf;

    fn sample_record() -> DownloadRecord {
        DownloadRecord {
            id: "id-1".to_string(),
            url: "https://example.com/video".to_string(),
            title: "My Video".to_string(),
            output_path: PathBuf::from("/tmp/out.mp4"),
            file_size: Some(2 * 1024 * 1024),
            status: "Completed".to_string(),
            created_at: Utc::now(),
            completed_at: None,
            error_message: None,
        }
    }

    #[test]
    fn title_uses_the_video_title_when_present() {
        let record = sample_record();
        assert_eq!(history_row_title(&record), "My Video");
    }

    #[test]
    fn title_falls_back_to_url_when_title_is_empty() {
        let mut record = sample_record();
        record.title = String::new();
        assert_eq!(history_row_title(&record), "https://example.com/video");
    }

    #[test]
    fn size_text_formats_known_size_in_mb() {
        assert_eq!(history_row_size_text(Some(2 * 1024 * 1024)), "2.0 MB");
    }

    #[test]
    fn size_text_is_explicit_about_unknown_size() {
        // Must not read as "0.0 MB" -- that would misleadingly claim a known,
        // empty file rather than "we never recorded a size".
        assert_eq!(history_row_size_text(None), "Unknown size");
    }

    #[test]
    fn timestamp_prefers_completed_at_over_created_at() {
        let mut record = sample_record();
        record.created_at = "2026-01-01T00:00:00Z".parse().unwrap();
        record.completed_at = Some("2026-06-15T12:30:00Z".parse().unwrap());
        assert_eq!(history_row_timestamp(&record, &Utc), "2026-06-15 12:30");
    }

    #[test]
    fn timestamp_is_shown_in_the_given_zone() {
        let mut record = sample_record();
        record.completed_at = Some("2026-06-15T23:30:00Z".parse().unwrap());
        let riyadh = chrono::FixedOffset::east_opt(3 * 3600).unwrap();
        assert_eq!(history_row_timestamp(&record, &riyadh), "2026-06-16 02:30");
    }

    #[test]
    fn timestamp_falls_back_to_created_at_when_not_completed() {
        let mut record = sample_record();
        record.created_at = "2026-01-01T09:15:00Z".parse().unwrap();
        record.completed_at = None;
        assert_eq!(history_row_timestamp(&record, &Utc), "2026-01-01 09:15");
    }
}
