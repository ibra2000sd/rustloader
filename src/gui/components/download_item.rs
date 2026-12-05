//! One Queue row: picture, title, state, progress and the actions that apply.

use crate::backend::ShareState;
use crate::gui::app::{breakable, error_detail, DownloadTaskUI, Message, TorrentRow};
use crate::gui::components::progress_bar;
use crate::gui::components::torrent_files::{size as human_size, torrent_files};
use crate::gui::components::ui::{self, small_action, Kind};
use crate::gui::icons::{icon, Icon};
use crate::torrent::TorrentPhase;
use crate::utils::{classify_error, ErrorKind};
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

    // A running torrent says what it is doing; the queue's word for all of
    // it is Downloading.
    let phase = task
        .torrent_phase()
        .filter(|_| task.status == "Downloading" && !is_stalled);
    // A finished torrent's row goes on to say what its sharing is doing.
    let finished = task.torrent.as_ref().filter(|_| task.status == "Completed");
    let share = finished.and_then(|row| row.share.as_ref());
    let status = if is_stalled {
        "Stalled".to_string()
    } else if let Some(ShareState::Seeding { .. }) = share {
        "Seeding".to_string()
    } else if let Some(ShareState::Checking { .. }) = share {
        "Verifying…".to_string()
    } else if let Some(phase) = phase {
        match phase {
            TorrentPhase::ResolvingMetadata => "Resolving metadata…",
            TorrentPhase::Verifying => "Verifying…",
            TorrentPhase::WaitingForPeers => "Waiting for peers",
            TorrentPhase::Downloading => "Downloading",
        }
        .to_string()
    } else if task.was_resumed_after_failure && task.status == "Downloading" {
        "Retrying…".to_string()
    } else {
        task.status.replace("...", "…")
    };
    let tone = match task.status.as_str() {
        "Downloading" if is_stalled => theme::warning(),
        "Downloading" if phase.is_some_and(|phase| phase != TorrentPhase::Downloading) => {
            theme::fg_2()
        }
        "Downloading" => theme::accent(),
        "Paused" | "Pausing..." | "Resuming..." => theme::warning(),
        "Completed" if matches!(share, Some(ShareState::Seeding { .. })) => theme::accent(),
        "Completed" if matches!(share, Some(ShareState::Checking { .. })) => theme::fg_2(),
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

    // Playable before it is whole: the engine fetches from where the player
    // reads, and hands over verified pieces only.
    let watching = task.status == "Downloading";
    if let Some(file) = task
        .torrent
        .as_ref()
        .filter(|_| watching)
        .and_then(|row| row.files.as_ref()?.watchable())
    {
        actions = actions.push(small_action(
            Icon::Video,
            "Watch",
            Kind::Secondary,
            Some(Message::WatchTorrent { task: id(), file }),
        ));
    }
    if let Some(row) = task.torrent.as_ref().filter(|_| task.status != "Completed") {
        actions = actions.push(small_action(
            Icon::File,
            if row.files_open {
                "Hide files"
            } else {
                "Files"
            },
            Kind::Ghost,
            Some(Message::ShowTorrentFiles(id())),
        ));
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

    // Who a running torrent is connected to, and what it gives back.
    if let Some(report) = task
        .torrent
        .as_ref()
        .and_then(|row| row.progress.as_ref())
        .filter(|_| phase.is_some_and(|phase| phase != TorrentPhase::Verifying))
    {
        let mut line = format!(
            "{} of {} peer{} connected",
            report.peers,
            report.known_peers.max(report.peers),
            if report.known_peers.max(report.peers) == 1 {
                ""
            } else {
                "s"
            }
        );
        if report.uploaded_bytes > 0 {
            line.push_str(&format!(
                " · {} uploaded",
                human_size(report.uploaded_bytes)
            ));
        }
        body = body.push(text(line).size(12).style(theme::fg_3()));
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
        let kind = classify_error(raw);
        // The torrent engine's errors are already sentences for a person.
        let cause = if task.torrent.is_some() && kind == ErrorKind::Unknown && !raw.is_empty() {
            breakable(raw)
        } else {
            kind.message().to_string()
        };
        body = body.push(
            row![
                text(cause)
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

    if let Some(row) = finished {
        body = body.push(share_line(&task.id, row));
        if row.confirm_delete {
            body = body.push(delete_question(&task.id, row));
        }
    }

    if let Some(row) = task.torrent.as_ref().filter(|row| row.files_open) {
        let note = |words: &str, tone| {
            text(words.to_string())
                .size(12)
                .shaping(theme::SHAPING_CONTENT)
                .style(tone)
        };
        body = body.push(ui::divider());
        if let Some(why) = &row.files_error {
            body = body.push(note(&breakable(why), theme::danger_400()));
        }
        match &row.files {
            Some(files) => {
                let done = row.progress.as_ref().map(|report| &report.file_bytes[..]);
                let changed = files.selected != files.applied && !files.selected.is_empty();
                body = body
                    .push(torrent_files(
                        &files.preview,
                        &files.selected,
                        done,
                        Some(&task.id),
                        watching.then_some(&files.applied),
                    ))
                    .push(
                        row![
                            note(
                                "Applying a change starts this torrent again: what it has is \
                                 checked, not downloaded again.",
                                theme::fg_3()
                            )
                            .width(Length::Fill),
                            small_action(
                                Icon::Check,
                                "Apply",
                                Kind::Primary,
                                changed.then(|| Message::ApplyTorrentFiles(id())),
                            ),
                        ]
                        .spacing(10)
                        .align_items(Alignment::Center),
                    );
            }
            None if row.files_error.is_none() => {
                body = body.push(note("Reading the file list…", theme::fg_3()));
            }
            None => {}
        }
    }

    let glyph = if task.torrent.is_some() {
        Icon::Torrent
    } else {
        ui::kind_icon(&task.url)
    };
    let picture = ui::media_frame(thumbnail, glyph, FRAME.0, FRAME.1);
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

/// Under a finished torrent's row: what its sharing or its last check says,
/// and the actions on its files.
fn share_line(task_id: &str, row: &TorrentRow) -> Element<'static, Message> {
    use crate::gui::theme;
    let id = || task_id.to_string();
    let (words, bad) = share_words(row.share.as_ref());
    let tone = if bad { theme::warning() } else { theme::fg_3() };
    let mut actions = row![].spacing(6).align_items(Alignment::Center);
    match &row.share {
        Some(ShareState::Seeding { .. } | ShareState::Checking { sharing: true, .. }) => {
            actions = actions.push(small_action(
                Icon::Clear,
                "Stop seeding",
                Kind::Secondary,
                Some(Message::StopSeeding(id())),
            ));
        }
        Some(ShareState::Checking { .. }) => {
            actions = actions.push(small_action(
                Icon::Clear,
                "Stop check",
                Kind::Secondary,
                Some(Message::StopSeeding(id())),
            ));
        }
        _ => {
            actions = actions
                .push(small_action(
                    Icon::Globe,
                    "Seed",
                    Kind::Secondary,
                    Some(Message::SeedTorrent(id())),
                ))
                .push(small_action(
                    Icon::Check,
                    "Recheck",
                    Kind::Ghost,
                    Some(Message::RecheckTorrent(id())),
                ));
        }
    }
    actions = actions.push(small_action(
        Icon::Remove,
        "Delete files…",
        Kind::Ghost,
        (!row.confirm_delete).then(|| Message::AskDeleteTorrentFiles(id(), true)),
    ));
    row![
        text(breakable(&words))
            .size(12)
            .shaping(theme::SHAPING_CONTENT)
            .width(Length::Fill)
            .style(tone),
        actions
    ]
    .spacing(10)
    .align_items(Alignment::Center)
    .into()
}

/// Asked before a finished torrent's files are deleted: nothing in the row
/// deletes anything but this line's first button.
fn delete_question(task_id: &str, row: &TorrentRow) -> Element<'static, Message> {
    use crate::gui::theme;
    let (files, they) = match row.files.as_ref().map(|files| files.applied.len()) {
        Some(1) => ("the file".to_string(), "It"),
        Some(count) => (format!("the {count} files"), "They"),
        None => ("the files".to_string(), "They"),
    };
    row![
        text(format!(
            "Delete {files} this torrent downloaded from this Mac? {they} can't be brought back."
        ))
        .size(12)
        .width(Length::Fill)
        .style(theme::danger_400()),
        small_action(
            Icon::Remove,
            "Delete files",
            Kind::Danger,
            Some(Message::DeleteTorrentFiles(task_id.to_string())),
        ),
        small_action(
            Icon::Clear,
            "Keep them",
            Kind::Ghost,
            Some(Message::AskDeleteTorrentFiles(task_id.to_string(), false)),
        ),
    ]
    .spacing(8)
    .align_items(Alignment::Center)
    .into()
}

/// What a finished torrent's row says of its sharing, and whether it is
/// something the user should look at.
fn share_words(share: Option<&ShareState>) -> (String, bool) {
    let files = |count: usize| match count {
        1 => "1 file".to_string(),
        count => format!("{count} files"),
    };
    let named = |names: &[String]| {
        let mut shown = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        if names.len() > 3 {
            shown.push_str(&format!(" and {} more", names.len() - 3));
        }
        shown
    };
    match share {
        None | Some(ShareState::Idle(None)) => ("Not shared with other peers".to_string(), false),
        Some(ShareState::Idle(Some(why))) => (why.clone(), true),
        Some(ShareState::Checking { done, total, .. }) => {
            let percent = done.saturating_mul(100).checked_div(*total).unwrap_or(0);
            (format!("Checking its files… {}%", percent.min(100)), false)
        }
        Some(ShareState::Seeding {
            uploaded,
            size,
            speed,
            peers,
            changed,
        }) => {
            let mut words = format!(
                "{peers} peer{} connected · {} uploaded",
                if *peers == 1 { "" } else { "s" },
                human_size(*uploaded)
            );
            if *size > 0 {
                words.push_str(&format!(" · ratio {:.2}", *uploaded as f64 / *size as f64));
            }
            if *speed >= 1024.0 {
                words.push_str(&format!(" · {}/s", human_size(*speed as u64)));
            }
            if !changed.is_empty() {
                words.push_str(&format!(
                    " · {} no longer as downloaded and not shared: {}",
                    files(changed.len()),
                    named(changed)
                ));
            }
            (words, !changed.is_empty())
        }
        Some(ShareState::Checked(found)) if found.changed.is_empty() => {
            let mut words = format!(
                "Checked: {} as downloaded",
                match found.intact {
                    1 => "its file is".to_string(),
                    count => format!("all {count} files are"),
                }
            );
            if found.unchecked_pieces > 0 {
                words.push_str(&format!(
                    " ({} piece{} shared with files that were not downloaded could not be checked)",
                    found.unchecked_pieces,
                    if found.unchecked_pieces == 1 { "" } else { "s" }
                ));
            }
            (words, false)
        }
        Some(ShareState::Checked(found)) => (
            format!(
                "Checked: {} of {} no longer as downloaded: {}",
                found.changed.len(),
                files(found.intact + found.changed.len()),
                named(&found.changed)
            ),
            true,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::torrent::Checked;

    #[test]
    fn a_finished_torrents_row_says_what_its_sharing_and_checks_found() {
        let words = |share: ShareState| share_words(Some(&share));
        assert_eq!(share_words(None).0, "Not shared with other peers");
        assert_eq!(words(ShareState::Idle(None)), share_words(None));
        assert_eq!(
            words(ShareState::Idle(Some("Its files changed".into()))),
            ("Its files changed".to_string(), true)
        );
        let checking = |done, total| ShareState::Checking {
            done,
            total,
            sharing: false,
        };
        assert_eq!(words(checking(1, 3)).0, "Checking its files… 33%");
        assert_eq!(words(checking(0, 0)).0, "Checking its files… 0%");
        let seeding = |changed: &[&str]| ShareState::Seeding {
            uploaded: 3 * 1024 * 1024,
            size: 2 * 1024 * 1024,
            speed: 2048.0,
            peers: 1,
            changed: changed.iter().map(|name| name.to_string()).collect(),
        };
        let (shared, bad) = words(seeding(&[]));
        assert!(shared.starts_with("1 peer connected · "), "{shared}");
        assert!(shared.contains("ratio 1.50") && !bad, "{shared}");
        let (shared, bad) = words(seeding(&["a", "b", "c", "d", "e"]));
        assert!(
            shared.ends_with("5 files no longer as downloaded and not shared: a, b, c and 2 more")
        );
        assert!(bad);
        let checked = |intact, changed: &[&str], unchecked_pieces| {
            ShareState::Checked(Checked {
                intact,
                changed: changed.iter().map(|name| name.to_string()).collect(),
                unchecked_pieces,
            })
        };
        assert_eq!(
            words(checked(4, &[], 0)),
            ("Checked: all 4 files are as downloaded".to_string(), false)
        );
        assert!(words(checked(1, &[], 2))
            .0
            .starts_with("Checked: its file is as downloaded (2 pieces"));
        assert_eq!(
            words(checked(3, &["x.bin"], 0)),
            (
                "Checked: 1 of 4 files no longer as downloaded: x.bin".to_string(),
                true
            )
        );
    }
}
