//! Utility modules for error handling and configuration
#![allow(dead_code, unused_variables, unused_imports)]

pub mod bundle_paths;
pub mod config;
pub mod cookies;
pub mod depcheck;
pub mod diagnostics;
#[cfg(unix)]
pub mod engine_update;
pub mod error;
pub mod metadata;
pub mod opened;
pub mod openpgp;
pub mod organizer;
pub mod platform;
pub(crate) mod public_fetch;
pub mod update_check;
pub mod version;

// Re-export for convenience
pub use bundle_paths::{
    check_app_data_ready, download_dir_conflict, download_dir_conflict_with, get_app_support_dir,
    get_database_path, get_download_file_path, get_downloads_dir, lock_instance,
    protected_data_dir, try_app_support_dir,
};
pub use config::{AppSettings, OutputFormat};
pub use cookies::CookieConfig;
pub use error::{classify_error, make_error_user_friendly, ErrorKind, RustloaderError};
pub use metadata::{MetadataManager, MetadataStats, VideoMetadata};
pub use organizer::{
    library_root, staged_library_root, staged_output_path, ContentType, FileOrganizer,
    OrganizationSettings, OrganizeMode, QualityTier,
};
