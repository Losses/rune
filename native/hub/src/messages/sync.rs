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
#[derive(Serialize, Deserialize, DartSignal)]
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

#[derive(Serialize, Deserialize, DartSignal)]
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

#[derive(Serialize, Deserialize, DartSignal)]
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
#[derive(Serialize, Deserialize, DartSignal)]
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
#[derive(Serialize, Deserialize, DartSignal)]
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
