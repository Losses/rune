use std::path::PathBuf;

use thiserror::Error;

/// Expected failures caused by a request or a missing catalog object.
#[derive(Debug, Error)]
pub enum ExpectedError {
    #[error("{what} not found")]
    NotFound { what: &'static str },
    #[error("{detail}")]
    InvalidInput { detail: String },
}

/// A library database written by a newer version of Rune: it records
/// migrations newer than any this version has, so this version leaves it as
/// it is and does not open it.
#[derive(Debug, Error)]
#[error("the library database was written by a newer version of Rune ({})", .migrations.join(", "))]
pub struct NewerLibraryDatabase {
    pub migrations: Vec<String>,
}

/// A redirected catalog database exists on disk, but the local registry has no
/// recorded authority for it (for example, an orphaned `.redirect` marker).
#[derive(Debug, Error)]
#[error("Redirected catalog at {} has no recorded authority", .path.display())]
pub struct OrphanedRedirectCatalog {
    pub path: PathBuf,
}

/// Applying SQLite schema migrations to a library database failed.
#[derive(Debug, Error)]
#[error("Database migration failed: {detail}")]
pub struct DatabaseMigrationFailed {
    pub detail: String,
}
