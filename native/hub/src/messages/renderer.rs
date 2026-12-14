use super::playback::CastLibraryState;
use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct AttachRendererRequest {
    pub fingerprint: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Deserialize, Serialize, RustSignal)]
pub struct AttachRendererResponse {
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct DetachRendererRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Serialize, Deserialize, SignalPiece, Clone)]
pub struct AttachedRenderer {
    pub fingerprint: String,
    pub alias: String,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct RendererAttachmentChanged {
    pub renderer: Option<AttachedRenderer>,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct RendererLinkLost {
    pub fingerprint: String,
    pub alias: String,
}

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct ListRenderersRequest {
    pub library_ids: Vec<String>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Serialize, Deserialize, SignalPiece, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendererAvailability {
    Available,
    Offline,
    NotApproved,
    NoControl,
    CantPlay,
}

#[derive(Serialize, Deserialize, SignalPiece, Clone)]
pub struct RendererCandidate {
    pub fingerprint: String,
    pub alias: String,
    pub attached: bool,
    pub availability: RendererAvailability,
    pub blocked_library_id: Option<String>,
    pub library_state: Option<CastLibraryState>,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct ListRenderersResponse {
    pub renderers: Vec<RendererCandidate>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

crate::implement_rinf_rust_signal_trait!(RendererAttachmentChanged);
crate::implement_rinf_rust_signal_trait!(RendererLinkLost);
