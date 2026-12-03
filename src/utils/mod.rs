//! Utility modules for error handling and configuration
#![allow(dead_code, unused_variables, unused_imports)]

pub mod bundle_paths;
pub mod config;
pub mod cookies;
pub mod depcheck;
pub mod error;
pub mod metadata;
pub mod organizer;
pub mod platform;
pub mod update_check;

// Re-export for convenience
pub use bundle_paths::{
    check_app_data_ready, download_dir_conflict, download_dir_conflict_with, get_app_support_dir,
    get_database_path, get_download_file_path, get_downloads_dir, protected_data_dir,
    try_app_support_dir,
};
pub use config::{AppSettings, OutputFormat};
pub use cookies::CookieConfig;
pub use error::{make_error_user_friendly, RustloaderError};
pub use metadata::{MetadataManager, MetadataStats, VideoMetadata};
pub use organizer::{ContentType, FileOrganizer, OrganizationSettings, OrganizeMode, QualityTier};
