//! Whether this device may look songs' lyrics up at an online lyrics database when a track has
//! no lyrics of its own. The user decides it once for this device, and it is off until they turn
//! it on, as a lookup tells the database which songs are played.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::service::folder::{SERVICE_LIBRARIES, service_library_folder};
use crate::service::store::{create_private_dir, create_private_file};

/// The folder, in the configuration folder, that holds the global online lyrics consent and cache.
const ONLINE_LYRICS_FOLDER: &str = "online-lyrics";

/// The legacy per-library subfolder that held online lyrics consent and cache in earlier alphas.
const LEGACY_LYRICS_FOLDER: &str = "lyrics";

/// The file that says whether the lookups are allowed, in the folder of the kept lyrics.
const CONSENT_FILE: &str = "consent.json";

#[derive(Serialize, Deserialize)]
struct Consent {
    enabled: bool,
}

/// Where this device keeps the lyrics it looked up online and whether lookups are allowed.
pub(crate) fn kept_lyrics_folder(config_dir: &Path) -> PathBuf {
    config_dir.join(ONLINE_LYRICS_FOLDER)
}

fn consent_path(config_dir: &Path) -> PathBuf {
    kept_lyrics_folder(config_dir).join(CONSENT_FILE)
}

/// Whether a persisted consent file currently exists on disk.
pub(crate) fn consent_exists(config_dir: &Path) -> bool {
    consent_path(config_dir).exists()
}

/// Removes legacy per-library `<config_dir>/service-libraries/<id>/lyrics/` folders left behind
/// by earlier alphas without reading or migrating their consent, so stale listening history does
/// not stay on disk.
pub(crate) fn remove_legacy_folders(config_dir: &Path) {
    let entries = match std::fs::read_dir(config_dir.join(SERVICE_LIBRARIES)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            log::warn!("Could not inspect service libraries for legacy lyrics caches: {error}");
            return;
        }
    };
    for entry in entries.flatten() {
        let Ok(library_id) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        let legacy = service_library_folder(config_dir, library_id).join(LEGACY_LYRICS_FOLDER);
        match std::fs::remove_dir_all(&legacy) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                log::warn!("Could not remove legacy per-library lyrics cache: {error}");
            }
        }
    }
}

/// Whether this device may look lyrics up online. Starts off until explicitly allowed, and an
/// unreadable answer allows none. It reads a file, so it blocks.
pub(crate) fn allowed(config_dir: &Path) -> bool {
    let bytes = match std::fs::read(consent_path(config_dir)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return false,
        Err(error) => {
            log::warn!("Could not read whether lyrics may be looked up online: {error}");
            return false;
        }
    };
    match serde_json::from_slice::<Consent>(&bytes) {
        Ok(consent) => consent.enabled,
        Err(error) => {
            log::warn!("Ignored whether lyrics may be looked up online: {error}");
            false
        }
    }
}

/// Keeps whether this device may look lyrics up online, replacing the file whole. It writes a
/// file, so it blocks.
pub(crate) fn set_allowed(config_dir: &Path, enabled: bool) -> std::io::Result<()> {
    let path = consent_path(config_dir);
    let folder = kept_lyrics_folder(config_dir);
    std::fs::create_dir_all(config_dir)?;
    create_private_dir(&folder)?;
    let bytes = serde_json::to_vec(&Consent { enabled })?;
    let temporary = folder.join(format!(".consent.{}.tmp", Uuid::new_v4().simple()));
    let written = (|| {
        let mut file = create_private_file(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, &path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::{allowed, consent_path, kept_lyrics_folder, remove_legacy_folders, set_allowed};
    use crate::service::folder::service_library_folder;
    use uuid::Uuid;

    #[test]
    fn lookups_are_off_until_allowed_and_an_unreadable_answer_allows_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!allowed(dir.path()));
        set_allowed(dir.path(), true).unwrap();
        assert!(allowed(dir.path()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let folder_mode = std::fs::metadata(kept_lyrics_folder(dir.path()))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = std::fs::metadata(consent_path(dir.path()))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(folder_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
        set_allowed(dir.path(), false).unwrap();
        assert!(!allowed(dir.path()));
        set_allowed(dir.path(), true).unwrap();
        std::fs::write(consent_path(dir.path()), b"not json").unwrap();
        assert!(!allowed(dir.path()));
    }

    #[test]
    fn old_per_library_consent_is_removed_and_never_enables_global_online_lyrics() {
        let dir = tempfile::tempdir().unwrap();
        let service_dir = service_library_folder(dir.path(), Uuid::new_v4());
        let legacy_dir = service_dir.join("lyrics");
        let kept_sibling = service_dir.join("device-records");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::create_dir_all(&kept_sibling).unwrap();
        std::fs::write(legacy_dir.join("consent.json"), b"{\"enabled\":true}").unwrap();
        std::fs::write(legacy_dir.join("lyrics.json"), b"{}").unwrap();
        // Stray non-UUID files (like macOS .DS_Store) are ignored without error.
        std::fs::write(dir.path().join("service-libraries/.DS_Store"), b"junk").unwrap();
        assert!(!allowed(dir.path()));
        remove_legacy_folders(dir.path());
        assert!(!legacy_dir.exists());
        assert!(kept_sibling.exists());
        assert!(!allowed(dir.path()));
    }
}
