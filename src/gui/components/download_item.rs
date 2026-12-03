//! One Queue row: picture, title, state, progress and the actions that apply.

use crate::gui::app::{breakable, error_detail, DownloadTaskUI, Message};
use crate::gui::components::progress_bar;
use crate::gui::components::ui::{self, small_action, Kind};
use crate::gui::icons::{icon, Icon};
use crate::utils::classify_error;
use iced::widget::{column, container, image, row, text};
use iced::{Alignment, Element, Length};

/// The row's picture, 16:9.
const FRAME: (f32, f32) = (96.0, 54.0);

/// One Queue row. `show_advanced` adds Start Over to a failed row.
pub fn download_item(
    task: &DownloadTaskUI,
    show_advanced: bool,
    thumbnail: Option<image::Handle>,
) -> Element<'static, Message> {
    use crate::gui::theme;

    let is_stalled = task.is_stalled();
    let id = || task.id.clone();

    let status = if is_stalled {
        "Stalled".to_string()
    } else if task.was_resumed_after_failure && task.status == "Downloading" {
        "Retrying…".to_string()
    } else {
        task.status.replace("...", "…")
    };
    let tone = match task.status.as_str() {
        "Downloading" if is_stalled => theme::warning(),
        "Downloading" => theme::accent(),
        "Paused" | "Pausing..." | "Resuming..." => theme::warning(),
        "Completed" => theme::success(),
        "Failed" => theme::danger_400(),
        _ => theme::fg_2(),
    };

    let mut actions = row![].spacing(6).align_items(Alignment::Center);
    if is_stalled {
        actions = actions
            .push(small_action(
                Icon::Retry,
                "Restart",
                Kind::Primary,
                Some(Message::RestartStalled(id())),
            ))
            .push(small_action(
                Icon::Clear,
                "Cancel",
                Kind::Ghost,
                Some(Message::CancelDownload(id())),
            ));
    } else {
        match task.status.as_str() {
            "Downloading" => {
                actions = actions
                    .push(small_action(
                        Icon::Pause,
                        "Pause",
                        Kind::Secondary,
                        Some(Message::PauseDownload(id())),
                    ))
                    .push(small_action(
                        Icon::Clear,
                        "Cancel",
                        Kind::Ghost,
                        Some(Message::CancelDownload(id())),
                    ));
            }
            "Pausing..." | "Paused" | "Resuming..." => {
                actions = actions
                    .push(small_action(
                        Icon::Play,
                        "Resume",
                        Kind::Primary,
                        Some(Message::ResumeDownload(id())),
                    ))
                    .push(small_action(
                        Icon::Clear,
                        "Cancel",
                        Kind::Ghost,
                        Some(Message::CancelDownload(id())),
                    ));
            }
            "Completed" => {
                actions = actions
                    .push(small_action(
                        Icon::OpenFile,
                        "Open File",
                        Kind::Primary,
                        Some(Message::OpenFile(id())),
                    ))
                    .push(small_action(
                        Icon::OpenFolder,
                        "Show in Folder",
                        Kind::Secondary,
                        Some(Message::OpenDownloadFolder(id())),
                    ))
                    .push(small_action(
                        Icon::Remove,
                        "Remove",
                        Kind::Ghost,
                        Some(Message::RemoveCompleted(id())),
                    ));
            }
            // One action for the cause, then Remove.
            "Failed" => {
                let kind = classify_error(task.error_message.as_deref().unwrap_or(""));
                if kind.needs_sign_in() {
                    actions = actions.push(small_action(
                        Icon::Privacy,
                        "Sign-in settings",
                        Kind::Primary,
                        Some(Message::OpenSignInSettings),
                    ));
                } else if kind.retry_helps() {
                    actions = actions.push(small_action(
                        Icon::Retry,
                        "Retry",
                        Kind::Primary,
                        Some(Message::RetryDownload(id())),
                    ));
                }
                if show_advanced {
                    // Removes the task and checks its link again.
                    actions = actions.push(small_action(
                        Icon::StartOver,
                        "Start Over",
                        Kind::Secondary,
                        Some(Message::ResetTask(id())),
                    ));
                }
                actions = actions.push(small_action(
                    Icon::Remove,
                    "Remove",
                    Kind::Ghost,
                    Some(Message::RemoveCompleted(id())),
                ));
            }
            "Cancelling..." => {}
            _ => {
                actions = actions.push(small_action(
                    Icon::Clear,
                    "Cancel",
                    Kind::Ghost,
                    Some(Message::CancelDownload(id())),
                ));
            }
        }
    }

    let size = if task.status == "Completed" && task.total_mb > 0.0 {
        format!("{:.1} MB", task.total_mb)
    } else if task.total_mb > 0.0 {
        format!("{:.1} of {:.1} MB", task.downloaded_mb, task.total_mb)
    } else if task.downloaded_mb > 0.0 || task.status == "Completed" {
        format!("{:.1} MB", task.downloaded_mb)
    } else {
        String::new()
    };
    // The size sits beside the title, so the pill and the buttons share the
    // line under it even at the narrowest window.
    let mut title = row![text(breakable(&task.title))
        .size(14)
        .font(theme::FONT_UI_SEMIBOLD)
        .shaping(theme::SHAPING_CONTENT)
        .style(theme::fg_1())
        .width(Length::Fill)]
    .spacing(10);
    if !size.is_empty() && task.status != "Failed" {
        title = title.push(
            text(size)
                .size(12)
                .font(theme::FONT_MONO)
                .style(theme::fg_2()),
        );
    }

    let mut body = column![
        title,
        row![
            container(ui::pill(&status, tone)).width(Length::Fill),
            actions
        ]
        .spacing(10)
        .align_items(Alignment::Center),
    ]
    .spacing(8)
    .width(Length::Fill);

    let is_active = task.status == "Downloading" && !is_stalled;
    // Finished and failed rows have no progress worth showing.
    if task.status != "Failed" && task.status != "Completed" {
        let speed = format!("{:.1} MB/s", task.speed / 1024.0 / 1024.0);
        let idle = if task.status == "Queued" {
            "waiting to start"
        } else {
            ""
        };
        body = body.push(progress_bar(
            task.progress,
            task.eta_seconds,
            is_active,
            is_stalled,
            idle,
            &speed,
        ));
    }

    if is_stalled {
        body = body.push(
            row![
                icon(Icon::Warning, 13.0, theme::warning()),
                text("No progress for a while. Restart it, or cancel it.")
                    .size(12)
                    .style(theme::warning()),
            ]
            .spacing(6)
            .align_items(Alignment::Center),
        );
    }

    // A short cause; the raw error only on request.
    if task.status == "Failed" {
        let raw = task.error_message.as_deref().unwrap_or("");
        body = body.push(
            row![
                text(classify_error(raw).message())
                    .size(12)
                    .shaping(theme::SHAPING_CONTENT)
                    .width(Length::Fill)
                    .style(theme::danger_400()),
                small_action(
                    Icon::Info,
                    if task.details_open {
                        "Hide details"
                    } else {
                        "Details"
                    },
                    Kind::Ghost,
                    Some(Message::ToggleTaskDetails(id())),
                ),
            ]
            .spacing(8)
            .align_items(Alignment::Center),
        );
        if task.details_open && !raw.is_empty() {
            body = body.push(
                text(breakable(&error_detail(raw)))
                    .size(11)
                    .font(theme::FONT_MONO)
                    .shaping(theme::SHAPING_CONTENT)
                    .style(theme::fg_3()),
            );
        }
    }

    let picture = ui::media_frame(thumbnail, ui::kind_icon(&task.url), FRAME.0, FRAME.1);
    container(
        row![picture, body]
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
