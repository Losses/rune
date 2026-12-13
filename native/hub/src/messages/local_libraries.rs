use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

use super::{DeviceConnectionLevel, DeviceSyncLevel};

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct ListLocalLibrariesRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, SignalPiece, Debug)]
pub struct LocalLibrary {
    pub library_id: String,
    pub alias: String,
    pub path: String,
    pub owner_fingerprint: Option<String>,
    pub connection_access: Option<DeviceConnectionLevel>,
    pub sync_access: Option<DeviceSyncLevel>,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct ListLocalLibrariesResponse {
    pub libraries: Vec<LocalLibrary>,
    #[serde(default)]
    pub call_id: Option<u64>,
}
