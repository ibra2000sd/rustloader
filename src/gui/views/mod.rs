//! GUI views

pub mod history_view;
pub mod main_view;
pub mod queue_view;
pub mod search_view;
pub mod settings_view;

// Re-export for convenience
pub use history_view::history_view;
pub use main_view::{main_view, ComponentUpdate, MainProps};
pub use queue_view::queue_view;
pub use search_view::search_view;
pub use settings_view::{settings_view, SettingsProps};
