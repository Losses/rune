//! What the user chose of how an Apple Music library syncs, kept beside Rune's playlists in the
//! library's records folder (see `RunePlaylists::write_sync_settings`), so the choice goes with
//! the records, as the base of the sync does.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::apple_music_binding::AppleMusicBinding;
use crate::service::device_records::device_records_folder;
use crate::service::rune_playlists::SYNC_SETTINGS_FILE;

/// The choices, as the file keeps them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SyncSettings {
    /// Whether the catalog songs Rune's mixes play are appended to the playlist that holds them
    /// on Apple Music (see `apple_music_sync::HOLDING_PLAYLIST_NAME`). Off until the user turns
    /// it on.
    #[serde(default)]
    sync_mixes: bool,
}

/// What the library `library_id` keeps in `config_dir`; the defaults when there is nothing, or
/// it cannot be read, which is logged.
async fn read(config_dir: &Path, library_id: Uuid) -> SyncSettings {
    let path = device_records_folder(config_dir, library_id).join(SYNC_SETTINGS_FILE);
    match tokio::fs::read(&path).await {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            log::warn!("Ignored the Apple Music sync settings, which could not be read: {error}");
            SyncSettings::default()
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => SyncSettings::default(),
        Err(error) => {
            log::warn!("Could not read the Apple Music sync settings: {error}");
            SyncSettings::default()
        }
    }
}

/// Whether a sync of the library `library_id`, kept in `config_dir`, appends the catalog songs of
/// Rune's mixes to Apple Music.
pub(crate) async fn sync_mixes_of(config_dir: &Path, library_id: Uuid) -> bool {
    read(config_dir, library_id).await.sync_mixes
}

/// Whether a sync of the library of `binding` appends the catalog songs of Rune's mixes to Apple
/// Music.
pub(crate) async fn sync_mixes(binding: &AppleMusicBinding) -> bool {
    sync_mixes_of(&binding.config_dir, binding.library_id).await
}

/// Keeps whether a sync appends the catalog songs of Rune's mixes to Apple Music. Fails while the
/// records wait to be told whose they are, or once the library is removed.
pub(crate) async fn set_sync_mixes(binding: &AppleMusicBinding, enabled: bool) -> Result<()> {
    let mut settings = read(&binding.config_dir, binding.library_id).await;
    settings.sync_mixes = enabled;
    binding
        .rune_playlists
        .write_sync_settings(serde_json::to_vec_pretty(&settings)?)
        .await
        .context("saving the Apple Music sync settings")
}
