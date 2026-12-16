//! Syncs an Apple Music library's Rune likes and playlists with the user's Apple Music account,
//! when the user asks for it, as far as Apple's API lets them be written:
//!
//! - Likes go both ways, those of catalog songs too: a song liked or unliked on one side since
//!   the last sync is liked or unliked on the other, and Rune wins where both changed. A dislike
//!   on Apple is never written over: a like Rune has of such a song stays in Rune.
//! - Playlists go both ways: an Apple playlist new since the last sync comes into Rune, in the
//!   group of its folder (see `folders`), and a Rune playlist is made on Apple in the folder of
//!   its group. The songs of a playlist bound on both sides are merged (see
//!   `merge::merge_tracks`): what Apple added, removed or moved comes into Rune, and what Rune
//!   added is appended on Apple. Apple's API cannot remove songs from a playlist, move them,
//!   rename a playlist, move it to another folder or delete it, so such a change of Rune's stays
//!   in Rune, and the sync counts it as drift for the user to be told. A playlist deleted on
//!   Apple, as Apple confirms on its own, is deleted in Rune, unless Rune changed it since the
//!   last sync, which keeps it as Rune's own; one deleted in Rune is not brought in again. Apple
//!   moving songs is followed only while Rune holds a playlist as Apple did at the last sync:
//!   once Rune moved or removed some, it keeps its own order and takes only what Apple added or
//!   removed. A playlist Apple answers empty while it held songs is believed only when the next
//!   sync reads it empty again, and one Apple no longer lists is deleted only when the next sync
//!   finds it missing again and Apple answers 404 for it. A song appended counts as Apple's once
//!   a read shows it, however many syncs later: a song Apple shows late, that the user removed
//!   in Rune meanwhile, stays removed.
//! - When the user lets mixes sync (see `settings`), the catalog songs Rune's mixes play that are
//!   nowhere in the user's Apple Music, neither in the library nor in a playlist, are appended to
//!   a playlist Rune makes to hold them (see `HOLDING_PLAYLIST_NAME`), which Rune never lists
//!   among its own playlists nor among the library's songs. A like is never a reason for a song
//!   to go to it, as a like goes to Apple as a like; a liked song a mix plays goes with the mix.
//!
//! What each side held after the last sync is kept beside Rune's playlists (see `state`). Nothing
//! is added to the Apple library itself. A sync reads the library's lists afresh first, and runs
//! one at a time per library, a sync asked for while one runs waiting for its answer, and never
//! while what comes in once from Apple is imported (see `apple_music_import`). A change of the
//! sign-in stops it, without keeping what it saw, but for the writes that may not be made twice,
//! each noted before it is sent (see `SyncRun::note_request`); another account signed in since
//! the last sync sets what that sync saw aside (see `state::AccountMark`), and while the ids
//! cannot tell which account the library is of, nothing the account would decide is changed. A
//! sync that fails keeps what it did, and the base of what it did not reach as it was; a state it
//! cannot read stops it, and is left as it is. A playlist asked of Apple without an answer is
//! never asked for again, until Apple refuses it or lists what it made (see `claim_unanswered`),
//! and songs whose append may have been made are never sent again (see
//! `PlaylistBase::appended`); so it is of each write that may not be made twice.

mod folders;
mod merge;
pub(crate) mod settings;
pub(crate) mod state;
#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use apple_music::PLAYLIST_TRACKS_BATCH;
use apple_music::models::{LibraryPlaylist, LibrarySong, TrackRef};
use futures::future::{BoxFuture, Shared};
use futures::{FutureExt, StreamExt, stream};
use uuid::Uuid;

use crate::apple_music_account;
use crate::apple_music_binding::{
    AppleError, AppleMusicBinding, AppleSongs, AppleWriter, SongRef, Tokens, catalog_track,
    is_library_song_id, listed_track,
};
use crate::apple_music_held;
use crate::apple_music_translate::{APPLE_MUSIC_PLAYLIST_GROUP, track_about};
use crate::messages::{
    AppleMusicSyncFailure, AppleMusicSyncProgressUpdated, AppleMusicSyncSummary,
    MAX_FAILED_ITEM_DETAILS,
};
use crate::service::rune_likes::StoredLike;
use crate::service::rune_playlists::{StoredEntry, StoredPlaylist, TrackAbout};
use crate::utils::Broadcaster;

use folders::{Folders, folder_path};
use merge::{AppleRating, FieldMerge, LikeAction, Merged, RuneLike};
use state::{
    AskedUnder, FolderAsk, Merging, PendingCreate, PlaylistBase, SongKeys, SyncState, TokenHash,
    Verdict,
};

/// The name of the playlist Rune makes on Apple to hold the catalog songs its mixes play.
pub(crate) const HOLDING_PLAYLIST_NAME: &str = "Rune Mixes";

/// The description of the playlist Rune makes on Apple to hold the catalog songs its mixes play,
/// which tells it from a playlist of the user's of the same name.
pub(crate) const HOLDING_PLAYLIST_DESCRIPTION: &str =
    "Managed by Rune for catalog tracks used in Rune mixes.";

/// The description the playlist was first made with while this sync was written, before it held
/// the songs of mixes alone; it still tells the playlist, at no cost.
const EARLIER_HOLDING_PLAYLIST_DESCRIPTION: &str =
    "Managed by Rune for catalog tracks used in Rune mixes and likes.";

/// How many Apple playlists have their songs read at once.
const PLAYLIST_READS: usize = 4;

/// How a sync ended: why it failed, if it did, and what it changed.
#[cfg(test)]
pub(crate) type Outcome = (Option<AppleMusicSyncFailure>, AppleMusicSyncSummary);

/// How a sync ended, with the technical reason of its failure.
#[derive(Clone, Debug)]
pub(crate) struct SyncEnd {
    pub(crate) failure: Option<AppleMusicSyncFailure>,
    /// The reason of `failure`, in English and holding no token, at most `MAX_FAILURE_DETAIL_LEN`
    /// characters; None when the sync did not fail, or was interrupted.
    pub(crate) detail: Option<String>,
    pub(crate) summary: AppleMusicSyncSummary,
}

/// The sync of a library under way, which a sync asked for meanwhile waits for, by the number
/// it was started under.
pub(crate) type Running = (u64, Shared<BoxFuture<'static, SyncEnd>>);

/// The most characters of the reason a sync failed.
pub(crate) const MAX_FAILURE_DETAIL_LEN: usize = 1000;

/// Where the progress of the playlists bound or imported before ends, and that of those new on
/// either side begins.
const PLAYLISTS_BOUND_END: f64 = 0.58;

/// The progress range of appending the songs of mixes, the only append whose progress is told.
const MIXES_PROGRESS: (f64, f64) = (0.90, 0.97);

/// The most characters of the reason an item was not synced.
const MAX_FAILED_ITEM_DETAIL_LEN: usize = 300;

/// The fewest time between two progress signals of a sync within a phase.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// The most progress a sync sends: the end is told by its answer.
const PROGRESS_CEILING: f64 = 0.99;

/// `text` cut to at most `max` characters.
pub(crate) fn truncated(text: String, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => text[..end].to_owned(),
        None => text,
    }
}

/// When a sync sends its progress: never lower than before, not twice within
/// `PROGRESS_INTERVAL` in one phase, and at once when a phase begins.
#[derive(Debug, Default)]
struct Throttle {
    /// When the last signal was sent, its value, and the start of its phase.
    sent: Option<(Instant, f64, f64)>,
}

impl Throttle {
    /// Whether a signal of `value`, in the phase that begins at `phase`, is sent at `now`.
    fn admit(&mut self, now: Instant, phase: f64, value: f64) -> bool {
        if let Some((at, last, last_phase)) = self.sent {
            if value <= last {
                return false;
            }
            if phase == last_phase && now.saturating_duration_since(at) < PROGRESS_INTERVAL {
                return false;
            }
        }
        self.sent = Some((now, value, phase));
        true
    }
}

/// Tells how far a sync is, when it was asked for by the record of a library.
struct Progress {
    record_id: Option<String>,
    broadcaster: Arc<dyn Broadcaster>,
    throttle: Mutex<Throttle>,
}

impl Progress {
    fn new(record_id: Option<String>, broadcaster: Arc<dyn Broadcaster>) -> Self {
        Self {
            record_id,
            broadcaster,
            throttle: Mutex::new(Throttle::default()),
        }
    }

    /// Tells that `done` of `total` items of the phase from `start` to `end` are done.
    fn report(&self, start: f64, end: f64, done: usize, total: usize) {
        let Some(record_id) = &self.record_id else {
            return;
        };
        let part = if total == 0 {
            0.0
        } else {
            (done as f64 / total as f64).clamp(0.0, 1.0)
        };
        let value = (start + (end - start) * part).min(PROGRESS_CEILING);
        let admitted = self
            .throttle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .admit(Instant::now(), start, value);
        if admitted {
            self.broadcaster.broadcast(&AppleMusicSyncProgressUpdated {
                library_id: record_id.clone(),
                progress: value,
            });
        }
    }

    /// Tells that the sync has reached `value`.
    fn reach(&self, value: f64) {
        self.report(value, value, 1, 1);
    }
}

/// The syncs started, which numbers them.
static SYNCS: AtomicU64 = AtomicU64::new(0);

/// Whether `playlist` is the one Rune holds the catalog songs its mixes play in: the one
/// `holding` names, or else one Rune can append to with its name and description, as one made by
/// a sync whose state was lost. Every read of the user's playlists leaves it out.
pub(crate) fn is_holding_playlist(playlist: &LibraryPlaylist, holding: Option<&str>) -> bool {
    if holding == Some(playlist.id.as_str()) {
        return true;
    }
    let Some(attributes) = &playlist.attributes else {
        return false;
    };
    playlist.can_append()
        && attributes.name.as_deref() == Some(HOLDING_PLAYLIST_NAME)
        && attributes
            .description
            .as_ref()
            .and_then(|description| description.standard.as_deref())
            .is_some_and(|description| {
                description == HOLDING_PLAYLIST_DESCRIPTION
                    || description == EARLIER_HOLDING_PLAYLIST_DESCRIPTION
            })
}

/// The id of the playlist that holds the catalog songs Rune's mixes play, as the last
/// sync noted it; None when none was noted, or the state cannot be read.
pub(crate) async fn holding_playlist_id(binding: &AppleMusicBinding) -> Option<String> {
    match state::read(binding).await {
        Ok(state) => state.and_then(|state| state.holding_playlist_id),
        Err(error) => {
            log::warn!("Could not read the Apple Music sync state: {error:#}");
            None
        }
    }
}

/// Clears the sync of a library under way when its task ends, however it ends, so a sync that
/// panicked does not answer every later one.
struct Finished {
    binding: Arc<AppleMusicBinding>,
    number: u64,
}

impl Drop for Finished {
    fn drop(&mut self) {
        let mut running = self
            .binding
            .sync
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if running.as_ref().is_some_and(|(at, _)| *at == self.number) {
            *running = None;
        }
    }
}

/// Syncs the library of `binding` with the user's Apple Music account, or waits for the sync
/// under way, and answers how it ended. The sync runs on a task of its own, so it ends as it
/// began even when the caller stops waiting. The hub itself asks `sync_for`; this answers the
/// tests, which do not need the reason.
#[cfg(test)]
pub(crate) async fn sync(binding: &Arc<AppleMusicBinding>) -> Outcome {
    let end = sync_for(binding, None).await;
    (end.failure, end.summary)
}

/// Like `sync`, and tells the progress of the sync it starts as that of the library of the record
/// `record_id`, if one is given, and the technical reason when it failed. A sync that waits for
/// one under way tells nothing: the one under way does.
pub(crate) async fn sync_for(
    binding: &Arc<AppleMusicBinding>,
    record_id: Option<String>,
) -> SyncEnd {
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
                let finished = Finished {
                    binding: Arc::clone(binding),
                    number,
                };
                let progress = Progress::new(record_id, binding.covers.broadcaster.clone());
                let handle = tokio::spawn(async move {
                    let finished = finished;
                    run(&finished.binding, &progress).await
                });
                let shared = async move {
                    handle.await.unwrap_or_else(|error| {
                        log::error!("The Apple Music sync stopped unexpectedly: {error}");
                        SyncEnd {
                            failure: Some(AppleMusicSyncFailure::UnexpectedResponse),
                            detail: Some(truncated(
                                format!("the sync task stopped unexpectedly: {error}"),
                                MAX_FAILURE_DETAIL_LEN,
                            )),
                            summary: AppleMusicSyncSummary::default(),
                        }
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

/// A take-back of the note of a write Apple refused, applied to a sync state (see
/// `SyncRun::take_back`).
type TakeBack = Box<dyn Fn(&mut SyncState) + Send + Sync>;

/// Runs one sync, with no other sync or import of the library under way.
async fn run(binding: &AppleMusicBinding, progress: &Progress) -> SyncEnd {
    let _alone = binding.sync.lock.lock().await;
    progress.reach(0.0);
    // The tokens after the changes they were taken under: should another sign in meanwhile, the
    // changes tell.
    let changes = binding.token_changes();
    let tokens = binding.tokens_now();
    let mut sync = SyncRun {
        binding,
        changes,
        writer: tokens.as_ref().map(|tokens| binding.writer(tokens)),
        tokens,
        summary: AppleMusicSyncSummary::default(),
        progress,
        changed_rune: false,
        wrote: false,
        take_backs_failed: Vec::new(),
        next: None,
        unsure: false,
        songs_unread: false,
        likes_synced: false,
        account_ids: None,
    };
    // A sync the sign-in changed under is told as interrupted, however far it went and however
    // it failed: one that ended before the change was seen, or one whose write was refused as
    // the sign-in changed, did not sync the account signed in now. The sign-in is checked once
    // here, so the sync cannot pass one check and fail a later one: a change after it is told by
    // the write of the state, which is made under that sign-in alone.
    let mut result = sync.run().await;
    if sync.check().is_err() {
        result = Err(Stop::Interrupted);
    }
    // What was done is kept: all of it once the sync ended, and what it changed on either side
    // when it stopped, with the base of what it did not reach as it was. Nothing is kept when the
    // sign-in changed, as what was seen may be of two accounts, nor when the account could not be
    // told, nor when nothing was changed.
    progress.reach(0.97);
    let mut kept = false;
    if (result.is_ok() || sync.wrote)
        && !sync.unsure
        && !matches!(result, Err(Stop::Interrupted))
        && let Some(next) = &mut sync.next
    {
        next.synced |= result.is_ok();
        match state::write_under(binding, next, sync.changes).await {
            // A playlist noted as removed in Rune is needed no more once the state kept notes it
            // as deleted in Rune itself: not before, as one Apple leaves out of its list for a
            // while drops its base without being noted so.
            Ok(true) => {
                kept = true;
                let deleted = next.deleted_apple_playlists.clone();
                if let Err(error) = binding
                    .rune_playlists
                    .forget_removed_imports(move |from| !deleted.contains(from))
                    .await
                {
                    log::warn!("Could not forget the Rune playlists noted as removed: {error:#}");
                }
            }
            // Another signed in as it waited to be kept: it is not, and the sync did not end.
            Ok(false) => result = Err(Stop::Interrupted),
            Err(error) => {
                log::warn!("Could not keep what the Apple Music sync did: {error:#}");
                if result.is_ok() {
                    sync.finish();
                    return SyncEnd {
                        failure: Some(AppleMusicSyncFailure::LocalRecordsUnavailable),
                        detail: Some(truncated(
                            format!("could not keep what the sync did: {error:#}"),
                            MAX_FAILURE_DETAIL_LEN,
                        )),
                        summary: sync.summary,
                    };
                }
            }
        }
    }
    // Unless all that was kept, the take-backs that failed are made alone: a write Apple refused
    // is never left noted as sent.
    if !kept && !sync.take_backs_failed.is_empty() {
        let taken_back = async {
            let mut on_disk = state::read(binding).await?.unwrap_or_default();
            for take_back in &sync.take_backs_failed {
                take_back(&mut on_disk);
            }
            state::write(binding, &on_disk).await
        }
        .await;
        if let Err(error) = taken_back {
            log::warn!("Could not take back the note of a write Apple refused: {error:#}");
        }
    }
    // The ids of the account the records are used by now, read under the sign-in it began
    // under, once it ended.
    if result.is_ok()
        && let Some((songs, playlists)) = sync.account_ids.take()
    {
        apple_music_account::note(binding, sync.changes, songs, playlists).await;
    }
    sync.finish();
    let (failure, detail) = match result.err() {
        None => (None, None),
        Some(stop) => {
            let (failure, detail) = match stop {
                Stop::Apple(error) => {
                    log::warn!("The Apple Music sync stopped: {error}");
                    let failure = match &error {
                        AppleError::SignedOut => AppleMusicSyncFailure::SignInRequired,
                        AppleError::Refused => AppleMusicSyncFailure::Refused,
                        AppleError::Unavailable(_) => AppleMusicSyncFailure::Unavailable,
                        _ => AppleMusicSyncFailure::UnexpectedResponse,
                    };
                    (failure, Some(error.to_string()))
                }
                Stop::Local(error) => {
                    log::warn!("The Apple Music sync stopped: {error:#}");
                    (
                        AppleMusicSyncFailure::LocalRecordsUnavailable,
                        Some(format!("{error:#}")),
                    )
                }
                Stop::Interrupted if !binding.is_signed_in() => (
                    AppleMusicSyncFailure::SignInRequired,
                    Some(AppleError::SignedOut.to_string()),
                ),
                Stop::Interrupted => {
                    log::info!("The Apple Music sync stopped: the sign-in changed");
                    (AppleMusicSyncFailure::Interrupted, None)
                }
            };
            (Some(failure), detail)
        }
    };
    SyncEnd {
        failure,
        detail: detail.map(|detail| truncated(detail, MAX_FAILURE_DETAIL_LEN)),
        summary: sync.summary,
    }
}

/// The songs of an Apple playlist, each with its track, as read.
type AppleTracks = Vec<(String, LibrarySong)>;

/// Adds `by` to a count of the summary, which stays at its largest value rather than wrap.
fn bump(count: &mut u32, by: usize) {
    *count = count.saturating_add(u32::try_from(by).unwrap_or(u32::MAX));
}

/// The group an Apple playlist made for a Rune playlist of `group` is in: that of Apple Music's
/// playlists for one made in the root folder, else that of the folder it was made in, which a
/// group names however it is spaced (see `folders::folder_path`).
fn apple_group_of(group: &str) -> String {
    let path: Vec<String> = folder_path(group).into_iter().map(str::to_owned).collect();
    folders::group_of(&path)
}

/// One sync, as it goes.
struct SyncRun<'a> {
    binding: &'a AppleMusicBinding,
    /// The changes of the sign-in when the sync began (see `AppleMusicBinding::token_changes`).
    changes: u64,
    /// The tokens of the sign-in when the sync began, taken after `changes`, which a request to
    /// make a playlist is sent with alone: should another sign in meanwhile, `changes` tells.
    tokens: Option<Tokens>,
    /// What writes to Apple for the sign-in of `tokens` alone: every write of the sync goes
    /// through it, so none is sent once another signed in.
    writer: Option<AppleWriter<'a>>,
    summary: AppleMusicSyncSummary,
    /// Tells how far the sync is.
    progress: &'a Progress,
    /// Whether Rune's playlists or likes were changed, which the lists that show them reload for.
    changed_rune: bool,
    /// Whether anything was written to Apple or to Rune, which the state must then note.
    wrote: bool,
    /// The take-backs of notes of writes Apple refused that could not be made on disk, made
    /// again as the sync ends, however it ends: else such a write stays noted as sent, never to
    /// be sent again. Only they are, not what else the sync noted, which a sync that stopped does
    /// not keep (see `run`).
    take_backs_failed: Vec<TakeBack>,
    /// What the next sync compares with, once the last one's was read: what was done is noted
    /// as it is done, and what was not reached stays as it was.
    next: Option<SyncState>,
    /// Whether the library read empty though it held songs at the last sync, which a sync does
    /// not sync likes nor the songs of mixes on.
    unsure: bool,
    /// Whether the library's own list of songs read empty though it gave songs at the last sync
    /// (see `SyncState::library_read_empty`): what Apple has of its playlists comes into Rune,
    /// but nothing is written to Apple, and the likes and the songs of mixes are not synced, as
    /// a song's library id is needed for each.
    songs_unread: bool,
    /// Whether every like was synced, and every like an import noted is in Rune or was asked of
    /// Apple, which ends the import of the likes (see `sync_likes`).
    likes_synced: bool,
    /// The ids of the library's songs and playlists, as read once the account was told, which
    /// are kept beside the records once the sync is kept (see `apple_music_account::note`).
    account_ids: Option<(Vec<String>, Vec<String>)>,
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

impl Seen {
    /// Whether `playlist` is the one that holds the catalog songs Rune's mixes play, or
    /// one like it.
    fn holds(&self, playlist: &LibraryPlaylist) -> bool {
        is_holding_playlist(
            playlist,
            self.holding.as_ref().map(|holding| holding.id.as_str()),
        )
    }
}

impl<'a> SyncRun<'a> {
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
        self.skipped(format!(
            "could not {what}, trying again at the next sync: {error}"
        ));
        Ok(())
    }

    /// Counts one item that was not synced, tried again at the next sync, and keeps `detail`, in
    /// English and holding no token, to tell why: at most `MAX_FAILED_ITEM_DETAILS` are kept, the
    /// rest only counted, so the kept ones and the omitted ones always add up to `failed_items`.
    fn skipped(&mut self, detail: String) {
        let detail = truncated(detail, MAX_FAILED_ITEM_DETAIL_LEN);
        log::warn!("The Apple Music sync {detail}");
        bump(&mut self.summary.failed_items, 1);
        if self.summary.failed_item_details.len() < MAX_FAILED_ITEM_DETAILS {
            self.summary.failed_item_details.push(detail);
        } else {
            bump(&mut self.summary.failed_item_details_omitted, 1);
        }
    }

    fn next(&mut self) -> &mut SyncState {
        self.next.get_or_insert_with(SyncState::default)
    }

    /// Notes `base` as what both sides hold of its playlists, in place of what was noted of
    /// either.
    fn put_base(&mut self, base: PlaylistBase) {
        debug_assert!(
            base.knows_occurrences(),
            "a base notes the occurrence of each of its entries: {base:?}"
        );
        let bases = &mut self.next().playlists;
        bases.retain(|kept| kept.apple_id != base.apple_id && kept.rune_id != base.rune_id);
        bases.push(base);
    }

    /// Forgets the request to make the Rune playlist `rune_id` on Apple once a base of the
    /// playlist is kept.
    fn forget_create_once_based(&mut self, rune_id: &str) {
        let next = self.next();
        if next.playlists.iter().any(|base| base.rune_id == rune_id) {
            next.pending_creates
                .retain(|create| create.rune_id != rune_id);
        }
    }

    /// Forgets what was noted of the Apple playlist `apple_id`.
    fn drop_base(&mut self, apple_id: &str) {
        let next = self.next();
        next.playlists.retain(|base| base.apple_id != apple_id);
        next.pending_empty.remove(apple_id);
        next.pending_deletes.remove(apple_id);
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
                    "the Rune records a removed library left were not taken over yet".to_owned(),
                )));
            }
        }
        self.check()?;
        let songs = binding.refresh_for_sync().await.map_err(Stop::Apple)?;
        // How many songs the library's own list gave at the read this sync made, under the
        // sign-in it began under: never what another read counted.
        let own = songs.library_read();
        apple_music_held::refresh(binding)
            .await
            .map_err(Stop::Apple)?;
        let songs = binding.kept_songs().await.unwrap_or(songs);
        self.check()?;
        self.progress.reach(0.15);

        self.next = Some(state::read(binding).await?.unwrap_or_default());
        let rune = binding.rune_playlists.list().await?;
        self.take_merges_made(&rune);
        let mut seen = self.see(songs, own, &rune).await?;
        self.check()?;
        // The state of another account set aside is kept whole before anything is written: the
        // notes of the writes this sync sends are laid over the state on disk (see
        // `note_request`), which would else be the account before's, and tell it to be this one's.
        if self.summary.account_changed {
            self.keep_progress().await?;
        }
        if let Some(next) = &mut self.next {
            next.name_songs_by(&seen.keys);
        }
        // While it cannot be told which account the library is of, or it reads empty, nothing is
        // changed on either side, nor noted: whatever this sync brought in or noted would tell
        // the account at the next one.
        if self.unsure {
            self.skipped(
                "skipped the whole sync: the Apple Music library read empty, or cannot be told \
                 to be of the account the last sync was of; it syncs next time"
                    .to_owned(),
            );
            return Ok(());
        }
        self.account_ids = Some((
            apple_music_account::library_song_ids(&seen.songs).collect(),
            seen.playlists
                .iter()
                .map(|playlist| playlist.id.clone())
                .collect(),
        ));

        self.sync_playlists(&mut seen, &rune).await?;
        if self.songs_unread {
            self.skipped(
                "skipped the likes and the songs of mixes: the Apple Music library songs read \
                 empty though the library held songs; they sync next time"
                    .to_owned(),
            );
        } else {
            self.sync_likes(&seen).await?;
            self.hold_catalog_songs(&seen).await?;
        }
        self.check()?;

        // Noted under the sign-in the sync began under alone: one noted as another signs in
        // would skip that one's import.
        if !binding.rune_playlists.imported().await
            && !binding
                .rune_playlists
                .mark_imported_fenced(binding.fence(self.changes))
                .await?
        {
            return Err(Stop::Interrupted);
        }
        if self.likes_synced
            && !binding.rune_likes.imported().await
            && !binding
                .rune_likes
                .mark_imported_fenced(binding.fence(self.changes))
                .await?
        {
            return Err(Stop::Interrupted);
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
        let mut noted = self.binding.rune_playlists.noted_imports().await;
        noted.extend(
            self.binding
                .rune_playlists
                .removed_imports()
                .await
                .unwrap_or_default(),
        );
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

    /// Tells which account the state is of, as to the library that holds `songs` and `playlists`
    /// (see `SyncState::owner`, the one place that tells it). Of another one, what the last sync
    /// saw is set aside: the library was signed in to another Apple ID since, and both sides are
    /// joined as at a first sync, which removes nothing from Rune. When it cannot be told, or a
    /// library that held anything reads empty, nothing is synced. Else the sign-in and the mark
    /// of the account signed in now are noted. `own` is how many songs the library's own list
    /// gave at the read of `songs`, if that read counted them.
    fn check_account(
        &mut self,
        songs: &SongKeys,
        playlists: &[LibraryPlaylist],
        own: Option<usize>,
    ) {
        let library: HashSet<&str> = songs.library_songs().collect();
        let listed: HashSet<&str> = playlists
            .iter()
            .map(|playlist| playlist.id.as_str())
            .collect();
        let hash = self.token_hash();
        let next = self.next();
        let verdict = next.owner(hash.as_ref(), &library, &listed);
        // Apple answers an empty library for a while, as when it makes the library consistent
        // again: one that held anything before, of this account, is not believed empty. One
        // that held nothing is empty indeed: its mark, empty and whole, is noted, so what this
        // sync makes on Apple tells its account later.
        let read_empty = library.is_empty()
            && listed.is_empty()
            && verdict != Verdict::Another
            && next
                .known_account()
                .is_some_and(|account| !account.is_empty());
        if verdict == Verdict::Unknown || read_empty {
            // What the state holds stays as it is, and nothing is deleted, unliked nor written
            // to Apple, until a sync can tell.
            log::warn!(
                "The Apple Music library reads empty, or cannot be told to be of the account \
                 the last sync was of; this sync changes nothing that the account would decide"
            );
            self.unsure = true;
            return;
        }
        let mark = state::AccountMark::of(library.iter().copied(), listed.iter().copied());
        let other = verdict == Verdict::Another;
        if other {
            log::info!(
                "The Apple Music library is signed in to another account than at the last sync; \
                 this sync joins both sides as a first one does"
            );
            // What was asked of Apple and not heard back about may be of this account, unless
            // the library it was asked of tells another one.
            *next = next.set_aside(hash.as_ref(), &library, &listed);
            self.summary.account_changed = true;
        }
        // The library's own list of songs read empty though it gave songs at the last sync, as
        // it does for a while too, whatever the playlists hold: the mark stays, and the likes,
        // the songs of mixes and what is written to Apple are left to a sync that reads the
        // songs. Read empty again, the library is believed empty.
        let next = self.next();
        next.token_hash = hash;
        if !other && own == Some(0) && next.library_songs && !next.library_read_empty {
            next.library_read_empty = true;
            self.songs_unread = true;
            return;
        }
        next.library_read_empty = false;
        if let Some(own) = own {
            next.library_songs = own > 0;
        }
        next.account = Some(mark);
    }

    /// Reads what the sync needs of the user's Apple Music besides the likes: the playlists,
    /// their folders and their songs.
    async fn see(
        &mut self,
        songs: Arc<AppleSongs>,
        own: Option<usize>,
        rune: &[StoredPlaylist],
    ) -> Result<Seen, Stop> {
        let binding = self.binding;
        let playlists = binding
            .read_library_playlists()
            .await
            .map_err(Stop::Apple)?;
        let mut keys = SongKeys::of_songs(&songs);
        self.check_account(&keys, &playlists, own);
        self.note_deleted_imports(rune).await;
        let folders = match Folders::read(binding).await {
            Ok(folders) => {
                // A folder asked for that Apple lists is made, and is the group's from now on.
                self.next()
                    .folders_asked
                    .retain(|ask| folders.folder_of(&ask.group).is_none());
                Some(folders)
            }
            Err(AppleError::SignedOut) => return Err(Stop::Apple(AppleError::SignedOut)),
            Err(error) => {
                self.skipped(format!(
                    "could not read the playlist folders; playlists keep their groups, and \
                     those of a folder are made at the next sync: {error}"
                ));
                None
            }
        };
        let next = self.next();
        let holding_id = next.holding_playlist_id.clone();
        let holding = playlists
            .iter()
            .find(|playlist| holding_id.as_deref() == Some(playlist.id.as_str()))
            .or_else(|| {
                playlists
                    .iter()
                    .find(|playlist| is_holding_playlist(playlist, None))
            })
            .cloned();
        // One asked for without an answer is listed at last.
        if holding.is_some() {
            next.holding_asked = None;
        }
        // One noted that Apple does not list this time is kept, until Apple answers 404 for it
        // (see `hold_catalog_songs`).
        next.holding_playlist_id = holding
            .as_ref()
            .map(|playlist| playlist.id.clone())
            .or(holding_id);

        // An Apple playlist that comes in neither again nor for the first time is not read, nor
        // the one that holds the songs of Rune's mixes, unless mixes sync (see `settings`): then
        // the songs of every playlist on Apple tell which songs of mixes Apple holds already.
        let deleted = next.deleted_apple_playlists.clone();
        let holding_id = holding.as_ref().map(|holding| holding.id.clone());
        let sync_mixes = settings::sync_mixes(binding).await;
        let read: Vec<String> = playlists
            .iter()
            .filter(|playlist| {
                sync_mixes
                    || (!deleted.contains(&playlist.id)
                        && holding_id.as_ref() != Some(&playlist.id))
            })
            .map(|playlist| playlist.id.clone())
            .collect();
        let total = read.len();
        let read_done = AtomicUsize::new(0);
        let progress = self.progress;
        let answers: Vec<_> = stream::iter(read)
            .map(|id| {
                let read_done = &read_done;
                async move {
                    let songs = binding.read_library_playlist_songs(&id).await;
                    let done = read_done.fetch_add(1, Ordering::SeqCst) + 1;
                    progress.report(0.15, 0.40, done, total);
                    (id, songs)
                }
            })
            .buffered(PLAYLIST_READS)
            .collect()
            .await;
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
    /// before that are not bound yet, those a sync made on Apple without hearing back, those new
    /// on Apple, and those new in Rune. Each is noted as it is synced; one not reached keeps
    /// what was noted of it.
    ///
    /// A bound playlist Apple no longer lists is not deleted on Rune's side at once, as a list
    /// cut short or not yet consistent misses some too: it waits in `pending_deletes`, and the
    /// next sync deletes it if it is still missing and Apple answers 404 for it on its own.
    async fn sync_playlists(
        &mut self,
        seen: &mut Seen,
        rune: &[StoredPlaylist],
    ) -> Result<(), Stop> {
        let apple: HashMap<String, LibraryPlaylist> = seen
            .playlists
            .iter()
            .filter(|playlist| !seen.holds(playlist))
            .map(|playlist| (playlist.id.clone(), playlist.clone()))
            .collect();
        let by_id: HashMap<&str, &StoredPlaylist> = rune
            .iter()
            .map(|playlist| (playlist.id.as_str(), playlist))
            .collect();
        let bases = self.next().playlists.clone();
        let deleted = self.next().deleted_apple_playlists.clone();
        // Made by an import, as its notes of what came in tell, or as the removal of what it made
        // does, which is kept with the playlists (see `RunePlaylists::removed_imports`).
        let mut noted_imports = self.binding.rune_playlists.noted_imports().await;
        noted_imports.extend(self.binding.rune_playlists.removed_imports().await?);
        let made_by_import = |id: &str| noted_imports.contains(id);
        let based_rune: HashSet<&str> = bases.iter().map(|base| base.rune_id.as_str()).collect();
        let based_apple: HashSet<&str> = bases.iter().map(|base| base.apple_id.as_str()).collect();
        // Imported before, and not bound yet.
        let unbased: Vec<(&StoredPlaylist, String)> = rune
            .iter()
            .filter(|playlist| !based_rune.contains(playlist.id.as_str()))
            .filter_map(|playlist| Some((playlist, playlist.imported_from.clone()?)))
            .filter(|(_, from)| !deleted.contains(from) && !based_apple.contains(from.as_str()))
            .collect();
        // Since another account signed in, a playlist imported under the account before that
        // this one does not list is of the account before: Rune keeps it as its own, without
        // asking this account about it nor telling the user of it again.
        let reset = self.next().account_reset;
        let (before_reset, unbased): (Vec<_>, Vec<_>) = unbased
            .into_iter()
            .partition(|(_, from)| reset && !self.unsure && !apple.contains_key(from));
        for (_, from) in before_reset {
            self.next().deleted_apple_playlists.insert(from);
        }
        // The Apple playlists bound to a Rune playlist there still is that Apple did not list.
        let missing: Vec<String> = bases
            .iter()
            .filter(|base| by_id.contains_key(base.rune_id.as_str()))
            .map(|base| base.apple_id.clone())
            .chain(unbased.iter().map(|(_, from)| from.clone()))
            .filter(|id| !apple.contains_key(id))
            .collect();
        // A playlist read empty that Apple no longer lists is read empty twice anew once it is
        // listed again.
        for id in &missing {
            self.next().pending_empty.remove(id);
        }
        // Those listed again, or whose Rune playlist is gone, wait no more; those not reached
        // below keep waiting.
        let pending_before = self.next().pending_deletes.clone();
        self.next()
            .pending_deletes
            .retain(|id| missing.contains(id));

        let mut bound_apple = HashSet::new();
        let mut bound_rune = HashSet::new();
        // The playlists already bound or imported are the first part of the phase, those new on
        // either side the second (see `PLAYLISTS_BOUND_END`).
        let mut done = 0;
        let total = bases.len() + unbased.len();
        self.progress.report(0.40, PLAYLISTS_BOUND_END, done, total);
        for base in bases {
            bound_apple.insert(base.apple_id.clone());
            bound_rune.insert(base.rune_id.clone());
            match (apple.get(&base.apple_id), by_id.get(base.rune_id.as_str())) {
                (None, None) => self.drop_base(&base.apple_id),
                // Noted by an import that did not make its Rune playlist after all, as the notes
                // of what came in tell: it comes in as new. One it made is deleted in Rune.
                (Some(_), None) if base.pending_import && !made_by_import(&base.apple_id) => {
                    self.drop_base(&base.apple_id);
                    bound_apple.remove(&base.apple_id);
                }
                (Some(_), None) => {
                    // Deleted in Rune: Apple's API cannot delete it, and it is not brought in
                    // again.
                    self.next()
                        .deleted_apple_playlists
                        .insert(base.apple_id.clone());
                    self.drop_base(&base.apple_id);
                    bump(&mut self.summary.local_only_deleted_playlists, 1);
                }
                (None, Some(playlist)) => {
                    // A library that read empty though it held songs tells no deletion at all.
                    let may_delete = !self.unsure && pending_before.contains(&base.apple_id);
                    if self.gone_on_apple(&base.apple_id, may_delete).await? {
                        self.apple_deleted(&base, playlist, &seen.keys).await?;
                    }
                }
                (Some(apple), Some(playlist)) => {
                    self.merge_playlist(Some(base.clone()), apple, playlist, seen)
                        .await?;
                }
            }
            done += 1;
            self.progress.report(0.40, PLAYLISTS_BOUND_END, done, total);
        }

        for (playlist, from) in unbased {
            // Told before the playlist is synced, as it may be skipped: only those done count.
            self.progress.report(0.40, PLAYLISTS_BOUND_END, done, total);
            done += 1;
            bound_rune.insert(playlist.id.clone());
            if bound_apple.contains(&from) {
                continue;
            }
            bound_apple.insert(from.clone());
            // Bound to what a request made while the base was not kept yet, as a sync that
            // stops between the two leaves it: the request tells the base still.
            let asked = self
                .next()
                .pending_creates
                .iter()
                .find(|create| create.rune_id == playlist.id)
                .cloned();
            match apple.get(&from) {
                Some(apple) => {
                    let base = asked
                        .as_ref()
                        .map(|create| created_base(create, apple, playlist));
                    self.merge_playlist(base, apple, playlist, seen).await?;
                    // The request is forgotten once the base is kept, not before: a merge put
                    // off, as when Apple reads the playlist empty, takes it next time.
                    if asked.is_some() {
                        self.forget_create_once_based(&playlist.id);
                    }
                }
                None => {
                    let may_delete = !self.unsure && pending_before.contains(&from);
                    if self.gone_on_apple(&from, may_delete).await? {
                        // What Rune made of it since it came in is not known: Rune keeps it as
                        // its own.
                        self.next().deleted_apple_playlists.insert(from);
                        bump(&mut self.summary.local_only_kept_playlists, 1);
                    }
                }
            }
        }
        // Rune playlists of the binding that are bound already, or were imported, are not made.
        for playlist in rune {
            if playlist.imported_from.is_some() {
                bound_rune.insert(playlist.id.clone());
            }
        }

        self.claim_unanswered(rune, seen, &apple, &mut bound_apple, &mut bound_rune)
            .await?;

        let deleted = self.next().deleted_apple_playlists.clone();
        let new_on_apple: Vec<LibraryPlaylist> = seen
            .playlists
            .iter()
            .filter(|playlist| {
                !seen.holds(playlist)
                    && !bound_apple.contains(&playlist.id)
                    && !deleted.contains(&playlist.id)
            })
            .cloned()
            .collect();
        let to_make = rune
            .iter()
            .filter(|playlist| !bound_rune.contains(&playlist.id))
            .count();
        let total = new_on_apple.len() + to_make;
        let mut done = 0;
        self.progress.report(PLAYLISTS_BOUND_END, 0.75, done, total);
        for playlist in &new_on_apple {
            self.bring_in(playlist, seen).await?;
            done += 1;
            self.progress.report(PLAYLISTS_BOUND_END, 0.75, done, total);
        }

        for playlist in rune {
            if !bound_rune.contains(&playlist.id) {
                self.make_on_apple(playlist, seen).await?;
                done += 1;
                self.progress.report(PLAYLISTS_BOUND_END, 0.75, done, total);
            }
        }
        Ok(())
    }

    /// Whether the Apple playlist `id`, which Apple did not list, is gone, which only a 404 for
    /// it tells, and only when the sync `may_delete` on such an answer now, as the last sync found
    /// it missing too; otherwise it waits in `pending_deletes` for the next sync. One Apple
    /// answers for after all, or cannot tell about, stays as it is.
    async fn gone_on_apple(&mut self, id: &str, may_delete: bool) -> Result<bool, Stop> {
        if !may_delete {
            self.next().pending_deletes.insert(id.to_owned());
            return Ok(false);
        }
        match self.binding.playlist_gone(id).await {
            Ok(true) => {
                self.next().pending_deletes.remove(id);
                Ok(true)
            }
            Ok(false) => {
                self.next().pending_deletes.remove(id);
                self.skipped(
                    "an Apple Music playlist bound to a Rune playlist was not listed but is \
                     there; it syncs next time"
                        .to_owned(),
                );
                Ok(false)
            }
            Err(error) => {
                self.next().pending_deletes.insert(id.to_owned());
                self.item_failed(error, "tell whether a playlist was deleted")?;
                Ok(false)
            }
        }
    }

    /// A playlist bound at the last sync, `base`, is gone from Apple: Rune deletes `playlist`
    /// too, unless Rune changed it since, which keeps it as Rune's own from now on.
    async fn apple_deleted(
        &mut self,
        base: &PlaylistBase,
        playlist: &StoredPlaylist,
        keys: &SongKeys,
    ) -> Result<(), Stop> {
        self.check()?;
        self.next().pending_empty.remove(&base.apple_id);
        if base.unchanged(playlist, keys)
            && self
                .binding
                .rune_playlists
                .replace_if_unchanged(
                    playlist.clone(),
                    None,
                    Some(self.binding.fence(self.changes)),
                )
                .await?
        {
            self.changed_rune = true;
            self.wrote = true;
            self.drop_base(&base.apple_id);
            bump(&mut self.summary.playlists_removed, 1);
            return Ok(());
        }
        self.next()
            .deleted_apple_playlists
            .insert(base.apple_id.clone());
        self.drop_base(&base.apple_id);
        bump(&mut self.summary.local_only_kept_playlists, 1);
        Ok(())
    }

    /// Binds the Rune playlists a sync asked Apple to make and never heard back about (see
    /// `SyncState::pending_creates`) to the Apple playlist that answers to the request (see
    /// `answers_create`), holding just the songs asked, the first by id of several, and merges
    /// them as both sides held what was asked.
    /// Until one does, the request waits, counted as an item not synced, and its Rune playlist
    /// is not made again: Apple may list what it made only a while later, and nothing tells
    /// that it did not make it but its refusal, which forgets the request at once (see
    /// `make_on_apple`). A playlist that cannot be the answer is not taken for it: one there was
    /// before the request, one deleted in Rune, one of another name or folder, or of an account
    /// the request was not asked of, which forgets the request. Nor is a request of an account
    /// the ids cannot tell bound; and a playlist that may be the answer, as one whose songs or
    /// folder cannot be read, or one that holds some of the songs asked alone, is not brought in
    /// as one of its own meanwhile.
    async fn claim_unanswered(
        &mut self,
        rune: &[StoredPlaylist],
        seen: &Seen,
        apple: &HashMap<String, LibraryPlaylist>,
        bound_apple: &mut HashSet<String>,
        bound_rune: &mut HashSet<String>,
    ) -> Result<(), Stop> {
        // A library read empty answers none, and tells nothing of the account.
        if self.unsure {
            return Ok(());
        }
        let library: HashSet<&str> = seen.keys.library_songs().collect();
        let listed: HashSet<&str> = seen
            .playlists
            .iter()
            .map(|playlist| playlist.id.as_str())
            .collect();
        let hash = self.token_hash();
        let verdict = |create: &PendingCreate| create_verdict(create, &hash, &library, &listed);
        // Those whose Rune playlist is gone, or was bound since, are forgotten, as are those
        // asked of another account, which this one holds no answer to. So are those whose Rune
        // playlist, not bound yet, the user named or grouped anew since: the user gave up waiting
        // for the answer, which no longer names it, and the playlist is made anew (see
        // `make_on_apple`), while what Apple made comes in as a playlist of its own.
        let creates: Vec<PendingCreate> = {
            let next = self.next();
            let based: HashSet<String> = next
                .playlists
                .iter()
                .map(|base| base.rune_id.clone())
                .collect();
            // Bound, but not merged yet: the request tells the base still (see above).
            next.pending_creates.retain(|create| {
                rune.iter().any(|playlist| {
                    playlist.id == create.rune_id
                        && match playlist.imported_from {
                            None => {
                                playlist.name == create.name
                                    && apple_group_of(&playlist.group) == create.group
                            }
                            Some(_) => !based.contains(&playlist.id),
                        }
                }) && verdict(create) != Verdict::Another
            });
            next.pending_creates.clone()
        };
        let deleted = self.next().deleted_apple_playlists.clone();
        // What may answer a request that waits is not brought in as a playlist of its own; it is
        // held out once each request took what answers it, so it keeps no other request from
        // its answer.
        let mut held_out: Vec<String> = Vec::new();
        for create in creates {
            let Some(playlist) = rune.iter().find(|playlist| playlist.id == create.rune_id) else {
                continue;
            };
            // Bound already: merged from the request once Apple reads the playlist.
            if playlist.imported_from.is_some() {
                continue;
            }
            // Not made again while the request waits.
            bound_rune.insert(playlist.id.clone());
            let named: Vec<&LibraryPlaylist> = seen
                .playlists
                .iter()
                .filter(|candidate| {
                    apple.contains_key(&candidate.id)
                        && !bound_apple.contains(&candidate.id)
                        && !create.before.contains(&candidate.id)
                        && !deleted.contains(&candidate.id)
                        && candidate.can_append()
                        && playlist_name(candidate) == create.name
                })
                .collect();
            // Without the folders, or the account, it cannot be told which may answer: none is
            // taken, nor brought in.
            let candidates: Vec<&LibraryPlaylist> = match &seen.folders {
                Some(folders) if verdict(&create) == Verdict::Same => named
                    .iter()
                    .copied()
                    .filter(|candidate| folders.group(&candidate.id) == create.group)
                    .collect(),
                _ => {
                    held_out.extend(named.iter().map(|candidate| candidate.id.clone()));
                    self.create_waits(playlist, false);
                    continue;
                }
            };
            let held = |candidate: &LibraryPlaylist| -> Option<Vec<String>> {
                let tracks = seen.tracks.get(&candidate.id)?;
                Some(
                    tracks
                        .iter()
                        .map(|(track, _)| seen.keys.key(track))
                        .collect(),
                )
            };
            // Of those read, one that holds just the songs asked answers it; of several, which no
            // later sync can tell apart, the first by id, so that none waits for ever.
            let read: Vec<(&LibraryPlaylist, Vec<String>)> = candidates
                .iter()
                .copied()
                .filter_map(|candidate| Some((candidate, held(candidate)?)))
                .collect();
            let answers: Vec<&LibraryPlaylist> = read
                .iter()
                .filter(|(_, held)| answers_create(held, &create.tracks))
                .map(|(candidate, _)| *candidate)
                .collect();
            let Some(answer) = answers.iter().min_by(|one, other| one.id.cmp(&other.id)) else {
                // None answers yet. One whose songs could not be read may be the answer, as may
                // one that holds some of the songs asked alone, in order, or none, as Apple shows
                // a playlist it is still making a few songs at a time: none is taken, nor brought
                // in, until it holds them all, or is told to be another.
                held_out.extend(
                    candidates
                        .iter()
                        .filter(|candidate| {
                            held(candidate)
                                .is_none_or(|held| may_answer_create(&held, &create.tracks))
                        })
                        .map(|candidate| candidate.id.clone()),
                );
                // The user is told when Apple lists a playlist of the name, which may hold other
                // songs than those asked, or cannot be read: it is not taken for it.
                self.create_waits(playlist, !candidates.is_empty());
                continue;
            };
            let answer = (*answer).clone();
            // The others that answer, or may, are not brought in this time either.
            held_out.extend(
                candidates
                    .iter()
                    .filter(|candidate| {
                        candidate.id != answer.id
                            && held(candidate)
                                .is_none_or(|held| may_answer_create(&held, &create.tracks))
                    })
                    .map(|candidate| candidate.id.clone()),
            );
            self.check()?;
            // Apple shows each song asked, in its place: both sides held just what was asked.
            // Noted as a merge is before the link is made, which marks the Rune playlist with
            // it, so a sync that stops once it made the link still knows what Apple showed (see
            // `note_merging`).
            let base = claimed_base(&create, &answer, playlist);
            let merge = Uuid::new_v4().to_string();
            self.note_merging(
                Merging {
                    id: merge.clone(),
                    base: base.clone(),
                },
                playlist.merged_by.as_deref(),
            )
            .await?;
            if !self
                .binding
                .rune_playlists
                .link(
                    &playlist.id,
                    &answer.id,
                    Some(merge.clone()),
                    Some(self.binding.fence(self.changes)),
                    // Not once the user named or grouped it anew meanwhile, which gives up waiting.
                    {
                        let (name, group) = (create.name.clone(), create.group.clone());
                        move |playlist: &StoredPlaylist| {
                            playlist.name == name && apple_group_of(&playlist.group) == group
                        }
                    },
                )
                .await?
            {
                continue;
            }
            self.wrote = true;
            bound_apple.insert(answer.id.clone());
            let linked = StoredPlaylist {
                imported_from: Some(answer.id.clone()),
                merged_by: Some(merge),
                ..playlist.clone()
            };
            self.merge_playlist(Some(base), &answer, &linked, seen)
                .await?;
            self.forget_create_once_based(&playlist.id);
        }
        bound_apple.extend(held_out);
        Ok(())
    }

    /// Tells the user of the Rune playlist `playlist`, asked of Apple without an answer, whose
    /// Apple playlist is not found yet: it is not synced until it is. When Apple lists a playlist
    /// of its name that holds other songs than those asked (`mismatched`), the user is told so.
    fn create_waits(&mut self, playlist: &StoredPlaylist, mismatched: bool) {
        log::info!("An Apple Music playlist asked for is not listed as made yet; it syncs later");
        if mismatched {
            self.summary
                .mismatched_playlists
                .push(playlist.name.clone());
        } else {
            self.summary.waiting_playlists.push(playlist.name.clone());
        }
    }

    /// The sign-in a write sent now is sent under, to the library that holds `keys` and
    /// `playlists`: its token, and its mark, with every playlist the state knows to be of its
    /// account, as the account of the state is told (see `check_account`).
    fn asked_under(&mut self, keys: &SongKeys, playlists: &[LibraryPlaylist]) -> AskedUnder {
        let mut account = state::AccountMark::of(
            keys.library_songs(),
            playlists.iter().map(|apple| apple.id.as_str()),
        );
        account
            .playlists
            .extend(self.next().known_playlists().map(str::to_owned));
        AskedUnder {
            token_hash: self.token_hash(),
            account: Some(account),
        }
    }

    /// The folder a playlist of `group` is made in, else None when it cannot be made now: the
    /// folder that stands for the group, made with the folders around it that are missing. Each
    /// is noted on disk as asked for, under `asked`, before it is asked of Apple; one Apple may
    /// have made without saying so stays noted, and is not asked for again, in this sync or a
    /// later one, until Apple lists it (see `SyncState::folders_asked`); one Apple refused is
    /// forgotten, and asked for again next time.
    async fn folder_for(
        &mut self,
        folders: &mut Folders,
        group: &str,
        asked: &AskedUnder,
    ) -> Result<Option<String>, Stop> {
        let mut parent: Option<String> = None;
        let mut names: Vec<String> = Vec::new();
        for name in folder_path(group) {
            names.push(name.to_owned());
            let group = folders::group_of(&names);
            if let Some(id) = folders.folder_of(&group) {
                parent = Some(id.to_owned());
                continue;
            }
            if self
                .next()
                .folders_asked
                .iter()
                .any(|ask| ask.group == group)
            {
                log::info!(
                    "An Apple Music playlist folder asked for is not listed as made yet; its \
                     playlists are made later"
                );
                if !self.summary.waiting_folders.contains(&group) {
                    self.summary.waiting_folders.push(group);
                }
                return Ok(None);
            }
            self.check()?;
            self.writer()?;
            let ask = FolderAsk {
                group: group.clone(),
                asked: asked.clone(),
            };
            self.note_request(|state| state.folders_asked.push(ask.clone()))
                .await?;
            let forget = {
                let group = group.clone();
                move |state: &mut SyncState| state.folders_asked.retain(|ask| ask.group != group)
            };
            let inside = folders.parent_of_made(parent.as_deref());
            match self.writer()?.create_folder(name, inside).await {
                Ok(made) => {
                    forget(self.next());
                    folders.note_folder(group.clone(), made.id.clone());
                    parent = Some(made.id);
                }
                Err((error, may_be_made)) => {
                    if !may_be_made {
                        self.take_back(forget).await?;
                    }
                    self.item_failed(error, "make a playlist folder")?;
                    return Ok(None);
                }
            }
        }
        Ok(parent)
    }

    /// What writes to Apple for the sign-in the sync began under; none once signed out.
    fn writer(&self) -> Result<&AppleWriter<'a>, Stop> {
        self.writer.as_ref().ok_or(Stop::Interrupted)
    }

    /// The hash of the Music User Token of the sign-in the sync began under, if any.
    fn token_hash(&self) -> Option<TokenHash> {
        self.tokens.as_ref().map(TokenHash::of)
    }

    /// Notes on disk that the Rune playlist `rune_id` was asked of Apple as `create`, or no
    /// longer is when that is None, beside what the state on disk holds, so a sync that never
    /// hears back finds it whatever else it did; and notes it in what this sync keeps too.
    async fn note_pending_create(
        &mut self,
        rune_id: &str,
        create: Option<PendingCreate>,
    ) -> Result<(), Stop> {
        let rune_id = rune_id.to_owned();
        let asking = create.is_some();
        let change = move |state: &mut SyncState| {
            state
                .pending_creates
                .retain(|pending| pending.rune_id != rune_id);
            state.pending_creates.extend(create.clone());
        };
        if asking {
            self.note_request(change).await
        } else {
            self.take_back(change).await
        }
    }

    /// Notes `change`, the note of a write about to be sent to Apple that may not be made twice,
    /// or of one Apple refused, on disk, beside what the state there holds, and in what this
    /// sync keeps too: a sync that never hears back, as when Rune quits meanwhile, finds the
    /// write noted, and what else this sync noted is kept as the end of the sync keeps it (see
    /// `run`), if at all.
    ///
    /// Written under the sign-in the sync began under alone (see `AppleMusicBinding::fence`): the
    /// sync stops as interrupted, and sends nothing, once another signed in.
    async fn note_request(&mut self, change: impl Fn(&mut SyncState)) -> Result<(), Stop> {
        let mut on_disk = state::read(self.binding).await?.unwrap_or_default();
        change(&mut on_disk);
        if !state::write_under(self.binding, &on_disk, self.changes).await? {
            return Err(Stop::Interrupted);
        }
        // Kept only once noted on disk: a write never sent is never kept as sent.
        change(self.next());
        Ok(())
    }

    /// Takes back on disk, beside what the state there holds, and in what this sync keeps, the
    /// note of a write Apple refused, or that was not sent (see `note_request`), whatever the
    /// sign-in is now: it forgets nothing but what this sync noted.
    async fn take_back(
        &mut self,
        change: impl Fn(&mut SyncState) + Send + Sync + 'static,
    ) -> Result<(), Stop> {
        // Taken back in what this sync keeps first, which its end keeps, should the disk fail.
        change(self.next());
        let taken_back = async {
            let mut on_disk = state::read(self.binding).await?.unwrap_or_default();
            change(&mut on_disk);
            state::write(self.binding, &on_disk).await
        }
        .await;
        if taken_back.is_err() {
            self.take_backs_failed.push(Box::new(change));
        }
        Ok(taken_back?)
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
    /// notes the result for the next sync as it goes. A playlist whose songs could not be read
    /// is left as it is. One that read empty while it held songs is believed once the next sync
    /// reads it empty again (see `SyncState::pending_empty`).
    async fn merge_playlist(
        &mut self,
        base: Option<PlaylistBase>,
        apple: &LibraryPlaylist,
        playlist: &StoredPlaylist,
        seen: &Seen,
    ) -> Result<(), Stop> {
        let Some(apple_tracks) = seen.tracks.get(&apple.id) else {
            // Synced next time; the base stays.
            return Ok(());
        };
        let keys = &seen.keys;
        let apple_keys: Vec<String> = apple_tracks
            .iter()
            .map(|(track, _)| keys.key(track))
            .collect();
        // Songs were expected on Apple: those the last sync left there, those it appended, or,
        // bound for the first time, those Rune holds.
        let expected = match &base {
            Some(base) => base.expects_songs(),
            None => !playlist.entries.is_empty(),
        };
        if apple_keys.is_empty() && expected {
            // Apple answers a playlist it is still making consistent, or one it lost, as empty:
            // believed once the next sync reads it empty again, and Apple answers each time that
            // it has the playlist. A playlist Apple lists and answers 404 for is a
            // contradiction, which empties nothing and deletes nothing: a deletion is only told
            // by the playlist missing from the list (see `gone_on_apple`).
            let empty_before = self.next().pending_empty.contains(&apple.id);
            match self.binding.playlist_gone(&apple.id).await {
                Ok(false) if empty_before => {}
                Ok(false) => {
                    self.next().pending_empty.insert(apple.id.clone());
                    return Ok(());
                }
                Ok(true) => {
                    self.skipped(
                        "Apple Music lists a playlist bound to a Rune playlist that it answers \
                         404 for; it syncs next time"
                            .to_owned(),
                    );
                    return Ok(());
                }
                Err(error) => return self.item_failed(error, "tell whether a playlist is empty"),
            }
        }
        self.next().pending_empty.remove(&apple.id);
        let rune_keys = keys.of_entries(&playlist.entries);
        let occurrences: Vec<String> = playlist
            .entries
            .iter()
            .map(|entry| entry.occurrence.clone())
            .collect();
        let can_edit = apple.can_append();
        // What both sides held, with the songs the last sync appended that Apple shows now; one
        // Apple does not show stays in Rune, and is not appended again.
        let plan = merge::plan_songs(
            base.as_ref(),
            &apple_keys,
            &rune_keys,
            &occurrences,
            can_edit,
        );
        // A song sent to Apple that Apple does not show stays in Rune, and stays sent, to be
        // confirmed by a later read however many reads do not show it: told as such each time,
        // or, once, as a song Rune removed when Rune no longer holds it either.
        if let (Some(base), Some(confirmed)) = (&base, &plan.confirmed) {
            let (waiting, removed) = merge::unconfirmed(
                &plan.unconfirmed,
                confirmed,
                &base.rune_tracks,
                &apple_keys,
                &rune_keys,
            );
            bump(&mut self.summary.unconfirmed_tracks, waiting);
            bump(&mut self.summary.local_only_removals, removed);
        }
        let merged = &plan.merge;
        let apple_name = playlist_name(apple).to_owned();
        let known_group = base
            .as_ref()
            .map_or(playlist.group.as_str(), |base| base.group.as_str());
        let apple_group = Self::apple_group(seen, apple, known_group);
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
        let wrote_rune = merged_playlist != *playlist;
        // What Rune added is appended on Apple; a song Apple has no id for stays in Rune. While the
        // library, or its songs, read empty or cannot be told, nothing is: the next sync appends
        // it.
        let mut held_back: HashSet<usize> = if self.unsure || self.songs_unread {
            merged.push.iter().copied().collect()
        } else {
            HashSet::new()
        };
        let mut pushing: Vec<(usize, TrackRef)> = Vec::new();
        let mut unsynced = 0;
        for at in &merged.push {
            if held_back.contains(at) {
                continue;
            }
            match track_ref(keys, &playlist.entries[*at].track) {
                Some(song) => pushing.push((*at, song)),
                // It stays in Rune alone, left out of the base as one held back is, so no
                // removal Apple makes is of it.
                None => {
                    held_back.insert(*at);
                    unsynced += 1;
                }
            }
        }
        // What both sides hold once the first `pushed` songs were appended, which count as
        // Apple's once a read shows them. A song whose append did not happen is left out of
        // Rune's side, so the next sync counts it as added in Rune, and appends it.
        let pushing_at: Vec<usize> = pushing.iter().map(|(at, _)| *at).collect();
        let merged_occurrences: Vec<String> = merged_playlist
            .entries
            .iter()
            .map(|entry| entry.occurrence.clone())
            .collect();
        let based = |pushed: usize| {
            let noted = plan.noted(
                &apple_keys,
                &rune_keys,
                &occurrences,
                &merged_occurrences,
                &pushing_at,
                pushed,
                &held_back,
            );
            PlaylistBase {
                apple_id: apple.id.clone(),
                rune_id: playlist.id.clone(),
                name: apple_name.clone(),
                group: apple_group.clone(),
                rune_name: merged_playlist.name.clone(),
                rune_group: merged_playlist.group.clone(),
                can_edit,
                apple_tracks: noted.apple_tracks,
                rune_tracks: noted.rune_tracks,
                rune_occurrences: noted.rune_occurrences,
                appended: noted.appended,
                appended_occurrences: noted.appended_occurrences,
                rune_local: noted.rune_local,
                rune_local_tracks: noted.rune_local_tracks,
                pending_import: false,
            }
        };
        // What Rune took is noted on disk as it is taken, before anything is sent to Apple, and
        // what Apple took batch by batch, so a sync that stops anywhere keeps each, and only
        // each: what Apple added that Rune took is never sent back to Apple as Rune's.
        if wrote_rune {
            self.check()?;
            let merge = Uuid::new_v4().to_string();
            self.note_merging(
                Merging {
                    id: merge.clone(),
                    base: based(0),
                },
                playlist.merged_by.as_deref(),
            )
            .await?;
            // Marked by its merge in the same write, which tells the next sync it was made.
            let written = StoredPlaylist {
                merged_by: Some(merge),
                ..merged_playlist.clone()
            };
            if !self
                .binding
                .rune_playlists
                .replace_if_unchanged(
                    playlist.clone(),
                    Some(written),
                    Some(self.binding.fence(self.changes)),
                )
                .await?
            {
                // The user changed it meanwhile: the next sync merges that.
                self.skipped(
                    "a Rune playlist changed during the sync; it syncs next time".to_owned(),
                );
                return Ok(());
            }
            self.changed_rune = true;
            self.wrote = true;
            self.put_base(based(0));
            self.keep_on_disk(&apple.id).await?;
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

        bump(&mut self.summary.unsynced_tracks, unsynced);
        let refs: Vec<TrackRef> = pushing.iter().map(|(_, song)| song.clone()).collect();
        let pushed = self
            .append(
                &apple.id,
                &refs,
                0,
                |summary| &mut summary.tracks_pushed,
                |sync, pushed| sync.put_base(based(pushed)),
                None,
            )
            .await?;
        self.put_base(based(pushed));
        Ok(())
    }

    /// Appends `songs` to the Apple playlist `id`, a batch at a time, and answers how many were
    /// sent: those of the batches before one that failed, and that one too when Apple may have
    /// appended it all the same, as a server error or a lost answer leaves it; such a batch
    /// counts as sent, to be confirmed by a later read (see
    /// `PlaylistBase::appended`), and is never sent twice. Each batch appended is counted in the
    /// summary's count `counted` names, and `noted` is told how many songs, `before` the first of
    /// them, count as sent. Each batch is noted on disk as sent before it is sent (see
    /// `keep_on_disk`), so a sync that never hears back, as when Rune quits meanwhile, finds it
    /// sent; only a refusal, which tells it was not appended, takes it back, as it was on disk
    /// before, and a failure to note it, as it was not sent then.
    async fn append(
        &mut self,
        id: &str,
        songs: &[TrackRef],
        before: usize,
        counted: fn(&mut AppleMusicSyncSummary) -> &mut u32,
        mut noted: impl FnMut(&mut Self, usize),
        progress: Option<(f64, f64)>,
    ) -> Result<usize, Stop> {
        let mut appended = 0;
        for batch in songs.chunks(PLAYLIST_TRACKS_BATCH) {
            if let Some((start, end)) = progress {
                self.progress
                    .report(start, end, before + appended, before + songs.len());
            }
            self.check()?;
            self.writer()?;
            noted(self, before + appended + batch.len());
            // Nothing was sent when it cannot be noted: the sync notes no more than was.
            let before_on_disk = match self.keep_on_disk(id).await {
                Ok(before_on_disk) => before_on_disk,
                Err(stop) => {
                    noted(self, before + appended);
                    return Err(stop);
                }
            };
            match self.writer()?.append(id, batch).await {
                Ok(()) => {
                    self.wrote = true;
                    appended += batch.len();
                    bump(counted(&mut self.summary), batch.len());
                }
                Err((error, may_be_made)) => {
                    if may_be_made {
                        self.wrote = true;
                        appended += batch.len();
                    } else {
                        noted(self, before + appended);
                        if let Err(error) = state::write(self.binding, &before_on_disk).await {
                            self.take_backs_failed
                                .push(Box::new(move |state| *state = before_on_disk.clone()));
                            return Err(error.into());
                        }
                    }
                    self.item_failed(error, "append songs to a playlist")?;
                    break;
                }
            }
        }
        Ok(appended)
    }

    /// Keeps on disk, beside what the state there holds, what this sync notes now of the Apple
    /// playlist `id`: the songs sent to the playlist that holds the songs of mixes, when it is that
    /// one; else the base of the playlist, in place of the one there, which also ends the merge
    /// noted as under way (see `note_merging`). That base holds what this sync read of Apple's
    /// side and took into Rune's: what the last sync left lacks the copies Apple added since, of
    /// which Rune took some, which a later sync would take for songs Rune added, or appended.
    /// Answers the state on disk as it was.
    async fn keep_on_disk(&mut self, id: &str) -> Result<SyncState, Stop> {
        let before = state::read(self.binding).await?.unwrap_or_default();
        let mut on_disk = before.clone();
        let next = self.next();
        if next.holding_playlist_id.as_deref() == Some(id)
            && !next.playlists.iter().any(|base| base.apple_id == id)
        {
            on_disk.holding_sent = next.holding_sent.clone();
        } else if let Some(base) = next.playlists.iter().find(|base| base.apple_id == id) {
            on_disk
                .merging
                .retain(|merging| merging.base.rune_id != base.rune_id);
            on_disk
                .playlists
                .retain(|kept| kept.apple_id != base.apple_id && kept.rune_id != base.rune_id);
            on_disk.playlists.push(base.clone());
        }
        if !state::write_under(self.binding, &on_disk, self.changes).await? {
            return Err(Stop::Interrupted);
        }
        Ok(before)
    }

    /// Notes on disk, beside what the state there holds, the merge `merging` of a Rune playlist
    /// about to be written, which the next sync takes as the base of the playlist if the Rune
    /// playlist is marked as written by it, as when Rune quits before this one notes the base
    /// (see `take_merges_made`). Of the merges noted before of the playlist, on either side,
    /// the one the Rune playlist is marked as written by, `written`, is kept until this one notes
    /// the base; the others were never written, and go.
    async fn note_merging(&mut self, merging: Merging, written: Option<&str>) -> Result<(), Stop> {
        let mut on_disk = state::read(self.binding).await?.unwrap_or_default();
        on_disk.merging.retain(|kept| {
            kept.base.rune_id != merging.base.rune_id && kept.base.apple_id != merging.base.apple_id
                || Some(kept.id.as_str()) == written
        });
        on_disk.merging.push(merging);
        if !state::write_under(self.binding, &on_disk, self.changes).await? {
            return Err(Stop::Interrupted);
        }
        Ok(())
    }

    /// Takes as the base of each playlist whose merge a sync noted as under way (see
    /// `note_merging`) what that sync noted, when the Rune playlist, among `rune`, is marked as
    /// written by that merge: the sync stopped after it wrote it, before it noted the base, and
    /// whatever the user changed since is a change since that base. Else the merge was not
    /// written, and the base is as it was. The merges stay noted on disk until this sync keeps
    /// what it notes in their place.
    fn take_merges_made(&mut self, rune: &[StoredPlaylist]) {
        for merging in std::mem::take(&mut self.next().merging) {
            // One noted by a version before merges had ids has none, and is of no write.
            let made = !merging.id.is_empty()
                && rune.iter().any(|playlist| {
                    playlist.id == merging.base.rune_id
                        && playlist.merged_by.as_deref() == Some(merging.id.as_str())
                });
            if made {
                self.put_base(merging.base);
            }
        }
    }

    /// Keeps what the sync noted so far, once it set the state of another account aside, or once
    /// Apple made a playlist, which may not be made twice, so a sync that stops before it ends
    /// still knows of it. It is kept under the sign-in the sync began under alone (see
    /// `AppleMusicBinding::fence`): once another signed in, nothing is kept, and the sync stops
    /// as interrupted.
    async fn keep_progress(&mut self) -> Result<(), Stop> {
        if let Some(next) = &self.next
            && !state::write_under(self.binding, next, self.changes).await?
        {
            return Err(Stop::Interrupted);
        }
        Ok(())
    }

    /// Brings the Apple playlist `apple`, new since the last sync, into Rune, in the group of its
    /// folder.
    async fn bring_in(&mut self, apple: &LibraryPlaylist, seen: &Seen) -> Result<(), Stop> {
        let Some(apple_tracks) = seen.tracks.get(&apple.id) else {
            return Ok(());
        };
        let name = playlist_name(apple).to_owned();
        let group = Self::apple_group(seen, apple, APPLE_MUSIC_PLAYLIST_GROUP);
        let entries: Vec<StoredEntry> = apple_tracks
            .iter()
            .map(|(track, song)| StoredEntry {
                occurrence: Uuid::new_v4().to_string(),
                track: track.clone(),
                about: track_about(track, SongRef::Library(song)),
            })
            .collect();
        let tracks = seen.keys.of_entries(&entries);
        let merge = Uuid::new_v4().to_string();
        let playlist = StoredPlaylist {
            id: Uuid::new_v4().to_string(),
            name: name.clone(),
            group: group.clone(),
            entries,
            imported_from: Some(apple.id.clone()),
            merged_by: Some(merge.clone()),
        };
        let base = PlaylistBase {
            apple_id: apple.id.clone(),
            rune_id: playlist.id.clone(),
            name: name.clone(),
            group: group.clone(),
            rune_name: name,
            rune_group: group,
            can_edit: apple.can_append(),
            apple_tracks: tracks.clone(),
            rune_tracks: tracks,
            rune_occurrences: playlist
                .entries
                .iter()
                .map(|entry| entry.occurrence.clone())
                .collect(),
            appended: Vec::new(),
            appended_occurrences: Vec::new(),
            rune_local: Vec::new(),
            rune_local_tracks: Vec::new(),
            pending_import: false,
        };
        self.check()?;
        // Noted before it is made, as a merge is (see `note_merging`): a sync that stops once it
        // made it still knows what both sides held then.
        self.note_merging(
            Merging {
                id: merge,
                base: base.clone(),
            },
            None,
        )
        .await?;
        let Some(made) = self
            .binding
            .rune_playlists
            .bring_in(playlist, Some(self.binding.fence(self.changes)))
            .await?
        else {
            // Brought in before and deleted in Rune since.
            self.next().deleted_apple_playlists.insert(apple.id.clone());
            return Ok(());
        };
        self.changed_rune = true;
        self.wrote = true;
        bump(&mut self.summary.playlists_pulled, 1);
        bump(&mut self.summary.tracks_pulled, made.entries.len());
        self.put_base(base);
        self.keep_on_disk(&apple.id).await?;
        Ok(())
    }

    /// Makes the Rune playlist `playlist`, new since the last sync, on Apple, in the folder of
    /// its group, with its songs that Apple has ids for, and binds the two. The request is noted
    /// before it is sent (see `SyncState::pending_creates`), so a sync that never hears back
    /// binds it to what Apple made rather than make it twice.
    async fn make_on_apple(
        &mut self,
        playlist: &StoredPlaylist,
        seen: &mut Seen,
    ) -> Result<(), Stop> {
        // While the library, or its songs, read empty, which the ids of the songs are told by, it
        // is made next time.
        if self.unsure || self.songs_unread {
            return Ok(());
        }
        let binding = self.binding;
        let asked = self.asked_under(&seen.keys, &seen.playlists);
        let parent = if folder_path(&playlist.group).is_empty() {
            None
        } else {
            let Some(folders) = seen.folders.as_mut() else {
                // Without the folders it would land in the wrong one: made next time.
                self.skipped(
                    "did not make a playlist of a group, as the playlist folders were not read; \
                     it is made at the next sync"
                        .to_owned(),
                );
                return Ok(());
            };
            match self.folder_for(folders, &playlist.group, &asked).await? {
                Some(parent) => Some(parent),
                // Made once the folder is.
                None => return Ok(()),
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
        let rune_keys = keys.of_entries(&playlist.entries);
        let first = refs.len().min(PLAYLIST_TRACKS_BATCH);
        let group = apple_group_of(&playlist.group);
        // Sent with the tokens of the sign-in the sync began under alone, which the request is
        // noted for: once it is noted, nothing stops the sync before it is sent, and should
        // another sign in meanwhile, nothing is sent and the note is taken back (below).
        self.check()?;
        if self.writer.is_none() {
            return Err(Stop::Interrupted);
        }
        let create = PendingCreate {
            rune_id: playlist.id.clone(),
            name: playlist.name.clone(),
            group: group.clone(),
            tracks: songs[..first]
                .iter()
                .map(|(at, _)| rune_keys[*at].clone())
                .collect(),
            occurrences: songs[..first]
                .iter()
                .map(|(at, _)| playlist.entries[*at].occurrence.clone())
                .collect(),
            before: seen
                .playlists
                .iter()
                .filter(|apple| playlist_name(apple) == playlist.name)
                .map(|apple| apple.id.clone())
                .collect(),
            token_hash: asked.token_hash,
            account: asked.account,
        };
        debug_assert_eq!(create.tracks.len(), create.occurrences.len());
        self.note_pending_create(&playlist.id, Some(create)).await?;
        let made = match self
            .writer()?
            .create_playlist(&playlist.name, None, parent.as_deref(), &refs)
            .await
        {
            Ok(made) => made,
            Err((error, may_be_made)) => {
                // Apple refused it, or did not take it, or it was not sent: it is not there to be
                // bound.
                if !may_be_made {
                    self.note_pending_create(&playlist.id, None).await?;
                }
                self.check()?;
                return self.item_failed(error, "make a playlist");
            }
        };
        // Made under the sign-in before, if it changed meanwhile: not bound, the request waits
        // for the next sync to find its answer on the account it was asked of.
        self.check()?;
        self.wrote = true;
        bump(&mut self.summary.playlists_created, 1);
        bump(&mut self.summary.tracks_pushed, first);
        // Bound at once, so a sync that stops now never makes it twice.
        let linked = binding
            .rune_playlists
            .link(
                &playlist.id,
                &made.id,
                None,
                Some(binding.fence(self.changes)),
                |_| true,
            )
            .await?;
        self.next()
            .pending_creates
            .retain(|pending| pending.rune_id != playlist.id);
        if !linked {
            // Deleted in Rune meanwhile: it is not brought in.
            self.next().deleted_apple_playlists.insert(made.id);
            return Ok(());
        }
        self.changed_rune = true;
        // What both sides hold once the first `pushed` songs were asked to Apple. A song whose
        // append did not happen, or that Apple has no id for yet, is left out of Rune's side, so
        // the next sync appends it once it can.
        let based = |pushed: usize| {
            let appended: HashSet<usize> = songs[..pushed].iter().map(|(at, _)| *at).collect();
            let unpushed: HashSet<usize> = (0..rune_keys.len())
                .filter(|at| !appended.contains(at))
                .collect();
            PlaylistBase {
                apple_id: made.id.clone(),
                rune_id: playlist.id.clone(),
                name: playlist.name.clone(),
                group: group.clone(),
                rune_name: playlist.name.clone(),
                rune_group: playlist.group.clone(),
                can_edit: true,
                apple_tracks: Vec::new(),
                rune_tracks: rune_keys
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| !unpushed.contains(at))
                    .map(|(_, key)| key.clone())
                    .collect(),
                rune_occurrences: playlist
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| !unpushed.contains(at))
                    .map(|(_, entry)| entry.occurrence.clone())
                    .collect(),
                appended: songs[..pushed]
                    .iter()
                    .map(|(at, _)| rune_keys[*at].clone())
                    .collect(),
                appended_occurrences: songs[..pushed]
                    .iter()
                    .map(|(at, _)| playlist.entries[*at].occurrence.clone())
                    .collect(),
                rune_local: Vec::new(),
                rune_local_tracks: Vec::new(),
                pending_import: false,
            }
        };
        self.put_base(based(first));
        self.keep_progress().await?;
        let pushed = first
            + self
                .append(
                    &made.id,
                    &refs[first..],
                    first,
                    |summary| &mut summary.tracks_pushed,
                    |sync, pushed| sync.put_base(based(pushed)),
                    None,
                )
                .await?;
        self.put_base(based(pushed));
        Ok(())
    }

    /// Syncs the likes of the songs Apple has a rating of, Rune decided about, or the last sync
    /// saw liked (see `merge::like_action`). Apple has no list of liked songs, so the ratings
    /// are read of the library's songs, and of the catalog songs Rune names anywhere: its
    /// playlists, its likes and the songs its mixes play, whether mixes sync or not, as a like
    /// on Apple of such a song comes into Rune either way.
    ///
    /// With a base, each song is noted as it is done, so a sync that stops keeps what it did
    /// and the base of the songs it did not reach. Without one, the likes are noted once all
    /// are done: until then the next sync joins both sides again, which does each again at no
    /// cost. The sync that finds another account signed in unlikes nothing on Apple: Rune's
    /// unlikes are of the account before.
    async fn sync_likes(&mut self, seen: &Seen) -> Result<(), Stop> {
        let binding = self.binding;
        let keys = &seen.keys;
        let likes = binding.rune_likes.list().await?;
        let rune: HashMap<String, RuneLike> = rune_likes(&likes, keys);
        // Every key Rune's likes keep each song under, which a change made here changes alike.
        let mut aliases: HashMap<String, Vec<String>> = HashMap::new();
        for like in likes.iter() {
            let held = aliases.entry(keys.key(&like.id)).or_default();
            if !held.contains(&like.id) {
                held.push(like.id.clone());
            }
        }
        let base = self.next().likes.clone();
        let kept_before = self.next().kept_likes.clone();
        // Until the likes are imported, the base may hold likes an import noted and did not
        // keep in Rune yet (see `apple_music_import::import`): a song Rune holds no decision of
        // does not follow the base then, and both sides are joined for it, which brings Apple's
        // like in and unlikes nothing.
        let imported = binding.rune_likes.imported().await;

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
            apple_music_held::mix_tracks(binding)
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
        // Those whose rating a sync wrote without hearing back follow no base: Apple may hold
        // what the sync wrote, which is no change of the user's.
        let pending = self.next().likes_pending.clone();
        // Without a base, what is liked on both sides once all is done.
        let mut liked = BTreeSet::new();
        let mut kept = BTreeSet::new();
        let mut in_rune: Vec<(String, Vec<String>, bool)> = Vec::new();
        // Whether a like an import noted, that Rune holds no decision of, was not asked of Apple:
        // the import of the likes is not done (see `likes_synced`).
        let mut import_open = false;
        // What each song comes to, and the songs whose rating goes to Apple, by song key.
        let mut planned = Vec::new();
        let mut writes = BTreeSet::new();
        for key in decided {
            let Some((rating, apple_likes)) = apple.get(&key) else {
                // Apple was not asked about it: it stays as the last sync left it.
                if kept_before.contains(&key) {
                    kept.insert(key.clone());
                }
                if !imported
                    && !rune.contains_key(&key)
                    && base.as_ref().is_some_and(|base| base.contains(&key))
                {
                    import_open = true;
                }
                continue;
            };
            let rune_like = rune.get(&key).copied().unwrap_or(RuneLike::Unknown);
            let was = base
                .as_ref()
                .filter(|_| imported || rune_like != RuneLike::Unknown)
                .filter(|_| !pending.contains(&key))
                .map(|base| base.contains(&key));
            let mut action = merge::like_action(was, rune_like, *rating);
            if self.next().account_reset && action == LikeAction::UnlikeOnApple {
                action = LikeAction::Nothing;
            }
            if merge::kept_from_dislike(was, rune_like, *rating) {
                if !kept_before.contains(&key) {
                    bump(&mut self.summary.local_only_likes, 1);
                }
                kept.insert(key.clone());
            }
            // A dislike is never written over, whatever led here.
            let song = match action {
                LikeAction::LikeOnApple if *rating == AppleRating::Disliked => None,
                LikeAction::LikeOnApple => keys
                    .library_copy(&key)
                    .map(TrackRef::library)
                    .or_else(|| keys.catalog_id(&key).map(TrackRef::catalog)),
                _ => None,
            };
            if song.is_some() || action == LikeAction::UnlikeOnApple {
                writes.insert(key.clone());
            }
            planned.push((
                key,
                was,
                rune_like,
                *rating,
                apple_likes.clone(),
                action,
                song,
            ));
        }
        // Read now: what the last sync wrote without hearing back is told by what Apple holds.
        // What goes to Apple now is noted on disk before it is sent, and taken back once Apple
        // made it or refused it; a write Apple may have made without saying so stays noted.
        {
            let next = self.next();
            for (key, ..) in &planned {
                next.likes_pending.remove(key);
            }
        }
        if !writes.is_empty() {
            self.check()?;
            self.writer()?;
            self.note_request(|state| state.likes_pending.extend(writes.iter().cloned()))
                .await?;
        }
        let planned_total = planned.len();
        for (at, (key, was, rune_like, rating, apple_likes, action, song)) in
            planned.into_iter().enumerate()
        {
            self.progress.report(0.75, 0.90, at, planned_total);
            let done = match action {
                LikeAction::Nothing => true,
                LikeAction::LikeInRune | LikeAction::UnlikeInRune => {
                    // The key a like is kept under first, then every other one Rune holds.
                    let mut like_keys = binding.like_keys(&keys.track(&key));
                    for alias in aliases.get(&key).into_iter().flatten() {
                        if !like_keys.contains(alias) {
                            like_keys.push(alias.clone());
                        }
                    }
                    in_rune.push((key.clone(), like_keys, action == LikeAction::LikeInRune));
                    // Noted once Rune's likes are written, below.
                    continue;
                }
                LikeAction::LikeOnApple => match song {
                    Some(song) => {
                        self.check()?;
                        match self.writer()?.like(&song).await {
                            Ok(()) => {
                                self.next().likes_pending.remove(&key);
                                self.wrote = true;
                                bump(&mut self.summary.likes_pushed, 1);
                                true
                            }
                            Err((error, may_be_made)) => {
                                if may_be_made {
                                    self.wrote = true;
                                } else {
                                    self.next().likes_pending.remove(&key);
                                }
                                self.item_failed(error, "like a song")?;
                                false
                            }
                        }
                    }
                    None if rating == AppleRating::Disliked => false,
                    None => {
                        bump(&mut self.summary.unsynced_tracks, 1);
                        false
                    }
                },
                LikeAction::UnlikeOnApple => {
                    let mut done = true;
                    let mut unsure = false;
                    for song in &apple_likes {
                        self.check()?;
                        match self.writer()?.remove_rating(song).await {
                            Ok(()) => self.wrote = true,
                            Err((error, may_be_made)) => {
                                unsure |= may_be_made;
                                self.wrote |= may_be_made;
                                self.item_failed(error, "unlike a song")?;
                                done = false;
                            }
                        }
                    }
                    if !unsure {
                        self.next().likes_pending.remove(&key);
                    }
                    if done {
                        bump(&mut self.summary.unlikes_pushed, 1);
                    }
                    done
                }
            };
            let now = merge::liked_after(was, action, done, rune_like, rating);
            self.note_like(&mut liked, key, now);
        }
        // A song the user decided about in Rune while the ratings were read keeps what the user
        // made of it, and is synced next time.
        let mut changed_meanwhile = false;
        if !in_rune.is_empty() {
            self.check()?;
            let changes = in_rune
                .iter()
                .map(|(_, like_keys, like)| (like_keys.clone(), *like))
                .collect();
            let set = binding
                .rune_likes
                .set_many_unless_changed(changes, &likes, binding.fence(self.changes))
                .await?;
            for ((key, _, like), set) in in_rune.into_iter().zip(set) {
                if !set {
                    self.skipped(
                        "a Rune like changed during the sync; it syncs next time".to_owned(),
                    );
                    changed_meanwhile = true;
                    // Apple's side is noted as the base, so what the user decided meanwhile is a
                    // change of Rune's, which the next sync writes to Apple.
                    self.note_like(&mut liked, key, like);
                    continue;
                }
                self.changed_rune = true;
                self.wrote = true;
                if like {
                    bump(&mut self.summary.likes_pulled, 1);
                } else {
                    bump(&mut self.summary.unlikes_pulled, 1);
                }
                self.note_like(&mut liked, key, like);
            }
        }
        let next = self.next();
        // Without a base, a song not done leaves the likes to be joined again next time.
        if next.likes.is_none() && !changed_meanwhile {
            next.likes = Some(liked);
        }
        // Every like was read and noted under the account signed in now; one that failed to go
        // to Apple is not noted as liked on both sides, and goes again the next sync. Without
        // likes noted, the next sync joins the sides again, unliking nothing on Apple still.
        if next.likes.is_some() {
            next.account_reset = false;
        }
        next.kept_likes = kept;
        // The import of the likes ends once every like it noted is in Rune, or Apple was asked
        // about it; one Apple does not show waits for a sync that reads it.
        self.likes_synced = !import_open;
        Ok(())
    }

    /// Notes whether the song `key` is liked on both sides now: in the base at once when there
    /// is one, else in `liked`, which becomes the base once every song is done.
    fn note_like(&mut self, liked: &mut BTreeSet<String>, key: String, now: bool) {
        match &mut self.next().likes {
            Some(base) if now => {
                base.insert(key);
            }
            Some(base) => {
                base.remove(&key);
            }
            None if now => {
                liked.insert(key);
            }
            None => {}
        }
    }

    /// Appends to the playlist that holds them the catalog songs Rune's mixes play that are
    /// nowhere in the user's Apple Music: neither in the library nor in a playlist read, nor in
    /// that playlist; only while the user lets mixes sync to Apple Music (see
    /// `settings::sync_mixes`). It is made, or found, only once there is a song for it. A like is
    /// never a reason for a song to go to it, as a like goes to Apple as a like; a liked song a
    /// mix plays goes with the mix.
    async fn hold_catalog_songs(&mut self, seen: &Seen) -> Result<(), Stop> {
        let binding = self.binding;
        if !settings::sync_mixes(binding).await {
            // The user gave up waiting for the playlist asked for: it is asked for again once
            // mixes sync again, unless Apple lists it by then, as one Rune made (see
            // `is_holding_playlist`). The songs sent to it alone are sent again then.
            let next = self.next();
            if next.holding_asked.take().is_some() && next.holding_playlist_id.is_none() {
                next.holding_sent.clear();
            }
            return Ok(());
        }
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
                    .flat_map(|base| base.apple_tracks.iter().chain(&base.appended).cloned()),
            )
            .collect();
        // What was sent before and is shown now is the playlist's; what is not shown yet is
        // never sent again.
        if holding.is_some() {
            self.next().holding_sent.retain(|key| !held.contains(key));
        }
        let mut seen_keys = HashSet::new();
        let candidates: Vec<(String, TrackRef)> = apple_music_held::mix_tracks(binding)
            .await
            .iter()
            .map(|track| keys.key(track))
            .filter(|key| {
                keys.library_copy(key).is_none()
                    && !elsewhere.contains(key)
                    && !held.contains(key)
                    && seen_keys.insert(key.clone())
            })
            .filter_map(|key| {
                let song = keys.catalog_id(&key).map(TrackRef::catalog)?;
                Some((key, song))
            })
            .collect();
        if let Some(holding) = holding
            && !held.is_empty()
        {
            self.next().pending_empty.remove(&holding.id);
        }
        // One Apple did not list is read empty twice anew once listed again, as any playlist.
        if holding.is_none()
            && let Some(id) = self.next().holding_playlist_id.clone()
        {
            self.next().pending_empty.remove(&id);
        }
        if candidates.is_empty() {
            return Ok(());
        }
        // One noted before that Apple did not list this time is made again only once Apple
        // answers 404 for it, which forgets the songs sent to it too: they go to the new one.
        // Asked before the songs sent are left out, so songs sent to a playlist Apple no longer
        // has do not wait for ever.
        if holding.is_none()
            && let Some(id) = self.next().holding_playlist_id.clone()
        {
            match binding.playlist_gone(&id).await {
                Ok(true) => {
                    let next = self.next();
                    next.holding_playlist_id = None;
                    next.holding_sent.clear();
                }
                Ok(false) => {
                    self.skipped(
                        "the Apple Music playlist of Rune's mixes was not listed but is there; \
                         it is appended to next time"
                            .to_owned(),
                    );
                    return Ok(());
                }
                Err(error) => {
                    return self.item_failed(error, "find the playlist of Rune's mixes");
                }
            }
        }
        // One asked for without an answer may be there: none is asked for again until Apple
        // lists it, and the songs of mixes wait for it, which the user is told of, the songs
        // sent with the request too.
        if holding.is_none() && self.next().holding_asked.is_some() {
            log::info!(
                "The Apple Music playlist of Rune's mixes asked for is not listed yet; it is \
                 appended to once it is"
            );
            self.summary.waiting_mixes_playlist = true;
            return Ok(());
        }
        let sent_before = self.next().holding_sent.clone();
        let (wanted_keys, wanted): (Vec<String>, Vec<TrackRef>) = candidates
            .into_iter()
            .filter(|(key, _)| !sent_before.contains(key))
            .unzip();
        if wanted.is_empty() {
            return Ok(());
        }
        // The playlist read empty is believed once the next sync reads it empty again, as one
        // that holds songs: what it holds is never appended twice.
        if let Some(holding) = holding {
            let next = self.next();
            if held.is_empty() && !next.pending_empty.contains(&holding.id) {
                next.pending_empty.insert(holding.id.clone());
                return Ok(());
            }
            next.pending_empty.remove(&holding.id);
        }
        self.check()?;
        let counted: fn(&mut AppleMusicSyncSummary) -> &mut u32 =
            |summary| &mut summary.holding_tracks_pushed;
        // The songs that count as sent, `sent` of them, beside those sent before.
        let noted = |sync: &mut Self, sent: usize| {
            let mut holding_sent = sent_before.clone();
            holding_sent.extend(wanted_keys[..sent].iter().cloned());
            sync.next().holding_sent = holding_sent;
        };
        self.progress.reach(MIXES_PROGRESS.0);
        match holding {
            Some(holding) => {
                self.append(
                    &holding.id,
                    &wanted,
                    0,
                    counted,
                    noted,
                    Some(MIXES_PROGRESS),
                )
                .await?;
            }
            None => {
                self.check()?;
                self.writer()?;
                // Noted on disk as asked for, with the songs it is asked with, before it is
                // asked: taken back only once Apple refused it.
                let first = wanted.len().min(PLAYLIST_TRACKS_BATCH);
                let asked = self.asked_under(keys, &seen.playlists);
                let asked_songs = &wanted_keys[..first];
                self.note_request(|state| {
                    state.holding_asked = Some(asked.clone());
                    state.holding_sent.extend(asked_songs.iter().cloned());
                })
                .await?;
                let made = match self
                    .writer()?
                    .create_playlist(
                        HOLDING_PLAYLIST_NAME,
                        Some(HOLDING_PLAYLIST_DESCRIPTION),
                        None,
                        &wanted[..first],
                    )
                    .await
                {
                    Ok(made) => made,
                    Err((error, may_be_made)) => {
                        if !may_be_made {
                            let asked_songs = asked_songs.to_vec();
                            self.take_back(move |state| {
                                state.holding_asked = None;
                                state.holding_sent.retain(|key| !asked_songs.contains(key));
                            })
                            .await?;
                        }
                        return self.item_failed(error, "make the playlist of Rune's mixes");
                    }
                };
                self.wrote = true;
                let next = self.next();
                next.holding_playlist_id = Some(made.id.clone());
                next.holding_asked = None;
                self.keep_progress().await?;
                bump(&mut self.summary.holding_tracks_pushed, first);
                self.append(
                    &made.id,
                    &wanted[first..],
                    first,
                    counted,
                    noted,
                    Some(MIXES_PROGRESS),
                )
                .await?;
            }
        }
        Ok(())
    }
}

/// What account a library that holds `library` and `listed` is of, as to the request `create`:
/// the one it was asked of when the sign-in is the one it was sent under (`hash`), else as its
/// mark tells; a request without a mark cannot tell.
fn create_verdict(
    create: &PendingCreate,
    hash: &Option<TokenHash>,
    library: &HashSet<&str>,
    listed: &HashSet<&str>,
) -> Verdict {
    state::asked_verdict(
        create.token_hash.as_ref(),
        create.account.as_ref(),
        hash.as_ref(),
        library,
        listed,
    )
}

/// Whether an Apple playlist holding `held`, by song key, answers a request to make one with
/// `asked`: it holds just the songs asked, in order. One that holds fewer may be the answer still
/// being made (see `may_answer_create`), or one the user made, which cannot be told: its removals
/// are never taken for Rune's. One that holds a song not asked is another playlist.
fn answers_create(held: &[String], asked: &[String]) -> bool {
    held == asked
}

/// Whether an Apple playlist holding `held`, by song key, may be the answer to a request to make
/// one with `asked` that Apple shows a few songs at a time: it holds some of the songs asked, or
/// none yet, and just those, in order.
fn may_answer_create(held: &[String], asked: &[String]) -> bool {
    is_subsequence(held, asked)
}

/// Whether `part` is `whole` with some songs left out, in order.
fn is_subsequence(part: &[String], whole: &[String]) -> bool {
    let mut whole = whole.iter();
    part.iter()
        .all(|key| whole.any(|candidate| candidate == key))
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

/// The base of the Rune playlist `playlist` bound to `answer`, which Apple made of the request
/// `create` and shows holding just the songs asked: both sides held each song asked, in its
/// place, as the request was made. What either side did since is merged as a change of its own.
/// The entries are those asked; of a request noted before they were, the base does not tell them
/// apart, and the sides are joined (see `merge::plan_songs`).
fn claimed_base(
    create: &PendingCreate,
    answer: &LibraryPlaylist,
    playlist: &StoredPlaylist,
) -> PlaylistBase {
    PlaylistBase {
        apple_tracks: create.tracks.clone(),
        appended: Vec::new(),
        appended_occurrences: Vec::new(),
        ..created_base(create, answer, playlist)
    }
}

/// The base of the Rune playlist `playlist` bound to `answer`, what Apple made of the request
/// `create`: Rune held the songs asked, as the request was made, and they were appended to
/// Apple, which holds each once a read shows it (see `PlaylistBase::confirm_appended_at`), as
/// one a sync makes holds its first songs. What either side did since is merged as a change of
/// its own, and what Rune holds that was not asked is appended. The entries are those asked; of
/// a request noted before they were, the base does not tell them apart, and the sides are joined
/// (see `merge::plan_songs`).
fn created_base(
    create: &PendingCreate,
    answer: &LibraryPlaylist,
    playlist: &StoredPlaylist,
) -> PlaylistBase {
    let occurrences = if create.occurrences.len() == create.tracks.len() {
        create.occurrences.clone()
    } else {
        Vec::new()
    };
    PlaylistBase {
        apple_id: answer.id.clone(),
        rune_id: playlist.id.clone(),
        name: create.name.clone(),
        group: create.group.clone(),
        rune_name: create.name.clone(),
        rune_group: playlist.group.clone(),
        can_edit: answer.can_append(),
        apple_tracks: Vec::new(),
        rune_tracks: create.tracks.clone(),
        rune_occurrences: occurrences.clone(),
        appended: create.tracks.clone(),
        appended_occurrences: occurrences,
        rune_local: Vec::new(),
        rune_local_tracks: Vec::new(),
        pending_import: false,
    }
}

/// Notes, as what the first sync compares with, the Apple playlist `apple` an import is about to
/// bring in as the Rune playlist `rune_id`, named `name` and holding `tracks` as entries of the
/// `occurrences` it makes them with, in the group of
/// Apple Music's playlists, which the first sync moves to its folder's group: the base is noted
/// before the Rune playlist is made, so no playlist an import made is left without one, and one
/// the import failed to make is forgotten by the first sync (see `PlaylistBase::pending_import`).
/// Nothing is noted once a sync was made, as the sync joins what comes in later. The account is
/// told by the playlists `listed` and the songs `songs` the import read under `sign_in`, None when
/// it could not read them (see `SyncState::own_for_import`). Fails when the state cannot be read
/// or written, or the account cannot be told, and the playlist is then not made.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn journal_import(
    binding: &AppleMusicBinding,
    sign_in: &ImportSignIn,
    listed: &[LibraryPlaylist],
    songs: Option<&AppleSongs>,
    apple: &LibraryPlaylist,
    rune_id: &str,
    name: &str,
    tracks: &[(String, TrackAbout)],
    occurrences: &[String],
) -> anyhow::Result<()> {
    let mut state = state::read(binding).await?.unwrap_or_default();
    if state.synced {
        return Ok(());
    }
    // Never the songs kept, which may be of the account signed in before, as a sign-in keeps
    // the lists until they are read again: what the import read under its sign-in alone.
    let read = songs.map(SongKeys::of_songs);
    let library: Option<HashSet<&str>> = read.as_ref().map(|keys| keys.library_songs().collect());
    let mut keys = SongKeys::default();
    if !state.own_for_import(
        sign_in.hash.as_ref(),
        library.as_ref(),
        &listed.iter().map(|playlist| playlist.id.as_str()).collect(),
    ) {
        anyhow::bail!("the account the sync state is of cannot be told yet");
    }
    // One Rune holds already, as an import made it and could not note so, keeps the base noted
    // of it; the import makes it no second time.
    if binding
        .rune_playlists
        .list()
        .await?
        .iter()
        .any(|playlist| playlist.imported_from.as_deref() == Some(apple.id.as_str()))
    {
        return Ok(());
    }
    for (track, about) in tracks {
        keys.note(track, about.catalog_id.as_deref());
    }
    let tracks: Vec<String> = tracks.iter().map(|(track, _)| keys.key(track)).collect();
    state
        .playlists
        .retain(|base| base.apple_id != apple.id && base.rune_id != rune_id);
    state.playlists.push(PlaylistBase {
        apple_id: apple.id.clone(),
        rune_id: rune_id.to_owned(),
        name: name.to_owned(),
        group: APPLE_MUSIC_PLAYLIST_GROUP.to_owned(),
        rune_name: name.to_owned(),
        rune_group: APPLE_MUSIC_PLAYLIST_GROUP.to_owned(),
        can_edit: apple.can_append(),
        apple_tracks: tracks.clone(),
        rune_tracks: tracks,
        rune_occurrences: occurrences.to_vec(),
        appended: Vec::new(),
        appended_occurrences: Vec::new(),
        rune_local: Vec::new(),
        rune_local_tracks: Vec::new(),
        pending_import: true,
    });
    debug_assert!(
        state
            .playlists
            .last()
            .is_some_and(PlaylistBase::knows_occurrences)
    );
    if !state::write_under(binding, &state, sign_in.changes).await? {
        anyhow::bail!("the sign-in changed");
    }
    Ok(())
}

/// Notes that the import made the Rune playlists it noted as the base of the first sync (see
/// `journal_import`): each noted as about to be made that Rune holds, as this import or one
/// before it made it, whose own note could not be kept. A Rune playlist missing for one of them
/// from now on was deleted in Rune, also when the note of what came in could not be kept beside
/// the playlists either (see `PlaylistBase::pending_import`). Under the sign-in the import began
/// under alone.
pub(crate) async fn confirm_imports(
    binding: &AppleMusicBinding,
    sign_in: &ImportSignIn,
) -> anyhow::Result<()> {
    let Some(mut state) = state::read(binding).await? else {
        return Ok(());
    };
    if state.synced {
        return Ok(());
    }
    let rune = binding.rune_playlists.list().await?;
    let mut confirmed = false;
    for base in state
        .playlists
        .iter_mut()
        .filter(|base| base.pending_import)
    {
        if rune.iter().any(|playlist| {
            playlist.id == base.rune_id
                && playlist.imported_from.as_deref() == Some(base.apple_id.as_str())
        }) {
            base.pending_import = false;
            confirmed = true;
        }
    }
    if confirmed && !state::write_under(binding, &state, sign_in.changes).await? {
        anyhow::bail!("the sign-in changed");
    }
    Ok(())
}

/// The sign-in an import runs under, taken as it begins, which what it notes is of alone.
pub(crate) struct ImportSignIn {
    /// The changes of the sign-in (see `AppleMusicBinding::token_changes`).
    pub(crate) changes: u64,
    /// The hash of its Music User Token, taken after `changes`: should another sign in
    /// meanwhile, `changes` tells.
    pub(crate) hash: Option<TokenHash>,
}

impl ImportSignIn {
    /// The sign-in of `binding` now.
    pub(crate) fn of(binding: &AppleMusicBinding) -> Self {
        let changes = binding.token_changes();
        Self {
            changes,
            hash: binding.tokens_now().as_ref().map(TokenHash::of),
        }
    }
}

/// Keeps, as what the first sync compares with, what an import learned beside its playlists
/// (see `journal_import`), while no sync was made yet: when the likes were imported and none are
/// noted yet, Apple's likes `liked`, by track; whether the library's own list of songs gave
/// songs; and the mark of the account `playlists`, Apple's playlists when they were read, and
/// `songs` tell. `songs` are the library's songs as the import read them under `sign_in`, if it
/// did: never the songs kept, which may be of the account signed in before (see
/// `AppleMusicBinding::new`). Answers whether it is kept, or there was nothing to keep.
pub(crate) async fn note_import(
    binding: &AppleMusicBinding,
    sign_in: &ImportSignIn,
    songs: Option<&AppleSongs>,
    liked: Option<&[String]>,
    playlists: Option<&[LibraryPlaylist]>,
) -> bool {
    if liked.is_none() && playlists.is_none() {
        return true;
    }
    let mut state = match state::read(binding).await {
        Ok(None) => SyncState::default(),
        Ok(Some(state)) if !state.synced => state,
        Ok(Some(_)) => return true,
        Err(error) => {
            log::warn!("Could not note what the Apple Music import brought in: {error:#}");
            return false;
        }
    };
    let keys = songs.map(SongKeys::of_songs).unwrap_or_default();
    let library: Option<HashSet<&str>> = songs.map(|_| keys.library_songs().collect());
    if !state.own_for_import(
        sign_in.hash.as_ref(),
        library.as_ref(),
        &playlists
            .into_iter()
            .flatten()
            .map(|playlist| playlist.id.as_str())
            .collect(),
    ) {
        log::info!("The account the Apple Music sync state is of cannot be told yet");
        return false;
    }
    // Since another account signed in, only a sync notes the likes.
    if state.likes.is_none()
        && !state.account_reset
        && let Some(liked) = liked
    {
        state.likes = Some(liked.iter().map(|track| keys.key(track)).collect());
    }
    if let Some(own) = songs.and_then(AppleSongs::library_read) {
        state.library_songs = own > 0;
    }
    if state.account.is_none()
        && let Some(playlists) = playlists
    {
        state.account = Some(state::AccountMark::of(
            keys.library_songs(),
            playlists.iter().map(|playlist| playlist.id.as_str()),
        ));
        state.token_hash.clone_from(&sign_in.hash);
    }
    // Under the sign-in the import began under alone.
    match state::write_under(binding, &state, sign_in.changes).await {
        Ok(written) => written,
        Err(error) => {
            log::warn!("Could not note what the Apple Music import brought in: {error:#}");
            false
        }
    }
}

/// What a binding holds of its syncs: the one under way, and the lock a sync and an import take,
/// so neither runs beside the other.
#[derive(Default)]
pub(crate) struct SyncSlot {
    pub(crate) lock: tokio::sync::Mutex<()>,
    pub(crate) running: Mutex<Option<Running>>,
}
