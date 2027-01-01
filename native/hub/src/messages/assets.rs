use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

use crate::RequestCallId;

/// Where a model or dictionary is currently being loaded from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, SignalPiece)]
pub enum AssetActiveSource {
    None,
    External,
    Bundled,
    Embedded,
}

/// Configuration mode for the remote offline data catalog.
///
/// Uses `DefaultSource` instead of `Default` because `default` is a reserved keyword in Dart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, SignalPiece)]
pub enum AssetManifestSourceMode {
    #[default]
    DefaultSource,
    Custom,
    Disabled,
}

/// Download lifecycle state for a single asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, SignalPiece)]
pub enum AssetDownloadState {
    Idle,
    Connecting,
    Downloading,
    Verifying,
    Extracting,
    Completed,
    Failed,
    Cancelled,
}

/// Combined installed, manifest, active-source, and live transfer status for an asset.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, SignalPiece)]
pub struct AssetStatusEntry {
    pub id: String,
    pub active_source: AssetActiveSource,
    pub installed_externally: bool,
    pub installed_version: Option<String>,
    pub installed_sha256: Option<String>,
    pub installed_size_bytes: Option<u64>,
    pub installed_disk_size_bytes: Option<u64>,
    pub available_in_manifest: bool,
    pub manifest_version: Option<String>,
    pub manifest_sha256: Option<String>,
    pub manifest_size_bytes: Option<u64>,
    pub update_available: bool,
    pub can_download: bool,
    pub download_state: AssetDownloadState,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    pub last_error: Option<String>,
}

/// Request the current snapshot of all known and manifest-listed assets.
#[derive(Clone, Debug, Default, Deserialize, Serialize, DartSignal)]
pub struct ListAssetsRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
}

impl RequestCallId for ListAssetsRequest {
    fn call_id(&self) -> Option<u64> {
        self.call_id
    }
}

/// Snapshot of known and manifest-listed assets plus manifest metadata.
#[derive(Clone, Debug, Deserialize, Serialize, RustSignal)]
pub struct ListAssetsResponse {
    pub source_mode: AssetManifestSourceMode,
    pub manifest_url: Option<String>,
    pub has_manifest: bool,
    pub total_external_bytes: u64,
    pub assets: Vec<AssetStatusEntry>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Configure the remote offline data catalog mode and optional custom URL.
#[derive(Clone, Debug, Default, Deserialize, Serialize, DartSignal)]
pub struct SetAssetManifestUrlRequest {
    #[serde(default)]
    pub source_mode: AssetManifestSourceMode,
    pub manifest_url: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

impl RequestCallId for SetAssetManifestUrlRequest {
    fn call_id(&self) -> Option<u64> {
        self.call_id
    }
}

/// Updated manifest source mode and URL after validation and persistence.
#[derive(Clone, Debug, Deserialize, Serialize, RustSignal)]
pub struct SetAssetManifestUrlResponse {
    pub source_mode: AssetManifestSourceMode,
    pub manifest_url: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Refresh the remote manifest from the configured URL and return the updated snapshot.
#[derive(Clone, Debug, Default, Deserialize, Serialize, DartSignal)]
pub struct RefreshAssetManifestRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
}

impl RequestCallId for RefreshAssetManifestRequest {
    fn call_id(&self) -> Option<u64> {
        self.call_id
    }
}

/// Updated asset snapshot after refreshing the remote manifest.
#[derive(Clone, Debug, Deserialize, Serialize, RustSignal)]
pub struct RefreshAssetManifestResponse {
    pub source_mode: AssetManifestSourceMode,
    pub manifest_url: Option<String>,
    pub has_manifest: bool,
    pub total_external_bytes: u64,
    pub assets: Vec<AssetStatusEntry>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Download, verify, install, and hot-load the specified asset.
#[derive(Clone, Debug, Default, Deserialize, Serialize, DartSignal)]
pub struct DownloadAssetRequest {
    pub asset_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

impl RequestCallId for DownloadAssetRequest {
    fn call_id(&self) -> Option<u64> {
        self.call_id
    }
}

/// Updated asset status after completing installation and activation.
#[derive(Clone, Debug, Deserialize, Serialize, RustSignal)]
pub struct DownloadAssetResponse {
    pub asset: AssetStatusEntry,
    pub total_external_bytes: u64,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Cancel an in-flight download for `asset_id`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, DartSignal)]
pub struct CancelAssetDownloadRequest {
    pub asset_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

impl RequestCallId for CancelAssetDownloadRequest {
    fn call_id(&self) -> Option<u64> {
        self.call_id
    }
}

/// Whether an active download was found and signalled to cancel.
#[derive(Clone, Debug, Deserialize, Serialize, RustSignal)]
pub struct CancelAssetDownloadResponse {
    pub cancelled: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Remove an externally installed asset and detach any active external runtime override.
#[derive(Clone, Debug, Default, Deserialize, Serialize, DartSignal)]
pub struct RemoveAssetRequest {
    pub asset_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

impl RequestCallId for RemoveAssetRequest {
    fn call_id(&self) -> Option<u64> {
        self.call_id
    }
}

/// Updated asset status after removal and deactivation.
#[derive(Clone, Debug, Deserialize, Serialize, RustSignal)]
pub struct RemoveAssetResponse {
    pub removed: bool,
    pub asset: AssetStatusEntry,
    pub total_external_bytes: u64,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Live progress event emitted during asset download, verification, or extraction.
#[derive(Clone, Debug, Deserialize, Serialize, RustSignal)]
pub struct AssetDownloadProgressEvent {
    pub asset_id: String,
    pub state: AssetDownloadState,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
}
