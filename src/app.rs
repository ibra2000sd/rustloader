//! Application initialization and main entry point

use crate::gui::RustloaderApp;
use anyhow::Result;
use iced::Size;
use iced::{Application, Settings};

/// Run the Rustloader application
#[allow(dead_code)] // Retained for embedding/integration entrypoints
pub async fn run() -> Result<()> {
    // Initialize the application
    let mut settings = Settings::default();
    settings.window.size = Size::new(800.0, 600.0);
    settings.window.min_size = Some(Size::new(600.0, 400.0));

    // Same refusal as `main`: no unsafe data directory, no stray WAL.
    crate::utils::check_app_data_ready().map_err(anyhow::Error::msg)?;

    // Run the GUI
    RustloaderApp::run(settings)?;

    Ok(())
}
