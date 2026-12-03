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

/// Why the database could not be opened.
#[derive(Debug)]
pub struct OpenFailure {
    /// Shown to the user; names the file and SQLite's reason.
    pub message: String,
    /// The file is not a usable database (not SQLite, or corrupt), so starting
    /// over with a new one makes sense. False when the file may be fine and
    /// something else failed: it is locked, unreadable to us, or the disk erred.
    pub bad_contents: bool,
}

/// Open the database at `db_path` the way the GUI does (creating it when
/// missing), then close it.
pub async fn verify_database(db_path: &std::path::Path) -> std::result::Result<(), OpenFailure> {
    let failure = |reason: &dyn std::fmt::Display, bad_contents| OpenFailure {
        message: format!(
            "Rustloader could not open its database:\n\n{}\n\n{reason}",
            db_path.display()
        ),
        bad_contents,
    };
    // Don't let SQLite open a file that isn't a database: opening can delete a
    // journal file beside it. An empty file is a valid, empty database.
    let mut header = Vec::with_capacity(16);
    if let Ok(file) = std::fs::File::open(db_path) {
        use std::io::Read;
        let _ = file.take(16).read_to_end(&mut header);
    }
    if !header.is_empty() && header != b"SQLite format 3\0" {
        return Err(failure(&"the file is not an SQLite database", true));
    }

    let url = format!("sqlite://{}?mode=rwc", db_path.to_string_lossy());
    match initialize_database(&url).await {
        Ok(pool) => {
            pool.close().await;
            Ok(())
        }
        Err(e) => {
            // sqlx reports SQLite's extended result code; the low byte is the
            // primary code: 26 SQLITE_NOTADB, 11 SQLITE_CORRUPT.
            let primary = e
                .chain()
                .find_map(|c| c.downcast_ref::<sqlx::Error>())
                .and_then(|e| e.as_database_error())
                .and_then(|e| e.code())
                .and_then(|code| code.parse::<i32>().ok())
                .map(|code| code & 0xff);
            Err(failure(
                &format_args!("{e:#}"),
                matches!(primary, Some(26 | 11)),
            ))
        }
    }
}

/// Rename the database and the journal files SQLite keeps beside it to
/// `<name>.unreadable-<timestamp>` (nothing is deleted), so Rustloader can
/// start with a new one. Returns the new path of the database file.
pub fn move_aside(db_path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let renamed = |path: &std::path::Path| {
        let mut name = path.as_os_str().to_os_string();
        name.push(format!(".unreadable-{stamp}"));
        std::path::PathBuf::from(name)
    };
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut sibling = db_path.as_os_str().to_os_string();
        sibling.push(suffix);
        let sibling = std::path::PathBuf::from(sibling);
        if sibling.symlink_metadata().is_ok() {
            std::fs::rename(&sibling, renamed(&sibling))?;
        }
    }
    let target = renamed(db_path);
    std::fs::rename(db_path, &target)?;
    Ok(target)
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

    /// AUD-14: a file that isn't an SQLite database used to panic the GUI
    /// at launch. It is reported instead, and moving it aside keeps every
    /// byte and lets a fresh database open.
    #[tokio::test]
    async fn an_unreadable_database_is_reported_and_moved_aside_intact() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("rustloader.db");
        let garbage = vec![0xA5u8; 8192];
        std::fs::write(&db, &garbage).expect("write garbage");
        std::fs::write(dir.path().join("rustloader.db-journal"), b"journal").expect("journal");

        let failure = verify_database(&db)
            .await
            .expect_err("garbage is not a database");
        assert!(failure.bad_contents, "{failure:?}");
        assert!(
            failure.message.contains(&db.display().to_string()),
            "{failure:?}"
        );

        let moved = move_aside(&db).expect("move aside");
        assert_eq!(std::fs::read(&moved).expect("moved db"), garbage);
        let journal = std::path::PathBuf::from(
            moved
                .to_string_lossy()
                .replace("rustloader.db.", "rustloader.db-journal."),
        );
        assert_eq!(std::fs::read(&journal).expect("moved journal"), b"journal");
        assert!(!db.exists() && !dir.path().join("rustloader.db-journal").exists());

        verify_database(&db).await.expect("a fresh database opens");
    }

    #[tokio::test]
    async fn a_valid_database_passes_verification() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("rustloader.db");
        verify_database(&db).await.expect("created and opened");
        verify_database(&db).await.expect("reopened");
    }

    /// Past the header check, SQLite's own verdict decides.
    #[tokio::test]
    async fn a_corrupt_sqlite_file_is_reported_as_bad_contents() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("rustloader.db");
        let mut bytes = b"SQLite format 3\0".to_vec();
        bytes.resize(8192, 0xA5);
        std::fs::write(&db, &bytes).expect("write");
        let failure = verify_database(&db).await.expect_err("corrupt");
        assert!(failure.bad_contents, "{failure:?}");
        assert!(
            failure.message.contains("code: "),
            "SQLite's reason: {failure:?}"
        );
    }

    /// A failure that isn't about the file's contents must not offer to move
    /// the database aside: here the path can't be opened at all.
    #[tokio::test]
    async fn an_unopenable_path_is_not_reported_as_bad_contents() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("rustloader.db");
        std::fs::create_dir(&db).expect("a directory where the file should be");
        let failure = verify_database(&db)
            .await
            .expect_err("a directory is not openable");
        assert!(!failure.bad_contents, "{failure:?}");
    }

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
