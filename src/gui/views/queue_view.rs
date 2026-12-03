//! Queue: everything downloading, waiting, paused or just finished.

use crate::gui::app::{DownloadTaskUI, Message};
use crate::gui::components::download_item;
use crate::gui::components::ui::{self, action, Kind};
use crate::gui::icons::Icon;
use crate::gui::theme;
use iced::widget::{column, container, image, row, scrollable, text, Space};
use iced::{Alignment, Element, Length};
use std::collections::HashMap;

/// `thumbnails` holds the pictures New Download fetched, by page address.
pub fn queue_view(
    downloads: &[DownloadTaskUI],
    show_advanced: bool,
    thumbnails: &HashMap<String, image::Handle>,
) -> Element<'static, Message> {
    let downloading = downloads
        .iter()
        .filter(|t| t.status == "Downloading")
        .count();
    let summary = match downloads.len() {
        0 => "Nothing in the queue".to_string(),
        1 => format!("1 item · {downloading} downloading"),
        n => format!("{n} items · {downloading} downloading"),
    };

    let mut header = row![column![
        text("Queue")
            .size(24)
            .font(theme::FONT_UI_SEMIBOLD)
            .style(theme::fg_1()),
        text(summary).size(13).style(theme::fg_3()),
    ]
    .spacing(4)
    .width(Length::Fill)]
    .spacing(8)
    .align_items(Alignment::Center);
    if !downloads.is_empty() {
        header = header
            .push(action(
                Icon::Play,
                "Resume All",
                Kind::Secondary,
                Some(Message::ResumeAll),
            ))
            .push(action(
                Icon::Check,
                "Clear Completed",
                Kind::Secondary,
                Some(Message::ClearAllCompleted),
            ));
    }

    let body: Element<'static, Message> = if downloads.is_empty() {
        container(
            column![
                ui::tile(Icon::Queue, 56.0, theme::accent()),
                text("No downloads yet")
                    .size(16)
                    .font(theme::FONT_UI_SEMIBOLD)
                    .style(theme::fg_1()),
                text("Downloads you start appear here.")
                    .size(13)
                    .style(theme::fg_3()),
                action(
                    Icon::NewDownload,
                    "New Download",
                    Kind::Primary,
                    Some(Message::SwitchToMain)
                ),
            ]
            .spacing(10)
            .align_items(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([40, 24])
        .center_x()
        .style(iced::theme::Container::Custom(Box::new(theme::QuietCard)))
        .into()
    } else {
        let mut list = column![].spacing(10);
        for task in downloads {
            list = list.push(download_item(
                task,
                show_advanced,
                thumbnails.get(&task.url).cloned(),
            ));
        }
        list.into()
    };

    scrollable(
        column![header, body, Space::with_height(8)]
            .spacing(20)
            .padding([12, 12]),
    )
    .height(Length::Fill)
    .style(iced::theme::Scrollable::Custom(Box::new(
        theme::ScrollableStyle,
    )))
    .into()
}
