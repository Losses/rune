//! Rune's own playlists in a streaming service's library, kept on this device in the library's
//! records folder (see `device_records`). They hold tracks of the service by its own keys. The
//! service's own playlists come in once, as Rune's (see `RunePlaylists::import`); after that,
//! nothing is written to the service but by a sync the user asks for (see `apple_music_sync`),
//! whose base is kept beside them (see `SYNC_STATE_FILE`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use database::error::ExpectedError;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::service::device_records::{DeviceStore, StoredRecord, WriteFence};

/// The file of a library's records folder that holds its playlists.
pub(crate) const PLAYLISTS_FILE: &str = "playlists.json";

/// The extension of the marker beside the playlists that says the service's playlists were
/// imported once, after which they never are again: `playlists.imported`.
const IMPORTED_EXTENSION: &str = "imported";

/// The extension of the note beside the playlists of the service's playlists an import brought
/// in, by their ids: `playlists.imports`. One the user removed before the import was finished is
/// not brought in again by the rest of it.
const IMPORTS_EXTENSION: &str = "imports";

/// The file beside the playlists that keeps some ids of the service account the library belongs
/// to, which tell whose the records are once the library's record is removed.
const ACCOUNT_FILE: &str = "account.json";

/// The file beside the playlists that keeps what a sync of the library with its service saw
/// last, both sides agreeing, which the next sync compares each side with (see
/// `apple_music_sync`). It lives in the records folder, so it follows the records wherever
/// they go and is deleted with them.
pub(crate) const SYNC_STATE_FILE: &str = "sync_state.json";

/// The file beside the playlists that keeps what the user chose of how the library syncs with
/// its service (see `apple_music_sync::settings`).
pub(crate) const SYNC_SETTINGS_FILE: &str = "sync_settings.json";

/// One track of a playlist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredEntry {
    /// Names this entry for as long as it is in the playlist, however the others move.
    pub(crate) occurrence: String,
    /// The service's key of the track.
    pub(crate) track: String,
    /// What was known of the track when it was added.
    #[serde(flatten)]
    pub(crate) about: TrackAbout,
}

/// What was known of a track when it was added to a playlist, so that it can still be played or
/// named once the service no longer has it under its key. Each part may be missing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TrackAbout {
    /// The catalog id of a song of the library, which plays it once its library copy is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) catalog_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) album: Option<String>,
}

/// One playlist, with its tracks in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredPlaylist {
    /// Names the playlist for good. The ids the UI knows it by are the binding's.
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) group: String,
    pub(crate) entries: Vec<StoredEntry>,
    /// The id of the service's own playlist it was imported from, so an import that was cut
    /// short never imports that playlist twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) imported_from: Option<String>,
    /// The merge of a sync that wrote it last, which the playlist keeps however the user changes
    /// it since: the sync tells by it that the write was made (see
    /// `apple_music_sync::state::Merging`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) merged_by: Option<String>,
}

impl StoredRecord for StoredPlaylist {
    const FIELD: &'static str = "playlists";
    const FORMAT: u32 = 1;
    const WHAT: &'static str = "Rune playlists";
    /// The service's playlists whose Rune playlist, imported from them, was removed (see
    /// `RunePlaylists::removed_imports`).
    const REMOVED_FIELD: Option<&'static str> = Some("removed_imports");

    fn id(&self) -> &str {
        &self.id
    }
}

/// The playlists of one service library, in a store of their own.
pub(crate) struct RunePlaylists {
    store: DeviceStore<StoredPlaylist>,
    /// See `IMPORTED_EXTENSION`.
    imported_marker: PathBuf,
    /// See `IMPORTS_EXTENSION`.
    imports: PathBuf,
    /// See `ACCOUNT_FILE`.
    account: PathBuf,
    /// See `SYNC_STATE_FILE`.
    sync_state: PathBuf,
    /// See `SYNC_SETTINGS_FILE`.
    sync_settings: PathBuf,
    /// Tells, in a test, whether a write of the sync state fails, by what it writes.
    #[cfg(test)]
    sync_state_fault: std::sync::Mutex<Option<SyncStateFault>>,
    /// Tells, in a test, whether a read of the sync state fails.
    #[cfg(test)]
    sync_state_read_fault: std::sync::Mutex<Option<Box<dyn FnMut() -> bool + Send>>>,
    /// Runs, in a test, before a sync replaces a playlist, brings one in or links one.
    #[cfg(test)]
    before_sync_write: std::sync::Mutex<Option<Box<dyn FnMut() + Send>>>,
}

/// Tells whether a write of the sync state fails, by what it writes (see
/// `RunePlaylists::fail_sync_state_writes`).
#[cfg(test)]
pub(crate) type SyncStateFault = Box<dyn FnMut(&[u8]) -> bool + Send>;

fn playlist_not_found() -> anyhow::Error {
    ExpectedError::NotFound { what: "playlist" }.into()
}

fn occurrence_not_found() -> anyhow::Error {
    ExpectedError::NotFound {
        what: "playlist occurrence",
    }
    .into()
}

impl RunePlaylists {
    /// The playlists kept in the file at `path`.
    pub(crate) fn new(path: PathBuf) -> Self {
        Self::with_store(path, DeviceStore::new)
    }

    /// Playlists whose file is not read until `release` (see `DeviceStore::held`).
    pub(crate) fn held(path: PathBuf) -> Self {
        Self::with_store(path, DeviceStore::held)
    }

    fn with_store(path: PathBuf, store: fn(PathBuf) -> DeviceStore<StoredPlaylist>) -> Self {
        Self {
            imported_marker: path.with_extension(IMPORTED_EXTENSION),
            imports: path.with_extension(IMPORTS_EXTENSION),
            account: path.with_file_name(ACCOUNT_FILE),
            sync_state: path.with_file_name(SYNC_STATE_FILE),
            sync_settings: path.with_file_name(SYNC_SETTINGS_FILE),
            store: store(path),
            #[cfg(test)]
            sync_state_fault: std::sync::Mutex::new(None),
            #[cfg(test)]
            sync_state_read_fault: std::sync::Mutex::new(None),
            #[cfg(test)]
            before_sync_write: std::sync::Mutex::new(None),
        }
    }

    /// Runs `before` before each later replacement of a playlist, playlist brought in, or link
    /// (see `replace_if_unchanged`, `bring_in`, `link`).
    #[cfg(test)]
    pub(crate) fn before_sync_write(&self, before: Option<Box<dyn FnMut() + Send>>) {
        *self.before_sync_write.lock().unwrap() = before;
    }

    /// Runs, in a test, what `before_sync_write` asks.
    fn sync_write_begins(&self) {
        #[cfg(test)]
        if let Some(before) = self.before_sync_write.lock().unwrap().as_mut() {
            before();
        }
    }

    /// Applies `change` to the playlists as the store does, while the moment `fence` stands for
    /// is still the one, when told: once it is not, nothing is changed, and it fails.
    async fn change_under<A: Send + 'static>(
        &self,
        fence: Option<WriteFence>,
        change: impl FnOnce(&mut Vec<StoredPlaylist>) -> Result<A> + Send + 'static,
    ) -> Result<A> {
        match fence {
            None => self.store.change(change).await,
            Some(fence) => self
                .store
                .change_fenced(fence, change)
                .await?
                .ok_or_else(|| {
                    anyhow::anyhow!("The Rune playlists were not written, as another signed in")
                }),
        }
    }

    /// Makes each later write of the sync state fail that `fault` tells, by what it writes, as a
    /// disk that fails, or Rune quitting, does; None makes none fail.
    #[cfg(test)]
    pub(crate) fn fail_sync_state_writes(&self, fault: Option<SyncStateFault>) {
        *self.sync_state_fault.lock().unwrap() = fault;
    }

    /// Makes each later read of the sync state fail that `fault` tells; None makes none fail.
    #[cfg(test)]
    pub(crate) fn fail_sync_state_reads(&self, fault: Option<Box<dyn FnMut() -> bool + Send>>) {
        *self.sync_state_read_fault.lock().unwrap() = fault;
    }

    /// Fails, in a test, a write of the sync state `bytes` that `fail_sync_state_writes` tells.
    fn sync_state_fault(&self, _bytes: &[u8]) -> Result<()> {
        #[cfg(test)]
        if let Some(fault) = self.sync_state_fault.lock().unwrap().as_mut()
            && fault(_bytes)
        {
            anyhow::bail!("the sync state could not be written, as a test asked");
        }
        Ok(())
    }

    /// The store the playlists are kept in, which a test holds to make a write wait.
    #[cfg(test)]
    pub(crate) fn store(&self) -> &DeviceStore<StoredPlaylist> {
        &self.store
    }

    /// Reads the file from now on (see `DeviceStore::release`).
    pub(crate) async fn release(&self) {
        self.store.release().await;
    }

    /// Every playlist, in the order they were made. A file that cannot be read fails with
    /// `UnreadableStore`, which names it.
    pub(crate) async fn list(&self) -> Result<Arc<Vec<StoredPlaylist>>> {
        self.store.list().await
    }

    /// The playlists to list. A file that cannot be read lists none, so the lists that show
    /// them still answer; it is logged once, until the file can be read again, and everything
    /// that uses one of the playlists still fails with it.
    pub(crate) async fn listed(&self) -> Result<Arc<Vec<StoredPlaylist>>> {
        self.store.listed().await
    }

    /// The playlist `id`.
    pub(crate) async fn playlist(&self, id: &str) -> Result<StoredPlaylist> {
        self.list()
            .await?
            .iter()
            .find(|playlist| playlist.id == id)
            .cloned()
            .ok_or_else(playlist_not_found)
    }

    /// Makes a playlist without tracks.
    pub(crate) async fn create(&self, name: &str, group: &str) -> Result<StoredPlaylist> {
        let playlist = StoredPlaylist {
            id: Uuid::new_v4().to_string(),
            name: name.to_owned(),
            group: group.to_owned(),
            entries: Vec::new(),
            imported_from: None,
            merged_by: None,
        };
        let made = playlist.clone();
        self.store
            .change(move |playlists| {
                playlists.push(playlist);
                Ok(())
            })
            .await?;
        Ok(made)
    }

    /// Names and groups the playlist `id` anew.
    pub(crate) async fn update(&self, id: &str, name: &str, group: &str) -> Result<StoredPlaylist> {
        let (id, name, group) = (id.to_owned(), name.to_owned(), group.to_owned());
        self.store
            .change(move |playlists| {
                let playlist = find(playlists, &id)?;
                playlist.name = name;
                playlist.group = group;
                Ok(playlist.clone())
            })
            .await
    }

    /// Removes the playlist `id` with its tracks. One imported from a service's playlist is
    /// noted as removed in the same write (see `removed_imports`).
    pub(crate) async fn remove(&self, id: &str) -> Result<()> {
        let id = id.to_owned();
        self.store
            .change_removing(move |playlists, removed| {
                let index = playlists
                    .iter()
                    .position(|playlist| playlist.id == id)
                    .ok_or_else(playlist_not_found)?;
                let playlist = playlists.remove(index);
                if let Some(from) = playlist.imported_from
                    && !removed.contains(&from)
                {
                    removed.push(from);
                }
                Ok(())
            })
            .await
    }

    /// The service's playlists whose Rune playlist, imported from them, the user removed,
    /// kept with the playlists themselves, so the removal and its note are kept together: a
    /// playlist an import made is told removed, rather than never made, however the notes of
    /// what came in fared (see `IMPORTS_EXTENSION`). A sync forgets each once the state it kept
    /// notes it as deleted in Rune (see `forget_removed_imports`).
    pub(crate) async fn removed_imports(&self) -> Result<HashSet<String>> {
        Ok(self.store.removed().await?.iter().cloned().collect())
    }

    /// Forgets the service's playlists noted as removed (see `removed_imports`) that `needed`
    /// does not name. Nothing is written when none is forgotten.
    pub(crate) async fn forget_removed_imports(
        &self,
        needed: impl Fn(&str) -> bool + Send + 'static,
    ) -> Result<()> {
        if self.store.removed().await?.iter().all(|from| needed(from)) {
            return Ok(());
        }
        self.store
            .change_removing(move |_, removed| {
                removed.retain(|from| needed(from));
                Ok(())
            })
            .await
    }

    /// Puts `track`, of which `about` is known, into the playlist `id` at `position`, or at the
    /// end when it is None or past the end. Answers the new entry's occurrence.
    pub(crate) async fn add(
        &self,
        id: &str,
        track: &str,
        about: TrackAbout,
        position: Option<usize>,
    ) -> Result<String> {
        let (id, track) = (id.to_owned(), track.to_owned());
        self.store
            .change(move |playlists| {
                let playlist = find(playlists, &id)?;
                let occurrence = Uuid::new_v4().to_string();
                let index = position.unwrap_or(usize::MAX).min(playlist.entries.len());
                playlist.entries.insert(
                    index,
                    StoredEntry {
                        occurrence: occurrence.clone(),
                        track,
                        about,
                    },
                );
                Ok(occurrence)
            })
            .await
    }

    /// Takes the entry `occurrence` out of the playlist `id`.
    pub(crate) async fn remove_entry(&self, id: &str, occurrence: &str) -> Result<()> {
        let (id, occurrence) = (id.to_owned(), occurrence.to_owned());
        self.store
            .change(move |playlists| {
                let playlist = find(playlists, &id)?;
                let index = entry_index(playlist, &occurrence)?;
                playlist.entries.remove(index);
                Ok(())
            })
            .await
    }

    /// Moves the entry `occurrence` of the playlist `id` so that it ends up at `position`, or
    /// last when that is past the end.
    pub(crate) async fn move_entry(
        &self,
        id: &str,
        occurrence: &str,
        position: usize,
    ) -> Result<()> {
        let (id, occurrence) = (id.to_owned(), occurrence.to_owned());
        self.store
            .change(move |playlists| {
                let playlist = find(playlists, &id)?;
                let index = entry_index(playlist, &occurrence)?;
                let entry = playlist.entries.remove(index);
                let position = position.min(playlist.entries.len());
                playlist.entries.insert(position, entry);
                Ok(())
            })
            .await
    }

    /// Keeps a playlist imported from the service's playlist `from`, with `tracks` and what was
    /// known of each in order, as `bring_in` does. Answers whether it was made.
    #[cfg(test)]
    pub(crate) async fn import(
        &self,
        name: &str,
        group: &str,
        from: &str,
        tracks: Vec<(String, TrackAbout)>,
    ) -> Result<bool> {
        let entries = tracks
            .into_iter()
            .map(|(track, about)| StoredEntry {
                occurrence: Uuid::new_v4().to_string(),
                track,
                about,
            })
            .collect();
        let playlist = StoredPlaylist {
            id: Uuid::new_v4().to_string(),
            name: name.to_owned(),
            group: group.to_owned(),
            entries,
            imported_from: Some(from.to_owned()),
            merged_by: None,
        };
        Ok(self.bring_in(playlist, None).await?.is_some())
    }

    /// Keeps `playlist`, imported from the service's playlist it names (`imported_from`), whose
    /// id and the occurrences of whose entries a caller may have noted before it was made, unless
    /// one imported from that playlist is kept already or was brought in and removed since (see
    /// `IMPORTS_EXTENSION`); under `fence`, when told (see `change_under`). The playlist is
    /// written whole, so an import cut short keeps all of it or none. Answers it, or None when it
    /// was not made. The playlists of an import come in one after another.
    pub(crate) async fn bring_in(
        &self,
        playlist: StoredPlaylist,
        fence: Option<WriteFence>,
    ) -> Result<Option<StoredPlaylist>> {
        let from = playlist
            .imported_from
            .clone()
            .ok_or_else(|| anyhow::anyhow!("A playlist brought in names none it came from"))?;
        let from = from.as_str();
        self.sync_write_begins();
        let mut noted = self.noted_imports().await;
        if noted.contains(from) {
            return Ok(None);
        }
        let made = self
            .change_under(fence, move |playlists| {
                if playlists
                    .iter()
                    .any(|kept| kept.imported_from == playlist.imported_from)
                {
                    return Ok(None);
                }
                playlists.push(playlist.clone());
                Ok(Some(playlist))
            })
            .await?;
        if made.is_some() {
            noted.insert(from.to_owned());
            self.write_imports(noted).await;
        }
        Ok(made)
    }

    /// Notes the service's playlist `from` as brought in (see `IMPORTS_EXTENSION`).
    async fn note_import(&self, from: &str) {
        let mut noted = self.noted_imports().await;
        if noted.insert(from.to_owned()) {
            self.write_imports(noted).await;
        }
    }

    /// Writes `noted` as the service's playlists brought in. The playlists are kept either way;
    /// without the note, one removed before an import is finished may come in again.
    async fn write_imports(&self, noted: HashSet<String>) {
        let mut ids: Vec<String> = noted.into_iter().collect();
        ids.sort_unstable();
        let written = match serde_json::to_vec(&ids) {
            Ok(bytes) => self.store.write_beside(self.imports.clone(), bytes).await,
            Err(error) => Err(error.into()),
        };
        if let Err(error) = written {
            log::warn!("Could not note that a playlist was imported: {error:#}");
        }
    }

    /// Notes that the playlist `id` is the service's playlist `from` from now on, unless it
    /// names one already, or `still` tells it is not the playlist meant any more, as it is when
    /// written; marked by the merge `merged_by` of a sync, when told (see
    /// `StoredPlaylist::merged_by`). Answers whether it was noted; a playlist no longer kept is
    /// not.
    pub(crate) async fn link(
        &self,
        id: &str,
        from: &str,
        merged_by: Option<String>,
        fence: Option<WriteFence>,
        still: impl FnOnce(&StoredPlaylist) -> bool + Send + 'static,
    ) -> Result<bool> {
        self.sync_write_begins();
        let (id, linked) = (id.to_owned(), from.to_owned());
        let linked = self
            .change_under(fence, move |playlists| {
                match playlists
                    .iter_mut()
                    .find(|playlist| playlist.id == id && playlist.imported_from.is_none())
                {
                    Some(playlist) if still(playlist) => {
                        playlist.imported_from = Some(linked);
                        if merged_by.is_some() {
                            playlist.merged_by = merged_by;
                        }
                        Ok(true)
                    }
                    _ => Ok(false),
                }
            })
            .await?;
        // Noted as an import is, so the service's playlist is not brought in once the user
        // deletes this one.
        if linked {
            self.note_import(from).await;
        }
        Ok(linked)
    }

    /// The service's playlists an import brought in: those a playlist kept was imported from,
    /// those noted beside them, which the user may have removed since, and those noted as removed
    /// with the playlists (see `removed_imports`). A file that cannot be read fails with
    /// `UnreadableStore`, which names it.
    pub(crate) async fn imported_sources(&self) -> Result<HashSet<String>> {
        let mut sources = self.noted_imports().await;
        sources.extend(self.removed_imports().await?);
        sources.extend(
            self.list()
                .await?
                .iter()
                .filter_map(|playlist| playlist.imported_from.clone()),
        );
        Ok(sources)
    }

    /// The service's playlists noted as brought in (see `IMPORTS_EXTENSION`); none when the
    /// note cannot be read.
    pub(crate) async fn noted_imports(&self) -> HashSet<String> {
        tokio::fs::read(&self.imports)
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
            .map(|ids| ids.into_iter().collect())
            .unwrap_or_default()
    }

    /// Whether the service's own playlists were imported once, after which they never are
    /// again.
    pub(crate) async fn imported(&self) -> bool {
        tokio::fs::try_exists(&self.imported_marker)
            .await
            .unwrap_or(false)
    }

    /// Notes that the service's own playlists were imported, unless the store was closed or is
    /// held.
    #[cfg(test)]
    pub(crate) async fn mark_imported(&self) -> Result<()> {
        self.store
            .write_beside(self.imported_marker.clone(), Vec::new())
            .await
    }

    /// Notes that the service's own playlists were imported as `mark_imported` does, while the
    /// moment `fence` stands for is still the one. Answers whether it was noted.
    pub(crate) async fn mark_imported_fenced(&self, fence: WriteFence) -> Result<bool> {
        self.store
            .write_beside_fenced(self.imported_marker.clone(), Vec::new(), fence)
            .await
    }

    /// What `ACCOUNT_FILE` holds, if it can be read.
    pub(crate) async fn account(&self) -> Option<Vec<u8>> {
        tokio::fs::read(&self.account).await.ok()
    }

    /// Writes `ACCOUNT_FILE`, unless the store was closed or is held.
    #[cfg(test)]
    pub(crate) async fn write_account(&self, bytes: Vec<u8>) -> Result<()> {
        self.store.write_beside(self.account.clone(), bytes).await
    }

    /// Writes `bytes` as `ACCOUNT_FILE` as `write_account` does, while the moment `fence` stands
    /// for is still the one. Answers whether it was written.
    pub(crate) async fn write_account_fenced(
        &self,
        bytes: Vec<u8>,
        fence: WriteFence,
    ) -> Result<bool> {
        self.store
            .write_beside_fenced(self.account.clone(), bytes, fence)
            .await
    }

    /// Replaces the playlist `expected` names with `replacement`, or removes it when that is
    /// None, unless it changed since `expected` was read: a change the user made meanwhile is
    /// never overwritten. Answers whether it was replaced; a playlist no longer kept is not.
    /// Under `fence`, when told (see `change_under`).
    pub(crate) async fn replace_if_unchanged(
        &self,
        expected: StoredPlaylist,
        replacement: Option<StoredPlaylist>,
        fence: Option<WriteFence>,
    ) -> Result<bool> {
        self.sync_write_begins();
        self.change_under(fence, move |playlists| {
            let Some(index) = playlists.iter().position(|kept| *kept == expected) else {
                return Ok(false);
            };
            match replacement {
                Some(replacement) => playlists[index] = replacement,
                None => {
                    playlists.remove(index);
                }
            }
            Ok(true)
        })
        .await
    }

    /// What `SYNC_STATE_FILE` holds; None when there is no such file. A file that cannot be read
    /// fails.
    pub(crate) async fn sync_state(&self) -> Result<Option<Vec<u8>>> {
        #[cfg(test)]
        if let Some(fault) = self.sync_state_read_fault.lock().unwrap().as_mut()
            && fault()
        {
            anyhow::bail!("the sync state could not be read, as a test asked");
        }
        read_if_there(&self.sync_state).await
    }

    /// Writes `SYNC_SETTINGS_FILE` whole, unless the store was closed or is held.
    pub(crate) async fn write_sync_settings(&self, bytes: Vec<u8>) -> Result<()> {
        self.store
            .write_beside(self.sync_settings.clone(), bytes)
            .await
    }

    /// Writes `SYNC_STATE_FILE` whole, unless the store was closed or is held.
    pub(crate) async fn write_sync_state(&self, bytes: Vec<u8>) -> Result<()> {
        self.sync_state_fault(&bytes)?;
        self.store
            .write_beside(self.sync_state.clone(), bytes)
            .await
    }

    /// Writes `bytes` as the sync state as `write_sync_state` does, while the moment `fence`
    /// stands for is still the one. Answers whether it was written.
    pub(crate) async fn write_sync_state_fenced(
        &self,
        bytes: Vec<u8>,
        fence: WriteFence,
    ) -> Result<bool> {
        self.sync_state_fault(&bytes)?;
        self.store
            .write_beside_fenced(self.sync_state.clone(), bytes, fence)
            .await
    }

    /// Waits for a change being written, then refuses every later one: the library record is
    /// being removed.
    pub(crate) async fn close(&self) {
        self.store.close().await;
    }
}

/// What the file at `path` holds; None when there is no such file.
async fn read_if_there(path: &Path) -> Result<Option<Vec<u8>>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            Err(anyhow::Error::from(error).context(format!("Could not read {}", path.display())))
        }
    }
}

/// The file in the records folder `folder` that keeps some ids of the service account the
/// library belongs to (see `ACCOUNT_FILE`).
pub(crate) fn account_file(folder: &Path) -> PathBuf {
    folder.join(ACCOUNT_FILE)
}

fn find<'a>(playlists: &'a mut [StoredPlaylist], id: &str) -> Result<&'a mut StoredPlaylist> {
    playlists
        .iter_mut()
        .find(|playlist| playlist.id == id)
        .ok_or_else(playlist_not_found)
}

fn entry_index(playlist: &StoredPlaylist, occurrence: &str) -> Result<usize> {
    playlist
        .entries
        .iter()
        .position(|entry| entry.occurrence == occurrence)
        .ok_or_else(occurrence_not_found)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::request_error::ExpectedRequestError;
    use crate::service::device_records::device_records_folder;

    fn store(dir: &Path) -> (PathBuf, RunePlaylists) {
        let path = device_records_folder(dir, Uuid::new_v4()).join(PLAYLISTS_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        (path.clone(), RunePlaylists::new(path))
    }

    fn tracks(playlist: &StoredPlaylist) -> Vec<&str> {
        playlist
            .entries
            .iter()
            .map(|entry| entry.track.as_str())
            .collect()
    }

    #[tokio::test]
    async fn playlists_are_made_filled_reordered_and_read_back_by_another_store() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (path, playlists) = store(dir.path());
        let made = playlists.create("Night", "Favorite").await?;
        let first = playlists
            .add(&made.id, "i.a", TrackAbout::default(), None)
            .await?;
        playlists
            .add(&made.id, "i.b", TrackAbout::default(), Some(0))
            .await?;
        playlists
            .add(&made.id, "catalog:1", TrackAbout::default(), Some(1))
            .await?;
        playlists
            .add(&made.id, "i.c", TrackAbout::default(), Some(99))
            .await?;
        assert_eq!(
            tracks(&playlists.playlist(&made.id).await?),
            ["i.b", "catalog:1", "i.a", "i.c"]
        );
        playlists.move_entry(&made.id, &first, 0).await?;
        playlists.move_entry(&made.id, &first, 99).await?;
        assert_eq!(
            tracks(&playlists.playlist(&made.id).await?),
            ["i.b", "catalog:1", "i.c", "i.a"]
        );
        playlists.remove_entry(&made.id, &first).await?;
        playlists.update(&made.id, "Late Night", "Mood").await?;

        let again = RunePlaylists::new(path);
        let read = again.playlist(&made.id).await?;
        assert_eq!(
            (read.name.as_str(), read.group.as_str()),
            ("Late Night", "Mood")
        );
        assert_eq!(tracks(&read), ["i.b", "catalog:1", "i.c"]);
        assert_eq!(read, playlists.playlist(&made.id).await?);

        again.remove(&made.id).await?;
        assert!(again.list().await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn what_was_known_of_a_track_is_kept_and_may_be_missing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (path, playlists) = store(dir.path());
        let made = playlists.create("Night", "Favorite").await?;
        let about = TrackAbout {
            catalog_id: Some("777".into()),
            title: Some("Tune".into()),
            artist: Some("Singer".into()),
            album: None,
        };
        playlists.add(&made.id, "i.a", about.clone(), None).await?;
        playlists
            .add(&made.id, "i.b", TrackAbout::default(), None)
            .await?;
        let written = std::fs::read_to_string(&path)?;
        // Parts that are not known are left out of the file.
        assert!(written.contains("\"catalog_id\": \"777\"") && !written.contains("album"));
        assert!(!written.contains("imported_from"));
        let read = RunePlaylists::new(path.clone()).playlist(&made.id).await?;
        assert_eq!(read.entries[0].about, about);
        assert_eq!(read.entries[1].about, TrackAbout::default());

        // An entry that names its track only is read too.
        std::fs::write(
            &path,
            br#"{"format": 1, "playlists": [{"id": "a", "name": "A", "group": "G",
                "entries": [{"occurrence": "o", "track": "i.a"}]}]}"#,
        )?;
        let bare = RunePlaylists::new(path).playlist("a").await?;
        assert_eq!(bare.entries[0].about, TrackAbout::default());
        assert_eq!(bare.imported_from, None);
        Ok(())
    }

    #[tokio::test]
    async fn unknown_playlists_and_entries_are_not_found() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (_, playlists) = store(dir.path());
        let made = playlists.create("Night", "Favorite").await?;
        let not_found = |error: anyhow::Error| {
            matches!(
                error.downcast_ref::<ExpectedError>(),
                Some(ExpectedError::NotFound { .. })
            )
        };
        assert!(not_found(playlists.playlist("missing").await.unwrap_err()));
        assert!(not_found(
            playlists
                .add("missing", "i.a", TrackAbout::default(), None)
                .await
                .unwrap_err()
        ));
        assert!(not_found(
            playlists
                .remove_entry(&made.id, "missing")
                .await
                .unwrap_err()
        ));
        assert!(not_found(
            playlists
                .move_entry(&made.id, "missing", 0)
                .await
                .unwrap_err()
        ));
        assert!(not_found(playlists.remove("missing").await.unwrap_err()));
        assert!(not_found(
            playlists.update("missing", "A", "G").await.unwrap_err()
        ));
        Ok(())
    }

    #[tokio::test]
    async fn an_import_keeps_each_playlist_once_beside_its_marker_and_the_account() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (path, playlists) = store(dir.path());
        let mine = playlists.create("Mine", "Mood").await?;
        let songs = vec![
            ("i.a".to_owned(), TrackAbout::default()),
            ("i.b".to_owned(), TrackAbout::default()),
        ];
        assert!(
            playlists
                .import("Road", "Imported", "p.1", songs.clone())
                .await?
        );
        // An import cut short and made again keeps the playlist once.
        assert!(!playlists.import("Road", "Imported", "p.1", songs).await?);
        let kept = playlists.list().await?;
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0], mine);
        assert_eq!(
            (kept[1].imported_from.as_deref(), tracks(&kept[1])),
            (Some("p.1"), vec!["i.a", "i.b"])
        );
        assert!(!playlists.imported().await);
        playlists.mark_imported().await?;
        playlists.write_account(b"ids".to_vec()).await?;
        let folder = path.parent().unwrap();
        assert!(folder.join("playlists.imported").exists());
        assert_eq!(account_file(folder), folder.join("account.json"));
        let again = RunePlaylists::new(path.clone());
        assert!(again.imported().await);
        assert_eq!(again.account().await.as_deref(), Some(&b"ids"[..]));
        // Held, the playlists list none and nothing is written beside them until they are
        // released.
        let held = RunePlaylists::held(path);
        assert!(held.list().await?.is_empty());
        assert!(held.write_account(b"other".to_vec()).await.is_err());
        held.release().await;
        assert_eq!(held.list().await?.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn a_playlist_removed_before_its_import_is_finished_is_not_imported_again() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let (path, playlists) = store(dir.path());
        assert!(
            playlists
                .import("Road", "Imported", "p.1", Vec::new())
                .await?
        );
        let road = playlists.list().await?[0].id.clone();
        playlists.remove(&road).await?;
        // The import, cut short, runs again: also in a store made afresh, as at the next sign-in.
        for playlists in [&playlists, &RunePlaylists::new(path.clone())] {
            assert!(playlists.imported_sources().await?.contains("p.1"));
            assert!(
                !playlists
                    .import("Road", "Imported", "p.1", Vec::new())
                    .await?
            );
        }
        assert!(
            playlists
                .import("Jazz", "Imported", "p.2", Vec::new())
                .await?
        );
        let sources = playlists.imported_sources().await?;
        assert_eq!(sources, HashSet::from(["p.1".to_owned(), "p.2".to_owned()]));
        assert_eq!(playlists.list().await?.len(), 1);
        Ok(())
    }

    /// Owner R5 #3: removing a playlist imported from the service notes its source in the same
    /// write, which the imports read as brought in and a sync forgets once needed no more; what
    /// is listed, for the UI, the mixes or an export, holds the playlists alone.
    #[tokio::test]
    async fn a_removed_import_is_noted_with_the_playlists_and_lists_nothing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (path, playlists) = store(dir.path());
        // The note of what came in cannot be written.
        std::fs::create_dir_all(path.with_extension(IMPORTS_EXTENSION))?;
        assert!(
            playlists
                .import("Road", "Imported", "p.1", Vec::new())
                .await?
        );
        let mine = playlists.create("Mine", "Mixes").await?;
        let road = playlists.list().await?[0].id.clone();
        playlists.remove(&road).await?;
        playlists.remove(&mine.id).await?;
        let again = RunePlaylists::new(path.clone());
        assert_eq!(
            again.removed_imports().await?,
            HashSet::from(["p.1".to_owned()])
        );
        assert!(again.imported_sources().await?.contains("p.1"));
        assert!(again.list().await?.is_empty());
        assert!(again.listed().await?.is_empty());
        let kept = again.create("Kept", "Mixes").await?;
        assert_eq!(*again.list().await?, [kept]);
        again.forget_removed_imports(|from| from == "p.2").await?;
        assert!(RunePlaylists::new(path).removed_imports().await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn a_playlist_is_replaced_only_as_it_was_read() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (_, playlists) = store(dir.path());
        let made = playlists.create("Night", "Favorite").await?;
        let renamed = StoredPlaylist {
            name: "Late".into(),
            ..made.clone()
        };
        assert!(
            playlists
                .replace_if_unchanged(made.clone(), Some(renamed.clone()), None)
                .await?
        );
        // `made` is no longer what is kept, so nothing is replaced or removed.
        assert!(
            !playlists
                .replace_if_unchanged(made.clone(), None, None)
                .await?
        );
        assert_eq!(playlists.playlist(&made.id).await?, renamed);
        assert!(playlists.replace_if_unchanged(renamed, None, None).await?);
        assert!(playlists.list().await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn the_sync_state_is_kept_beside_the_playlists_unless_held() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (path, playlists) = store(dir.path());
        assert_eq!(playlists.sync_state().await?, None);
        playlists.write_sync_state(b"{}".to_vec()).await?;
        assert_eq!(
            path.with_file_name(SYNC_STATE_FILE),
            path.parent().unwrap().join("sync_state.json")
        );
        assert_eq!(
            RunePlaylists::new(path.clone()).sync_state().await?,
            Some(b"{}".to_vec())
        );
        let held = RunePlaylists::held(path.clone());
        assert!(held.write_sync_state(b"[]".to_vec()).await.is_err());
        playlists.close().await;
        assert!(playlists.write_sync_state(b"[]".to_vec()).await.is_err());
        assert_eq!(
            RunePlaylists::new(path).sync_state().await?,
            Some(b"{}".to_vec())
        );
        Ok(())
    }

    #[tokio::test]
    async fn closed_playlists_refuse_changes_and_keep_their_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (path, playlists) = store(dir.path());
        playlists.create("Night", "Favorite").await?;
        playlists.close().await;
        let refused = playlists.create("Later", "Favorite").await.unwrap_err();
        assert!(matches!(
            refused.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::Unavailable { .. })
        ));
        assert_eq!(RunePlaylists::new(path).list().await?.len(), 1);
        Ok(())
    }
}
