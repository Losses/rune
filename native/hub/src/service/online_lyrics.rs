//! Whether this device may look songs' lyrics up at an online lyrics database when a track has
//! no lyrics of its own. The user decides it once for this device, and it is off until they turn
//! it on, as a lookup tells the database which songs are played.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::service::folder::{SERVICE_LIBRARIES, service_library_folder};
use crate::service::store::write_private_atomically;

/// The folder, in the configuration folder, that holds the global online lyrics consent, and in
/// the cache folder, that holds the sharded lyrics cache.
pub(crate) const ONLINE_LYRICS_FOLDER: &str = "online-lyrics";

/// The legacy per-library subfolder that held online lyrics consent and cache in earlier alphas.
const LEGACY_LYRICS_FOLDER: &str = "lyrics";

/// The file that says whether the lookups are allowed, in the config `online-lyrics` folder.
const CONSENT_FILE: &str = "consent.json";

/// Legacy monolithic cache filename stored alongside `consent.json` in earlier builds.
pub(crate) const LEGACY_LYRICS_FILE: &str = "lyrics.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Consent {
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_epoch: Option<String>,
}

/// The persisted cache epoch state inside `<config_dir>/online-lyrics/consent.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConsentCacheEpoch {
    /// `consent.json` does not exist (never enabled or factory reset completed).
    Absent,
    /// `consent.json` exists from an older build (missing or blank `cache_epoch`).
    LegacyNoEpoch,
    /// `consent.json` carries a valid non-empty `cache_epoch`.
    Present(String),
    /// `consent.json` is corrupt or temporarily unreadable (must not trigger cache deletion).
    Unreadable,
}

fn normalized_epoch(epoch: Option<String>) -> Option<String> {
    epoch.filter(|value| !value.trim().is_empty())
}

fn log_invalid_consent_json(action: &str, error: &serde_json::Error) {
    log::warn!(
        "{action}: invalid JSON ({:?}) at line {} column {}",
        error.classify(),
        error.line(),
        error.column()
    );
}

/// Ensures `<config_dir>/online-lyrics`, if present, is a real directory and never a symlink or
/// non-directory file.
pub(crate) fn ensure_real_config_folder(config_dir: &Path) -> std::io::Result<()> {
    let folder = kept_lyrics_folder(config_dir);
    match std::fs::symlink_metadata(&folder) {
        Ok(meta) if meta.file_type().is_symlink() => Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!(
                "refusing to traverse symlinked online lyrics config folder {}",
                folder.display()
            ),
        )),
        Ok(meta) if !meta.file_type().is_dir() => Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!(
                "expected online lyrics config folder to be a directory {}",
                folder.display()
            ),
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn write_consent(config_dir: &Path, enabled: bool, cache_epoch: String) -> std::io::Result<()> {
    ensure_real_config_folder(config_dir)?;
    let path = consent_path(config_dir);
    let bytes = serde_json::to_vec(&Consent {
        enabled,
        cache_epoch: Some(cache_epoch),
    })?;
    write_private_atomically(&path, &bytes)
}

/// Reads the persisted `cache_epoch` from `consent.json` without modifying disk.
pub(crate) fn read_cache_epoch(config_dir: &Path) -> ConsentCacheEpoch {
    if let Err(error) = ensure_real_config_folder(config_dir) {
        log::warn!("Refusing to read online lyrics cache epoch: {error}");
        return ConsentCacheEpoch::Unreadable;
    }
    let bytes = match std::fs::read(consent_path(config_dir)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return ConsentCacheEpoch::Absent,
        Err(error) => {
            log::warn!("Could not read online lyrics cache epoch: {error}");
            return ConsentCacheEpoch::Unreadable;
        }
    };
    match serde_json::from_slice::<Consent>(&bytes) {
        Ok(consent) => match normalized_epoch(consent.cache_epoch) {
            Some(epoch) => ConsentCacheEpoch::Present(epoch),
            None => ConsentCacheEpoch::LegacyNoEpoch,
        },
        Err(error) => {
            log_invalid_consent_json("Ignored online lyrics cache epoch", &error);
            ConsentCacheEpoch::Unreadable
        }
    }
}

/// Upgrades a valid legacy `consent.json` lacking `cache_epoch` in place while preserving its
/// `enabled` flag. Returns `Ok(None)` if `consent.json` does not exist.
pub(crate) fn ensure_cache_epoch(config_dir: &Path) -> std::io::Result<Option<String>> {
    ensure_real_config_folder(config_dir)?;
    let bytes = match std::fs::read(consent_path(config_dir)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let consent = serde_json::from_slice::<Consent>(&bytes).map_err(|error| {
        log_invalid_consent_json("Could not upgrade online lyrics consent epoch", &error);
        std::io::Error::new(ErrorKind::InvalidData, "invalid consent JSON")
    })?;
    if let Some(existing) = normalized_epoch(consent.cache_epoch) {
        return Ok(Some(existing));
    }
    let epoch = Uuid::new_v4().to_string();
    write_consent(config_dir, consent.enabled, epoch.clone())?;
    Ok(Some(epoch))
}

/// Persisted consent state returned when `rotate_cache_epoch` updates `consent.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RotatedConsent {
    pub(crate) enabled: bool,
    pub(crate) cache_epoch: String,
}

/// Rotates `cache_epoch` in `consent.json` while preserving `enabled`, used by `clear_cache()`.
/// Returns `Ok(None)` if `consent.json` does not exist so clearing cache never creates consent.
/// Returns `Err` on unreadable I/O errors; on corrupt JSON writes `enabled: false` with a fresh
/// epoch and emits a sanitized warning, returning the persisted `enabled` flag so callers can
/// synchronize live state.
pub(crate) fn rotate_cache_epoch(config_dir: &Path) -> std::io::Result<Option<RotatedConsent>> {
    ensure_real_config_folder(config_dir)?;
    let bytes = match std::fs::read(consent_path(config_dir)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let enabled = match serde_json::from_slice::<Consent>(&bytes) {
        Ok(consent) => consent.enabled,
        Err(error) => {
            log_invalid_consent_json(
                "Reset corrupt online lyrics consent during cache clear",
                &error,
            );
            false
        }
    };
    let new_epoch = Uuid::new_v4().to_string();
    write_consent(config_dir, enabled, new_epoch.clone())?;
    Ok(Some(RotatedConsent {
        enabled,
        cache_epoch: new_epoch,
    }))
}

/// Persists `enabled: false` with a fresh `cache_epoch` before factory reset deletes directories,
/// so any unreachable platform cache is invalidated even if folder deletion fails.
pub(crate) fn disable_and_rotate_cache_epoch(config_dir: &Path) -> std::io::Result<()> {
    write_consent(config_dir, false, Uuid::new_v4().to_string())
}

/// Where this device keeps its online lyrics consent (and any unmigrated legacy `lyrics.json`).
pub(crate) fn kept_lyrics_folder(config_dir: &Path) -> PathBuf {
    config_dir.join(ONLINE_LYRICS_FOLDER)
}

/// Where this device keeps the sharded online lyrics cache under the OS cache directory.
pub(crate) fn cache_root(cache_dir: &Path) -> PathBuf {
    cache_dir.join(ONLINE_LYRICS_FOLDER)
}

/// Removes legacy `<config_dir>/online-lyrics/lyrics.json` and any `.lyrics.json.*.tmp` temp
/// files without touching `consent.json`. Returns the first non-`NotFound` error encountered.
pub(crate) fn remove_legacy_cache_files(config_dir: &Path) -> std::io::Result<()> {
    ensure_real_config_folder(config_dir)?;
    let folder = kept_lyrics_folder(config_dir);
    let mut first_error: Option<std::io::Error> = None;
    if let Err(error) = std::fs::remove_file(folder.join(LEGACY_LYRICS_FILE))
        && error.kind() != ErrorKind::NotFound
    {
        first_error = Some(error);
    }
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(first_error.unwrap_or(error));
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
                continue;
            }
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".lyrics.json.")
            && name.ends_with(".tmp")
            && let Err(error) = std::fs::remove_file(entry.path())
            && error.kind() != ErrorKind::NotFound
            && first_error.is_none()
        {
            first_error = Some(error);
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    Ok(())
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
    if let Err(error) = ensure_real_config_folder(config_dir) {
        log::warn!("Refusing to read whether lyrics may be looked up online: {error}");
        return false;
    }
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
            log_invalid_consent_json("Ignored whether lyrics may be looked up online", &error);
            false
        }
    }
}

/// Keeps whether this device may look lyrics up online, replacing the file whole while preserving
/// any existing non-empty `cache_epoch` (or generating a new UUIDv4 if absent). It writes a file,
/// so it blocks.
pub(crate) fn set_allowed(config_dir: &Path, enabled: bool) -> std::io::Result<()> {
    ensure_real_config_folder(config_dir)?;
    let existing_epoch = match std::fs::read(consent_path(config_dir)) {
        Ok(bytes) => match serde_json::from_slice::<Consent>(&bytes) {
            Ok(consent) => normalized_epoch(consent.cache_epoch),
            Err(error) => {
                log_invalid_consent_json("Replaced corrupt online lyrics consent", &error);
                None
            }
        },
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let epoch = existing_epoch.unwrap_or_else(|| Uuid::new_v4().to_string());
    write_consent(config_dir, enabled, epoch)
}

#[cfg(test)]
mod tests {
    use super::{
        ConsentCacheEpoch, allowed, consent_path, disable_and_rotate_cache_epoch,
        ensure_cache_epoch, kept_lyrics_folder, read_cache_epoch, remove_legacy_folders,
        rotate_cache_epoch, set_allowed,
    };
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

    #[test]
    fn set_allowed_preserves_cache_epoch_and_rotate_changes_it_without_changing_enabled() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_cache_epoch(dir.path()), ConsentCacheEpoch::Absent);
        assert_eq!(rotate_cache_epoch(dir.path()).unwrap(), None);
        assert!(!consent_path(dir.path()).exists());

        set_allowed(dir.path(), true).unwrap();
        let ConsentCacheEpoch::Present(ep1) = read_cache_epoch(dir.path()) else {
            panic!("expected Present cache_epoch after set_allowed(true)");
        };
        assert!(Uuid::parse_str(&ep1).is_ok());

        // Toggling off and back on preserves the same cache_epoch.
        set_allowed(dir.path(), false).unwrap();
        assert_eq!(
            read_cache_epoch(dir.path()),
            ConsentCacheEpoch::Present(ep1.clone())
        );
        set_allowed(dir.path(), true).unwrap();
        assert_eq!(
            read_cache_epoch(dir.path()),
            ConsentCacheEpoch::Present(ep1.clone())
        );

        // rotate_cache_epoch keeps enabled=true and issues a distinct UUID.
        let rotated2 = rotate_cache_epoch(dir.path()).unwrap().unwrap();
        assert!(rotated2.enabled);
        let ep2 = rotated2.cache_epoch;
        assert_ne!(ep2, ep1);
        assert!(allowed(dir.path()));
        assert_eq!(
            read_cache_epoch(dir.path()),
            ConsentCacheEpoch::Present(ep2.clone())
        );

        // rotate_cache_epoch also preserves enabled=false.
        set_allowed(dir.path(), false).unwrap();
        let rotated3 = rotate_cache_epoch(dir.path()).unwrap().unwrap();
        assert!(!rotated3.enabled);
        let ep3 = rotated3.cache_epoch;
        assert_ne!(ep3, ep2);
        assert!(!allowed(dir.path()));
        assert_eq!(
            read_cache_epoch(dir.path()),
            ConsentCacheEpoch::Present(ep3.clone())
        );

        // disable_and_rotate_cache_epoch sets enabled=false and rotates epoch.
        set_allowed(dir.path(), true).unwrap();
        disable_and_rotate_cache_epoch(dir.path()).unwrap();
        assert!(!allowed(dir.path()));
        let ConsentCacheEpoch::Present(ep4) = read_cache_epoch(dir.path()) else {
            panic!("expected Present cache_epoch after disable_and_rotate_cache_epoch");
        };
        assert_ne!(ep4, ep3);
    }

    #[test]
    fn legacy_consent_without_epoch_upgrades_in_place_and_corrupt_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(kept_lyrics_folder(dir.path())).unwrap();
        std::fs::write(consent_path(dir.path()), br#"{"enabled":true}"#).unwrap();

        assert_eq!(
            read_cache_epoch(dir.path()),
            ConsentCacheEpoch::LegacyNoEpoch
        );
        let upgraded = ensure_cache_epoch(dir.path()).unwrap().unwrap();
        assert!(allowed(dir.path()));
        assert_eq!(
            read_cache_epoch(dir.path()),
            ConsentCacheEpoch::Present(upgraded.clone())
        );
        // Calling ensure_cache_epoch again is a no-op returning the same epoch.
        assert_eq!(ensure_cache_epoch(dir.path()).unwrap(), Some(upgraded));

        // Blank cache_epoch is treated as LegacyNoEpoch and upgraded.
        std::fs::write(
            consent_path(dir.path()),
            br#"{"enabled":false,"cache_epoch":"   "}"#,
        )
        .unwrap();
        assert_eq!(
            read_cache_epoch(dir.path()),
            ConsentCacheEpoch::LegacyNoEpoch
        );
        let upgraded_blank = ensure_cache_epoch(dir.path()).unwrap().unwrap();
        assert!(!allowed(dir.path()));
        assert_eq!(
            read_cache_epoch(dir.path()),
            ConsentCacheEpoch::Present(upgraded_blank)
        );

        // Corrupt JSON reports Unreadable; rotate_cache_epoch resets it to enabled=false with a
        // fresh epoch.
        std::fs::write(consent_path(dir.path()), b"{broken").unwrap();
        assert_eq!(read_cache_epoch(dir.path()), ConsentCacheEpoch::Unreadable);
        let rotated = rotate_cache_epoch(dir.path()).unwrap().unwrap();
        assert!(!rotated.enabled);
        let reset_ep = rotated.cache_epoch;
        assert!(!allowed(dir.path()));
        assert_eq!(
            read_cache_epoch(dir.path()),
            ConsentCacheEpoch::Present(reset_ep)
        );
    }
}
