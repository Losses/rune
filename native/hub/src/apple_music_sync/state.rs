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
    /// The Apple playlist that holds the catalog songs Rune's mixes play that are nowhere else
    /// in the user's Apple Music, once one was made or found.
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
    /// The Apple playlists bound to Rune's that Apple no longer listed, which a sync does not
    /// believe at once: they are deleted in Rune only when the next sync finds them missing again
    /// and Apple answers 404 for each.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) pending_deletes: BTreeSet<String>,
    /// The Apple playlists bound to Rune's that read empty while they held songs, as Apple
    /// answers for a while for one it is still making consistent: emptied in Rune only when the
    /// next sync reads them empty again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) pending_empty: BTreeSet<String>,
    /// The Rune playlists a sync asked Apple to make and did not hear back about, which may be
    /// on Apple all the same: the next sync binds such a one to it rather than make it twice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pending_creates: Vec<PendingCreate>,
    /// Whether the library was signed in to another account than the one this state was of,
    /// since which no sync went through the likes to their end and noted them: until one does,
    /// nothing is unliked on Apple, as Rune's unlikes were made under the account before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) account_reset: bool,
    /// Whether the library's own list of songs gave songs at the last sync, apart from the songs
    /// of the playlists.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) library_songs: bool,
    /// Whether the last sync read the library's own list of songs empty though the one before
    /// read songs: not believed at once, as Apple answers so for a while, but once the next sync
    /// reads it empty again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) library_read_empty: bool,
}

/// A Rune playlist a sync asked Apple to make, as it was asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PendingCreate {
    pub(crate) rune_id: String,
    pub(crate) name: String,
    /// The group of the folder it was made in (see `folders`).
    pub(crate) group: String,
    /// The songs it was made with, by song key, in order.
    pub(crate) tracks: Vec<String>,
    /// The Apple playlists of its name there were when it was asked for, none of which is the
    /// answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) before: Vec<String>,
    /// The mark of the library it was asked of, with the playlists the state then knew to be of
    /// its account (see `SyncState::known_playlists`), whose account alone may hold the answer;
    /// None when not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account: Option<AccountMark>,
    /// Whether a sync found no answer to it once already: Apple may list a playlist it made
    /// only a while later, so the next sync that finds none asks for it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) waited: bool,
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
            pending_deletes: BTreeSet::new(),
            pending_empty: BTreeSet::new(),
            pending_creates: Vec::new(),
            account_reset: false,
            library_songs: false,
            library_read_empty: false,
        }
    }
}

impl SyncState {
    /// Whether it holds a base of anything, which a sync compares Apple and Rune with.
    pub(crate) fn has_base(&self) -> bool {
        self.likes.is_some() || !self.playlists.is_empty()
    }

    /// The playlists the state knows to be of its account besides those of its mark: those
    /// bound, and the one that holds the songs of mixes, which a reset clears alike. Not those
    /// deleted in Rune, which may be of the account before.
    pub(crate) fn known_playlists(&self) -> impl Iterator<Item = &str> {
        self.playlists
            .iter()
            .map(|base| base.apple_id.as_str())
            .chain(self.holding_playlist_id.as_deref())
    }

    /// The mark of the account the state is of, with every playlist it knows to be of it (see
    /// `known_playlists`), which a mark taken before a sync made them on Apple lacks; None
    /// before the account was known.
    pub(crate) fn known_account(&self) -> Option<AccountMark> {
        let mut mark = self.account.clone()?;
        mark.playlists
            .extend(self.known_playlists().map(str::to_owned));
        Some(mark)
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

    /// Whether a library that holds `songs` and `playlists` holds any id of this mark's.
    pub(crate) fn shares_any(
        &self,
        songs: &std::collections::HashSet<&str>,
        playlists: &std::collections::HashSet<&str>,
    ) -> bool {
        self.songs.iter().any(|id| songs.contains(id.as_str()))
            || self
                .playlists
                .iter()
                .any(|id| playlists.contains(id.as_str()))
    }

    /// Whether a library that holds `songs` and `playlists` is of another account than this
    /// marks: none of its ids is one of the mark's, and of one kind at least both hold ids. A
    /// kind one side holds none of cannot tell, as Apple answers a list empty for a while, nor
    /// can a mark without ids or an empty library: they count as the same account.
    pub(crate) fn tells_another(
        &self,
        songs: &std::collections::HashSet<&str>,
        playlists: &std::collections::HashSet<&str>,
    ) -> bool {
        let comparable = (!self.songs.is_empty() && !songs.is_empty())
            || (!self.playlists.is_empty() && !playlists.is_empty());
        comparable
            && !self.songs.iter().any(|id| songs.contains(id.as_str()))
            && !self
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
    /// The songs appended to the Apple playlist since it was read, by song key, in order, which
    /// count as Apple's once a read shows them (see `confirm_appended`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) appended: Vec<String>,
}

impl PlaylistBase {
    /// Whether the last sync left Apple holding songs of the playlist, those it appended
    /// included.
    pub(crate) fn expects_songs(&self) -> bool {
        !self.apple_tracks.is_empty() || !self.appended.is_empty()
    }

    /// The songs of the Apple playlist as the last sync left it, with those it appended that
    /// `apple`, the songs Apple has now, shows, in order; and the appended songs it does not
    /// show, which Apple did not take: they stay in Rune, as songs the next sync does not
    /// append again, and are not taken for songs Apple removed.
    pub(crate) fn confirm_appended(&self, apple: &[String]) -> (Vec<String>, Vec<String>) {
        let mut left: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for key in apple {
            *left.entry(key.as_str()).or_default() += 1;
        }
        for key in &self.apple_tracks {
            if let Some(count) = left.get_mut(key.as_str()) {
                *count = count.saturating_sub(1);
            }
        }
        let mut confirmed = self.apple_tracks.clone();
        let mut missing = Vec::new();
        for key in &self.appended {
            match left.get_mut(key.as_str()) {
                Some(count) if *count > 0 => {
                    *count -= 1;
                    confirmed.push(key.clone());
                }
                _ => missing.push(key.clone()),
            }
        }
        (confirmed, missing)
    }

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
    fn a_mark_tells_another_account_by_ids_it_does_not_share() {
        use std::collections::HashSet;
        let mark = AccountMark::of(["i.1", "i.2", "catalog:9"], ["p.a", "pl.catalog"]);
        assert_eq!(mark.songs, ["i.1", "i.2"]);
        assert_eq!(mark.playlists, ["p.a"]);
        let set = |ids: &[&'static str]| ids.iter().copied().collect::<HashSet<&str>>();
        assert!(!mark.tells_another(&set(&["i.2", "i.9"]), &set(&[])));
        assert!(!mark.tells_another(&set(&[]), &set(&["p.a"])));
        assert!(mark.tells_another(&set(&["i.9"]), &set(&["p.z"])));
        assert!(mark.tells_another(&set(&["i.9"]), &set(&[])));
        assert!(mark.tells_another(&set(&[]), &set(&["p.z"])));
        // An empty library cannot tell.
        assert!(!mark.tells_another(&set(&[]), &set(&[])));
        // Nor a mark of an empty library.
        let blank = AccountMark::of([], []);
        assert!(!blank.tells_another(&set(&["i.9"]), &set(&[])));
        // Nor a kind one side holds none of: songs read empty with a mark of songs alone, or
        // playlists listed none with a mark of playlists alone.
        let songs_only = AccountMark::of(["i.1"], []);
        assert!(!songs_only.tells_another(&set(&[]), &set(&["p.new"])));
        assert!(songs_only.tells_another(&set(&["i.9"]), &set(&["p.new"])));
        let playlists_only = AccountMark::of([], ["p.a"]);
        assert!(!playlists_only.tells_another(&set(&["i.9"]), &set(&[])));
        assert!(playlists_only.tells_another(&set(&["i.9"]), &set(&["p.z"])));
    }

    #[test]
    fn songs_appended_count_once_a_read_shows_them() {
        let base = PlaylistBase {
            apple_id: "p".into(),
            rune_id: "r".into(),
            name: "N".into(),
            group: "G".into(),
            rune_name: "N".into(),
            rune_group: "G".into(),
            can_edit: true,
            apple_tracks: vec!["a".into(), "b".into()],
            rune_tracks: Vec::new(),
            appended: vec!["c".into(), "a".into(), "d".into()],
        };
        let keys = |list: &str| {
            list.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            base.confirm_appended(&keys("a b c a d")),
            (keys("a b c a d"), Vec::new())
        );
        // A second "a" Apple does not show, nor "d".
        assert_eq!(
            base.confirm_appended(&keys("a b c")),
            (keys("a b c"), keys("a d"))
        );
        assert_eq!(base.confirm_appended(&[]), (keys("a b"), keys("c a d")));
        assert!(base.expects_songs());
        let appended_only = PlaylistBase {
            apple_tracks: Vec::new(),
            ..base.clone()
        };
        assert!(appended_only.expects_songs());
        let none = PlaylistBase {
            appended: Vec::new(),
            ..appended_only
        };
        assert!(!none.expects_songs());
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
