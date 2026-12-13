use crate::access_policy::{Action, RuneAccessPolicy};
use discovery::access_policy::{AccessPolicy, PeerIdentity};
use std::time::Duration;
use std::{net::SocketAddr, sync::Arc};

use axum::{
    Extension,
    body::Bytes,
    extract::{
        ConnectInfo, State,
        ws::{
            CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade,
            rejection::WebSocketUpgradeRejection,
        },
    },
    http::StatusCode,
    http::{HeaderMap, HeaderName, HeaderValue, header::HOST},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use log::{debug, error, info, warn};
use tokio::{
    sync::{Mutex, Semaphore, broadcast::Receiver, broadcast::error::RecvError, mpsc, watch},
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

use crate::{
    Session,
    backends::remote::{decode_message_with_library_id, encode_message},
    macros::{RequestScope, capability_snapshot, request_scope},
    messages::{RemoteRequestFailed, RequestCapabilities, RequestCapability},
    node::NodeContext,
    request_error::{FailedCall, classify, request_failure_cause},
    server::{BroadcastEnvelope, ServerManager, ServerState, sync_auth::AuthenticatedFingerprint},
};
use discovery::endpoint::{DeviceAddress, DeviceScheme};
use discovery::protocol_version::{
    Compatibility, DEVICE_ALIAS_HEADER, PROTOCOL_VERSION, PROTOCOL_VERSION_HEADER, ProtocolVersion,
    compatibility,
};
use discovery::server::{User, UserStatus};
use std::future;
use tokio::time as tokio_time;

async fn capabilities_for_peer(
    node: &NodeContext,
    peer: &PeerIdentity,
) -> Option<RequestCapabilities> {
    let capabilities = capability_snapshot(node).ok()?;
    let library_id = node
        .current_ui()
        .await
        .ok()
        .and_then(|params| params.library_id);
    Some(node.capabilities_for_peer(capabilities, peer, library_id))
}

const ORDERED_RPC_QUEUE_CAPACITY: usize = 64;
const CONCURRENT_RPC_LIMIT: usize = 16;

fn is_ordered_rpc(msg_type: &str) -> bool {
    request_scope(msg_type) == Some(RequestScope::Session)
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn tailor_capability_envelope(
    envelope: &BroadcastEnvelope,
    capabilities: &RequestCapabilities,
) -> Bytes {
    match rinf::serialize(capabilities) {
        Ok(payload) => Bytes::from(encode_message(
            envelope.name,
            &payload,
            Some(envelope.request_id),
        )),
        Err(error) => {
            error!("Could not encode controller capabilities: {error}");
            envelope.wire_frame.clone()
        }
    }
}

/// Whether a pre-parsed broadcast envelope must be withheld from paired devices because it
/// references a library kept only on this device. Runs in O(1) without decoding the wire frame.
pub(crate) fn withheld_envelope(
    access_policy: &RuneAccessPolicy,
    envelope: &BroadcastEnvelope,
) -> bool {
    if envelope.name != "LibraryTaskStateChanged" {
        return false;
    }
    match envelope.record_id {
        Some(record) => access_policy.is_device_only(record),
        None => envelope.withhold_on_unknown,
    }
}

/// Whether a broadcast must not reach a paired device because it tells about a library kept on
/// this device. Only the task state names its library, by record. Content changes name none:
/// the bindings of such libraries broadcast to this device's own UI only, so they never get here.
/// A message that cannot be read is withheld.
#[cfg(test)]
pub(crate) fn withheld_library_event(
    access_policy: &RuneAccessPolicy,
    name: &str,
    payload: &[u8],
) -> bool {
    if name != "LibraryTaskStateChanged" {
        return false;
    }
    let Ok(changed) = rinf::deserialize::<crate::messages::LibraryTaskStateChanged>(payload) else {
        return true;
    };
    uuid::Uuid::parse_str(changed.state.record_id())
        .is_ok_and(|record| access_policy.is_device_only(record))
}

pub async fn websocket_handler(
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    Extension(AuthenticatedFingerprint(fingerprint)): Extension<AuthenticatedFingerprint>,
    Extension(manager): Extension<Arc<ServerManager>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    // Take the token before reading the setting: a session admitted just before remote
    // control is switched off then still holds the token that the switch cancels.
    let remote_control_cancel = manager.remote_control_token();
    let Some(node) = state.node.upgrade() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // Controllers already handle 404 from a device that does not offer remote control. It
    // answers every request, well-formed upgrade or not, as a missing route would.
    if !node.sync_settings.read().await.accept_remote_control {
        return StatusCode::NOT_FOUND.into_response();
    }
    drop(node);
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return rejection.into_response(),
    };
    let (local_version, local_alias) = {
        let info = state.discovery_device_info.read().await;
        (
            info.protocol_version.unwrap_or(PROTOCOL_VERSION),
            info.alias.clone(),
        )
    };
    let version_header = HeaderName::from_static(PROTOCOL_VERSION_HEADER);
    let mut response_headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&local_version.to_string()) {
        response_headers.insert(version_header.clone(), value);
    }
    // The client names this device in its "needs update" message.
    if let Ok(alias) = HeaderValue::from_str(&local_alias) {
        response_headers.insert(HeaderName::from_static(DEVICE_ALIAS_HEADER), alias);
    }
    let peer_version = headers
        .get(&version_header)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| ProtocolVersion::parse(value).ok());
    // Controllers reach this device at the address they dialled, which the Host header
    // carries together with the port.
    let base_url = headers
        .get(HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<DeviceAddress>().ok())
        .and_then(|address| address.url(DeviceScheme::Https, "/").ok());
    let user = state
        .permission_manager
        .read()
        .await
        .verify_by_fingerprint(&fingerprint)
        .await
        .filter(|user| user.status == UserStatus::Approved);
    match user {
        Some(user) => {
            let compatible = peer_version.is_some_and(|version| {
                matches!(
                    compatibility(local_version, version),
                    Compatibility::Compatible { .. }
                )
            });
            if !compatible {
                return (StatusCode::UPGRADE_REQUIRED, response_headers).into_response();
            }
            info!("Connection authorized for {} @ {}", user.alias, addr);
            let Some(base_url) = base_url else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let broadcast_rx = state.websocket_service.broadcast_tx.subscribe();
            let mut fft_rx = state.websocket_service.fft_tx.subscribe();
            // Skip any stale FFT frame sent before this client connected.
            fft_rx.borrow_and_update();
            (
                response_headers,
                ws.on_upgrade(move |socket| {
                    handle_socket(
                        socket,
                        state,
                        user,
                        base_url,
                        broadcast_rx,
                        fft_rx,
                        remote_control_cancel,
                    )
                }),
            )
                .into_response()
        }
        None => {
            warn!("Unauthorized connection attempt from {}", addr);
            StatusCode::UNAUTHORIZED.into_response()
        }
    }
}

pub async fn handle_socket(
    socket: WebSocket,
    state: Arc<ServerState>,
    user: User,
    base_url: url::Url,
    mut broadcast_rx: Receiver<Arc<BroadcastEnvelope>>,
    mut fft_rx: watch::Receiver<Option<Bytes>>,
    remote_control_cancel: CancellationToken,
) {
    let mut changes = state.permission_manager.read().await.changes();
    let Some(node) = state.node.upgrade() else {
        return;
    };
    let Ok(session) = node.session() else {
        return;
    };
    let policy = node.access_policy.clone();
    let controller_guard = policy
        .check(
            &PeerIdentity {
                fingerprint: user.fingerprint.clone(),
                public_key: user.public_key.clone(),
            },
            &Action::Control,
        )
        .is_ok()
        .then(|| session.attach_controller(user.fingerprint.clone(), user.alias.clone()));
    let controller_cancel = controller_guard
        .as_ref()
        .map(|guard| guard.cancellation_token());
    let is_controller = controller_cancel.is_some();
    drop(node);
    let peer = PeerIdentity {
        fingerprint: user.fingerprint.clone(),
        public_key: user.public_key.clone(),
    };
    let permission_manager = state.permission_manager.clone();
    let session_cancel = state.session_cancel.clone();
    let session_fingerprint = user.fingerprint.clone();
    let controller_watch_cancel = CancellationToken::new();
    let controller_watch = {
        let policy = policy.clone();
        let peer = peer.clone();
        let cancel = controller_watch_cancel.clone();
        let mut changes = policy.changes();
        tokio::spawn(async move {
            let Some(guard) = controller_guard else {
                return;
            };
            loop {
                if policy.check(&peer, &Action::Control).is_err() {
                    break;
                }
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    result = changes.changed() => if result.is_err() { break; },
                }
            }
            drop(guard);
        })
    };
    let (mut sender, receiver) = socket.split();
    let receiver = Arc::new(Mutex::new(receiver));
    let (tx, mut rx) = mpsc::channel(32);

    let alias = user.alias.clone();
    let fingerprint = user.fingerprint.clone();

    info!("[{alias}] WebSocket connection established");

    // Clone alias for send_task
    let send_task_alias = alias.clone();
    let send_task = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if let Err(e) = sender.send(msg).await {
                error!("[{send_task_alias}] Failed to send message: {e}");
                break;
            }
        }
    });

    // Clone alias for incoming task
    let incoming_tx = tx.clone();
    let incoming_alias = alias.clone();
    let incoming_public_key = peer.public_key.clone();
    let incoming_receiver = receiver.clone();
    let outgoing_node = state.node.clone();
    enum IncomingEnd {
        PeerClose(Option<CloseFrame>),
        Ended,
    }
    struct IncomingRpc {
        msg_type: String,
        msg_payload: Vec<u8>,
        uuid: uuid::Uuid,
        library_id: Option<uuid::Uuid>,
    }

    async fn dispatch_incoming_rpc(
        state: &ServerState,
        rpc: IncomingRpc,
        session: Session,
        alias: &str,
        tx: &mpsc::Sender<WsMessage>,
    ) {
        let Some(node) = state.node.upgrade() else {
            return;
        };
        let IncomingRpc {
            msg_type,
            msg_payload,
            uuid,
            library_id,
        } = rpc;
        let result = state
            .websocket_service
            .handle_addressed_message(&msg_type, msg_payload, Some(session), library_id, &node)
            .await;
        if let Some((resp_type, response)) = result {
            let (response_type, response) = match response {
                Ok(response) => (resp_type, response),
                Err(e) => {
                    error!("[{alias}] Failed to handle {msg_type}: {e:#}");
                    let failure = remote_failure(msg_type, &e);
                    match rinf::serialize(&failure) {
                        Ok(payload) => ("RemoteRequestFailed".to_owned(), payload),
                        Err(error) => {
                            error!("[{alias}] Failed to encode request failure: {error}");
                            return;
                        }
                    }
                }
            };

            let response_payload = encode_message(&response_type, &response, Some(uuid));
            if let Err(e) = tx.send(WsMessage::Binary(response_payload.into())).await {
                error!("[{alias}] Failed to queue response: {e}");
            }
        }
    }

    let incoming = async move {
        let (ordered_tx, mut ordered_rx) = mpsc::channel::<IncomingRpc>(ORDERED_RPC_QUEUE_CAPACITY);
        let ordered_state = Arc::clone(&state);
        let ordered_tx_resp = incoming_tx.clone();
        let ordered_alias = incoming_alias.clone();
        let ordered_fingerprint = fingerprint.clone();
        let ordered_public_key = incoming_public_key.clone();
        let ordered_base_url = base_url.clone();
        let _ordered_worker = AbortOnDrop(tokio::spawn(async move {
            while let Some(rpc) = ordered_rx.recv().await {
                let session = Session {
                    fingerprint: ordered_fingerprint.clone(),
                    public_key: ordered_public_key.clone(),
                    base_url: ordered_base_url.clone(),
                };
                dispatch_incoming_rpc(
                    &ordered_state,
                    rpc,
                    session,
                    &ordered_alias,
                    &ordered_tx_resp,
                )
                .await;
            }
        }));

        let concurrent_permits = Arc::new(Semaphore::new(CONCURRENT_RPC_LIMIT));
        let mut concurrent_tasks = JoinSet::new();

        loop {
            while concurrent_tasks.try_join_next().is_some() {}
            let message = incoming_receiver.lock().await.next().await;
            let msg = match message {
                Some(Ok(msg)) => msg,
                Some(Err(error)) => {
                    warn!("[{incoming_alias}] WebSocket receive failed: {error}");
                    break;
                }
                None => break,
            };
            match msg {
                WsMessage::Close(frame) => {
                    return IncomingEnd::PeerClose(frame);
                }
                WsMessage::Binary(payload)
                    if let Some((msg_type, msg_payload, uuid, library_id)) =
                        decode_message_with_library_id(&payload) =>
                {
                    debug!("[{incoming_alias}] Received: {msg_type}");
                    let rpc = IncomingRpc {
                        msg_type,
                        msg_payload,
                        uuid,
                        library_id,
                    };
                    if is_ordered_rpc(&rpc.msg_type) {
                        if ordered_tx.send(rpc).await.is_err() {
                            break;
                        }
                    } else {
                        let Ok(permit) = Arc::clone(&concurrent_permits).acquire_owned().await
                        else {
                            break;
                        };
                        let task_state = Arc::clone(&state);
                        let task_tx = incoming_tx.clone();
                        let task_alias = incoming_alias.clone();
                        let session = Session {
                            fingerprint: fingerprint.clone(),
                            public_key: incoming_public_key.clone(),
                            base_url: base_url.clone(),
                        };
                        concurrent_tasks.spawn(async move {
                            let _permit = permit;
                            dispatch_incoming_rpc(&task_state, rpc, session, &task_alias, &task_tx)
                                .await;
                        });
                    }
                }
                _ => {}
            }
        }

        drop(incoming_tx);
        IncomingEnd::Ended
    };

    // Clone alias for outgoing task
    let broadcast_tx = tx.clone();
    let outgoing_alias = alias.clone();
    let outgoing_policy = policy.clone();
    let outgoing_peer = peer.clone();
    let outgoing = async move {
        enum OutgoingFrame {
            Envelope(Arc<BroadcastEnvelope>),
            Capabilities(Bytes),
            Fft(Bytes),
        }

        let mut grant_changes = outgoing_policy.changes();
        if is_controller
            && let Some(node) = outgoing_node.upgrade()
            && let Some(capabilities) = capabilities_for_peer(&node, &outgoing_peer).await
            && capabilities.set_liked_request != RequestCapability::Available
            && let Ok(payload) = rinf::serialize(&capabilities)
        {
            let message = encode_message("RequestCapabilities", &payload, None);
            if broadcast_tx
                .send(WsMessage::Binary(message.into()))
                .await
                .is_err()
            {
                return;
            }
        }
        loop {
            let next = tokio::select! {
                message = broadcast_rx.recv() => match message {
                    Ok(envelope) => Some(OutgoingFrame::Envelope(envelope)),
                    Err(RecvError::Lagged(skipped)) => {
                        warn!(
                            "[{outgoing_alias}] Broadcast receiver lagged by {skipped} messages; pushing fresh capabilities"
                        );
                        let Some(node) = outgoing_node.upgrade() else {
                            break;
                        };
                        if outgoing_policy
                            .check(&outgoing_peer, &Action::Control)
                            .is_ok()
                            && let Some(capabilities) =
                                capabilities_for_peer(&node, &outgoing_peer).await
                            && let Ok(payload) = rinf::serialize(&capabilities)
                        {
                            Some(OutgoingFrame::Capabilities(Bytes::from(encode_message(
                                "RequestCapabilities",
                                &payload,
                                None,
                            ))))
                        } else {
                            None
                        }
                    }
                    Err(RecvError::Closed) => break,
                },
                changed = fft_rx.changed() => {
                    if changed.is_err() {
                        None
                    } else {
                        fft_rx.borrow_and_update().clone().map(OutgoingFrame::Fft)
                    }
                },
                changed = grant_changes.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let Some(node) = outgoing_node.upgrade() else {
                        break;
                    };
                    if let Some(capabilities) = capabilities_for_peer(&node, &outgoing_peer).await
                        && let Ok(payload) = rinf::serialize(&capabilities)
                    {
                        Some(OutgoingFrame::Capabilities(Bytes::from(encode_message(
                            "RequestCapabilities",
                            &payload,
                            None,
                        ))))
                    } else {
                        None
                    }
                }
            };
            let Some(next) = next else {
                continue;
            };
            if outgoing_policy
                .check(&outgoing_peer, &Action::Control)
                .is_err()
            {
                continue;
            }
            match next {
                OutgoingFrame::Fft(frame) => {
                    match broadcast_tx.try_send(WsMessage::Binary(frame)) {
                        Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
                        Err(mpsc::error::TrySendError::Closed(_)) => break,
                    }
                }
                OutgoingFrame::Capabilities(frame) => {
                    if let Err(error) = broadcast_tx.send(WsMessage::Binary(frame)).await {
                        error!("[{outgoing_alias}] Failed to queue broadcast: {error}");
                        break;
                    }
                }
                OutgoingFrame::Envelope(envelope) => {
                    if withheld_envelope(&outgoing_policy, &envelope) {
                        continue;
                    }
                    let frame = if envelope.name == "RequestCapabilities" {
                        let Some(node) = outgoing_node.upgrade() else {
                            break;
                        };
                        let Some(capabilities) = capabilities_for_peer(&node, &outgoing_peer).await
                        else {
                            continue;
                        };
                        tailor_capability_envelope(&envelope, &capabilities)
                    } else {
                        envelope.wire_frame.clone()
                    };
                    if let Err(error) = broadcast_tx.send(WsMessage::Binary(frame)).await {
                        error!("[{outgoing_alias}] Failed to queue broadcast: {error}");
                        break;
                    }
                }
            }
        }

        drop(broadcast_tx);
    };

    let revoked = async {
        loop {
            let approved = permission_manager
                .read()
                .await
                .verify_by_fingerprint(&session_fingerprint)
                .await
                .is_some_and(|user| user.status == UserStatus::Approved);
            if !approved {
                break;
            }
            tokio::select! {
                result = changes.changed() => if result.is_err() { break; },
            }
        }
    };
    let controller_cancelled = async {
        match &controller_cancel {
            Some(cancel) => cancel.cancelled().await,
            None => future::pending().await,
        }
    };
    let (close, drain_peer) = tokio::select! {
        biased;
        _ = session_cancel.cancelled() => (
            Some(CloseFrame { code: 1001, reason: "server stopping".into() }),
            true,
        ),
        _ = remote_control_cancel.cancelled() => (
            Some(CloseFrame { code: 1001, reason: "remote control disabled".into() }),
            true,
        ),
        end = incoming => match end {
            IncomingEnd::PeerClose(frame) => (
                Some(frame.unwrap_or(CloseFrame {
                    code: 1000,
                    reason: "".into(),
                })),
                false,
            ),
            IncomingEnd::Ended => (None, false),
        },
        _ = outgoing => (None, false),
        _ = revoked => (
            Some(CloseFrame { code: 4403, reason: "revoked".into() }),
            true,
        ),
        _ = controller_cancelled => (
            Some(CloseFrame { code: 4409, reason: "detached".into() }),
            true,
        ),
    };
    if let Some(frame) = close {
        // A peer that stops reading keeps the outgoing queue full, so queuing the
        // Close frame must not wait forever. Without a queued Close the peer has
        // nothing to answer, so the drain is skipped.
        let queued = tokio::time::timeout(
            Duration::from_secs(1),
            tx.send(WsMessage::Close(Some(frame))),
        )
        .await
        .is_ok_and(|sent| sent.is_ok());
        if queued && drain_peer {
            let drain = async {
                let mut receiver = receiver.lock().await;
                while let Some(message) = receiver.next().await {
                    if matches!(message, Ok(WsMessage::Close(_)) | Err(_)) {
                        break;
                    }
                }
            };
            let _ = tokio_time::timeout(Duration::from_secs(1), drain).await;
        }
    }
    drop(tx);
    controller_watch_cancel.cancel();
    let _ = controller_watch.await;

    wait_for_send_task(send_task).await;
    info!("[{alias}] WebSocket connection closed");
}

async fn wait_for_send_task(mut send_task: JoinHandle<()>) {
    match tokio_time::timeout(Duration::from_secs(1), &mut send_task).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) if !error.is_cancelled() => {
            warn!("WebSocket send task failed during shutdown: {error}");
        }
        Ok(Err(_)) => {}
        Err(_) => {
            send_task.abort();
            let _ = send_task.await;
            warn!("WebSocket send task did not stop within one second");
        }
    }
}

/// The failure frame for a request that failed on this node. It carries the
/// typed kind and cause, and the call id when the request had one.
fn remote_failure(request: String, error: &anyhow::Error) -> RemoteRequestFailed {
    RemoteRequestFailed {
        kind: classify(error),
        request,
        call_id: error
            .downcast_ref::<FailedCall>()
            .map(|failed| failed.call_id),
        detail: format!("{error:#}"),
        cause: request_failure_cause(error),
    }
}

#[cfg(test)]
mod failure_tests {
    use super::{FailedCall, remote_failure, wait_for_send_task};
    use std::future;
    use std::time::Duration;
    use tokio::time::timeout;

    #[test]
    fn failure_frame_names_the_failed_call() {
        let error = anyhow::anyhow!("search failed").context(FailedCall { call_id: 41 });
        assert_eq!(
            remote_failure("SearchForRequest".into(), &error).call_id,
            Some(41)
        );
        let plain = anyhow::anyhow!("pause failed");
        assert_eq!(remote_failure("PauseRequest".into(), &plain).call_id, None);
    }

    #[tokio::test]
    async fn stalled_send_task_is_cancelled_during_shutdown() {
        let send_task = tokio::spawn(future::pending());
        timeout(Duration::from_secs(3), wait_for_send_task(send_task))
            .await
            .expect("send task shutdown must be bounded");
    }

    #[test]
    fn broadcast_envelope_preserves_metadata_and_shares_wire_frame() {
        use crate::backends::remote::decode_message;
        use crate::messages::{LibraryTaskState, LibraryTaskStateChanged, ScanTaskPhase};
        use crate::server::WebSocketService;
        use crate::utils::Broadcaster;
        use uuid::Uuid;

        let service = WebSocketService::new();
        let mut rx_a = service.broadcast_tx.subscribe();
        let mut rx_b = service.broadcast_tx.subscribe();
        let record_id = Uuid::new_v4();
        service.broadcast(&LibraryTaskStateChanged {
            state: LibraryTaskState::ScanRunning {
                record_id: record_id.to_string(),
                run_id: "run-1".into(),
                progress: 1,
                total: 5,
                phase: ScanTaskPhase::IndexFiles,
            },
        });

        let env_a = rx_a.try_recv().expect("subscriber A receives envelope");
        let env_b = rx_b.try_recv().expect("subscriber B receives envelope");
        assert!(std::sync::Arc::ptr_eq(&env_a, &env_b));
        assert_eq!(env_a.name, "LibraryTaskStateChanged");
        assert_eq!(env_a.record_id, Some(record_id));
        assert!(!env_a.withhold_on_unknown);
        let (decoded_name, _, decoded_req_id) =
            decode_message(&env_a.wire_frame).expect("valid wire frame");
        assert_eq!(decoded_name, "LibraryTaskStateChanged");
        assert_eq!(decoded_req_id, env_a.request_id);
    }

    #[test]
    fn realtime_fft_uses_dedicated_watch_channel_without_flooding_broadcast() {
        use crate::backends::remote::decode_message;
        use crate::messages::RealtimeFFT;
        use crate::server::WebSocketService;
        use crate::utils::Broadcaster;
        use tokio::sync::broadcast::error::TryRecvError;

        let service = WebSocketService::new();
        let mut broadcast_rx = service.broadcast_tx.subscribe();
        let mut fft_rx = service.fft_tx.subscribe();
        fft_rx.borrow_and_update();

        for i in 0..512 {
            service.broadcast(&RealtimeFFT {
                value: vec![i as f32],
            });
        }

        // Reliable broadcast channel stayed completely empty and never lagged.
        assert!(matches!(broadcast_rx.try_recv(), Err(TryRecvError::Empty)));
        // Watch channel holds the latest encoded FFT frame.
        assert!(fft_rx.has_changed().unwrap());
        let frame = fft_rx
            .borrow_and_update()
            .clone()
            .expect("latest FFT frame present");
        let (name, _, _) = decode_message(&frame).expect("valid FFT wire frame");
        assert_eq!(name, "RealtimeFFT");
    }

    #[test]
    fn withheld_envelope_fails_closed_for_unknown_task_events() {
        use crate::access_policy::RuneAccessPolicy;
        use crate::server::BroadcastEnvelope;
        use axum::body::Bytes;
        use tempfile::TempDir;
        use uuid::Uuid;

        let dir = TempDir::new().unwrap();
        let policy = RuneAccessPolicy::load(dir.path(), &[]).unwrap();
        let kept_id = Uuid::new_v4();
        policy.keep_on_this_device(kept_id);

        let unknown_task = BroadcastEnvelope {
            name: "LibraryTaskStateChanged",
            record_id: None,
            withhold_on_unknown: true,
            request_id: Uuid::new_v4(),
            wire_frame: Bytes::new(),
        };
        assert!(super::withheld_envelope(&policy, &unknown_task));

        let kept_task = BroadcastEnvelope {
            name: "LibraryTaskStateChanged",
            record_id: Some(kept_id),
            withhold_on_unknown: false,
            request_id: Uuid::new_v4(),
            wire_frame: Bytes::new(),
        };
        assert!(super::withheld_envelope(&policy, &kept_task));

        let other_task = BroadcastEnvelope {
            name: "LibraryTaskStateChanged",
            record_id: Some(Uuid::new_v4()),
            withhold_on_unknown: false,
            request_id: Uuid::new_v4(),
            wire_frame: Bytes::new(),
        };
        assert!(!super::withheld_envelope(&policy, &other_task));

        let non_task = BroadcastEnvelope {
            name: "PlaybackStatus",
            record_id: None,
            withhold_on_unknown: false,
            request_id: Uuid::new_v4(),
            wire_frame: Bytes::new(),
        };
        assert!(!super::withheld_envelope(&policy, &non_task));
    }

    #[test]
    fn ordered_lane_matches_session_requests_only() {
        assert!(super::is_ordered_rpc("PlayRequest"));
        assert!(super::is_ordered_rpc("PauseRequest"));
        assert!(!super::is_ordered_rpc("SearchForRequest"));
        assert!(!super::is_ordered_rpc("FetchMediaFilesRequest"));
    }
}
