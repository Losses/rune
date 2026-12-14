mod access;
pub mod api;
pub mod http;
pub(crate) mod libraries;
mod manager;
pub(crate) mod server_request;
pub mod sync;
pub(crate) mod sync_auth;
pub(crate) mod sync_worker;
pub use sync_worker::PairedAudioResolver;
use tokio_util::sync as tokio_util_sync;
pub mod utils;

pub use manager::{
    ServerManager, generate_or_load_certificates, get_or_generate_alias, update_root_password,
};
pub(crate) use manager::{classify_broadcast_start_error, classify_server_start_error};

use std::{
    path::PathBuf,
    sync::{Arc, Weak},
};

use anyhow::Result;
use axum::body::Bytes;
use log::error;
use tokio::sync::{RwLock, broadcast, watch};
use uuid::Uuid;

use ::discovery::{protocol::DiscoveryService, server::PermissionManager, utils::DeviceInfo};

use crate::{
    Session,
    backends::remote::encode_message,
    macros::dispatch_remote,
    messages::LibraryTaskStateChanged,
    node::NodeContext,
    utils::{Broadcaster, RinfRustSignal},
};

#[derive(Debug)]
pub struct BroadcastEnvelope {
    pub name: &'static str,
    pub record_id: Option<Uuid>,
    pub withhold_on_unknown: bool,
    pub request_id: Uuid,
    pub wire_frame: Bytes,
}

pub type BroadcastTx = broadcast::Sender<Arc<BroadcastEnvelope>>;
pub type FftTx = watch::Sender<Option<Bytes>>;

pub struct AppState {
    pub cover_temp_dir: PathBuf,
}

#[derive(Clone)]
pub struct ServerState {
    pub node: Weak<NodeContext>,
    pub app_state: Arc<AppState>,
    pub websocket_service: Arc<WebSocketService>,
    pub session_cancel: tokio_util_sync::CancellationToken,
    pub discovery_device_info: Arc<RwLock<DeviceInfo>>,
    pub permission_manager: Arc<RwLock<PermissionManager>>,
    pub device_scanner: Arc<DiscoveryService>,
}

pub struct WebSocketService {
    pub broadcast_tx: BroadcastTx,
    pub fft_tx: FftTx,
}

impl Default for WebSocketService {
    fn default() -> Self {
        WebSocketService::new()
    }
}

impl WebSocketService {
    pub fn new() -> Self {
        let (broadcast_tx, _) = broadcast::channel(256);
        let (fft_tx, _) = watch::channel(None);
        WebSocketService {
            broadcast_tx,
            fft_tx,
        }
    }

    pub fn has_subscribers(&self) -> bool {
        self.broadcast_tx.receiver_count() > 0 || self.fft_tx.receiver_count() > 0
    }

    pub async fn handle_addressed_message(
        &self,
        msg_type: &str,
        payload: Vec<u8>,
        session: Option<Session>,
        library_id: Option<Uuid>,
        node: &Arc<NodeContext>,
    ) -> Option<(String, Result<Vec<u8>>)> {
        dispatch_remote(msg_type, &payload, session, library_id, node).await
    }

    #[cfg(test)]
    async fn handle_message(
        &self,
        msg_type: &str,
        payload: Vec<u8>,
        session: Option<Session>,
        node: &Arc<NodeContext>,
    ) -> Option<(String, Result<Vec<u8>>)> {
        self.handle_addressed_message(msg_type, payload, session, None, node)
            .await
    }
}

impl Broadcaster for WebSocketService {
    fn broadcast(&self, message: &dyn RinfRustSignal) {
        let type_name = message.name();
        if type_name == "RealtimeFFT" {
            if self.fft_tx.receiver_count() == 0 {
                return;
            }
            let payload = match message.encode_to_vec() {
                Ok(payload) => payload,
                Err(e) => {
                    error!("Failed to encode RealtimeFFT message: {e}");
                    return;
                }
            };
            let request_id = Uuid::new_v4();
            let wire_frame = Bytes::from(encode_message(type_name, &payload, Some(request_id)));
            let _ = self.fft_tx.send(Some(wire_frame));
            return;
        }

        let (record_id, withhold_on_unknown, remote_scan) =
            match message.as_any().downcast_ref::<LibraryTaskStateChanged>() {
                Some(event) => (
                    Uuid::parse_str(event.state.record_id()).ok(),
                    false,
                    event.state.remote_scan_failure(),
                ),
                None => (None, type_name == "LibraryTaskStateChanged", None),
            };
        let payload = match remote_scan.map_or_else(
            || message.encode_to_vec(),
            |state| LibraryTaskStateChanged { state }.encode_to_vec(),
        ) {
            Ok(payload) => payload,
            Err(e) => {
                error!("Failed to encode message: {e}");
                return;
            }
        };

        let request_id = Uuid::new_v4();
        let wire_frame = Bytes::from(encode_message(type_name, &payload, Some(request_id)));
        let envelope = Arc::new(BroadcastEnvelope {
            name: type_name,
            record_id,
            withhold_on_unknown,
            request_id,
            wire_frame,
        });

        if let Err(e) = self.broadcast_tx.send(envelope) {
            error!("Failed to broadcast message: {e}");
        }
    }
}

impl Clone for WebSocketService {
    fn clone(&self) -> Self {
        WebSocketService {
            broadcast_tx: self.broadcast_tx.clone(),
            fft_tx: self.fft_tx.clone(),
        }
    }
}
