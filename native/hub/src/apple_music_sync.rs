//! Syncs an Apple Music library's Rune likes and playlists with the user's Apple Music account,
//! when the user asks for it, as far as Apple's API lets them be written:
//!
//! - Likes go both ways, those of catalog songs too: a song liked or unliked on one side since
//!   the last sync is liked or unliked on the other, and Rune wins where both changed. A song
//!   Apple has disliked is never unliked there.
//! - Playlists go both ways: an Apple playlist new since the last sync comes into Rune, in the
//!   group of its folder (see `folders`), and a Rune playlist is made on Apple in the folder of
//!   its group. The songs of a playlist bound on both sides are merged (see
//!   `merge::merge_tracks`): what Apple added, removed or moved comes into Rune, and what Rune
//!   added is appended on Apple. Apple's API cannot remove songs from a playlist, move them,
//!   rename a playlist, move it to another folder or delete it, so such a change of Rune's stays
//!   in Rune, and the sync counts it as drift for the user to be told. A playlist deleted on
//!   Apple is deleted in Rune, unless Rune changed it since the last sync, which keeps it as
//!   Rune's own; one deleted in Rune is not brought in again.
//! - The catalog songs Rune's mixes and likes hold that are nowhere in the user's Apple Music,
//!   neither in the library nor in a playlist, are appended to a playlist Rune makes to hold
//!   them (see `HOLDING_PLAYLIST_NAME`), which Rune never lists among its own playlists.
//!
//! What each side held after the last sync is kept beside Rune's playlists (see `state`). Nothing
//! is added to the Apple library itself. A sync reads the library's lists afresh first, and runs
//! one at a time per library, a sync asked for while one runs waiting for its answer, and never
//! while what comes in once from Apple is imported (see `apple_music_import`). A change of the
//! sign-in stops it, without keeping what it saw.

mod folders;
mod merge;
pub(crate) mod state;
#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use apple_music::PLAYLIST_TRACKS_BATCH;
use apple_music::models::{LibraryPlaylist, LibrarySong, TrackRef};
use futures::future::{BoxFuture, Shared};
use futures::{FutureExt, StreamExt, stream};
use uuid::Uuid;

use crate::apple_music_account;
use crate::apple_music_binding::{
    AppleError, AppleMusicBinding, AppleSongs, SongRef, catalog_track, is_library_song_id,
    listed_track,
};
use crate::apple_music_held;
use crate::apple_music_translate::{APPLE_MUSIC_PLAYLIST_GROUP, track_about};
use crate::messages::{AppleMusicSyncFailure, AppleMusicSyncSummary};
use crate::service::rune_likes::StoredLike;
use crate::service::rune_playlists::{StoredEntry, StoredPlaylist};

use folders::{Folders, folder_path};
use merge::{AppleRating, FieldMerge, LikeAction, Merged, RuneLike};
use state::{PlaylistBase, SongKeys, SyncState};

/// The name of the playlist Rune makes on Apple to hold the catalog songs of its mixes and likes.
pub(crate) const HOLDING_PLAYLIST_NAME: &str = "Rune Mixes";

/// The description of the playlist Rune makes on Apple to hold the catalog songs of its mixes
/// and likes, which tells it from a playlist of the user's of the same name.
pub(crate) const HOLDING_PLAYLIST_DESCRIPTION: &str =
    "Managed by Rune for catalog tracks used in Rune mixes and likes.";

/// How many Apple playlists have their songs read at once.
const PLAYLIST_READS: usize = 4;

/// How a sync ended: why it failed, if it did, and what it changed.
pub(crate) type Outcome = (Option<AppleMusicSyncFailure>, AppleMusicSyncSummary);

/// The sync of a library under way, which a sync asked for meanwhile waits for, by the number
/// it was started under.
pub(crate) type Running = (u64, Shared<BoxFuture<'static, Outcome>>);

/// The syncs started, which numbers them.
static SYNCS: AtomicU64 = AtomicU64::new(0);

/// Whether `playlist` is the one Rune holds the catalog songs of its mixes and likes in: the one
/// `holding` names, or one with its name and description.
pub(crate) fn is_holding_playlist(playlist: &LibraryPlaylist, holding: Option<&str>) -> bool {
    if holding == Some(playlist.id.as_str()) {
        return true;
    }
    let Some(attributes) = &playlist.attributes else {
        return false;
    };
    attributes.name.as_deref() == Some(HOLDING_PLAYLIST_NAME)
        && attributes
            .description
            .as_ref()
            .and_then(|description| description.standard.as_deref())
            == Some(HOLDING_PLAYLIST_DESCRIPTION)
}

/// Syncs the library of `binding` with the user's Apple Music account, or waits for the sync
/// under way, and answers how it ended. The sync runs on a task of its own, so it ends as it
/// began even when the caller stops waiting.
pub(crate) async fn sync(binding: &Arc<AppleMusicBinding>) -> Outcome {
    let running = {
        let mut running = binding
            .sync
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match running.as_ref() {
            Some((_, shared)) => shared.clone(),
            None => {
                let number = SYNCS.fetch_add(1, Ordering::SeqCst);
                let task = Arc::clone(binding);
                let handle = tokio::spawn(async move {
                    let outcome = run(&task).await;
                    let mut running = task
                        .sync
                        .running
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if running.as_ref().is_some_and(|(at, _)| *at == number) {
                        *running = None;
                    }
                    outcome
                });
                let shared = async move {
                    handle.await.unwrap_or_else(|error| {
                        log::error!("The Apple Music sync stopped unexpectedly: {error}");
                        (
                            Some(AppleMusicSyncFailure::UnexpectedResponse),
                            AppleMusicSyncSummary::default(),
                        )
                    })
                }
                .boxed()
                .shared();
                *running = Some((number, shared.clone()));
                shared
            }
        }
    };
    running.await
}

/// Why a sync stopped.
#[derive(Debug)]
enum Stop {
    /// Apple failed in a way that stops everything, as a sign-in it rejects.
    Apple(AppleError),
    /// What Rune keeps on this device could not be read or written.
    Local(anyhow::Error),
    /// The sign-in changed, or the library is going away.
    Interrupted,
}

impl From<anyhow::Error> for Stop {
    fn from(error: anyhow::Error) -> Self {
        Self::Local(error)
    }
}

/// Runs one sync, with no other sync or import of the library under way.
async fn run(binding: &AppleMusicBinding) -> Outcome {
    let _alone = binding.sync.lock.lock().await;
    let mut sync = Sync {
        binding,
        changes: binding.token_changes(),
        summary: AppleMusicSyncSummary::default(),
        changed_rune: false,
        next: None,
    };
    let result = sync.run().await;
    // What was done is kept, unless the sign-in changed: then what was seen may be of two
    // accounts.
    if !matches!(result, Err(Stop::Interrupted))
        && sync.check().is_ok()
        && let Some(next) = &sync.next
        && let Err(error) = state::write(binding, next).await
    {
        log::warn!("Could not keep what the Apple Music sync did: {error:#}");
        if result.is_ok() {
            sync.finish();
            return (
                Some(AppleMusicSyncFailure::LocalRecordsUnavailable),
                sync.summary,
            );
        }
    }
    sync.finish();
    let failure = result.err().map(|stop| match stop {
        Stop::Apple(AppleError::SignedOut) => AppleMusicSyncFailure::SignInRequired,
        Stop::Apple(AppleError::Refused) => AppleMusicSyncFailure::Refused,
        Stop::Apple(AppleError::Unavailable(detail)) => {
            log::warn!("The Apple Music sync stopped, as Apple Music is unavailable: {detail}");
            AppleMusicSyncFailure::Unavailable
        }
        Stop::Apple(error) => {
            log::warn!("The Apple Music sync stopped: {error}");
            AppleMusicSyncFailure::UnexpectedResponse
        }
        Stop::Local(error) => {
            log::warn!("The Apple Music sync stopped: {error:#}");
            AppleMusicSyncFailure::LocalRecordsUnavailable
        }
        Stop::Interrupted if !binding.is_signed_in() => AppleMusicSyncFailure::SignInRequired,
        Stop::Interrupted => {
            log::info!("The Apple Music sync stopped: the sign-in changed");
            AppleMusicSyncFailure::Interrupted
        }
    });
    (failure, sync.summary)
}

/// The songs of an Apple playlist, each with its track, as read.
type AppleTracks = Vec<(String, LibrarySong)>;

/// Adds one to a count of the summary.
fn bump(count: &mut u32, by: usize) {
    *count = count.saturating_add(u32::try_from(by).unwrap_or(u32::MAX));
}

/// One sync, as it goes.
struct Sync<'a> {
    binding: &'a AppleMusicBinding,
    /// The changes of the sign-in when the sync began (see `AppleMusicBinding::token_changes`).
    changes: u64,
    summary: AppleMusicSyncSummary,
    /// Whether Rune's playlists or likes were changed, which the lists that show them reload for.
    changed_rune: bool,
    /// What the next sync compares with, once the last one's was read: what was done is noted
    /// as it is done.
    next: Option<SyncState>,
}

/// What a sync read of the user's Apple Music, besides its likes.
struct Seen {
    songs: Arc<AppleSongs>,
    keys: SongKeys,
    playlists: Vec<LibraryPlaylist>,
    /// The songs of each playlist read, by playlist id. A playlist whose songs could not be
    /// read is absent, and synced next time.
    tracks: HashMap<String, AppleTracks>,
    /// The folders, unless they could not be read: then no playlist changes its group and no
    /// playlist is made in a folder.
    folders: Option<Folders>,
    holding: Option<LibraryPlaylist>,
}

impl Sync<'_> {
    /// Fails when the sign-in changed since the sync began, or is gone.
    fn check(&self) -> Result<(), Stop> {
        if self.binding.token_changes() != self.changes || !self.binding.is_signed_in() {
            return Err(Stop::Interrupted);
        }
        Ok(())
    }

    /// Notes that a read or write of one item failed, which the next sync tries again; one that
    /// fails as the sign-in is rejected stops the sync.
    fn item_failed(&mut self, error: AppleError, what: &str) -> Result<(), Stop> {
        if error == AppleError::SignedOut {
            return Err(Stop::Apple(error));
        }
        log::warn!("The Apple Music sync could not {what}, trying again at the next sync: {error}");
        bump(&mut self.summary.failed_items, 1);
        Ok(())
    }

    fn next(&mut self) -> &mut SyncState {
        self.next.get_or_insert_with(SyncState::default)
    }

    /// Tells the UI what changed.
    fn finish(&self) {
        if self.changed_rune {
            self.binding.content_changed();
        }
    }

    async fn run(&mut self) -> Result<(), Stop> {
        let binding = self.binding;
        if !binding.is_signed_in() {
            return Err(Stop::Apple(AppleError::SignedOut));
        }
        if binding.records_held.load(Ordering::SeqCst) {
            let (ready, _) = apple_music_account::attach(binding).await;
            if !ready {
                return Err(Stop::Apple(AppleError::Unavailable(
                    "whose the Rune records left are could not be told yet".to_owned(),
                )));
            }
        }
        self.check()?;
        let songs = binding.refresh_for_sync().await.map_err(Stop::Apple)?;
        apple_music_held::refresh(binding)
            .await
            .map_err(Stop::Apple)?;
        let songs = binding.kept_songs().await.unwrap_or(songs);
        self.check()?;

        self.next = Some(state::read(binding).await?.unwrap_or_default());
        let rune = binding.rune_playlists.list().await?;
        self.note_deleted_imports(&rune).await;
        let mut seen = self.see(songs, &rune).await?;
        self.check()?;

        self.sync_playlists(&mut seen, &rune).await?;
        self.sync_likes(&seen).await?;
        self.hold_catalog_songs(&seen).await?;
        self.check()?;

        if !binding.rune_playlists.imported().await {
            binding.rune_playlists.mark_imported().await?;
        }
        if !binding.rune_likes.imported().await {
            binding.rune_likes.mark_imported().await?;
        }
        Ok(())
    }

    /// Notes as deleted in Rune the Apple playlists an import or an earlier sync brought in
    /// whose Rune playlist is gone and that are not bound (see `RunePlaylists::noted_imports`),
    /// so they are not brought in again.
    async fn note_deleted_imports(&mut self, rune: &[StoredPlaylist]) {
        let linked: HashSet<&str> = rune
            .iter()
            .filter_map(|playlist| playlist.imported_from.as_deref())
            .collect();
        let noted = self.binding.rune_playlists.noted_imports().await;
        let next = self.next();
        let based: HashSet<&str> = next
            .playlists
            .iter()
            .map(|base| base.apple_id.as_str())
            .collect();
        let deleted: Vec<String> = noted
            .into_iter()
            .filter(|id| !linked.contains(id.as_str()) && !based.contains(id.as_str()))
            .collect();
        next.deleted_apple_playlists.extend(deleted);
    }

    /// Reads what the sync needs of the user's Apple Music besides the likes: the playlists,
    /// their folders and their songs.
    async fn see(&mut self, songs: Arc<AppleSongs>, rune: &[StoredPlaylist]) -> Result<Seen, Stop> {
        let binding = self.binding;
        let playlists = binding
            .read_library_playlists()
            .await
            .map_err(Stop::Apple)?;
        let folders = match Folders::read(binding).await {
            Ok(folders) => Some(folders),
            Err(AppleError::SignedOut) => return Err(Stop::Apple(AppleError::SignedOut)),
            Err(error) => {
                log::warn!(
                    "Could not read the Apple Music playlist folders; playlists keep their \
                     groups, and those of a folder are made at the next sync: {error}"
                );
                bump(&mut self.summary.failed_items, 1);
                None
            }
        };
        let next = self.next();
        let holding_id = next.holding_playlist_id.clone();
        let holding = playlists
            .iter()
            .find(|playlist| is_holding_playlist(playlist, holding_id.as_deref()))
            .cloned();
        next.holding_playlist_id = holding.as_ref().map(|playlist| playlist.id.clone());

        // An Apple playlist that comes in neither again nor for the first time is not read.
        let deleted = next.deleted_apple_playlists.clone();
        let read: Vec<String> = playlists
            .iter()
            .filter(|playlist| !deleted.contains(&playlist.id))
            .map(|playlist| playlist.id.clone())
            .collect();
        let answers: Vec<_> = stream::iter(read)
            .map(|id| async move {
                let songs = binding.read_library_playlist_songs(&id).await;
                (id, songs)
            })
            .buffered(PLAYLIST_READS)
            .collect()
            .await;
        let mut keys = SongKeys::of_songs(&songs);
        keys.note_entries(rune.iter().flat_map(|playlist| &playlist.entries));
        let mut tracks = HashMap::new();
        for (id, answer) in answers {
            match answer {
                Ok(songs) => {
                    let listed: AppleTracks = songs
                        .into_iter()
                        .filter_map(|song| Some((listed_track(&song)?, song)))
                        .collect();
                    for (track, song) in &listed {
                        keys.note(track, song.store_id());
                    }
                    tracks.insert(id, listed);
                }
                Err(error) => self.item_failed(error, "read the songs of a playlist")?,
            }
        }
        Ok(Seen {
            songs,
            keys,
            playlists,
            tracks,
            folders,
            holding,
        })
    }

    /// Syncs the playlists: those bound at the last sync, those Rune imported or brought in
    /// before that are not bound yet, those new on Apple, and those new in Rune.
    async fn sync_playlists(
        &mut self,
        seen: &mut Seen,
        rune: &[StoredPlaylist],
    ) -> Result<(), Stop> {
        let holding = seen.holding.as_ref().map(|playlist| playlist.id.clone());
        let apple: HashMap<String, LibraryPlaylist> = seen
            .playlists
            .iter()
            .filter(|playlist| Some(&playlist.id) != holding.as_ref())
            .map(|playlist| (playlist.id.clone(), playlist.clone()))
            .collect();
        let by_id: HashMap<&str, &StoredPlaylist> = rune
            .iter()
            .map(|playlist| (playlist.id.as_str(), playlist))
            .collect();

        let bases = mem::take(&mut self.next().playlists);

        let mut bound_apple = HashSet::new();
        let mut bound_rune = HashSet::new();
        for base in bases {
            bound_apple.insert(base.apple_id.clone());
            bound_rune.insert(base.rune_id.clone());
            match (apple.get(&base.apple_id), by_id.get(base.rune_id.as_str())) {
                (None, None) => {}
                (Some(_), None) => {
                    // Deleted in Rune: Apple's API cannot delete it, and it is not brought in
                    // again.
                    self.next()
                        .deleted_apple_playlists
                        .insert(base.apple_id.clone());
                    bump(&mut self.summary.local_only_deleted_playlists, 1);
                }
                (None, Some(playlist)) => {
                    self.apple_deleted(&base, playlist, &seen.keys).await?;
                }
                (Some(apple), Some(playlist)) => {
                    self.merge_playlist(Some(base.clone()), apple, playlist, seen)
                        .await?;
                }
            }
        }

        for playlist in rune {
            if bound_rune.contains(&playlist.id) {
                continue;
            }
            let Some(from) = playlist.imported_from.clone() else {
                continue;
            };
            bound_rune.insert(playlist.id.clone());
            if self.next().deleted_apple_playlists.contains(&from) || bound_apple.contains(&from) {
                continue;
            }
            bound_apple.insert(from.clone());
            match apple.get(&from) {
                Some(apple) => self.merge_playlist(None, apple, playlist, seen).await?,
                None => {
                    // Its Apple playlist is gone, and what Rune made of it since is not known:
                    // Rune keeps it as its own.
                    self.next().deleted_apple_playlists.insert(from);
                    bump(&mut self.summary.local_only_kept_playlists, 1);
                }
            }
        }

        let deleted = self.next().deleted_apple_playlists.clone();
        let new_on_apple: Vec<LibraryPlaylist> = seen
            .playlists
            .iter()
            .filter(|playlist| {
                Some(&playlist.id) != holding.as_ref()
                    && !bound_apple.contains(&playlist.id)
                    && !deleted.contains(&playlist.id)
            })
            .cloned()
            .collect();
        for playlist in &new_on_apple {
            self.bring_in(playlist, seen).await?;
        }

        for playlist in rune {
            if !bound_rune.contains(&playlist.id) && playlist.imported_from.is_none() {
                self.make_on_apple(playlist, seen).await?;
            }
        }
        Ok(())
    }

    /// A playlist bound at the last sync, `base`, was deleted on Apple: Rune deletes `playlist`
    /// too, unless Rune changed it since, which keeps it as Rune's own from now on.
    async fn apple_deleted(
        &mut self,
        base: &PlaylistBase,
        playlist: &StoredPlaylist,
        keys: &SongKeys,
    ) -> Result<(), Stop> {
        self.check()?;
        if base.unchanged(playlist, keys)
            && self
                .binding
                .rune_playlists
                .replace_if_unchanged(playlist.clone(), None)
                .await?
        {
            self.changed_rune = true;
            bump(&mut self.summary.playlists_removed, 1);
            return Ok(());
        }
        self.next()
            .deleted_apple_playlists
            .insert(base.apple_id.clone());
        bump(&mut self.summary.local_only_kept_playlists, 1);
        Ok(())
    }

    /// The group of the Apple playlist `apple`: its folder's, or, when the folders could not be
    /// read, `known`, which leaves the group as it is.
    fn apple_group(seen: &Seen, apple: &LibraryPlaylist, known: &str) -> String {
        match &seen.folders {
            Some(folders) => folders.group(&apple.id),
            None => known.to_owned(),
        }
    }

    /// Merges the Rune playlist `playlist` with the Apple playlist `apple` it is bound to, as
    /// `base` left them, or for the first time when it is None (see `merge::merge_tracks`), and
    /// notes the result for the next sync. A playlist whose songs could not be read is left as
    /// it is.
    async fn merge_playlist(
        &mut self,
        base: Option<PlaylistBase>,
        apple: &LibraryPlaylist,
        playlist: &StoredPlaylist,
        seen: &Seen,
    ) -> Result<(), Stop> {
        let Some(apple_tracks) = seen.tracks.get(&apple.id) else {
            // Synced next time; the base stays.
            if let Some(base) = base {
                self.next().playlists.push(base);
            }
            return Ok(());
        };
        let keys = &seen.keys;
        let apple_keys: Vec<String> = apple_tracks
            .iter()
            .map(|(track, _)| keys.key(track))
            .collect();
        let rune_keys = keys.of_entries(&playlist.entries);
        let can_edit = apple.can_append();
        let apple_name = playlist_name(apple).to_owned();
        let known_group = base
            .as_ref()
            .map_or(playlist.group.as_str(), |base| base.group.as_str());
        let apple_group = Self::apple_group(seen, apple, known_group);
        let merged = merge::merge_tracks(
            base.as_ref()
                .map(|base| (base.apple_tracks.as_slice(), base.rune_tracks.as_slice())),
            &apple_keys,
            &rune_keys,
            can_edit,
        );
        let name = merge::merge_field(
            base.as_ref()
                .map(|base| (base.name.as_str(), base.rune_name.as_str())),
            &apple_name,
            &playlist.name,
            None,
        );
        let group = merge::merge_field(
            base.as_ref()
                .map(|base| (base.group.as_str(), base.rune_group.as_str())),
            &apple_group,
            &playlist.group,
            Some(APPLE_MUSIC_PLAYLIST_GROUP),
        );

        let entries: Vec<StoredEntry> = merged
            .rune
            .iter()
            .map(|merged| match merged {
                Merged::Kept(at) => playlist.entries[*at].clone(),
                Merged::Pulled(at) => {
                    let (track, song) = &apple_tracks[*at];
                    StoredEntry {
                        occurrence: Uuid::new_v4().to_string(),
                        track: track.clone(),
                        about: track_about(track, SongRef::Library(song)),
                    }
                }
            })
            .collect();
        let merged_playlist = StoredPlaylist {
            name: if name == FieldMerge::TakeApple {
                apple_name.clone()
            } else {
                playlist.name.clone()
            },
            group: if group == FieldMerge::TakeApple {
                apple_group.clone()
            } else {
                playlist.group.clone()
            },
            entries,
            ..playlist.clone()
        };
        if merged_playlist != *playlist {
            self.check()?;
            if !self
                .binding
                .rune_playlists
                .replace_if_unchanged(playlist.clone(), Some(merged_playlist.clone()))
                .await?
            {
                // The user changed it meanwhile: the next sync merges that.
                log::info!(
                    "A Rune playlist changed during the Apple Music sync; it syncs next time"
                );
                bump(&mut self.summary.failed_items, 1);
                if let Some(base) = base {
                    self.next().playlists.push(base);
                }
                return Ok(());
            }
            self.changed_rune = true;
            bump(&mut self.summary.tracks_pulled, merged.pulled);
            bump(&mut self.summary.tracks_removed, merged.removed);
            if name == FieldMerge::TakeApple || group == FieldMerge::TakeApple {
                bump(&mut self.summary.playlists_updated, 1);
            }
        }
        if name == FieldMerge::Drift {
            bump(&mut self.summary.local_only_renames, 1);
        }
        if group == FieldMerge::Drift {
            bump(&mut self.summary.local_only_regroups, 1);
        }
        bump(&mut self.summary.local_only_removals, merged.local_removals);
        if merged.local_reorder {
            bump(&mut self.summary.local_only_reorders, 1);
        }
        bump(
            &mut self.summary.read_only_playlist_edits,
            merged.read_only_adds,
        );

        // What Rune added is appended on Apple; a song Apple has no id for stays in Rune.
        let mut apple_after = apple_keys;
        let mut unpushed: HashSet<usize> = HashSet::new();
        let mut pushing: Vec<(usize, TrackRef)> = Vec::new();
        for at in &merged.push {
            match track_ref(keys, &playlist.entries[*at].track) {
                Some(song) => pushing.push((*at, song)),
                None => bump(&mut self.summary.unsynced_tracks, 1),
            }
        }
        let refs: Vec<TrackRef> = pushing.iter().map(|(_, song)| song.clone()).collect();
        let pushed = self.append(&apple.id, &refs).await?;
        bump(&mut self.summary.tracks_pushed, pushed);
        for (at, _) in &pushing[..pushed] {
            apple_after.push(rune_keys[*at].clone());
        }
        unpushed.extend(pushing[pushed..].iter().map(|(at, _)| *at));
        // A song whose append failed is left out of Rune's songs as both sides hold them, so
        // the next sync counts it as added in Rune, and appends it.
        let rune_after: Vec<String> = merged
            .rune
            .iter()
            .filter_map(|merged| match merged {
                Merged::Kept(at) if unpushed.contains(at) => None,
                Merged::Kept(at) => Some(rune_keys[*at].clone()),
                Merged::Pulled(at) => Some(keys.key(&apple_tracks[*at].0)),
            })
            .collect();
        self.next().playlists.push(PlaylistBase {
            apple_id: apple.id.clone(),
            rune_id: playlist.id.clone(),
            name: apple_name,
            group: apple_group,
            rune_name: merged_playlist.name,
            rune_group: merged_playlist.group,
            can_edit,
            apple_tracks: apple_after,
            rune_tracks: rune_after,
        });
        Ok(())
    }

    /// Appends `songs` to the Apple playlist `id`, a batch at a time, and answers how many were
    /// appended: those of the batches before one that failed.
    async fn append(&mut self, id: &str, songs: &[TrackRef]) -> Result<usize, Stop> {
        let mut appended = 0;
        for batch in songs.chunks(PLAYLIST_TRACKS_BATCH) {
            self.check()?;
            match self.binding.append_to_library_playlist(id, batch).await {
                Ok(()) => appended += batch.len(),
                Err(error) => {
                    self.item_failed(error, "append songs to a playlist")?;
                    break;
                }
            }
        }
        Ok(appended)
    }

    /// Brings the Apple playlist `apple`, new since the last sync, into Rune, in the group of its
    /// folder.
    async fn bring_in(&mut self, apple: &LibraryPlaylist, seen: &Seen) -> Result<(), Stop> {
        let Some(apple_tracks) = seen.tracks.get(&apple.id) else {
            return Ok(());
        };
        let name = playlist_name(apple).to_owned();
        let group = Self::apple_group(seen, apple, APPLE_MUSIC_PLAYLIST_GROUP);
        let tracks = apple_tracks
            .iter()
            .map(|(track, song)| (track.clone(), track_about(track, SongRef::Library(song))))
            .collect();
        self.check()?;
        let Some(made) = self
            .binding
            .rune_playlists
            .bring_in(&name, &group, &apple.id, tracks)
            .await?
        else {
            // Brought in before and deleted in Rune since.
            self.next().deleted_apple_playlists.insert(apple.id.clone());
            return Ok(());
        };
        self.changed_rune = true;
        bump(&mut self.summary.playlists_pulled, 1);
        bump(&mut self.summary.tracks_pulled, made.entries.len());
        let tracks = seen.keys.of_entries(&made.entries);
        self.next().playlists.push(PlaylistBase {
            apple_id: apple.id.clone(),
            rune_id: made.id,
            name: name.clone(),
            group: group.clone(),
            rune_name: name,
            rune_group: group,
            can_edit: apple.can_append(),
            apple_tracks: tracks.clone(),
            rune_tracks: tracks,
        });
        Ok(())
    }

    /// Makes the Rune playlist `playlist`, new since the last sync, on Apple, in the folder of
    /// its group, with its songs that Apple has ids for, and binds the two.
    async fn make_on_apple(
        &mut self,
        playlist: &StoredPlaylist,
        seen: &mut Seen,
    ) -> Result<(), Stop> {
        let binding = self.binding;
        let parent = if folder_path(&playlist.group).is_empty() {
            None
        } else {
            let Some(folders) = seen.folders.as_mut() else {
                // Without the folders it would land in the wrong one: made next time.
                bump(&mut self.summary.failed_items, 1);
                return Ok(());
            };
            self.check()?;
            match folders.folder_for(binding, &playlist.group).await {
                Ok(parent) => parent,
                Err(error) => return self.item_failed(error, "make a playlist folder"),
            }
        };
        let keys = &seen.keys;
        let mut songs: Vec<(usize, TrackRef)> = Vec::new();
        for (at, entry) in playlist.entries.iter().enumerate() {
            match track_ref(keys, &entry.track) {
                Some(song) => songs.push((at, song)),
                None => bump(&mut self.summary.unsynced_tracks, 1),
            }
        }
        let refs: Vec<TrackRef> = songs.iter().map(|(_, song)| song.clone()).collect();
        self.check()?;
        let made = match binding
            .create_library_playlist(&playlist.name, None, parent.as_deref(), &refs)
            .await
        {
            Ok(made) => made,
            Err(error) => return self.item_failed(error, "make a playlist"),
        };
        bump(&mut self.summary.playlists_created, 1);
        // Bound at once, so a sync that stops now never makes it twice.
        if !binding.rune_playlists.link(&playlist.id, &made.id).await? {
            // Deleted in Rune meanwhile: it is not brought in.
            self.next().deleted_apple_playlists.insert(made.id);
            bump(
                &mut self.summary.tracks_pushed,
                refs.len().min(PLAYLIST_TRACKS_BATCH),
            );
            return Ok(());
        }
        self.changed_rune = true;
        let first = refs.len().min(PLAYLIST_TRACKS_BATCH);
        let pushed = first + self.append(&made.id, &refs[first..]).await?;
        bump(&mut self.summary.tracks_pushed, pushed);
        let rune_keys = keys.of_entries(&playlist.entries);
        let unpushed: HashSet<usize> = songs[pushed..].iter().map(|(at, _)| *at).collect();
        let apple_tracks = songs[..pushed]
            .iter()
            .map(|(at, _)| rune_keys[*at].clone())
            .collect();
        let rune_tracks = rune_keys
            .iter()
            .enumerate()
            .filter(|(at, _)| !unpushed.contains(at))
            .map(|(_, key)| key.clone())
            .collect();
        let group = if seen.folders.is_some() {
            playlist.group.clone()
        } else {
            APPLE_MUSIC_PLAYLIST_GROUP.to_owned()
        };
        self.next().playlists.push(PlaylistBase {
            apple_id: made.id,
            rune_id: playlist.id.clone(),
            name: playlist.name.clone(),
            group,
            rune_name: playlist.name.clone(),
            rune_group: playlist.group.clone(),
            can_edit: true,
            apple_tracks,
            rune_tracks,
        });
        Ok(())
    }

    /// Syncs the likes of the songs Apple has a rating of, Rune decided about, or the last sync
    /// saw liked (see `merge::like_action`). Apple has no list of liked songs, so the ratings
    /// are read of the library's songs, and of the catalog songs Rune names anywhere.
    async fn sync_likes(&mut self, seen: &Seen) -> Result<(), Stop> {
        let binding = self.binding;
        let keys = &seen.keys;
        let likes = binding.rune_likes.list().await?;
        let rune: HashMap<String, RuneLike> = rune_likes(&likes, keys);
        let base = self.next().likes.clone();

        let library_ids: Vec<String> = seen
            .songs
            .library_entries()
            .map(|(track, _)| track)
            .filter(|track| is_library_song_id(track))
            .map(str::to_owned)
            .collect();
        let mut named: BTreeSet<String> = rune.keys().cloned().collect();
        named.extend(base.iter().flatten().cloned());
        named.extend(
            seen.tracks
                .values()
                .flatten()
                .map(|(track, _)| keys.key(track)),
        );
        let rune_playlists = binding.rune_playlists.list().await?;
        named.extend(
            rune_playlists
                .iter()
                .flat_map(|playlist| keys.of_entries(&playlist.entries)),
        );
        named.extend(
            apple_music_held::mix_and_like_tracks(binding)
                .await
                .iter()
                .map(|track| keys.key(track)),
        );
        let catalog_ids: Vec<String> = named
            .iter()
            .filter_map(|key| keys.catalog_id(key))
            .map(str::to_owned)
            .collect();
        self.check()?;
        let (library_ratings, catalog_ratings) =
            match binding.song_ratings(&library_ids, &catalog_ids).await {
                Ok(ratings) => ratings,
                Err(error) => return self.item_failed(error, "read the likes"),
            };

        // How Apple rates each song read, with the ids of its likes, which an unlike removes.
        let mut apple: HashMap<String, (AppleRating, Vec<TrackRef>)> = HashMap::new();
        let mut rate = |key: String, value: Option<i8>, song: TrackRef| {
            let (rating, liked) = apple
                .entry(key)
                .or_insert((AppleRating::Unrated, Vec::new()));
            match value {
                Some(-1) => *rating = AppleRating::Disliked,
                Some(1) => {
                    if *rating != AppleRating::Disliked {
                        *rating = AppleRating::Liked;
                    }
                    liked.push(song);
                }
                _ => {}
            }
        };
        for id in &library_ids {
            rate(
                keys.key(id),
                library_ratings.get(id).copied(),
                TrackRef::library(id.clone()),
            );
        }
        for id in &catalog_ids {
            rate(
                catalog_track(id),
                catalog_ratings.get(id).copied(),
                TrackRef::catalog(id.clone()),
            );
        }

        let mut decided: BTreeSet<String> = rune.keys().cloned().collect();
        decided.extend(apple.keys().cloned());
        decided.extend(base.iter().flatten().cloned());
        let mut liked = BTreeSet::new();
        let mut in_rune: Vec<(String, Vec<String>, bool)> = Vec::new();
        for key in decided {
            let Some((rating, apple_likes)) = apple.get(&key) else {
                // Apple was not asked about it: it stays as the last sync left it.
                if base.as_ref().is_some_and(|base| base.contains(&key)) {
                    liked.insert(key);
                }
                continue;
            };
            let rune_like = rune.get(&key).copied().unwrap_or(RuneLike::Unknown);
            let action = merge::like_action(
                base.as_ref().map(|base| base.contains(&key)),
                rune_like,
                *rating,
            );
            let done = match action {
                LikeAction::Nothing => true,
                LikeAction::LikeInRune | LikeAction::UnlikeInRune => {
                    let like_keys = binding.like_keys(&keys.track(&key));
                    in_rune.push((key.clone(), like_keys, action == LikeAction::LikeInRune));
                    // Noted once Rune's likes are written, below.
                    continue;
                }
                LikeAction::LikeOnApple => {
                    let song = keys
                        .library_copy(&key)
                        .map(TrackRef::library)
                        .or_else(|| keys.catalog_id(&key).map(TrackRef::catalog));
                    match song {
                        Some(song) => {
                            self.check()?;
                            match binding.like_on_apple(&song).await {
                                Ok(()) => {
                                    bump(&mut self.summary.likes_pushed, 1);
                                    true
                                }
                                Err(error) => {
                                    self.item_failed(error, "like a song")?;
                                    false
                                }
                            }
                        }
                        None => {
                            bump(&mut self.summary.unsynced_tracks, 1);
                            false
                        }
                    }
                }
                LikeAction::UnlikeOnApple => {
                    let mut done = true;
                    for song in apple_likes {
                        self.check()?;
                        if let Err(error) = binding.remove_rating_on_apple(song).await {
                            self.item_failed(error, "unlike a song")?;
                            done = false;
                        }
                    }
                    if done {
                        bump(&mut self.summary.unlikes_pushed, 1);
                    }
                    done
                }
            };
            if merge::liked_after(action, done, rune_like, *rating) {
                liked.insert(key);
            }
        }
        if !in_rune.is_empty() {
            self.check()?;
            let changes = in_rune
                .iter()
                .map(|(_, like_keys, like)| (like_keys.clone(), *like))
                .collect();
            binding.rune_likes.set_many(changes).await?;
            self.changed_rune = true;
            for (key, _, like) in in_rune {
                if like {
                    bump(&mut self.summary.likes_pulled, 1);
                    liked.insert(key);
                } else {
                    bump(&mut self.summary.unlikes_pulled, 1);
                }
            }
        }
        self.next().likes = Some(liked);
        Ok(())
    }

    /// Appends to the playlist that holds them the catalog songs Rune's mixes and likes hold
    /// that are nowhere in the user's Apple Music: neither in the library nor in a playlist read,
    /// nor in that playlist. It is made, or found, only once there is a song for it.
    async fn hold_catalog_songs(&mut self, seen: &Seen) -> Result<(), Stop> {
        let binding = self.binding;
        let keys = &seen.keys;
        let holding = seen.holding.as_ref();
        let held: HashSet<String> = match holding {
            Some(holding) => match seen.tracks.get(&holding.id) {
                Some(tracks) => tracks.iter().map(|(track, _)| keys.key(track)).collect(),
                // Its songs could not be read: nothing is appended twice.
                None => return Ok(()),
            },
            None => HashSet::new(),
        };
        let elsewhere: HashSet<String> = seen
            .tracks
            .iter()
            .filter(|(id, _)| Some(*id) != holding.map(|holding| &holding.id))
            .flat_map(|(_, tracks)| tracks.iter().map(|(track, _)| keys.key(track)))
            .chain(
                self.next
                    .iter()
                    .flat_map(|next| &next.playlists)
                    .flat_map(|base| base.apple_tracks.iter().cloned()),
            )
            .collect();
        let mut seen_keys = HashSet::new();
        let wanted: Vec<TrackRef> = apple_music_held::mix_and_like_tracks(binding)
            .await
            .iter()
            .map(|track| keys.key(track))
            .filter(|key| {
                keys.library_copy(key).is_none()
                    && !elsewhere.contains(key)
                    && !held.contains(key)
                    && seen_keys.insert(key.clone())
            })
            .filter_map(|key| keys.catalog_id(&key).map(TrackRef::catalog))
            .collect();
        if wanted.is_empty() {
            return Ok(());
        }
        self.check()?;
        let pushed = match holding {
            Some(holding) => self.append(&holding.id, &wanted).await?,
            None => {
                let made = match binding
                    .create_library_playlist(
                        HOLDING_PLAYLIST_NAME,
                        Some(HOLDING_PLAYLIST_DESCRIPTION),
                        None,
                        &wanted,
                    )
                    .await
                {
                    Ok(made) => made,
                    Err(error) => {
                        return self.item_failed(error, "make the playlist of Rune's mixes");
                    }
                };
                self.next().holding_playlist_id = Some(made.id.clone());
                let first = wanted.len().min(PLAYLIST_TRACKS_BATCH);
                first + self.append(&made.id, &wanted[first..]).await?
            }
        };
        bump(&mut self.summary.holding_tracks_pushed, pushed);
        Ok(())
    }
}

/// The name of an Apple playlist; empty when Apple gives none.
fn playlist_name(playlist: &LibraryPlaylist) -> &str {
    playlist
        .attributes
        .as_ref()
        .and_then(|attributes| attributes.name.as_deref())
        .unwrap_or_default()
}

/// How Apple's API names the song of a Rune playlist's `track` when it is written to a playlist:
/// a library song the library holds by its library id, any other by its catalog id when it has
/// one, as a library song gone from the library by the catalog id its entry knew. None for a
/// song Apple has no id for, which is not written.
fn track_ref(keys: &SongKeys, track: &str) -> Option<TrackRef> {
    if is_library_song_id(track) && keys.in_library(track) {
        return Some(TrackRef::library(track));
    }
    keys.catalog_id(&keys.key(track)).map(TrackRef::catalog)
}

/// How Rune's likes stand for each song: the decision made last under any of its keys.
fn rune_likes(likes: &[StoredLike], keys: &SongKeys) -> HashMap<String, RuneLike> {
    likes
        .iter()
        .map(|like| {
            let state = if like.liked {
                RuneLike::Liked
            } else {
                RuneLike::Unliked
            };
            (keys.key(&like.id), state)
        })
        .collect()
}

/// Keeps, as what the first sync compares with, what an import brought in from Apple this time,
/// when no sync was made yet: the playlists `imported` names, bound as they came in, in the group
/// of Apple Music's playlists, which the first sync moves to their folders' groups, and, when the
/// likes were imported, Apple's likes `liked`, by track. What was imported earlier is joined by
/// the first sync instead (see `merge::merge_tracks`).
pub(crate) async fn note_import(
    binding: &AppleMusicBinding,
    imported: &[LibraryPlaylist],
    liked: Option<&[String]>,
) {
    if imported.is_empty() && liked.is_none() {
        return;
    }
    match state::read(binding).await {
        Ok(None) => {}
        Ok(Some(_)) => return,
        Err(error) => {
            log::warn!("Could not note what the Apple Music import brought in: {error:#}");
            return;
        }
    }
    let Ok(rune) = binding.rune_playlists.list().await else {
        return;
    };
    let mut keys = binding
        .known_songs()
        .map(|songs| SongKeys::of_songs(&songs))
        .unwrap_or_default();
    keys.note_entries(rune.iter().flat_map(|playlist| &playlist.entries));
    let imported: HashMap<&str, &LibraryPlaylist> = imported
        .iter()
        .map(|playlist| (playlist.id.as_str(), playlist))
        .collect();
    let playlists = rune
        .iter()
        .filter_map(|playlist| {
            let apple = imported.get(playlist.imported_from.as_deref()?)?;
            let tracks = keys.of_entries(&playlist.entries);
            Some(PlaylistBase {
                apple_id: apple.id.clone(),
                rune_id: playlist.id.clone(),
                name: playlist.name.clone(),
                group: playlist.group.clone(),
                rune_name: playlist.name.clone(),
                rune_group: playlist.group.clone(),
                can_edit: apple.can_append(),
                apple_tracks: tracks.clone(),
                rune_tracks: tracks,
            })
        })
        .collect();
    let state = SyncState {
        likes: liked.map(|liked| liked.iter().map(|track| keys.key(track)).collect()),
        playlists,
        ..SyncState::default()
    };
    if let Err(error) = state::write(binding, &state).await {
        log::warn!("Could not note what the Apple Music import brought in: {error:#}");
    }
}

/// What a binding holds of its syncs: the one under way, and the lock a sync and an import
/// take, so neither runs beside the other.
#[derive(Default)]
pub(crate) struct SyncSlot {
    pub(crate) lock: tokio::sync::Mutex<()>,
    pub(crate) running: Mutex<Option<Running>>,
}
