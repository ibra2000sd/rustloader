//! A Queue row's progress: a thin bar, then how far, how fast, how long.

use iced::widget::{progress_bar as iced_progress_bar, row, text};
use iced::{Alignment, Element, Length};
use std::time::Duration;

/// `speed` is shown while active ("2.1 MB/s"); `idle` while nothing moves
/// ("Paused", "Waiting to start").
pub fn progress_bar(
    progress: f32,
    eta_seconds: Option<u64>,
    is_active: bool,
    is_stalled: bool,
    idle: &str,
    speed: &str,
) -> Element<'static, crate::gui::app::Message> {
    use crate::gui::theme;
    let style = if progress >= 1.0 {
        iced::theme::ProgressBar::Custom(Box::new(theme::ProgressBarCompleted))
    } else if is_stalled {
        iced::theme::ProgressBar::Custom(Box::new(theme::ProgressBarStalled))
    } else if is_active {
        iced::theme::ProgressBar::Custom(Box::new(theme::ProgressBarStyle))
    } else {
        iced::theme::ProgressBar::Custom(Box::new(theme::ProgressBarDimmed))
    };

    let eta = if progress >= 1.0 || is_stalled {
        String::new()
    } else if let Some(seconds) = eta_seconds {
        if seconds == 0 {
            "almost done".to_string()
        } else {
            format!("{} left", format_duration(Duration::from_secs(seconds)))
        }
    } else if is_active {
        "estimating…".to_string()
    } else {
        idle.to_string()
    };
    let percent = format!("{:.0}%", (progress.clamp(0.0, 1.0) * 100.0).floor());
    let speed = if is_active { speed } else { "" };
    let caption = [percent.as_str(), speed, eta.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");

    row![
        iced_progress_bar(0.0..=1.0, progress)
            .height(Length::Fixed(6.0))
            .width(Length::Fill)
            .style(style),
        // Live data: Geist Mono, per the design system.
        text(caption)
            .size(12)
            .font(theme::FONT_MONO)
            .style(if is_active {
                theme::data_hot()
            } else {
                theme::fg_2()
            }),
    ]
    .spacing(12)
    .align_items(Alignment::Center)
    .into()
}

/// Format duration as human-readable string
fn format_duration(duration: Duration) -> String {
    let total_seconds = duration.as_secs();

    if total_seconds < 60 {
        format!("{}s", total_seconds)
    } else if total_seconds < 3600 {
        let minutes = total_seconds / 60;
        let seconds = total_seconds % 60;
        format!("{}m {}s", minutes, seconds)
    } else {
        let hours = total_seconds / 3600;
        let minutes = (total_seconds % 3600) / 60;
        let seconds = total_seconds % 60;
        format!("{}h {}m {}s", hours, minutes, seconds)
    }
}
