use database::actions::metadata::MissingHostFilePolicy as MetadataMissingHostFilePolicy;
use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

use super::MixQuery;

/// Typed failures reported by the background share worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum ShareSyncFailure {
    ReadOnlyShare,
    ProbeFailed,
    ShareChanged,
    ObjectMissing,
    StoreUnavailable,
    CredentialsRejected,
    SchemaMismatch,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct LibrarySyncStatusUpdated {
    pub library_id: String,
    pub share_failure: Option<ShareSyncFailure>,
}

crate::implement_rinf_rust_signal_trait!(LibrarySyncStatusUpdated);

/// Whether a paired-device replica is waiting for its metadata pass to retry.
#[derive(Serialize, Deserialize, RustSignal)]
pub struct PeerMetadataSyncStatusUpdated {
    pub library_id: String,
    pub owner_fingerprint: String,
    pub retrying: bool,
}

crate::implement_rinf_rust_signal_trait!(PeerMetadataSyncStatusUpdated);

/// Whether the local worker is running a metadata pass for this paired replica.
#[derive(Serialize, Deserialize, RustSignal)]
pub struct PeerMetadataSyncActivityChanged {
    /// The ID of the local replica library being synchronized.
    pub library_id: String,
    /// True when a metadata pass starts, false when it ends or is cancelled.
    pub active: bool,
}

crate::implement_rinf_rust_signal_trait!(PeerMetadataSyncActivityChanged);

/// Measured work of a running replica metadata receive pass: candidates
/// reconciled so far, and the exact candidate total of the snapshot being
/// reconciled when its descriptor has been received. Counts restart when a
/// recovery opens a new snapshot; an idle peer sends no progress at all.
#[derive(Serialize, Deserialize, RustSignal)]
pub struct PeerMetadataSyncProgressUpdated {
    pub library_id: String,
    pub owner_fingerprint: String,
    pub applied: u64,
    pub total: Option<u64>,
}

crate::implement_rinf_rust_signal_trait!(PeerMetadataSyncProgressUpdated);

/// A device-local selection for persistent audio downloads.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct SetDownloadRuleRequest {
    pub request_id: String,
    pub queries: Vec<MixQuery>,
    pub mix_id: Option<i32>,
    pub enabled: bool,
    pub delete_unselected_files: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct SetDownloadRuleResponse {
    pub request_id: String,
    pub rule_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct RemoveDownloadRuleRequest {
    pub request_id: String,
    pub rule_id: String,
    pub delete_unselected_files: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}
#[derive(Serialize, Deserialize, RustSignal)]
pub struct RemoveDownloadRuleResponse {
    pub request_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Copy, Serialize, Deserialize, SignalPiece)]
pub enum MissingHostFilePolicy {
    RemoveEverywhere,
    KeepAsRemote,
}

impl From<MetadataMissingHostFilePolicy> for MissingHostFilePolicy {
    fn from(value: MetadataMissingHostFilePolicy) -> Self {
        match value {
            MetadataMissingHostFilePolicy::RemoveEverywhere => Self::RemoveEverywhere,
            MetadataMissingHostFilePolicy::KeepAsRemote => Self::KeepAsRemote,
        }
    }
}
impl From<MissingHostFilePolicy> for MetadataMissingHostFilePolicy {
    fn from(value: MissingHostFilePolicy) -> Self {
        match value {
            MissingHostFilePolicy::RemoveEverywhere => Self::RemoveEverywhere,
            MissingHostFilePolicy::KeepAsRemote => Self::KeepAsRemote,
        }
    }
}

/// Runtime lifecycle state of the local media server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum MediaServerStatus {
    Stopped,
    Starting,
    Running,
}

/// Typed failures for starting the local media server or its LAN broadcast.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum MediaServerFailure {
    ServerPortInUse { port: u16 },
    ServerStartFailed,
    BroadcastPortInUse { port: u16 },
    BroadcastStartFailed,
}

/// Broadcast whenever the media server or its LAN broadcast changes runtime
/// state, or when an asynchronous startup attempt fails.
#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct MediaServerStatusUpdated {
    pub status: MediaServerStatus,
    pub broadcasting: bool,
    /// Present when an asynchronous startup attempt failed (either the server
    /// itself or its LAN broadcast).
    pub startup_failure: Option<MediaServerFailure>,
}

crate::implement_rinf_rust_signal_trait!(MediaServerStatusUpdated);

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct GetSyncSettingsRequest {
    pub request_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}
#[derive(Serialize, Deserialize, RustSignal)]
pub struct GetSyncSettingsResponse {
    pub request_id: String,
    pub media_server: bool,
    pub media_server_status: MediaServerStatus,
    pub broadcast: bool,
    pub broadcasting: bool,
    pub accept_remote_control: bool,
    pub accept_sync: bool,
    pub auto_device_sync: bool,
    pub auto_share_sync: bool,
    pub missing_host_file: MissingHostFilePolicy,
    #[serde(default)]
    pub call_id: Option<u64>,
}
/// Changes the named sync settings. An absent field is left as it is, so writers that each
/// change a different setting do not overwrite one another.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct SetSyncSettingsRequest {
    pub request_id: String,
    pub media_server: Option<bool>,
    pub broadcast: Option<bool>,
    pub accept_remote_control: Option<bool>,
    pub accept_sync: Option<bool>,
    pub auto_device_sync: Option<bool>,
    pub auto_share_sync: Option<bool>,
    pub missing_host_file: Option<MissingHostFilePolicy>,
    #[serde(default)]
    pub call_id: Option<u64>,
}
#[derive(Serialize, Deserialize, RustSignal)]
pub struct SetSyncSettingsResponse {
    pub request_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Sync one library stored in a shared folder with that folder now. The answer comes when the
/// pass has ended.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct SyncShareLibraryRequest {
    pub library_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}
#[derive(Serialize, Deserialize, RustSignal)]
pub struct SyncShareLibraryResponse {
    pub share_failure: Option<ShareSyncFailure>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Why a sync of an Apple Music library with the user's Apple Music account failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum AppleMusicSyncFailure {
    /// No library on this device has the record id.
    NotFound,
    /// The library is not an Apple Music library.
    NotAppleMusic,
    /// The library holds no sign-in, or Apple rejects it: the user has to sign in again.
    SignInRequired,
    /// Apple Music or the network cannot answer now; a later sync may work.
    Unavailable,
    /// Apple Music refused a request though the sign-in works.
    Refused,
    /// Apple Music answered in a way the sync cannot use.
    UnexpectedResponse,
    /// The sign-in changed, or the library was removed, while the sync ran, so it stopped
    /// without noting what it saw.
    Interrupted,
    /// What Rune keeps of the library on this device could not be read or written.
    LocalRecordsUnavailable,
}

/// The most `AppleMusicSyncSummary::failed_item_details` a sync keeps.
pub const MAX_FAILED_ITEM_DETAILS: usize = 20;

/// What a sync of an Apple Music library changed, and what it could not change. Every count is
/// of this sync alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub struct AppleMusicSyncSummary {
    /// Songs liked in Rune that were liked on Apple Music.
    pub likes_pushed: u32,
    /// Songs unliked in Rune whose like was removed on Apple Music. A dislike is never removed.
    pub unlikes_pushed: u32,
    /// Songs liked on Apple Music that were liked in Rune.
    pub likes_pulled: u32,
    /// Songs unliked on Apple Music that were unliked in Rune.
    pub unlikes_pulled: u32,
    /// Rune playlists made on Apple Music.
    pub playlists_created: u32,
    /// Apple Music playlists brought into Rune.
    pub playlists_pulled: u32,
    /// Rune playlists removed because their Apple Music playlist was deleted.
    pub playlists_removed: u32,
    /// Rune playlists renamed or moved to another group as their Apple Music playlist was.
    pub playlists_updated: u32,
    /// Songs added to Apple Music playlists.
    pub tracks_pushed: u32,
    /// Songs added to Rune playlists from Apple Music.
    pub tracks_pulled: u32,
    /// Songs removed from Rune playlists, or moved, as on Apple Music.
    pub tracks_removed: u32,
    /// Catalog songs Rune's mixes play added to the playlist that holds them on Apple Music.
    pub holding_tracks_pushed: u32,
    /// Songs that could not be written to Apple Music, as Apple has no song to name them by.
    pub unsynced_tracks: u32,
    /// Items whose read or write failed; the next sync tries them again.
    pub failed_items: u32,
    /// Why items failed, in English, one per counted item, at most `MAX_FAILED_ITEM_DETAILS`;
    /// the rest are counted in `failed_item_details_omitted`, so that the two add up to
    /// `failed_items`. They never hold a token.
    #[serde(default)]
    pub failed_item_details: Vec<String>,
    /// How many failed items have no entry in `failed_item_details`.
    #[serde(default)]
    pub failed_item_details_omitted: u32,
    /// Songs removed from Rune playlists that stay on Apple Music: Apple's API cannot remove
    /// songs from a playlist.
    pub local_only_removals: u32,
    /// Rune playlists reordered in Rune only: Apple's API cannot reorder a playlist.
    pub local_only_reorders: u32,
    /// Rune playlists renamed in Rune only: Apple's API cannot rename a playlist.
    pub local_only_renames: u32,
    /// Rune playlists moved to another group in Rune only: Apple's API cannot move a playlist
    /// to another folder.
    pub local_only_regroups: u32,
    /// Playlists deleted in Rune that stay on Apple Music: Apple's API cannot delete a playlist.
    pub local_only_deleted_playlists: u32,
    /// Rune playlists changed in Rune whose Apple Music playlist was deleted, kept in Rune only.
    pub local_only_kept_playlists: u32,
    /// Songs added in Rune to playlists Apple Music does not let the user change, as the
    /// Favorite Songs or a playlist subscribed to, kept in Rune only.
    pub read_only_playlist_edits: u32,
    /// Songs liked in Rune that the user dislikes on Apple Music, which no sync writes over:
    /// they stay liked in Rune only.
    pub local_only_likes: u32,
    /// Whether the library is signed in to another Apple Music account than at the last sync:
    /// what that sync saw was set aside, and both sides were joined as at a first sync, without
    /// removing anything from Rune.
    pub account_changed: bool,
    /// Songs appended to Apple Music playlists that Apple did not show afterwards: they stay in
    /// Rune, and are not sent again.
    pub unconfirmed_tracks: u32,
    /// The names of the Rune playlists Apple Music was asked to make without an answer, whose
    /// Apple Music playlist was not found yet: they are not synced, nor asked for again, until
    /// Apple Music lists what it made.
    pub waiting_playlists: Vec<String>,
    /// The Rune playlists Rune asked Apple Music to make, by name, for which Apple Music lists a
    /// playlist of the name in its folder that cannot be told to hold just the songs asked, as
    /// it holds others, or cannot be read: it is not taken for the one asked, and they are not
    /// synced until Apple Music shows one holding just those songs, or the user names or groups
    /// them anew in Rune.
    pub mismatched_playlists: Vec<String>,
    /// The groups of the playlist folders Apple Music was asked to make without an answer,
    /// whose folder was not found yet: the Rune playlists of each are not made on Apple Music,
    /// nor the folder asked for again, until Apple Music lists it. A playlist moved to another
    /// group in Rune no longer waits for it.
    pub waiting_folders: Vec<String>,
    /// Whether the playlist that holds the catalog songs of Rune's mixes was asked of Apple Music
    /// without an answer, and was not found yet: those songs are not synced, nor the playlist
    /// asked for again, until Apple Music lists it. Turning off the sync of mixes forgets the
    /// request.
    pub waiting_mixes_playlist: bool,
}

/// Lets a sync of the Apple Music library of the record `record_id` append the catalog songs of
/// Rune's mixes to the user's Apple Music, or stops it. The choice is kept on this device, with
/// the library's records; it is off until the user turns it on.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct SetAppleMusicSyncMixesRequest {
    pub record_id: String,
    pub enabled: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}
/// Sent once the choice is kept. A failure is a typed request failure.
#[derive(Serialize, Deserialize, RustSignal)]
pub struct SetAppleMusicSyncMixesResponse {
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Syncs the Apple Music library of the record `library_id` with the user's Apple Music account
/// now: likes both ways, playlists both ways as far as Apple's API allows, and, when the user lets
/// them, the catalog songs Rune's mixes play. The answer comes when the sync has ended.
#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct SyncAppleMusicLibraryRequest {
    /// The record id of the Apple Music library.
    pub library_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}
/// Sent once the sync has ended: `failure` says why it failed, and `summary` what it changed.
/// A sync that failed may have changed something before it stopped, which `summary` counts.
#[derive(Serialize, Deserialize, RustSignal)]
pub struct SyncAppleMusicLibraryResponse {
    pub failure: Option<AppleMusicSyncFailure>,
    /// The technical reason of `failure`, in English, at most 1000 characters, never holding a
    /// token.
    #[serde(default)]
    pub failure_detail: Option<String>,
    pub summary: AppleMusicSyncSummary,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// How far a sync of the Apple Music library of the record `library_id` is, sent while it runs:
/// from 0.0 up to, but never reaching, 1.0, and never lower than an earlier one of the same sync.
/// The sync's response tells that it ended.
#[derive(Serialize, Deserialize, RustSignal)]
pub struct AppleMusicSyncProgressUpdated {
    /// The record id of the Apple Music library, as in `SyncAppleMusicLibraryRequest`.
    pub library_id: String,
    pub progress: f64,
}

crate::implement_rinf_rust_signal_trait!(AppleMusicSyncProgressUpdated);
