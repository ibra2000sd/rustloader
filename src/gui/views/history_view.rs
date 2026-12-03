//! Download-history view implementation (Shape-3 PR-2)
//!
//! Reads the persisted `downloads` table (F-HIST-001, #34) — a durable log of
//! every download ever started, independent of the live queue. This view is
//! read/delete only: it never mutates the live queue's state, which remains
//! the sole runtime authority for in-flight downloads.

use crate::database::DownloadRecord;
use crate::gui::app::Message;
use crate::gui::components::history_item;
use crate::gui::components::ui::{self, action, Kind};
use crate::gui::icons::Icon;
use iced::widget::{column, container, row, scrollable, text};
use iced::{Alignment, Element, Length};

/// Create the download-history view.
pub fn history_view(
    history: &[DownloadRecord],
    is_loading: bool,
    load_error: Option<&str>,
) -> Element<'static, Message> {
    use crate::gui::theme;

    let header = row![
        column![
            text("History")
                .size(24)
                .font(theme::FONT_UI_SEMIBOLD)
                .style(theme::fg_1()),
            text("Everything Rustloader has downloaded, newest first.")
                .size(13)
                .style(theme::fg_3()),
        ]
        .spacing(4)
        .width(Length::Fill),
        action(
            Icon::Updates,
            if is_loading {
                "Refreshing…"
            } else {
                "Refresh"
            },
            Kind::Secondary,
            (!is_loading).then_some(Message::RefreshHistory),
        ),
    ]
    .spacing(10)
    .align_items(Alignment::Center);

    let notice = |glyph: Icon, tone, title: &str, detail: String| -> Element<'static, Message> {
        container(
            column![
                ui::tile(glyph, 56.0, tone),
                text(title.to_string())
                    .size(16)
                    .font(theme::FONT_UI_SEMIBOLD)
                    .style(theme::fg_1()),
                text(detail)
                    .size(13)
                    .shaping(theme::SHAPING_CONTENT)
                    .horizontal_alignment(iced::alignment::Horizontal::Center)
                    .style(theme::fg_3()),
            ]
            .spacing(10)
            .align_items(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([40, 24])
        .center_x()
        .style(iced::theme::Container::Custom(Box::new(theme::QuietCard)))
        .into()
    };

    let body: Element<'static, Message> = if let Some(error) = load_error {
        notice(
            Icon::Error,
            theme::danger_400(),
            "Couldn't load download history",
            error.to_string(),
        )
    } else if history.is_empty() {
        notice(
            Icon::History,
            theme::accent(),
            if is_loading {
                "Loading history…"
            } else {
                "No download history yet"
            },
            "Downloads you complete will show up here.".to_string(),
        )
    } else {
        let mut history_col = column![].spacing(10);
        for record in history {
            history_col = history_col.push(history_item(record));
        }

        // Room on the right for the scrollbar, clear of the cards.
        scrollable(container(history_col).padding([0, 12, 0, 0]))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(iced::theme::Scrollable::Custom(Box::new(
                theme::ScrollableStyle,
            )))
            .into()
    };

    let content = column![header, body]
        .spacing(20)
        .padding([12, 12])
        .width(Length::Fill)
        .height(Length::Fill);

    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(iced::theme::Container::Custom(Box::new(
            theme::WindowContainer,
        )))
        .into()
}
