//! What a sync keeps of the last one, `sync_state.json` beside Rune's playlists (see
//! `RunePlaylists::sync_state`), and the song keys it names songs by.

use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::apple_music_binding::{
    AppleIdKind, AppleMusicBinding, AppleSongs, catalog_track, is_library_song_id, song_of_track,
};
use crate::service::rune_playlists::{StoredEntry, StoredPlaylist};

/// The version of the file's format. A file of another version is not read, and the next sync
/// runs as the first one does.
pub(crate) const FORMAT: u32 = 1;

/// What the last sync saw, both sides agreeing, by song key (see `SongKeys`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SyncState {
    pub(crate) format: u32,
    /// The songs liked on both sides; None until the likes were synced once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) likes: Option<BTreeSet<String>>,
    /// The playlists bound on both sides.
    #[serde(default)]
    pub(crate) playlists: Vec<PlaylistBase>,
    /// The Apple playlists Rune does not bring in, nor sync again: those whose Rune playlist the
    /// user deleted, and those deleted on Apple whose Rune playlist Rune keeps as its own.
    #[serde(default)]
    pub(crate) deleted_apple_playlists: BTreeSet<String>,
    /// The Apple playlist that holds the catalog songs Rune's mixes and likes name that are
    /// nowhere else in the user's Apple Music, once one was made or found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) holding_playlist_id: Option<String>,
    /// The songs Rune likes that Apple dislikes, which stay liked in Rune only, by song key, so
    /// each is told of once.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) kept_likes: BTreeSet<String>,
    /// Some ids of the account the state is of (see `AccountMark`); None before it was known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account: Option<AccountMark>,
    /// Whether a sync was made, after which an import adds nothing to the state.
    #[serde(default)]
    pub(crate) synced: bool,
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            format: FORMAT,
            likes: None,
            playlists: Vec::new(),
            deleted_apple_playlists: BTreeSet::new(),
            holding_playlist_id: None,
            kept_likes: BTreeSet::new(),
            account: None,
            synced: false,
        }
    }
}

impl SyncState {
    /// Whether it holds a base of anything, which a sync compares Apple and Rune with.
    pub(crate) fn has_base(&self) -> bool {
        self.likes.is_some() || !self.playlists.is_empty()
    }
}

/// How many ids of each kind an `AccountMark` keeps.
const MARK_IDS: usize = 16;

/// Some ids of the songs and playlists of an Apple Music library, which are its account's alone:
/// the smallest of those known, so mostly the same ones are kept as the library changes. The ids
/// of another account's library share none of them, which tells a state of the account signed in
/// before (see `apple_music_account`, which tells the account of left records the same way).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AccountMark {
    #[serde(default)]
    pub(crate) songs: Vec<String>,
    #[serde(default)]
    pub(crate) playlists: Vec<String>,
}

impl AccountMark {
    /// The mark of a library that holds the library songs `songs` and the playlists `playlists`.
    pub(crate) fn of<'a>(
        songs: impl IntoIterator<Item = &'a str>,
        playlists: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let smallest = |ids: &mut dyn Iterator<Item = &'a str>| {
            let ids: BTreeSet<&str> = ids.collect();
            ids.into_iter()
                .take(MARK_IDS)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        Self {
            songs: smallest(&mut songs.into_iter().filter(|id| is_library_song_id(id))),
            playlists: smallest(&mut playlists.into_iter().filter(|id| id.starts_with("p."))),
        }
    }

    /// Whether a library that holds `songs` and `playlists` is of the account this marks. A mark
    /// without ids, or a library without any, cannot tell, and counts as the same account.
    pub(crate) fn matches(
        &self,
        songs: &std::collections::HashSet<&str>,
        playlists: &std::collections::HashSet<&str>,
    ) -> bool {
        let known = !self.songs.is_empty() || !self.playlists.is_empty();
        let holds_any = !songs.is_empty() || !playlists.is_empty();
        !known
            || !holds_any
            || self.songs.iter().any(|id| songs.contains(id.as_str()))
            || self
                .playlists
                .iter()
                .any(|id| playlists.contains(id.as_str()))
    }
}

/// A playlist bound on both sides, as the last sync left it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PlaylistBase {
    pub(crate) apple_id: String,
    pub(crate) rune_id: String,
    /// The Apple playlist's name.
    pub(crate) name: String,
    /// The group of the Apple playlist's folder (see `folders`).
    pub(crate) group: String,
    /// The Rune playlist's name, which differs from Apple's once Rune renamed it.
    pub(crate) rune_name: String,
    /// The Rune playlist's group, which differs from Apple's once Rune moved it.
    pub(crate) rune_group: String,
    /// Whether Apple lets the user append to the playlist.
    pub(crate) can_edit: bool,
    /// The songs of the Apple playlist, by song key, in order.
    pub(crate) apple_tracks: Vec<String>,
    /// The songs of the Rune playlist, by song key, in order.
    pub(crate) rune_tracks: Vec<String>,
}

impl PlaylistBase {
    /// Whether `playlist` is as this left it: what the user did since may not be lost.
    pub(crate) fn unchanged(&self, playlist: &StoredPlaylist, keys: &SongKeys) -> bool {
        playlist.name == self.rune_name
            && playlist.group == self.rune_group
            && keys.of_entries(&playlist.entries) == self.rune_tracks
    }
}

/// The state the last sync kept; None when there is none, or it cannot be used, as one of
/// another format. A file that cannot be read fails.
pub(crate) async fn read(binding: &AppleMusicBinding) -> Result<Option<SyncState>> {
    let Some(bytes) = binding
        .rune_playlists
        .sync_state()
        .await
        .context("reading the Apple Music sync state")?
    else {
        return Ok(None);
    };
    match serde_json::from_slice::<SyncState>(&bytes) {
        Ok(state) if state.format == FORMAT => Ok(Some(state)),
        Ok(state) => {
            log::warn!(
                "Ignored the Apple Music sync state of format {}; the next sync starts afresh",
                state.format
            );
            Ok(None)
        }
        Err(error) => {
            log::warn!(
                "Ignored an Apple Music sync state that could not be read ({error}); the next \
                 sync starts afresh"
            );
            Ok(None)
        }
    }
}

/// Keeps `state` for the next sync.
pub(crate) async fn write(binding: &AppleMusicBinding, state: &SyncState) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(state)?;
    binding
        .rune_playlists
        .write_sync_state(bytes)
        .await
        .context("saving the Apple Music sync state")
}

/// Names each song by one key, whichever of its tracks names it: a library copy and the catalog
/// song it is a copy of are one song. The key of a song with a catalog id is its catalog track,
/// `catalog:<id>`, as a catalog id does not change while a library copy comes and goes; a song
/// of the library without one, as a song the user uploaded, is named by its library track.
#[derive(Clone, Debug, Default)]
pub(crate) struct SongKeys {
    /// The catalog id of each library song whose catalog id is known, by library id.
    catalog_of: HashMap<String, String>,
    /// The library song of the library now that is a copy of each catalog song, by catalog id.
    library_of: HashMap<String, String>,
    /// The library songs the library holds now.
    in_library: std::collections::HashSet<String>,
}

impl SongKeys {
    /// The keys the song list `songs` tells: the library's songs, and the catalog ids of those
    /// that have one.
    pub(crate) fn of_songs(songs: &AppleSongs) -> Self {
        let mut keys = Self::default();
        for (track, song) in songs.entries() {
            if !is_library_song_id(track) {
                continue;
            }
            keys.in_library.insert(track.to_owned());
            if let Some(catalog_id) = song.store_id().filter(|id| !id.is_empty()) {
                keys.catalog_of
                    .insert(track.to_owned(), catalog_id.to_owned());
            }
        }
        // The copy the song list names of a catalog song first, then each library song in the
        // order the list holds them: the copy chosen does not change from one read to the next.
        for (catalog_id, library_id) in songs.twins() {
            keys.catalog_of
                .entry(library_id.to_owned())
                .or_insert_with(|| catalog_id.to_owned());
            if keys.in_library.contains(library_id) {
                keys.library_of
                    .entry(catalog_id.to_owned())
                    .or_insert_with(|| library_id.to_owned());
            }
        }
        for (track, _) in songs.entries() {
            if let Some(catalog_id) = keys.catalog_of.get(track)
                && keys.in_library.contains(track)
            {
                keys.library_of
                    .entry(catalog_id.clone())
                    .or_insert_with(|| track.to_owned());
            }
        }
        keys
    }

    /// Notes that the library song `library_id` is a copy of the catalog song `catalog_id`, as
    /// a playlist's song or entry tells, unless that is known already.
    pub(crate) fn note(&mut self, library_id: &str, catalog_id: Option<&str>) {
        if let Some(catalog_id) = catalog_id.filter(|id| !id.is_empty())
            && is_library_song_id(library_id)
        {
            self.catalog_of
                .entry(library_id.to_owned())
                .or_insert_with(|| catalog_id.to_owned());
        }
    }

    /// Notes what the entries of Rune's playlists know of their songs' catalog ids.
    pub(crate) fn note_entries<'a>(&mut self, entries: impl IntoIterator<Item = &'a StoredEntry>) {
        for entry in entries {
            self.note(&entry.track, entry.about.catalog_id.as_deref());
        }
    }

    /// The key of the song `track` names.
    pub(crate) fn key(&self, track: &str) -> String {
        match self.catalog_of.get(track) {
            Some(catalog_id) => catalog_track(catalog_id),
            None => track.to_owned(),
        }
    }

    /// The keys of the songs of `entries`, in order.
    pub(crate) fn of_entries(&self, entries: &[StoredEntry]) -> Vec<String> {
        entries.iter().map(|entry| self.key(&entry.track)).collect()
    }

    /// The library songs the library holds now.
    pub(crate) fn library_songs(&self) -> impl Iterator<Item = &str> {
        self.in_library.iter().map(String::as_str)
    }

    /// Whether the library holds the library song `track` now.
    pub(crate) fn in_library(&self, track: &str) -> bool {
        self.in_library.contains(track)
    }

    /// The library song of the library now that the song `key` names: itself when it is one,
    /// or the library's copy of its catalog song.
    pub(crate) fn library_copy(&self, key: &str) -> Option<&str> {
        match song_of_track(key)? {
            (AppleIdKind::LibrarySong, id) => self.in_library.get(id).map(String::as_str),
            (AppleIdKind::CatalogSong, id) => self.library_of.get(id).map(String::as_str),
            _ => None,
        }
    }

    /// The catalog id of the song `key` names, if it has one.
    pub(crate) fn catalog_id<'a>(&self, key: &'a str) -> Option<&'a str> {
        match song_of_track(key)? {
            (AppleIdKind::CatalogSong, id) => Some(id),
            _ => None,
        }
    }

    /// The track Rune names the song `key` by: its library copy when the library holds one,
    /// else the key itself.
    pub(crate) fn track(&self, key: &str) -> String {
        self.library_copy(key)
            .map_or_else(|| key.to_owned(), str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::rune_playlists::TrackAbout;

    fn entry(track: &str, catalog_id: Option<&str>) -> StoredEntry {
        StoredEntry {
            occurrence: track.to_owned(),
            track: track.to_owned(),
            about: TrackAbout {
                catalog_id: catalog_id.map(str::to_owned),
                ..TrackAbout::default()
            },
        }
    }

    #[test]
    fn a_library_copy_and_its_catalog_song_share_a_key() {
        let mut keys = SongKeys::default();
        keys.in_library.insert("i.a".into());
        keys.note("i.a", Some("100"));
        keys.library_of.insert("100".into(), "i.a".into());
        keys.note_entries([&entry("i.gone", Some("200")), &entry("i.mine", None)]);
        assert_eq!(keys.key("i.a"), "catalog:100");
        assert_eq!(keys.key("catalog:100"), "catalog:100");
        // A library song no longer in the library keeps the key its entry knew.
        assert_eq!(keys.key("i.gone"), "catalog:200");
        assert_eq!(keys.library_copy("catalog:200"), None);
        // A song without a catalog id is its own key.
        assert_eq!(keys.key("i.mine"), "i.mine");
        assert_eq!(keys.track("catalog:100"), "i.a");
        assert_eq!(keys.track("catalog:200"), "catalog:200");
        assert_eq!(keys.library_copy("catalog:100"), Some("i.a"));
        assert_eq!(keys.catalog_id("catalog:100"), Some("100"));
        assert_eq!(keys.catalog_id("i.mine"), None);
        // A catalog id given later does not replace the first one known.
        keys.note("i.a", Some("999"));
        assert_eq!(keys.key("i.a"), "catalog:100");
    }

    #[test]
    fn the_state_reads_back_and_leaves_out_what_it_lacks() {
        let state = SyncState::default();
        let written = serde_json::to_string(&state).unwrap();
        assert!(!written.contains("likes") && !written.contains("holding"));
        assert_eq!(serde_json::from_str::<SyncState>(&written).unwrap(), state);
        let bare: SyncState = serde_json::from_str(r#"{"format": 1}"#).unwrap();
        assert_eq!(bare, state);
    }
}
