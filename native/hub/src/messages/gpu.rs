use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

/// Outcome classification returned by [`LookupGpuBenchmarkResponse`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, SignalPiece)]
pub enum GpuMatchStatus {
    PciExact,
    PciArchFallback,
    Exact,
    FuzzyVersion,
    Substring,
    GenericAppleSilicon,
    Blocklisted,
    NotFound,
}

/// Device-local request to resolve a renderer GPU name (and optional PCI IDs)
/// against the embedded catalog.
#[derive(Clone, Debug, Deserialize, Serialize, DartSignal)]
pub struct LookupGpuBenchmarkRequest {
    pub renderer_name: String,
    pub is_mobile_hint: Option<bool>,
    #[serde(default)]
    pub vendor_id: Option<u32>,
    #[serde(default)]
    pub device_id: Option<u32>,
    #[serde(default)]
    pub revision_id: Option<u32>,
    #[serde(default)]
    pub call_id: Option<u64>,
}

/// Resolved GPU benchmark score (uncapped 1080p FPS), tier, and driver quirks
/// bitmask for the local device.
#[derive(Clone, Debug, Deserialize, Serialize, RustSignal)]
pub struct LookupGpuBenchmarkResponse {
    pub status: GpuMatchStatus,
    pub matched_key: Option<String>,
    pub score: Option<u32>,
    pub onscreen_fps: Option<u32>,
    pub tier: Option<u8>,
    pub confidence_pct: Option<u8>,
    pub is_imputed: bool,
    #[serde(default)]
    pub quirks: u32,
    #[serde(default)]
    pub call_id: Option<u64>,
}
