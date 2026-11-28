//! Database schema

use anyhow::Result;
use sqlx::{sqlite::SqlitePoolOptions, Pool, Sqlite};
use tracing::{debug, info};

/// Initialize the database
pub async fn initialize_database(db_path: &str) -> Result<Pool<Sqlite>> {
    // For SQLite, the database file is created automatically on connect if it doesn't exist
    // No need to explicitly check/create like with MySQL/Postgres

    // Connect to the database (creates file if doesn't exist)
    let pool = SqlitePoolOptions::new()
        .max_connections(10)
        .connect(db_path)
        .await?;

    // Run migrations
    info!("Running database migrations");
    create_tables(&pool).await?;

    Ok(pool)
}

/// Create database tables
async fn create_tables(pool: &Pool<Sqlite>) -> Result<()> {
    // Create downloads table
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS downloads (
            id TEXT PRIMARY KEY,
            url TEXT NOT NULL,
            title TEXT NOT NULL,
            output_path TEXT NOT NULL,
            file_size INTEGER,
            status TEXT NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            completed_at DATETIME,
            error_message TEXT
        )
        "#,
    )
    .execute(pool)
    .await?;

    // Create download_segments table
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS download_segments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            download_id TEXT NOT NULL,
            segment_number INTEGER NOT NULL,
            start_byte INTEGER NOT NULL,
            end_byte INTEGER NOT NULL,
            downloaded_bytes INTEGER DEFAULT 0,
            completed BOOLEAN DEFAULT FALSE,
            FOREIGN KEY (download_id) REFERENCES downloads(id)
        )
        "#,
    )
    .execute(pool)
    .await?;

    // Create settings table
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        )
        "#,
    )
    .execute(pool)
    .await?;

    // Create indexes
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_downloads_status ON downloads(status)")
        .execute(pool)
        .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_segments_download ON download_segments(download_id)",
    )
    .execute(pool)
    .await?;

    debug!("Database tables created successfully");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RUSTSEC-2026-0459 / CVE-2026-119375: SQLite before 3.54.0 can return
    /// uninitialized page-cache memory for a database opened beside a crafted
    /// `-wal` file. This asks the library actually linked into the binary, so
    /// a dependency change that brings back an older bundled SQLite fails here.
    #[tokio::test]
    async fn linked_sqlite_is_patched_for_rustsec_2026_0459() {
        let pool = initialize_database("sqlite::memory:")
            .await
            .expect("open in-memory database");
        let (version,): (String,) = sqlx::query_as("SELECT sqlite_version()")
            .fetch_one(&pool)
            .await
            .expect("query sqlite_version()");

        let parts: Vec<u32> = version
            .split('.')
            .map(|p| p.parse().expect("numeric version part"))
            .collect();
        assert!(
            parts[..] >= [3, 54, 0][..],
            "linked SQLite {version} is older than 3.54.0 (RUSTSEC-2026-0459)"
        );
    }
}
