use rinf::{DartSignal, RustSignal, SignalPiece};
use serde::{Deserialize, Serialize};

use super::{DeviceConnectionLevel, DeviceSyncLevel};

#[derive(Serialize, Deserialize, SignalPiece, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeerLibraryKind {
    #[default]
    Native,
    RemoteService,
}

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct ListPeerLibrariesRequest {
    pub fingerprint: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, SignalPiece, Debug)]
pub struct PeerLibrary {
    pub library_id: String,
    pub alias: String,
    pub added: bool,
    pub connection: DeviceConnectionLevel,
    pub sync: DeviceSyncLevel,
    #[serde(default)]
    pub kind: PeerLibraryKind,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct ListPeerLibrariesResponse {
    pub libraries: Vec<PeerLibrary>,
    #[serde(default)]
    pub can_control: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, DartSignal)]
pub struct AddRemoteLibraryRequest {
    pub fingerprint: String,
    pub library_id: String,
    pub alias: String,
    pub connection: DeviceConnectionLevel,
    pub sync: DeviceSyncLevel,
    #[serde(default)]
    pub call_id: Option<u64>,
    #[serde(default)]
    pub kind: PeerLibraryKind,
}

#[derive(Serialize, Deserialize, RustSignal)]
pub struct AddRemoteLibraryResponse {
    pub record_id: String,
    #[serde(default)]
    pub call_id: Option<u64>,
}
