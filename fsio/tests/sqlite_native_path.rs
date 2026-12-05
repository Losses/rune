#![cfg(target_os = "linux")]

//! AndroidFsIo must hand SQLite a native path, not `/proc/self/fd/N`.
//! SQLite resolves the procfs magic link itself with lstat/readlink. When that
//! resolution does not yield a usable native file it falls back to creating the
//! database inside procfs, which is not writable, producing
//! `unable to open database file: /proc/self/fd/N`. Resolving the native path
//! from the granted descriptor and opening that instead avoids the failure.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;

#[test]
fn sqlite_cannot_create_a_database_at_an_unresolved_procfs_path() {
    let dir = tempfile::tempdir().unwrap();
    let native = dir.path().join("cache.db");
    fs::write(&native, b"").unwrap();

    // A procfs fd path that does not resolve to a native file. procfs is never
    // writable, so SQLite cannot create the database or its journal there.
    let procfs = PathBuf::from("/proc/self/fd/1000000");
    assert!(fs::symlink_metadata(&procfs).is_err());
    let error = rusqlite::Connection::open(&procfs).unwrap_err();
    assert!(
        error.to_string().contains("unable to open database file"),
        "unexpected error: {error}"
    );

    // The native path opens and takes a rollback journal beside the file.
    let db = rusqlite::Connection::open(&native).unwrap();
    db.execute("CREATE TABLE fs_cache (path TEXT PRIMARY KEY)", [])
        .unwrap();
    db.execute("BEGIN", []).unwrap();
    db.execute("INSERT INTO fs_cache VALUES ('entry')", [])
        .unwrap();
    assert!(dir.path().join("cache.db-journal").exists());
    db.execute("COMMIT", []).unwrap();
}

#[test]
fn native_path_resolved_from_granted_descriptor_matches_and_opens() {
    let dir = tempfile::tempdir().unwrap();
    let native = dir.path().join("cache.db");
    fs::write(&native, b"").unwrap();

    let granted = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&native)
        .unwrap();
    let procfs = PathBuf::from(format!("/proc/self/fd/{}", granted.as_raw_fd()));
    // A live descriptor lets readlink resolve the magic link to the native file,
    // which is why the procfs route can appear to work intermittently.
    let resolved = fs::read_link(&procfs).unwrap();
    assert_eq!(resolved, native);

    let reopened = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&resolved)
        .unwrap();
    let granted_meta = granted.metadata().unwrap();
    let reopened_meta = reopened.metadata().unwrap();
    assert!(reopened_meta.is_file());
    assert_eq!(
        (granted_meta.dev(), granted_meta.ino()),
        (reopened_meta.dev(), reopened_meta.ino())
    );

    let db = rusqlite::Connection::open(&resolved).unwrap();
    db.execute("CREATE TABLE fs_cache (path TEXT PRIMARY KEY)", [])
        .unwrap();
    db.execute("INSERT INTO fs_cache VALUES ('entry')", [])
        .unwrap();
}
