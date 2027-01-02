use std::io::ErrorKind;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::Duration,
};

use anyhow::{Context, Result};
use log::{info, warn};
use sea_orm::sqlx;
use sea_orm::{
    Database, SqlxSqliteConnector,
    sqlx::{
        ConnectOptions, Connection,
        sqlite::{
            SqliteConnectOptions, SqliteJournalMode, SqliteLockingMode, SqlitePoolOptions,
            SqliteSynchronous,
        },
    },
};
#[cfg(windows)]
use std::path as std_path;
use sync_orm::causal_store;
use tokio::fs;
use uuid::Uuid;
#[cfg(windows)]
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};
#[cfg(windows)]
use windows::core::PWSTR;

use ::fsio::FsIo;

use crate::actions::mixes::initialize_mix_queries_before_replication;
use crate::actions::recommendation::load_recommendation_vectors;
use crate::error::{DatabaseMigrationFailed, NewerLibraryDatabase};

#[derive(Debug, Clone, PartialEq)]
pub enum StorageMode {
    Portable,
    Redirected(Uuid),
}

pub(crate) fn redirected_db_dir(db_root: &Path, key: Uuid) -> PathBuf {
    db_root.join(key.to_string())
}

pub(crate) const MAIN_DATABASE_FILE: &str = ".0.db";

pub struct StorageInfo {
    pub state: LibraryState,
    pub rune_dir: PathBuf,
    pub db_dir: PathBuf,
}

impl StorageInfo {
    pub fn get_main_db_path(&self) -> PathBuf {
        self.db_dir.join(MAIN_DATABASE_FILE)
    }

    /// Where older versions kept the LMDB recommendation index: a directory
    /// (`.analysis`, before August 2025) or a file (`.analysis.db`). Nothing
    /// reads them any more, they are only deleted.
    pub fn get_legacy_recommendation_db_paths(&self) -> [PathBuf; 2] {
        [
            self.db_dir.join(".analysis"),
            self.db_dir.join(".analysis.db"),
        ]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LibraryState {
    Uninitialized,
    Initialized(StorageMode),
}

impl LibraryState {
    pub fn storage_mode(&self) -> Option<&StorageMode> {
        match self {
            LibraryState::Uninitialized => None,
            LibraryState::Initialized(mode) => Some(mode),
        }
    }
}

/// Android SAF roots address `.rune` relative to the granted tree.
/// Native folders, including replicas in app storage, use the full path.
fn rune_dir_path(lib_path: &str) -> PathBuf {
    if cfg!(target_os = "android") && lib_path.starts_with("content://") {
        PathBuf::from(RUNE_INDEX_DIRECTORY)
    } else {
        Path::new(lib_path).join(RUNE_INDEX_DIRECTORY)
    }
}

pub(crate) const RUNE_INDEX_DIRECTORY: &str = ".rune";

/// Redirected databases live in the app's local storage (an absolute path),
/// which FsIo on Android cannot address (it is rooted at the SAF tree).
fn db_uses_local_fs(db_dir: &Path) -> bool {
    cfg!(target_os = "android") && db_dir.is_absolute()
}

pub fn check_library_state(fsio: &FsIo, lib_path: &str) -> Result<LibraryState> {
    let rune_dir = rune_dir_path(lib_path);
    let redirect_file = rune_dir.join(".redirect");

    // The marker of an initialized library is its main DB or a redirect file,
    // not the bare .rune directory: FsIo on Android creates that eagerly for
    // its fs cache (.rune/.android-fs.db) before any initialization happens.
    // The redirect is probed first because a redirected catalog keeps its main
    // DB outside the media root, and on Android every miss lists the whole tree.
    if fsio.exists(&redirect_file)? {
        let content = fsio.read_to_string(&redirect_file)?;
        let uuid = Uuid::parse_str(content.trim()).context("Invalid UUID in .redirect file")?;
        return Ok(LibraryState::Initialized(StorageMode::Redirected(uuid)));
    }

    if !fsio.exists(&rune_dir.join(MAIN_DATABASE_FILE))? {
        return Ok(LibraryState::Uninitialized);
    }

    Ok(LibraryState::Initialized(StorageMode::Portable))
}

#[cfg(windows)]
fn set_hidden_attribute(path: &std_path::Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();

    unsafe {
        SetFileAttributesW(PWSTR(wide.as_ptr() as *mut u16), FILE_ATTRIBUTE_HIDDEN)?;
    }
    Ok(())
}

pub fn check_storage_mode(fsio: &FsIo, lib_path: &str) -> Result<StorageMode> {
    let rune_dir = rune_dir_path(lib_path);
    let redirect_file = rune_dir.join(".redirect");

    if !fsio.exists(&rune_dir)? {
        return Ok(StorageMode::Portable);
    }

    if fsio.exists(&redirect_file)? {
        let content = fsio.read_to_string(&redirect_file)?;
        let uuid = Uuid::parse_str(content.trim())?;
        Ok(StorageMode::Redirected(uuid))
    } else {
        Ok(StorageMode::Portable)
    }
}

pub async fn create_redirect(fsio: &FsIo, lib_path: &str) -> Result<()> {
    let rune_dir = rune_dir_path(lib_path);
    if !fsio.exists(&rune_dir)? {
        fsio.ensure_directory(&rune_dir).await?;
        #[cfg(windows)]
        set_hidden_attribute(&rune_dir)?;
    }

    let redirect_file = rune_dir.join(".redirect");
    fsio.write_string(&redirect_file, &Uuid::new_v4().to_string())
        .await?;
    Ok(())
}

pub fn get_storage_info(fsio: &FsIo, lib_path: &str, db_path: Option<&str>) -> Result<StorageInfo> {
    let rune_dir = rune_dir_path(lib_path);
    let state = check_library_state(fsio, lib_path)?;

    let db_dir = match &state {
        LibraryState::Uninitialized => rune_dir.clone(),
        LibraryState::Initialized(mode) => match mode {
            StorageMode::Portable => rune_dir.clone(),
            StorageMode::Redirected(uuid) => {
                let db_path = db_path.context("db_path is required for redirected storage")?;
                redirected_db_dir(Path::new(db_path), *uuid)
            }
        },
    };

    Ok(StorageInfo {
        state,
        rune_dir,
        db_dir,
    })
}

pub type MainDbConnection = sea_orm::DatabaseConnection;

#[derive(Debug)]
enum WalFallbackReason {
    CouldNotOpen(String),
    CouldNotEnable(String),
    UnexpectedMode(String),
    ProbeFailed(String),
}

fn open_sqlite_options(path: &Path) -> SqliteConnectOptions {
    // The storage backend already opened or created the catalog. If it was
    // removed since then, SQLite must not replace it with an empty database.
    // Keep EXTRA durability while sizing the page cache and temp storage for
    // large catalog and sync scans.
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .synchronous(SqliteSynchronous::Extra)
        .busy_timeout(Duration::from_secs(5))
}

async fn set_delete_mode(path: &Path, exclusive: bool) -> Result<()> {
    let mut options = open_sqlite_options(path).journal_mode(SqliteJournalMode::Delete);
    if exclusive {
        options = options.locking_mode(SqliteLockingMode::Exclusive);
    }
    let mut connection = options.connect().await?;
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode=DELETE")
        .fetch_one(&mut connection)
        .await?;
    connection.close().await?;
    anyhow::ensure!(
        mode.eq_ignore_ascii_case("delete"),
        "SQLite reported journal mode {mode} after requesting DELETE"
    );
    Ok(())
}

/// Read and rewrite the header's `user_version` through the WAL. Reading maps the
/// `-shm` index and writing appends to `-wal`, which is what fails on filesystems
/// without shared-memory support. It changes neither the schema nor any data.
async fn probe_wal(connection: &mut sqlx::SqliteConnection) -> Result<()> {
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *connection)
        .await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA user_version = {version}"
    )))
    .execute(&mut *connection)
    .await?;
    let reread: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *connection)
        .await?;
    anyhow::ensure!(
        reread == version,
        "SQLite WAL probe read back a different value"
    );
    Ok(())
}

async fn configure_journal_mode(
    path: &Path,
    wal_preferred: bool,
    fail_wal_probe: bool,
) -> Result<bool> {
    if !wal_preferred {
        set_delete_mode(path, false).await?;
        return Ok(false);
    }

    let attempt = async {
        let options = open_sqlite_options(path);
        let mut connection = options
            .connect()
            .await
            .map_err(|error| WalFallbackReason::CouldNotOpen(format!("{error:#}")))?;
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode=WAL")
            .fetch_one(&mut connection)
            .await
            .map_err(|error| WalFallbackReason::CouldNotEnable(format!("{error:#}")))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(WalFallbackReason::UnexpectedMode(mode));
        }
        if fail_wal_probe {
            return Err(WalFallbackReason::ProbeFailed(
                "injected WAL probe failure".to_string(),
            ));
        }
        probe_wal(&mut connection)
            .await
            .map_err(|error| WalFallbackReason::ProbeFailed(format!("{error:#}")))?;
        connection
            .close()
            .await
            .map_err(|error| WalFallbackReason::ProbeFailed(format!("{error:#}")))?;
        Ok(())
    }
    .await;

    match attempt {
        Ok(()) => Ok(true),
        Err(reason) => {
            let detail = match &reason {
                WalFallbackReason::CouldNotOpen(detail)
                | WalFallbackReason::CouldNotEnable(detail)
                | WalFallbackReason::UnexpectedMode(detail)
                | WalFallbackReason::ProbeFailed(detail) => detail,
            };
            warn!(
                "SQLite WAL unavailable for this catalog; falling back to DELETE ({reason:?}): {detail}"
            );
            set_delete_mode(path, true).await?;
            Ok(false)
        }
    }
}

async fn query_recorded_migrations(connection: &mut sqlx::SqliteConnection) -> Result<Vec<String>> {
    let table: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'seaql_migrations'",
    )
    .fetch_optional(&mut *connection)
    .await?;
    let versions = match table {
        Some(_) => {
            sqlx::query_scalar("SELECT version FROM seaql_migrations")
                .fetch_all(&mut *connection)
                .await?
        }
        None => Vec::new(),
    };
    Ok(versions)
}

/// The migrations the SQLite database at [path] records; none for a new,
/// empty file.
async fn recorded_migrations(path: &Path) -> Result<Vec<String>> {
    let readonly_result: Result<Vec<String>> = async {
        let mut connection = SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .busy_timeout(Duration::from_secs(5))
            .connect()
            .await?;
        let versions = query_recorded_migrations(&mut connection).await;
        let _ = connection.close().await;
        versions
    }
    .await;

    match readonly_result {
        Ok(versions) => Ok(versions),
        Err(readonly_err) => {
            // After an unclean shutdown (e.g. force-quit mid-scan) in WAL mode,
            // SQLite cannot perform WAL recovery on a read-only connection and
            // fails with SQLITE_READONLY_RECOVERY / SQLITE_CANTOPEN. Reopening
            // without read_only lets SQLite replay committed WAL frames while
            // we still only run SELECT queries and refuse newer schemas before
            // migrating.
            let mut wal_os = path.as_os_str().to_os_string();
            wal_os.push("-wal");
            if !PathBuf::from(wal_os).exists() {
                return Err(readonly_err);
            }
            warn!(
                "Read-only migration check failed on WAL database ({readonly_err:#}); retrying with WAL recovery"
            );
            let mut connection = SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(false)
                .busy_timeout(Duration::from_secs(5))
                .connect()
                .await?;
            let versions = query_recorded_migrations(&mut connection).await;
            let _ = connection.close().await;
            versions
        }
    }
}

/// A library database written by a newer Rune records migrations this
/// version does not have. It is left as it is and not opened
/// ([`NewerLibraryDatabase`]); every other one goes to the migrator.
async fn refuse_newer_history(sqlite_path: &Path) -> Result<()> {
    match migration::MigrationHistory::of(&recorded_migrations(sqlite_path).await?) {
        migration::MigrationHistory::Newer(migrations) => {
            Err(NewerLibraryDatabase { migrations }.into())
        }
        migration::MigrationHistory::Known | migration::MigrationHistory::Unknown(_) => Ok(()),
    }
}

pub async fn connect_main_db(
    fsio: &FsIo,
    lib_path: &str,
    db_path: Option<&str>,
    node_id: &str,
) -> Result<MainDbConnection> {
    connect_main_db_with_probe(fsio, lib_path, db_path, node_id, false, false).await
}

/// Open a catalog kept in the app's own storage, such as a replica's. Its files are
/// on a local disk rather than in a media folder that may be a network share or a
/// removable drive, so WAL is safe to ask for and the probe still guards it.
pub async fn connect_main_db_local_catalog(
    fsio: &FsIo,
    lib_path: &str,
    db_path: Option<&str>,
    node_id: &str,
) -> Result<MainDbConnection> {
    connect_main_db_with_probe(fsio, lib_path, db_path, node_id, false, true).await
}

async fn connect_main_db_with_probe(
    fsio: &FsIo,
    lib_path: &str,
    db_path: Option<&str>,
    node_id: &str,
    fail_wal_probe: bool,
    local_catalog: bool,
) -> Result<MainDbConnection> {
    let storage_info = get_storage_info(fsio, lib_path, db_path)?;
    let catalog_fs = (!db_uses_local_fs(&storage_info.db_dir)).then_some(fsio);
    connect_main_db_from_storage_info(
        catalog_fs,
        storage_info,
        node_id,
        fail_wal_probe,
        local_catalog,
    )
    .await
}

/// Open a redirected catalog whose media root is remote and has no Rune marker.
/// Its SQLite files still follow the regular `<config>/<storage_key>/.0.db` layout.
pub async fn connect_main_db_redirected(
    db_dir: &Path,
    storage_key: Uuid,
    node_id: &str,
) -> Result<MainDbConnection> {
    let storage_info = StorageInfo {
        state: LibraryState::Initialized(StorageMode::Redirected(storage_key)),
        rune_dir: PathBuf::new(),
        db_dir: db_dir.to_path_buf(),
    };
    connect_main_db_from_storage_info(None, storage_info, node_id, false, false).await
}

async fn connect_main_db_from_storage_info(
    catalog_fs: Option<&FsIo>,
    storage_info: StorageInfo,
    node_id: &str,
    fail_wal_probe: bool,
    local_catalog: bool,
) -> Result<MainDbConnection> {
    let db_file = storage_info.get_main_db_path();

    let db_path = if let Some(fsio) = catalog_fs {
        fsio.ensure_sqlite_path(&db_file).await?
    } else {
        fs::create_dir_all(&storage_info.db_dir).await?;
        if !fs::try_exists(&db_file).await? {
            fs::write(&db_file, b"").await?;
        }
        db_file
    };
    refuse_newer_history(&db_path).await?;

    // The path goes in as it is, not through a URL: a Windows path such as `\\?\UNC\...`
    // would otherwise be cut at its `?`.
    let wal_enabled = configure_journal_mode(
        &db_path,
        local_catalog
            || matches!(
                storage_info.state.storage_mode(),
                Some(StorageMode::Redirected(_))
            ),
        fail_wal_probe,
    )
    .await?;

    let journal_mode = if wal_enabled {
        SqliteJournalMode::Wal
    } else {
        SqliteJournalMode::Delete
    };
    let mut connection_options = open_sqlite_options(&db_path).journal_mode(journal_mode);
    // Bound both pool size and per-connection page cache so worst-case memory
    // stays <= 64 MiB on desktop (4 x 16 MiB) and <= 16 MiB on mobile (2 x 8 MiB).
    // DELETE-mode (portable / network-share) databases serialize writers against
    // readers inside SQLite, but readers still run concurrently with each other.
    // A pool of 2 lets one write transaction plus one busy reader starve every
    // other acquire, so desktop keeps 4 connections and a longer busy_timeout so
    // SMB/NAS file-lock round-trips do not fail with SQLITE_BUSY during
    // concurrent maintenance and scans.
    let (max_connections, cache_size_kib): (u32, &str) =
        if cfg!(any(target_os = "ios", target_os = "android")) {
            (2, "-8192")
        } else {
            (4, "-16384")
        };
    let busy_timeout = if wal_enabled {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(30)
    };
    connection_options = connection_options
        .pragma("cache_size", cache_size_kib)
        .pragma("temp_store", "MEMORY")
        .busy_timeout(busy_timeout);
    if wal_enabled {
        // WAL is crash-safe with synchronous=NORMAL; checkpoint every ~64MB
        // (16000 pages) instead of SQLite's 1000-page (~4MB) default.
        // Memory-map hot catalog reads and cap retained WAL size after
        // checkpoints (64 MiB desktop, 16 MiB mobile).
        let (mmap_size, journal_size_limit) = if cfg!(any(target_os = "ios", target_os = "android"))
        {
            ("16777216", "16777216")
        } else {
            ("67108864", "67108864")
        };
        connection_options = connection_options
            .synchronous(SqliteSynchronous::Normal)
            .pragma("wal_autocheckpoint", "16000")
            .pragma("mmap_size", mmap_size)
            .pragma("journal_size_limit", journal_size_limit);
    }

    let pool = SqlitePoolOptions::new()
        .max_connections(max_connections)
        .connect_with(connection_options)
        .await?;

    info!("Initializing main database: {}", db_path.display());

    let db = SqlxSqliteConnector::from_sqlx_sqlite_pool(pool);

    if let Err(err) = initialize_db(&db, node_id).await {
        let _ = db.close().await;
        return Err(err);
    }

    Ok(db)
}

pub async fn initialize_db(conn: &sea_orm::DatabaseConnection, node_id: &str) -> Result<()> {
    // Initialize node_id for migrations.
    // We ignore the result because it might have been initialized already, which is fine.
    let _ = migration::initialize_node_id(node_id.to_string());

    migration::up_with_actor(conn, Some(node_id), None)
        .await
        .map_err(|error| DatabaseMigrationFailed {
            detail: format!("{error:#}"),
        })?;
    if causal_store::list_namespace_ids_on(conn, 1)
        .await?
        .is_empty()
    {
        initialize_mix_queries_before_replication(conn).await?;
    }
    Ok(())
}

pub async fn connect_fake_main_db() -> Result<MainDbConnection> {
    info!("Initializing fake main database.");

    let db = Database::connect("sqlite::memory:").await?;

    Ok(db)
}

#[cfg(test)]
mod journal_mode_tests {
    use super::*;
    use sea_orm::sqlx;
    use sea_orm::sqlx::SqlitePool;
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    use std::fs;
    use tempfile::TempDir;

    async fn mode(db: &MainDbConnection) -> Result<String> {
        Ok(db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "PRAGMA journal_mode".to_string(),
            ))
            .await?
            .context("missing journal mode")?
            .try_get::<String>("", "journal_mode")?)
    }

    async fn pragma_i64(db: &MainDbConnection, name: &str) -> Result<i64> {
        Ok(db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                format!("PRAGMA {name}"),
            ))
            .await?
            .context("missing pragma row")?
            .try_get::<i64>("", name)?)
    }

    #[tokio::test]
    async fn remote_catalog_opens_existing_database_in_its_local_directory() -> Result<()> {
        let temp = TempDir::new()?;
        let key = Uuid::new_v4();
        let catalog = temp.path().join(key.to_string());
        let db = connect_main_db_redirected(&catalog, key, "node").await?;
        assert!(catalog.join(".0.db").is_file());
        assert_eq!(mode(&db).await?.to_ascii_lowercase(), "wal");
        db.execute_unprepared("CREATE TABLE reopen_probe (value INTEGER)")
            .await?;
        db.execute_unprepared("INSERT INTO reopen_probe VALUES (73)")
            .await?;
        db.close().await?;

        let db = connect_main_db_redirected(&catalog, key, "node").await?;
        let value: i64 = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT value FROM reopen_probe",
            ))
            .await?
            .context("missing saved row")?
            .try_get("", "value")?;
        assert_eq!(value, 73);
        db.close().await?;
        Ok(())
    }

    /// A library folder whose database records [versions], with a table the
    /// way an old version made it.
    async fn library_recording(root: &Path, versions: &[&str]) -> Result<Vec<u8>> {
        let rune_dir = root.join(".rune");
        tokio::fs::create_dir_all(&rune_dir).await?;
        let mut old = SqliteConnectOptions::new()
            .filename(rune_dir.join(".0.db"))
            .create_if_missing(true)
            .connect()
            .await?;
        sqlx::query("CREATE TABLE seaql_migrations (version TEXT PRIMARY KEY, applied_at INTEGER)")
            .execute(&mut old)
            .await?;
        for version in versions {
            sqlx::query("INSERT INTO seaql_migrations VALUES (?, 0)")
                .bind(*version)
                .execute(&mut old)
                .await?;
        }
        sqlx::query("CREATE TABLE media_analysis (id INTEGER PRIMARY KEY)")
            .execute(&mut old)
            .await?;
        old.close().await?;
        Ok(tokio::fs::read(rune_dir.join(".0.db")).await?)
    }

    #[tokio::test]
    async fn a_library_from_before_the_first_release_opens_in_place() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().join("Chaos");
        let rune_dir = root.join(".rune");
        tokio::fs::create_dir_all(&rune_dir).await?;
        let old = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(rune_dir.join(".0.db"))
                .create_if_missing(true),
        )
        .await?;
        migration::test_fixtures::write_pre_release_library(
            &SqlxSqliteConnector::from_sqlx_sqlite_pool(old.clone()),
            migration::test_fixtures::PreReleaseLibrary::August26,
        )
        .await?;
        old.close().await;

        let fsio = FsIo::new();
        let db =
            connect_main_db(&fsio, root.to_str().context("library path")?, None, "node").await?;
        let files: Vec<String> =
            sqlx::query_scalar("SELECT file_name FROM media_files ORDER BY id")
                .fetch_all(db.get_sqlite_connection_pool())
                .await?;
        assert_eq!(files, ["Intro.flac", "Outro.flac"]);
        db.close().await?;
        // Migrated where it is: nothing beside it.
        let mut entries = tokio::fs::read_dir(&rune_dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(name.starts_with(".0.db"), "{name}");
            assert!(!name.contains("replaced"), "{name}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_database_from_a_newer_version_is_left_alone() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().join("Later");
        let recorded = library_recording(
            &root,
            &[
                "m20230701_000001_create_media_files_table",
                "m29991231_000999_from_a_later_version",
            ],
        )
        .await?;
        let fsio = FsIo::new();
        let opened =
            connect_main_db(&fsio, root.to_str().context("library path")?, None, "node").await;
        let refused = opened.err().context("a newer library opened")?;
        let newer = refused
            .downcast_ref::<NewerLibraryDatabase>()
            .context("refused for another reason")?;
        assert_eq!(newer.migrations, ["m29991231_000999_from_a_later_version"]);
        assert_eq!(tokio::fs::read(root.join(".rune/.0.db")).await?, recorded);
        Ok(())
    }

    #[tokio::test]
    async fn redirected_database_uses_wal_after_verified_probe() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().join("library").to_string_lossy().into_owned();
        let fsio = FsIo::new();
        create_redirect(&fsio, &root).await?;
        let db = connect_main_db(
            &fsio,
            &root,
            Some(dir.path().to_str().context("temp path")?),
            "node",
        )
        .await?;
        assert_eq!(mode(&db).await?.to_ascii_lowercase(), "wal");
        db.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn portable_database_converts_existing_wal_to_delete() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().join("library");
        let rune_dir = root.join(".rune");
        fs::create_dir_all(&rune_dir)?;
        let file = rune_dir.join(".0.db");
        let mut existing = SqliteConnectOptions::new()
            .filename(&file)
            .create_if_missing(true)
            .connect()
            .await?;
        sqlx::query_scalar::<_, String>("PRAGMA journal_mode=WAL")
            .fetch_one(&mut existing)
            .await?;
        existing.close().await?;

        let fsio = FsIo::new();
        let db =
            connect_main_db(&fsio, root.to_str().context("library path")?, None, "node").await?;
        assert_eq!(mode(&db).await?.to_ascii_lowercase(), "delete");
        db.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn local_catalog_reopens_a_portable_database_in_wal() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().to_str().context("library path")?;
        let fsio = FsIo::new();
        let portable = connect_main_db(&fsio, root, None, "node").await?;
        assert_eq!(mode(&portable).await?.to_ascii_lowercase(), "delete");
        portable.close().await?;

        let local = connect_main_db_local_catalog(&fsio, root, None, "node").await?;
        assert_eq!(mode(&local).await?.to_ascii_lowercase(), "wal");
        assert_eq!(pragma_i64(&local, "synchronous").await?, 1);
        local.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn sqlite_connections_do_not_recreate_a_removed_catalog() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().to_str().context("library path")?;
        let db = connect_main_db(&FsIo::new(), root, None, "node").await?;
        let pool_options = db.get_sqlite_connection_pool().connect_options();
        db.close().await?;
        let file = dir.path().join(".rune/.0.db");
        fs::remove_file(&file)?;

        assert!(configure_journal_mode(&file, false, false).await.is_err());
        assert!(pool_options.connect().await.is_err());
        assert!(!file.try_exists()?);
        Ok(())
    }

    #[tokio::test]
    async fn wal_probe_failure_falls_back_to_delete_without_failing_open() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().join("library").to_string_lossy().into_owned();
        let fsio = FsIo::new();
        create_redirect(&fsio, &root).await?;
        let db = connect_main_db_with_probe(
            &fsio,
            &root,
            Some(dir.path().to_str().context("temp path")?),
            "node",
            true,
            false,
        )
        .await?;
        assert_eq!(mode(&db).await?.to_ascii_lowercase(), "delete");
        db.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn wal_main_db_connection_uses_normal_synchronous_and_tuned_pragmas() -> Result<()> {
        let temp = TempDir::new()?;
        let key = Uuid::new_v4();
        let catalog = temp.path().join(key.to_string());
        let db = connect_main_db_redirected(&catalog, key, "node").await?;
        assert_eq!(mode(&db).await?.to_ascii_lowercase(), "wal");
        // synchronous: NORMAL == 1, crash-safe in WAL mode
        assert_eq!(pragma_i64(&db, "synchronous").await?, 1);
        assert_eq!(pragma_i64(&db, "wal_autocheckpoint").await?, 16000);
        // temp_store: MEMORY == 2
        assert_eq!(pragma_i64(&db, "temp_store").await?, 2);
        // negative cache_size is kibibytes: -16384 on desktop, -8192 on mobile
        let expected_cache = if cfg!(any(target_os = "ios", target_os = "android")) {
            -8192
        } else {
            -16384
        };
        assert_eq!(pragma_i64(&db, "cache_size").await?, expected_cache);
        let expected_journal_size_limit = if cfg!(any(target_os = "ios", target_os = "android")) {
            16_777_216
        } else {
            67_108_864
        };
        assert_eq!(
            pragma_i64(&db, "journal_size_limit").await?,
            expected_journal_size_limit
        );
        let expected_connections = if cfg!(any(target_os = "ios", target_os = "android")) {
            2
        } else {
            4
        };
        assert_eq!(
            db.get_sqlite_connection_pool()
                .options()
                .get_max_connections(),
            expected_connections
        );
        db.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn delete_fallback_main_db_connection_keeps_extra_synchronous() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().join("library").to_string_lossy().into_owned();
        let fsio = FsIo::new();
        create_redirect(&fsio, &root).await?;
        let db = connect_main_db_with_probe(
            &fsio,
            &root,
            Some(dir.path().to_str().context("temp path")?),
            "node",
            true,
            false,
        )
        .await?;
        assert_eq!(mode(&db).await?.to_ascii_lowercase(), "delete");
        // synchronous: EXTRA == 3, required for crash safety without WAL
        assert_eq!(pragma_i64(&db, "synchronous").await?, 3);
        // Readers run concurrently in DELETE mode; the desktop pool must not
        // starve behind one writer plus one busy reader.
        let expected_connections = if cfg!(any(target_os = "ios", target_os = "android")) {
            2
        } else {
            4
        };
        assert_eq!(
            db.get_sqlite_connection_pool()
                .options()
                .get_max_connections(),
            expected_connections
        );
        db.close().await?;
        Ok(())
    }

    #[tokio::test]
    async fn wal_database_recovers_after_unclean_shutdown_without_shm() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().join("library").to_string_lossy().into_owned();
        let fsio = FsIo::new();
        create_redirect(&fsio, &root).await?;
        let storage_info = get_storage_info(
            &fsio,
            &root,
            Some(dir.path().to_str().context("temp path")?),
        )?;
        let db_path = storage_info.get_main_db_path();

        // Open normally in WAL mode and commit a write while keeping frames in -wal.
        let db = connect_main_db(
            &fsio,
            &root,
            Some(dir.path().to_str().context("temp path")?),
            "node",
        )
        .await?;
        assert_eq!(mode(&db).await?.to_ascii_lowercase(), "wal");
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA wal_autocheckpoint = 0".to_string(),
        ))
        .await?;
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "CREATE TABLE IF NOT EXISTS crash_probe (id INTEGER PRIMARY KEY, val TEXT)".to_string(),
        ))
        .await?;
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "INSERT INTO crash_probe (id, val) VALUES (1, 'survived')".to_string(),
        ))
        .await?;

        // Snapshot .0.db and .0.db-wal WITHOUT .0.db-shm while the live connection
        // still holds uncheckpointed WAL frames (exact state left by SIGKILL/force-quit).
        let mut wal_path = db_path.as_os_str().to_os_string();
        wal_path.push("-wal");
        let wal_path = PathBuf::from(wal_path);
        assert!(wal_path.exists(), "WAL file must exist before snapshot");
        let db_bytes = fs::read(&db_path)?;
        let wal_bytes = fs::read(&wal_path)?;
        db.close().await?;

        // Restore the uncheckpointed .0.db + .0.db-wal with no .0.db-shm.
        let mut shm_path = db_path.as_os_str().to_os_string();
        shm_path.push("-shm");
        let _ = fs::remove_file(PathBuf::from(shm_path));
        fs::write(&db_path, db_bytes)?;
        fs::write(&wal_path, wal_bytes)?;

        // Reopening must recover cleanly instead of failing on read-only migration check.
        let reopened = connect_main_db(
            &fsio,
            &root,
            Some(dir.path().to_str().context("temp path")?),
            "node",
        )
        .await?;
        let integrity: String = reopened
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "PRAGMA integrity_check".to_string(),
            ))
            .await?
            .context("integrity_check row")?
            .try_get("", "integrity_check")?;
        assert_eq!(integrity, "ok");
        let recovered: String = reopened
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT val FROM crash_probe WHERE id = 1".to_string(),
            ))
            .await?
            .context("crash_probe row")?
            .try_get("", "val")?;
        assert_eq!(recovered, "survived");
        reopened.close().await?;
        Ok(())
    }
}

/// The feature vectors of the analysed tracks with their file ids, sorted by
/// file id.
pub type RecommendationVectors = Arc<Vec<(u32, [f32; 61])>>;

const MAX_PERCENTILE_CACHE_ENTRIES: usize = 64;

#[derive(Debug, Default)]
struct RecommendationState {
    generation: u64,
    vectors: RecommendationVectors,
    percentiles: std::collections::HashMap<u64, [f32; 61]>,
}

/// The vectors of all analysed tracks, kept in memory for exact
/// nearest-neighbour search.
///
/// The data lives in the `media_analysis` table of the main database and is
/// read from there: when the library is opened (see
/// [`connect_recommendation_db`]), before and after a library scan, and again
/// after every analysis run (see `sync_recommendation`). Nothing is stored on
/// disk.
///
/// The vectors are replaced as a whole behind an `Arc`, so a query only holds
/// the lock for the moment it takes to clone the pointer and never while it
/// computes (or awaits).
#[derive(Debug, Default)]
pub struct RecommendationDbConnection {
    state: RwLock<RecommendationState>,
}

impl RecommendationDbConnection {
    /// An empty store, which finds no recommendations until vectors are
    /// loaded into it.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current vectors, sorted by file id, one per file.
    pub fn vectors(&self) -> RecommendationVectors {
        match self.state.read() {
            Ok(guard) => guard.vectors.clone(),
            Err(poisoned) => poisoned.into_inner().vectors.clone(),
        }
    }

    /// Replace all vectors. The input is sorted by file id; on duplicate ids
    /// the last one wins. Clears the cached percentile vectors.
    pub fn replace(&self, vectors: impl IntoIterator<Item = (u32, [f32; 61])>) {
        let raw: Vec<(u32, [f32; 61])> = vectors.into_iter().collect();
        let deduped = if raw.windows(2).all(|w| w[0].0 < w[1].0) {
            raw
        } else {
            let mut order: Vec<usize> = (0..raw.len()).collect();
            order.sort_unstable_by_key(|&i| (raw[i].0, i));
            let mut out = Vec::with_capacity(order.len());
            for pos in 0..order.len() {
                let idx = order[pos];
                let id = raw[idx].0;
                if pos + 1 < order.len() && raw[order[pos + 1]].0 == id {
                    continue;
                }
                out.push((id, raw[idx].1));
            }
            out
        };
        raw_drop_guard(deduped, &self.state);
    }

    /// Compute and cache the per-feature percentile vector over the in-memory
    /// recommendation vectors using `select_nth_unstable_by`.
    /// Invalidated automatically whenever `replace` is called.
    pub fn percentile_vector(&self, percentile: f64) -> [f32; 61] {
        let norm_p = if percentile == 0.0 { 0.0 } else { percentile };
        let key = norm_p.to_bits();
        let (observed_gen, vectors) = {
            let guard = match self.state.read() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if let Some(cached) = guard.percentiles.get(&key) {
                return *cached;
            }
            (guard.generation, guard.vectors.clone())
        };

        let n = vectors.len();
        if n == 0 || !norm_p.is_finite() {
            return [0.0; 61];
        }
        let index = (norm_p * (n as f64 - 1.0)).round() as usize;
        if index >= n {
            return [0.0; 61];
        }

        let mut col = Vec::with_capacity(n);
        let mut virtual_point = [0.0f32; 61];
        for (col_idx, slot) in virtual_point.iter_mut().enumerate() {
            col.clear();
            for (_, vec) in vectors.iter() {
                col.push(vec[col_idx]);
            }
            let (_, nth, _) = col.select_nth_unstable_by(index, |a, b| a.total_cmp(b));
            *slot = *nth;
        }

        let mut guard = match self.state.write() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if guard.generation == observed_gen {
            if guard.percentiles.len() >= MAX_PERCENTILE_CACHE_ENTRIES
                && !guard.percentiles.contains_key(&key)
            {
                guard.percentiles.clear();
            }
            guard.percentiles.insert(key, virtual_point);
        }
        virtual_point
    }

    #[cfg(test)]
    pub(crate) fn percentile_cache_len(&self) -> usize {
        match self.state.read() {
            Ok(g) => g.percentiles.len(),
            Err(p) => p.into_inner().percentiles.len(),
        }
    }
}

fn raw_drop_guard(deduped: Vec<(u32, [f32; 61])>, state: &RwLock<RecommendationState>) {
    let vectors = Arc::new(deduped);
    match state.write() {
        Ok(mut guard) => {
            guard.generation = guard.generation.wrapping_add(1);
            guard.vectors = vectors;
            guard.percentiles.clear();
        }
        Err(poisoned) => {
            let mut guard = poisoned.into_inner();
            guard.generation = guard.generation.wrapping_add(1);
            guard.vectors = vectors;
            guard.percentiles.clear();
        }
    }
}

/// Prepare the recommendation store of a library.
///
/// Older versions kept the vectors in a LMDB index (the directory `.analysis`
/// or the file `.analysis.db`). It was only a copy of `media_analysis`, so it
/// is deleted here. The store is then filled from `main_db`. Neither a failure
/// to delete the legacy data nor a failure to read the vectors prevents the
/// library from opening: both are logged, and the store stays empty in the
/// second case until the next `sync_recommendation`.
pub async fn connect_recommendation_db(
    fsio: &FsIo,
    lib_path: &str,
    db_path: Option<&str>,
    main_db: &MainDbConnection,
) -> Result<RecommendationDbConnection> {
    let storage_info = get_storage_info(fsio, lib_path, db_path)?;

    for legacy_path in storage_info.get_legacy_recommendation_db_paths() {
        if let Err(e) = remove_legacy_recommendation_db(fsio, &storage_info, &legacy_path).await {
            warn!(
                "Failed to delete the legacy recommendation database {}: {e:#}",
                legacy_path.display()
            );
        }
    }

    info!("Loading recommendation vectors");
    let recommend_db = RecommendationDbConnection::new();
    if let Err(e) = load_recommendation_vectors(main_db, &recommend_db).await {
        warn!("Failed to load the recommendation vectors, recommendations are empty: {e:#}");
    }

    Ok(recommend_db)
}

/// Open recommendation state for a redirected catalog with a remote media root.
/// Legacy files, if present, are removed from the same local storage directory.
pub async fn connect_recommendation_db_redirected(
    db_dir: &Path,
    main_db: &MainDbConnection,
) -> Result<RecommendationDbConnection> {
    for legacy_path in [db_dir.join(".analysis"), db_dir.join(".analysis.db")] {
        match fs::symlink_metadata(&legacy_path).await {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&legacy_path).await?,
            Ok(_) => fs::remove_file(&legacy_path).await?,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    info!("Loading recommendation vectors");
    let recommend_db = RecommendationDbConnection::new();
    if let Err(error) = load_recommendation_vectors(main_db, &recommend_db).await {
        warn!("Failed to load the recommendation vectors, recommendations are empty: {error:#}");
    }
    Ok(recommend_db)
}

/// Delete a legacy recommendation file or directory (with its content).
/// Does nothing if it does not exist.
async fn remove_legacy_recommendation_db(
    fsio: &FsIo,
    storage_info: &StorageInfo,
    legacy_path: &Path,
) -> Result<()> {
    if db_uses_local_fs(&storage_info.db_dir) {
        let metadata = match fs::symlink_metadata(legacy_path).await {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if metadata.is_dir() {
            fs::remove_dir_all(legacy_path).await?;
        } else {
            fs::remove_file(legacy_path).await?;
        }
    } else {
        if !fsio.exists(legacy_path)? {
            return Ok(());
        }
        if fsio.is_dir(legacy_path).await? {
            fsio.remove_dir_all(legacy_path).await?;
        } else {
            fsio.remove_file(legacy_path).await?;
        }
    }
    info!(
        "Deleted legacy recommendation database {}",
        legacy_path.display()
    );
    Ok(())
}

pub fn connect_fake_recommendation_db() -> Result<RecommendationDbConnection> {
    info!("Initializing fake recommendation database");

    Ok(RecommendationDbConnection::new())
}

#[cfg(test)]
mod library_state_tests {
    use super::*;
    use tempfile::TempDir;

    async fn rune_dir_with(name: &str, bytes: &[u8]) -> Result<(TempDir, PathBuf)> {
        let dir = TempDir::new()?;
        let root = dir.path().join("Library");
        let rune = root.join(RUNE_INDEX_DIRECTORY);
        tokio::fs::create_dir_all(&rune).await?;
        tokio::fs::write(rune.join(name), bytes).await?;
        Ok((dir, root))
    }

    fn state(root: &Path) -> Result<LibraryState> {
        check_library_state(&FsIo::new(), root.to_str().context("library path")?)
    }

    #[tokio::test]
    async fn a_redirect_marks_the_library_initialized_without_a_main_database() -> Result<()> {
        let key = Uuid::new_v4();
        let (_dir, root) = rune_dir_with(".redirect", key.to_string().as_bytes()).await?;
        assert_eq!(
            state(&root)?,
            LibraryState::Initialized(StorageMode::Redirected(key))
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_main_database_marks_the_library_portable() -> Result<()> {
        let (_dir, root) = rune_dir_with(MAIN_DATABASE_FILE, b"").await?;
        assert_eq!(
            state(&root)?,
            LibraryState::Initialized(StorageMode::Portable)
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_redirect_wins_over_a_main_database_beside_it() -> Result<()> {
        let key = Uuid::new_v4();
        let (_dir, root) = rune_dir_with(".redirect", key.to_string().as_bytes()).await?;
        tokio::fs::write(
            root.join(RUNE_INDEX_DIRECTORY).join(MAIN_DATABASE_FILE),
            b"",
        )
        .await?;
        assert_eq!(
            state(&root)?,
            LibraryState::Initialized(StorageMode::Redirected(key))
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_index_directory_alone_leaves_the_library_uninitialized() -> Result<()> {
        let dir = TempDir::new()?;
        let root = dir.path().join("Library");
        tokio::fs::create_dir_all(root.join(RUNE_INDEX_DIRECTORY)).await?;
        assert_eq!(state(&root)?, LibraryState::Uninitialized);
        Ok(())
    }
}
