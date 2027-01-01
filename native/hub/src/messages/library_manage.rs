use requests::NamedLibraries;
use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct InitializeNodeRequest {
    pub config_path: String,
    #[serde(default)]
    pub cache_path: Option<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Deserialize, Serialize, RustSignal)]
pub struct InitializeNodeResponse {
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct CloseLibraryRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Deserialize, Serialize, RustSignal)]
pub struct CloseLibraryResponse {
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct ScanAudioLibraryRequest {
    pub force: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, SignalPiece, NamedLibraries)]
pub struct EmptyLibraryCleanupProposal {
    pub generation: u64,
    pub scan_run_id: String,
    pub count: u32,
    pub fingerprint: String,
}

#[derive(Clone, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct EmptyLibraryCleanupRequest {
    pub record_id: String,
    pub confirmation: Option<EmptyLibraryCleanupProposal>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct EmptyLibraryCleanupResponse {
    pub proposal: Option<EmptyLibraryCleanupProposal>,
    pub removed: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct AnalyzeAudioLibraryRequest {
    pub workload_factor: f32,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct DeduplicateAudioLibraryRequest {
    pub similarity_threshold: f32,
    pub workload_factor: f32,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(
    Serialize, Deserialize, SignalPiece, Clone, Copy, Debug, PartialEq, Eq, NamedLibraries,
)]
pub enum CancelTaskType {
    AnalyzeAudioLibrary,
    ScanAudioLibrary,
    DeduplicateAudioLibrary,
}

#[derive(Clone, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct CancelTaskRequest {
    pub record_id: String,
    pub r#type: CancelTaskType,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct CancelTaskResponse {
    pub record_id: String,
    pub r#type: CancelTaskType,
    pub state: super::LibraryTaskState,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Library records changed after a sync transaction or audio import.
#[derive(Deserialize, Serialize, RustSignal)]
pub struct LibraryContentChanged {
    pub path: String,
}
