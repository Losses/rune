use requests::NamedLibraries;
use rinf::{DartSignal, RustSignal};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, DartSignal, NamedLibraries)]
pub struct CompactLibraryDatabaseRequest {
    #[serde(default)]
    pub call_id: Option<u64>,
}

#[derive(Deserialize, Serialize, RustSignal)]
pub struct CompactLibraryDatabaseResponse {
    pub covers_normalized: u64,
    pub provenance_slimmed: u64,
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub vacuumed: bool,
    #[serde(default)]
    pub call_id: Option<u64>,
}
