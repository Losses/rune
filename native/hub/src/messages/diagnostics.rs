use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct RunFsSelfTestRequest {
    pub path: String,
    pub db_path: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Deserialize, Serialize, RustSignal)]
pub struct FsSelfTestProgress {
    pub layer: String,
    pub outcome: FsSelfTestLayerOutcome,
    pub elapsed_ms: i64,
    pub detail: String,
}

#[derive(Deserialize, Serialize, SignalPiece, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsSelfTestLayerOutcome {
    Passed,
    Failed,
    Skipped,
}

/// Whether every layer of a filesystem self-test passed or was skipped.
#[derive(Deserialize, Serialize, SignalPiece, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsSelfTestOutcome {
    Passed,
    Failed,
}

#[derive(Deserialize, Serialize, RustSignal)]
pub struct RunFsSelfTestResponse {
    pub outcome: FsSelfTestOutcome,
    pub report_json: String,
    pub wal_probe: WalSelfTestResult,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Deserialize, Serialize, RustSignal, SignalPiece)]
pub struct WalSelfTestResult {
    pub supported: bool,
    pub detail: Option<String>,
}
