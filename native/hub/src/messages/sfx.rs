use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct SfxPlayRequest {
    pub path: String,
    #[serde(default)]
    pub call_id: Option<u64>,
    #[serde(default)]
    pub seq_id: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, SignalPiece)]
pub enum SfxClockState {
    Started,
    Tick,
    Completed,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize, RustSignal)]
pub struct SfxPlaybackClock {
    pub seq_id: u64,
    pub state: SfxClockState,
    pub position_ms: u64,
}
