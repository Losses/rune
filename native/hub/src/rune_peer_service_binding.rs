//! Generic `ServiceBinding` for remote streaming service libraries hosted by a paired Rune Device
//! (`PROTOCOL_VERSION >= 3.3.0`, `RuneForwardMode::Service`).
//!
//! Contains zero service-specific logic: catalogue requests are forwarded over the peer's
//! authenticated `/ws` WebSocket using Rune's native frames, audio streams locally via
//! `GET /libraries/{id}/stream/{track}` (with HTTP Range support), and covers download through
//! `ServiceCoverCache` via `GET /libraries/{id}/cover/{cover_id}`.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use anyhow::{Context, Error, Result};
use database::library_registry::ServiceKind;
use database::playing_item::PlayingItemMetadataSummary;
use discovery::client::CertValidator;
use discovery::endpoint::DeviceAddress;
use discovery::protocol_version::{PROTOCOL_VERSION, REMOTE_SERVICE_MIN_MINOR};
use discovery::remote_service::{
    RemoteServiceCapability, RemoteServiceInfo, RemoteServiceTrackSummariesRequest,
    RemoteServiceTrackSummary,
};
use futures::future::BoxFuture;
use futures::{SinkExt, StreamExt};
use playback::player::{
    AudioPlaybackNote, AudioRequest, AudioSourceMode, RemoteAudioError, RemoteAudioSource,
    ServiceTarget, UnavailableReason, validate_audio_response,
};
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode, header};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::{Mutex as AsyncMutex, RwLock, oneshot};
use tokio::task::JoinHandle;
use tokio::time as tokio_time;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::backends::remote::{
    RemoteConnectError, RemoteStream, connect_remote_with_min_minor, decode_message,
    encode_request, renderer_reply, token_error,
};
use crate::macros::{RequestAccess, RequestSlots, RequestTranslator};
use crate::messages::*;
use crate::request_error::ExpectedRequestError;
use crate::rpc::{Slot, TargetRequest, UnsupportedReason};
use crate::server::sync_worker::{SyncTokenStore, obtain_or_reuse_token, peer_base, tls_config};
use crate::service::ProtectedTracksProvider;
use crate::service::covers::{CoverSource, MAX_COVER_BYTES, ServiceCoverCache, cover_cache_root};
use crate::service::folder::prepare_service_library_folder;
use crate::service::home;
#[cfg(test)]
use crate::service::home::GROUP_LIMIT;
use crate::service::lists::{keep_value, kept_value};
use crate::service::lrclib::SongQuery;
#[cfg(test)]
use crate::service::offline::offline_cache_root;
use crate::service::offline::{
    OfflineCatalogSnapshot, OfflineCatalogTrack, OfflineCollectionRecord, OfflineDownloadSource,
    OfflineTrackMeta, OfflineTrackSummary, ProbeOutcome, ServiceOfflineCache, ServiceOfflineWorker,
    ServiceReach, sha256_hex,
};
use crate::service::{ServiceBinding, ServiceFuture, apply_online_lyrics_slot};
use crate::utils::Broadcaster;
use crate::visualizer::RANDOM_COVERS;

/// How many track summaries to keep in memory for instant queue/now-playing rendering.
const MAX_CACHED_SUMMARIES: usize = 4096;
/// How many cover tokens to retain for visualizer background cycling.
const MAX_KNOWN_COVERS: usize = 128;
/// Brief cooldown after an unreachable WS connect so bursts of UI requests fail fast instead of
/// serializing full connect timeouts behind the `ws` mutex.
const WS_UNREACHABLE_COOLDOWN: Duration = Duration::from_secs(2);
/// Name under which the last verified `RemoteServiceInfo` is persisted for cold offline open.
const PEER_SERVICE_INFO_STORE_KEY: &str = "peer-service-info";
/// Page size and safety cap when resolving offline download rules from a peer.
const RULE_RESOLVE_PAGE_SIZE: i32 = 200;
const RULE_RESOLVE_MAX_PAGES: usize = 50;

/// Account scope key tying persisted `RemoteServiceInfo` to a specific peer and remote library.
pub(crate) fn peer_service_info_scope(owner_fingerprint: &str, remote_library_id: Uuid) -> String {
    format!("{owner_fingerprint}:{remote_library_id}")
}

/// Reads the persisted `RemoteServiceInfo` for `(owner_fingerprint, remote_library_id)`, if any.
pub(crate) fn kept_peer_service_info(
    config_dir: &Path,
    library_id: Uuid,
    owner_fingerprint: &str,
    remote_library_id: Uuid,
) -> Option<RemoteServiceInfo> {
    let scope = peer_service_info_scope(owner_fingerprint, remote_library_id);
    kept_value(
        config_dir,
        library_id,
        Some(&scope),
        PEER_SERVICE_INFO_STORE_KEY,
    )
}

/// Persists `info` for `(owner_fingerprint, remote_library_id)` so cold offline open can proceed.
pub(crate) fn keep_peer_service_info(
    config_dir: &Path,
    library_id: Uuid,
    owner_fingerprint: &str,
    remote_library_id: Uuid,
    info: RemoteServiceInfo,
) {
    let scope = peer_service_info_scope(owner_fingerprint, remote_library_id);
    keep_value(
        config_dir,
        library_id,
        Some(&scope),
        PEER_SERVICE_INFO_STORE_KEY,
        info,
    );
}

fn is_remote_unreachable_error(error: &Error) -> bool {
    for cause in error.chain() {
        if let Some(ExpectedRequestError::RemoteOpenFailed {
            kind: LibraryOpenErrorKind::RemoteUnreachable,
        }) = cause.downcast_ref::<ExpectedRequestError>()
        {
            return true;
        }
        if matches!(
            cause.downcast_ref::<RemoteConnectError>(),
            Some(RemoteConnectError::Unreachable)
        ) {
            return true;
        }
    }
    false
}

fn is_remote_auth_error(error: &Error) -> bool {
    for cause in error.chain() {
        if let Some(ExpectedRequestError::RemoteOpenFailed {
            kind: LibraryOpenErrorKind::RemoteNotAuthorized | LibraryOpenErrorKind::RemoteUntrusted,
        }) = cause.downcast_ref::<ExpectedRequestError>()
        {
            return true;
        }
        if matches!(
            cause.downcast_ref::<RemoteConnectError>(),
            Some(RemoteConnectError::NotAuthorized | RemoteConnectError::UntrustedEndpoint)
        ) {
            return true;
        }
        if matches!(
            cause.downcast_ref::<RemoteAudioError>(),
            Some(RemoteAudioError::AccessRevoked)
        ) {
            return true;
        }
    }
    false
}

pub(crate) fn peer_account_scope(owner_fingerprint: &str, remote_library_id: Uuid) -> String {
    sha256_hex(&format!("peer:{owner_fingerprint}:{remote_library_id}"))
}

fn remote_connect_to_expected(err: RemoteConnectError) -> Error {
    match err {
        RemoteConnectError::PeerNeedsUpdate {
            local,
            peer,
            update_peer,
            peer_alias,
        } => ExpectedRequestError::PeerNeedsUpdate {
            update_side: if update_peer {
                ProtocolUpdateSide::Peer
            } else {
                ProtocolUpdateSide::ThisDevice
            },
            peer_alias,
            local_version: local,
            peer_version: peer,
        }
        .into(),
        RemoteConnectError::UntrustedEndpoint => ExpectedRequestError::RemoteOpenFailed {
            kind: LibraryOpenErrorKind::RemoteUntrusted,
        }
        .into(),
        RemoteConnectError::NotAuthorized => ExpectedRequestError::RemoteOpenFailed {
            kind: LibraryOpenErrorKind::RemoteNotAuthorized,
        }
        .into(),
        RemoteConnectError::Unreachable => ExpectedRequestError::RemoteOpenFailed {
            kind: LibraryOpenErrorKind::RemoteUnreachable,
        }
        .into(),
        RemoteConnectError::Protocol(_) => ExpectedRequestError::RemoteOpenFailed {
            kind: LibraryOpenErrorKind::RemoteProtocol,
        }
        .into(),
    }
}

enum PeerStreamError {
    Unreachable(String),
    AccessRevoked,
    TrackGone,
    Protocol(String),
}

fn stream_playback_error(
    error: PeerStreamError,
    failure_reason: &Mutex<Option<UnavailableReason>>,
) -> Error {
    let (reason, failure) = match error {
        PeerStreamError::Unreachable(msg) => (
            UnavailableReason::SourceUnreachable,
            RemoteAudioError::unreachable(msg),
        ),
        PeerStreamError::AccessRevoked => (
            UnavailableReason::AccessRevoked,
            RemoteAudioError::AccessRevoked,
        ),
        PeerStreamError::TrackGone => (UnavailableReason::TrackGone, RemoteAudioError::TrackGone),
        PeerStreamError::Protocol(msg) => (
            UnavailableReason::SourceUnreachable,
            RemoteAudioError::unreachable(msg),
        ),
    };
    if let Ok(mut stored) = failure_reason.lock() {
        *stored = Some(reason);
    }
    Error::new(failure)
}

/// The availability of a peer's track as this device sees it: whatever the peer holds is streamed
/// from it, but a track the peer itself cannot play stays unplayable.
fn remote_audio_availability(peer: AudioAvailability) -> AudioAvailability {
    match peer {
        AudioAvailability::Unavailable => AudioAvailability::Unavailable,
        AudioAvailability::Local
        | AudioAvailability::RemoteOnly
        | AudioAvailability::ImportPending => AudioAvailability::RemoteOnly,
    }
}

/// Authenticated HTTP & WebSocket transport to one remote streaming library on a paired Rune Device.
pub(crate) struct PeerServiceTransport {
    pub(crate) owner_fingerprint: String,
    pub(crate) remote_library_id: Uuid,
    pub(crate) own_fingerprint: String,
    pub(crate) private_key: String,
    pub(crate) config_path: PathBuf,
    pub(crate) cert_validator: Arc<RwLock<CertValidator>>,
    pub(crate) sync_tokens: SyncTokenStore,
    resolved: RwLock<Option<(String, u16)>>,
    http_client: AsyncMutex<Option<Client>>,
    stream_http_client: AsyncMutex<Option<Client>>,
    ws: AsyncMutex<Option<Arc<PeerWsConnection>>>,
    last_unreachable: AsyncMutex<Option<tokio_time::Instant>>,
    closed: CancellationToken,
    ws_generation: Mutex<CancellationToken>,
}

impl Drop for PeerServiceTransport {
    fn drop(&mut self) {
        self.closed.cancel();
    }
}

type PendingReplyMap = HashMap<Uuid, oneshot::Sender<Result<(String, Vec<u8>)>>>;

enum WsCallError {
    /// Failed before handing the binary frame to the WebSocket sink (connection already
    /// cancelled); safe to reconnect and retry once for any request.
    NotSent(Error),
    /// Writing the frame to the WebSocket sink returned a transport error; bytes may not have been
    /// delivered cleanly, so only read-only (`ConnectionView`) calls reconnect and retry once.
    SendError(Error),
    /// Failed after the frame may have reached the peer (send/flush timeout, post-send disconnect,
    /// or reply timeout); never replayed automatically so mutating requests cannot execute twice.
    Lost(Error),
    /// Peer returned an explicit error frame (already typed by `renderer_reply`); never retried.
    Remote(Error),
}

fn should_retry_ws_error(access: RequestAccess, err: &WsCallError) -> bool {
    match err {
        WsCallError::NotSent(_) => true,
        WsCallError::SendError(_) => matches!(access, RequestAccess::ConnectionView),
        WsCallError::Lost(_) | WsCallError::Remote(_) => false,
    }
}

struct PendingGuard<'a> {
    pending: &'a Mutex<PendingReplyMap>,
    req_id: Uuid,
    active: bool,
}

impl<'a> PendingGuard<'a> {
    fn new(pending: &'a Mutex<PendingReplyMap>, req_id: Uuid) -> Self {
        Self {
            pending,
            req_id,
            active: true,
        }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let mut map = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            map.remove(&self.req_id);
        }
    }
}

struct PeerWsConnection {
    write: AsyncMutex<futures::stream::SplitSink<RemoteStream, WsMessage>>,
    pending: Arc<Mutex<PendingReplyMap>>,
    cancel: CancellationToken,
    reader: JoinHandle<()>,
}

impl Drop for PeerWsConnection {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.reader.abort();
    }
}

impl PeerWsConnection {
    fn from_stream(stream: RemoteStream, cancel: CancellationToken) -> Arc<Self> {
        let (write, mut read) = stream.split();
        let pending: Arc<Mutex<PendingReplyMap>> = Arc::new(Mutex::new(HashMap::new()));
        let reader_pending = Arc::clone(&pending);
        let reader_cancel = cancel.clone();
        let reader = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = reader_cancel.cancelled() => break,
                    frame = read.next() => {
                        match frame {
                            Some(Ok(WsMessage::Binary(bytes))) => {
                                if let Some((name, body, req_id)) = decode_message(&bytes) {
                                    let reply = renderer_reply(name, body);
                                    let tx = reader_pending
                                        .lock()
                                        .unwrap_or_else(PoisonError::into_inner)
                                        .remove(&req_id);
                                    if let Some(tx) = tx {
                                        let _ = tx.send(reply);
                                    }
                                }
                            }
                            Some(Ok(WsMessage::Ping(_))) | Some(Ok(WsMessage::Pong(_))) => {}
                            Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => break,
                            _ => {}
                        }
                    }
                }
            }
            reader_cancel.cancel();
            // Drop all pending senders so waiting callers immediately wake with `RecvError` and
            // classify the disconnect as `WsCallError::Lost` (rather than `WsCallError::Remote`).
            let drained: Vec<_> = {
                let mut map = reader_pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                map.drain().collect()
            };
            drop(drained);
        });
        Arc::new(Self {
            write: AsyncMutex::new(write),
            pending,
            cancel,
            reader,
        })
    }

    fn is_closed(&self) -> bool {
        self.cancel.is_cancelled()
    }

    async fn call_raw(
        &self,
        wire_name: &str,
        payload: &[u8],
        library_id: Uuid,
    ) -> std::result::Result<(String, Vec<u8>), WsCallError> {
        if self.cancel.is_cancelled() {
            return Err(WsCallError::NotSent(
                ExpectedRequestError::RemoteOpenFailed {
                    kind: LibraryOpenErrorKind::RemoteUnreachable,
                }
                .into(),
            ));
        }
        let req_id = Uuid::new_v4();
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            if self.cancel.is_cancelled() {
                return Err(WsCallError::NotSent(
                    ExpectedRequestError::RemoteOpenFailed {
                        kind: LibraryOpenErrorKind::RemoteUnreachable,
                    }
                    .into(),
                ));
            }
            map.insert(req_id, tx);
        }
        let mut guard = PendingGuard::new(&self.pending, req_id);
        let frame = encode_request(wire_name, payload, req_id, library_id);
        let send_err = {
            let mut sink = self.write.lock().await;
            if self.cancel.is_cancelled() {
                return Err(WsCallError::NotSent(
                    ExpectedRequestError::RemoteOpenFailed {
                        kind: LibraryOpenErrorKind::RemoteUnreachable,
                    }
                    .into(),
                ));
            }
            match tokio_time::timeout(
                Duration::from_secs(10),
                sink.send(WsMessage::Binary(frame.into())),
            )
            .await
            {
                Ok(Ok(())) => None,
                Ok(Err(_)) => {
                    // Cancel before releasing `sink` so queued callers see cancellation instead of
                    // writing onto a broken stream.
                    self.cancel.cancel();
                    Some(WsCallError::SendError(
                        ExpectedRequestError::RemoteOpenFailed {
                            kind: LibraryOpenErrorKind::RemoteUnreachable,
                        }
                        .into(),
                    ))
                }
                Err(_elapsed) => {
                    // A send/flush timeout may have already placed bytes on the wire; cancel before
                    // releasing `sink` and classify as `Lost` so the request is never replayed.
                    self.cancel.cancel();
                    Some(WsCallError::Lost(
                        ExpectedRequestError::RemoteOpenFailed {
                            kind: LibraryOpenErrorKind::RemoteUnreachable,
                        }
                        .into(),
                    ))
                }
            }
        };
        if let Some(err) = send_err {
            return Err(err);
        }
        // The frame has been handed to the sink; any subsequent failure must not replay it.
        match tokio_time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(Ok(reply))) => {
                guard.disarm();
                Ok(reply)
            }
            Ok(Ok(Err(err))) => {
                guard.disarm();
                Err(WsCallError::Remote(err))
            }
            _ => Err(WsCallError::Lost(
                ExpectedRequestError::RemoteOpenFailed {
                    kind: LibraryOpenErrorKind::RemoteUnreachable,
                }
                .into(),
            )),
        }
    }
}

impl PeerServiceTransport {
    pub(crate) fn new(
        owner_fingerprint: String,
        remote_library_id: Uuid,
        own_fingerprint: String,
        private_key: String,
        config_path: PathBuf,
        cert_validator: Arc<RwLock<CertValidator>>,
        sync_tokens: SyncTokenStore,
    ) -> Self {
        let closed = CancellationToken::new();
        let ws_generation = Mutex::new(closed.child_token());
        Self {
            owner_fingerprint,
            remote_library_id,
            own_fingerprint,
            private_key,
            config_path,
            cert_validator,
            sync_tokens,
            resolved: RwLock::new(None),
            http_client: AsyncMutex::new(None),
            stream_http_client: AsyncMutex::new(None),
            ws: AsyncMutex::new(None),
            last_unreachable: AsyncMutex::new(None),
            closed,
            ws_generation,
        }
    }

    async fn candidate_endpoints(
        &self,
    ) -> std::result::Result<Vec<(String, u16)>, RemoteConnectError> {
        let hosts = self
            .cert_validator
            .read()
            .await
            .get_hosts_for_fingerprint(&self.owner_fingerprint)
            .await;
        let mut trusted = Vec::new();
        for host in hosts {
            if let Ok(addr) = host.parse::<DeviceAddress>() {
                let pair = (addr.host().to_owned(), addr.port());
                if !trusted.contains(&pair) {
                    trusted.push(pair);
                }
            }
        }
        if trusted.is_empty() {
            *self.resolved.write().await = None;
            return Err(RemoteConnectError::UntrustedEndpoint);
        }
        // Only prioritize the last resolved endpoint if it is still in the trusted host set, so
        // removing a trusted device takes effect immediately. Drop the read guard before taking
        // the write lock so replacing hosts never self-deadlocks.
        let cached = self.resolved.read().await.clone();
        if let Some(cached) = cached {
            if let Some(pos) = trusted.iter().position(|pair| pair == &cached) {
                if pos > 0 {
                    trusted.swap(0, pos);
                }
            } else {
                *self.resolved.write().await = None;
            }
        }
        Ok(trusted)
    }

    pub(crate) async fn is_peer_trusted(&self) -> bool {
        !self
            .cert_validator
            .read()
            .await
            .get_hosts_for_fingerprint(&self.owner_fingerprint)
            .await
            .is_empty()
    }

    async fn http_client(
        &self,
        streaming: bool,
    ) -> std::result::Result<Client, RemoteConnectError> {
        let slot = if streaming {
            &self.stream_http_client
        } else {
            &self.http_client
        };
        let mut guard = slot.lock().await;
        if let Some(client) = guard.as_ref() {
            return Ok(client.clone());
        }
        let validator = self.cert_validator.read().await.clone();
        let tls = tls_config(validator, &self.owner_fingerprint);
        let mut builder = Client::builder()
            .use_preconfigured_tls(tls)
            .connect_timeout(Duration::from_secs(5))
            .redirect(Policy::none());
        if streaming {
            // Audio streams (e.g. long lossless tracks) may remain open beyond 30s end-to-end;
            // enforce a per-chunk read timeout instead.
            builder = builder.read_timeout(Duration::from_secs(30));
        } else {
            builder = builder.timeout(Duration::from_secs(30));
        }
        let client = builder
            .build()
            .map_err(|err| RemoteConnectError::Protocol(err.to_string()))?;
        *guard = Some(client.clone());
        Ok(client)
    }

    async fn send_http_inner<F>(
        &self,
        streaming: bool,
        build: F,
    ) -> std::result::Result<reqwest::Response, RemoteConnectError>
    where
        F: Fn(&str, &Client) -> reqwest::RequestBuilder,
    {
        let client = self.http_client(streaming).await?;
        let endpoints = self.candidate_endpoints().await?;
        let mut last_err = RemoteConnectError::Unreachable;
        for (host, port) in endpoints {
            let base = match peer_base(&host, port) {
                Ok(b) => b,
                Err(err) => {
                    last_err = RemoteConnectError::Protocol(err.to_string());
                    continue;
                }
            };
            let token = match obtain_or_reuse_token(
                &self.sync_tokens,
                &client,
                &base,
                &self.own_fingerprint,
                &self.private_key,
                &self.owner_fingerprint,
            )
            .await
            {
                Ok(t) => t,
                Err(err) => {
                    let mapped = token_error(err);
                    if !matches!(mapped, RemoteConnectError::Unreachable) {
                        return Err(mapped);
                    }
                    last_err = mapped;
                    continue;
                }
            };
            let res = build(&base, &client).bearer_auth(&token).send().await;
            let resp = match res {
                Ok(resp) if resp.status() == StatusCode::UNAUTHORIZED => {
                    self.sync_tokens.invalidate(&self.owner_fingerprint, &base);
                    let fresh = match obtain_or_reuse_token(
                        &self.sync_tokens,
                        &client,
                        &base,
                        &self.own_fingerprint,
                        &self.private_key,
                        &self.owner_fingerprint,
                    )
                    .await
                    {
                        Ok(t) => t,
                        Err(err) => {
                            let mapped = token_error(err);
                            if !matches!(mapped, RemoteConnectError::Unreachable) {
                                return Err(mapped);
                            }
                            last_err = mapped;
                            continue;
                        }
                    };
                    match build(&base, &client).bearer_auth(&fresh).send().await {
                        Ok(retry) => retry,
                        Err(_) => {
                            last_err = RemoteConnectError::Unreachable;
                            continue;
                        }
                    }
                }
                Ok(resp) => resp,
                Err(_) => {
                    last_err = RemoteConnectError::Unreachable;
                    continue;
                }
            };
            if resp.status().is_redirection() {
                return Err(RemoteConnectError::Protocol(format!(
                    "Remote service returned unexpected redirect HTTP {}",
                    resp.status()
                )));
            }
            if resp.status() == StatusCode::UNAUTHORIZED {
                return Err(RemoteConnectError::NotAuthorized);
            }
            *self.resolved.write().await = Some((host, port));
            return Ok(resp);
        }
        Err(last_err)
    }

    pub(crate) async fn service_info(&self) -> Result<RemoteServiceInfo> {
        let lib_id = self.remote_library_id;
        let resp = self
            .send_http_inner(false, |base, client| {
                client.get(format!("{base}/libraries/{lib_id}/service-info"))
            })
            .await
            .map_err(Error::new)?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(Error::new(RemoteConnectError::NotAuthorized));
        }
        if !status.is_success() {
            return Err(Error::new(RemoteConnectError::Protocol(format!(
                "service-info returned HTTP {status}"
            ))));
        }
        resp.json().await.map_err(|err| {
            Error::new(RemoteConnectError::Protocol(format!(
                "Invalid service-info response: {err}"
            )))
        })
    }

    pub(crate) async fn track_summary(&self, track: &str) -> Result<RemoteServiceTrackSummary> {
        let lib_id = self.remote_library_id;
        let encoded = urlencoding::encode(track);
        let resp = self
            .send_http_inner(false, |base, client| {
                client.get(format!("{base}/libraries/{lib_id}/track-summary/{encoded}"))
            })
            .await
            .map_err(remote_connect_to_expected)?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(remote_connect_to_expected(
                RemoteConnectError::NotAuthorized,
            ));
        }
        if status == StatusCode::NOT_FOUND {
            return Err(ExpectedRequestError::Unavailable {
                what: "remote track metadata",
            }
            .into());
        }
        if !status.is_success() {
            return Err(remote_connect_to_expected(RemoteConnectError::Protocol(
                format!("track-summary returned HTTP {status}"),
            )));
        }
        resp.json().await.map_err(|err| {
            remote_connect_to_expected(RemoteConnectError::Protocol(format!(
                "Invalid track-summary response: {err}"
            )))
        })
    }

    pub(crate) async fn track_summaries(
        &self,
        tracks: &[String],
    ) -> Result<Vec<RemoteServiceTrackSummary>> {
        if tracks.is_empty() {
            return Ok(Vec::new());
        }
        let lib_id = self.remote_library_id;
        let body = RemoteServiceTrackSummariesRequest {
            tracks: tracks.to_vec(),
        };
        let resp = self
            .send_http_inner(false, |base, client| {
                client
                    .post(format!("{base}/libraries/{lib_id}/track-summaries"))
                    .json(&body)
            })
            .await
            .map_err(remote_connect_to_expected)?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(remote_connect_to_expected(
                RemoteConnectError::NotAuthorized,
            ));
        }
        if !status.is_success() {
            return Err(remote_connect_to_expected(RemoteConnectError::Protocol(
                format!("track-summaries returned HTTP {status}"),
            )));
        }
        resp.json().await.map_err(|err| {
            remote_connect_to_expected(RemoteConnectError::Protocol(format!(
                "Invalid track-summaries response: {err}"
            )))
        })
    }

    async fn stream(
        &self,
        track: &str,
        range: Option<(u64, Option<u64>)>,
    ) -> std::result::Result<reqwest::Response, PeerStreamError> {
        let lib_id = self.remote_library_id;
        let encoded = urlencoding::encode(track);
        let range_header = range.map(|(start, end)| match end {
            Some(end) => format!("bytes={start}-{end}"),
            None => format!("bytes={start}-"),
        });
        let resp = self
            .send_http_inner(true, |base, client| {
                let mut req = client.get(format!("{base}/libraries/{lib_id}/stream/{encoded}"));
                if let Some(ref range_val) = range_header {
                    req = req.header(header::RANGE, range_val);
                }
                req
            })
            .await
            .map_err(|err| match err {
                RemoteConnectError::UntrustedEndpoint | RemoteConnectError::NotAuthorized => {
                    PeerStreamError::AccessRevoked
                }
                RemoteConnectError::Unreachable => {
                    PeerStreamError::Unreachable("Remote service unreachable".to_owned())
                }
                RemoteConnectError::PeerNeedsUpdate { .. } | RemoteConnectError::Protocol(_) => {
                    PeerStreamError::Protocol(err.to_string())
                }
            })?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(PeerStreamError::AccessRevoked);
        }
        if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
            return Err(PeerStreamError::TrackGone);
        }
        if !status.is_success() {
            return Err(PeerStreamError::Protocol(format!(
                "Remote service stream returned HTTP {status}"
            )));
        }
        Ok(resp)
    }

    async fn ensure_ws(&self) -> Result<Arc<PeerWsConnection>> {
        if self.closed.is_cancelled() {
            return Err(ExpectedRequestError::Unavailable {
                what: "remote service",
            }
            .into());
        }
        let mut guard = self.ws.lock().await;
        let endpoints = match self.candidate_endpoints().await {
            Ok(endpoints) => endpoints,
            Err(err) => {
                if let Some(conn) = guard.take() {
                    conn.cancel.cancel();
                }
                return Err(remote_connect_to_expected(err));
            }
        };
        if let Some(conn) = guard.as_ref()
            && !conn.is_closed()
        {
            return Ok(Arc::clone(conn));
        }
        if let Some(since) = *self.last_unreachable.lock().await
            && since.elapsed() < WS_UNREACHABLE_COOLDOWN
        {
            return Err(remote_connect_to_expected(RemoteConnectError::Unreachable));
        }
        let validator = self.cert_validator.read().await.clone();
        let config_str = self.config_path.to_string_lossy().into_owned();
        let mut last_err = RemoteConnectError::Unreachable;
        for (host, port) in endpoints {
            // Pinned to the record's owner: the address only chooses where to reach it.
            match connect_remote_with_min_minor(
                &host,
                port,
                Some(&self.owner_fingerprint),
                &config_str,
                validator.clone(),
                &self.sync_tokens,
                PROTOCOL_VERSION,
                REMOTE_SERVICE_MIN_MINOR,
            )
            .await
            {
                Ok(stream) => {
                    *self.resolved.write().await = Some((host, port));
                    *self.last_unreachable.lock().await = None;
                    let parent = self
                        .ws_generation
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    let conn = PeerWsConnection::from_stream(stream, parent.child_token());
                    *guard = Some(Arc::clone(&conn));
                    return Ok(conn);
                }
                Err(err @ RemoteConnectError::PeerNeedsUpdate { .. })
                | Err(err @ RemoteConnectError::UntrustedEndpoint)
                | Err(err @ RemoteConnectError::NotAuthorized) => {
                    return Err(remote_connect_to_expected(err));
                }
                Err(err) => {
                    last_err = err;
                }
            }
        }
        if matches!(last_err, RemoteConnectError::Unreachable) {
            *self.last_unreachable.lock().await = Some(tokio_time::Instant::now());
        }
        Err(remote_connect_to_expected(last_err))
    }

    pub(crate) async fn call_ws<R>(&self, request: &R) -> Result<R::Response>
    where
        R: TargetRequest + Serialize,
        R::Response: DeserializeOwned,
    {
        let payload = rinf::serialize(request)?;
        for attempt in 0..2 {
            let conn = self.ensure_ws().await?;
            match conn
                .call_raw(R::wire_name(), &payload, self.remote_library_id)
                .await
            {
                Ok((resp_name, body)) => {
                    if resp_name != R::response_name() {
                        return Err(ExpectedRequestError::UnexpectedResponse {
                            expected: R::response_name().to_owned(),
                            actual: resp_name,
                        }
                        .into());
                    }
                    return rinf::deserialize(&body).with_context(|| {
                        format!("Could not decode remote {} response", R::wire_name())
                    });
                }
                Err(err)
                    if attempt == 0
                        && !self.closed.is_cancelled()
                        && should_retry_ws_error(R::ACCESS, &err) =>
                {
                    let mut guard = self.ws.lock().await;
                    if guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &conn)) {
                        *guard = None;
                    }
                    continue;
                }
                Err(WsCallError::NotSent(err))
                | Err(WsCallError::SendError(err))
                | Err(WsCallError::Lost(err))
                | Err(WsCallError::Remote(err)) => {
                    if conn.is_closed()
                        && let Ok(mut guard) = self.ws.try_lock()
                        && guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &conn))
                    {
                        *guard = None;
                    }
                    return Err(err);
                }
            }
        }
        Err(remote_connect_to_expected(RemoteConnectError::Unreachable))
    }

    /// Close any active WebSocket connection without permanently disabling HTTP cover/stream
    /// fetches (used when switching away from the library in the UI while its tracks may still be
    /// playing in the queue).
    pub(crate) fn disconnect_ws(&self) {
        let mut generation = self
            .ws_generation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        generation.cancel();
        *generation = self.closed.child_token();
    }

    pub(crate) fn close(&self) {
        self.closed.cancel();
    }
}

impl CoverSource for PeerServiceTransport {
    fn cover_bytes<'a>(&'a self, cover_id: &'a str) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let lib_id = self.remote_library_id;
            let encoded = urlencoding::encode(cover_id);
            let resp = self
                .send_http_inner(false, |base, client| {
                    client.get(format!("{base}/libraries/{lib_id}/cover/{encoded}"))
                })
                .await
                .map_err(remote_connect_to_expected)?;
            if resp.status() == StatusCode::NOT_FOUND {
                return Ok(Vec::new());
            }
            if matches!(
                resp.status(),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) {
                return Err(remote_connect_to_expected(
                    RemoteConnectError::NotAuthorized,
                ));
            }
            if !resp.status().is_success() {
                return Err(remote_connect_to_expected(RemoteConnectError::Protocol(
                    format!("Remote cover returned HTTP {}", resp.status()),
                )));
            }
            if resp
                .content_length()
                .is_some_and(|len| len > MAX_COVER_BYTES as u64)
            {
                anyhow::bail!("Remote cover exceeds maximum size");
            }
            let mut out = Vec::new();
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                if out.len().saturating_add(chunk.len()) > MAX_COVER_BYTES {
                    anyhow::bail!("Remote cover exceeds maximum size");
                }
                out.extend_from_slice(&chunk);
            }
            Ok(out)
        })
    }
}

struct PeerServiceAudioRequest {
    transport: Arc<PeerServiceTransport>,
    reach: Arc<ServiceReach>,
    offline: Arc<ServiceOfflineCache>,
    track: String,
    failure_reason: Arc<Mutex<Option<UnavailableReason>>>,
    /// The track's length, as the `Content-Range` of the range probe named it.
    size: Arc<OnceLock<u64>>,
}

/// The total length named by a `Content-Range: bytes {first}-{last}/{total}` header.
fn content_range_total(response: &reqwest::Response) -> Option<u64> {
    response
        .headers()
        .get(header::CONTENT_RANGE)?
        .to_str()
        .ok()?
        .rsplit_once('/')?
        .1
        .parse()
        .ok()
}

impl AudioRequest for PeerServiceAudioRequest {
    fn prepare(&self) -> BoxFuture<'static, Result<AudioSourceMode>> {
        let transport = Arc::clone(&self.transport);
        let reach = Arc::clone(&self.reach);
        let offline = Arc::clone(&self.offline);
        let track = self.track.clone();
        let failure_reason = Arc::clone(&self.failure_reason);
        let size = Arc::clone(&self.size);
        Box::pin(async move {
            let response = match transport.stream(&track, Some((0, Some(0)))).await {
                Ok(resp) => {
                    reach.mark_online();
                    resp
                }
                Err(err) => {
                    match &err {
                        PeerStreamError::Unreachable(_) => {
                            reach.mark_offline();
                        }
                        PeerStreamError::AccessRevoked => {
                            reach.close();
                            let _ = offline.revoke_and_purge_async().await;
                        }
                        PeerStreamError::TrackGone | PeerStreamError::Protocol(_) => {}
                    }
                    return Err(stream_playback_error(err, &failure_reason));
                }
            };
            // Only `206 Partial Content` proves the peer honored the byte range probe; a `200 OK`
            // response already carries the full audio stream even if `Accept-Ranges` is present.
            if response.status() == StatusCode::PARTIAL_CONTENT {
                // Every later range answer is checked against this length, so a probe that does
                // not name it cannot be streamed by range.
                let Some(total) = content_range_total(&response) else {
                    return Err(stream_playback_error(
                        PeerStreamError::Protocol(
                            "Remote audio probe named no track length".to_owned(),
                        ),
                        &failure_reason,
                    ));
                };
                let _ = size.set(total);
                return Ok(AudioSourceMode::Ranged);
            }
            if response.status() != StatusCode::OK {
                return Err(stream_playback_error(
                    PeerStreamError::Protocol(format!(
                        "Remote audio probe returned HTTP {}",
                        response.status()
                    )),
                    &failure_reason,
                ));
            }
            // Server ignored the Range header and returned the full audio body with 200 OK;
            // reuse this response directly instead of issuing a second download.
            let bytes = response.bytes().await.map_err(|err| {
                stream_playback_error(
                    PeerStreamError::Unreachable(err.to_string()),
                    &failure_reason,
                )
            })?;
            Ok(AudioSourceMode::Buffered {
                bytes: bytes.to_vec(),
                note: AudioPlaybackNote::RangeUnsupportedBuffered,
            })
        })
    }

    fn get(
        &self,
        range: Option<(u64, Option<u64>)>,
    ) -> BoxFuture<'static, Result<reqwest::Response>> {
        let transport = Arc::clone(&self.transport);
        let reach = Arc::clone(&self.reach);
        let offline = Arc::clone(&self.offline);
        let track = self.track.clone();
        let failure_reason = Arc::clone(&self.failure_reason);
        let size = Arc::clone(&self.size);
        Box::pin(async move {
            let response = match transport.stream(&track, range).await {
                Ok(resp) => {
                    reach.mark_online();
                    resp
                }
                Err(err) => {
                    match &err {
                        PeerStreamError::Unreachable(_) => {
                            reach.mark_offline();
                        }
                        PeerStreamError::AccessRevoked => {
                            reach.close();
                            let _ = offline.revoke_and_purge_async().await;
                        }
                        PeerStreamError::TrackGone | PeerStreamError::Protocol(_) => {}
                    }
                    return Err(stream_playback_error(err, &failure_reason));
                }
            };
            if range.is_none() {
                return Ok(response);
            }
            // The downloader writes a ranged answer at the offset it asked for, so the answer
            // must name exactly that range of the probed track before any of it is read.
            let checked = match size.get().copied() {
                Some(size) => validate_audio_response(&response, size, range),
                None => Err(Error::new(RemoteAudioError::unreachable(
                    "Remote audio range requested before a probe named the track length",
                ))),
            };
            if let Err(error) = checked {
                if let Ok(mut reason) = failure_reason.lock() {
                    reason.get_or_insert(UnavailableReason::classify(&error));
                }
                return Err(error);
            }
            Ok(response)
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CoverIdState {
    /// Not yet resolved (e.g. from a list query where `bake_cover_arts` was false).
    Unknown,
    /// Confirmed to have no cover art; avoids repeated HTTP metadata lookups.
    None,
    /// Confirmed opaque server-issued cover token.
    Some(String),
}

#[derive(Clone)]
struct CachedTrackMeta {
    summary: PlayingItemMetadataSummary,
    cover_id: CoverIdState,
}

#[derive(Default)]
struct BoundedTrackCache {
    entries: HashMap<String, CachedTrackMeta>,
    order: VecDeque<String>,
}

impl BoundedTrackCache {
    fn get(&self, track: &str) -> Option<&CachedTrackMeta> {
        self.entries.get(track)
    }

    fn upsert(&mut self, track: String, meta: CachedTrackMeta) {
        if let Some(existing) = self.entries.get_mut(&track) {
            existing.summary = meta.summary;
            if !matches!(meta.cover_id, CoverIdState::Unknown) {
                existing.cover_id = meta.cover_id;
            }
            return;
        }
        while self.entries.len() >= MAX_CACHED_SUMMARIES {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(track.clone());
        self.entries.insert(track, meta);
    }
}

#[derive(Default)]
struct BoundedCoverTokens {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl BoundedCoverTokens {
    fn insert(&mut self, token: String) {
        if self.set.contains(&token) {
            return;
        }
        while self.set.len() >= MAX_KNOWN_COVERS {
            if let Some(oldest) = self.order.pop_front() {
                self.set.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(token.clone());
        self.set.insert(token);
    }

    fn take_recent(&self, count: usize) -> Vec<String> {
        self.order.iter().rev().take(count).cloned().collect()
    }
}

/// Adapter that streams tracks, covers, and lyrics from a paired Rune peer into `ServiceOfflineCache`.
struct PeerServiceOfflineSource {
    transport: Arc<PeerServiceTransport>,
    reach: Arc<ServiceReach>,
    offline: Arc<ServiceOfflineCache>,
    has_lyrics: bool,
}

impl OfflineDownloadSource for PeerServiceOfflineSource {
    fn prepare_track<'a>(&'a self, track_key: &'a str) -> BoxFuture<'a, Result<OfflineTrackMeta>> {
        Box::pin(async move {
            let summary = match self.transport.track_summary(track_key).await {
                Ok(s) => {
                    self.reach.mark_online();
                    s
                }
                Err(err) => {
                    if is_remote_auth_error(&err) {
                        self.reach.close();
                        let _ = self.offline.revoke_and_purge_async().await;
                    } else if is_remote_unreachable_error(&err) {
                        self.reach.mark_offline();
                    }
                    return Err(err);
                }
            };
            Ok(OfflineTrackMeta {
                summary: OfflineTrackSummary {
                    title: summary.title,
                    artist: summary.artist,
                    album: summary.album,
                    duration: summary.duration,
                    track_number: summary.track_number.unwrap_or_default(),
                },
                preferred_ext: None,
                cover_key: summary.cover_id.filter(|c| !c.is_empty()),
                raw_artist: None,
                raw_title: None,
            })
        })
    }

    fn open_stream<'a>(&'a self, track_key: &'a str) -> BoxFuture<'a, Result<reqwest::Response>> {
        Box::pin(async move {
            match self.transport.stream(track_key, None).await {
                Ok(resp) => {
                    self.reach.mark_online();
                    Ok(resp)
                }
                Err(PeerStreamError::Unreachable(msg)) => {
                    self.reach.mark_offline();
                    Err(Error::new(RemoteConnectError::Unreachable).context(msg))
                }
                Err(PeerStreamError::AccessRevoked) => {
                    self.reach.close();
                    let _ = self.offline.revoke_and_purge_async().await;
                    Err(Error::new(RemoteConnectError::NotAuthorized))
                }
                Err(PeerStreamError::TrackGone) => Err(Error::new(RemoteAudioError::TrackGone)),
                Err(PeerStreamError::Protocol(msg)) => {
                    Err(Error::new(RemoteConnectError::Protocol(msg)))
                }
            }
        })
    }

    fn fetch_cover<'a>(&'a self, cover_key: &'a str) -> BoxFuture<'a, Result<Vec<u8>>> {
        let transport = Arc::clone(&self.transport);
        let reach = Arc::clone(&self.reach);
        let offline = Arc::clone(&self.offline);
        let key = cover_key.to_owned();
        Box::pin(async move {
            match transport.cover_bytes(&key).await {
                Ok(bytes) => {
                    reach.mark_online();
                    Ok(bytes)
                }
                Err(err) => {
                    if is_remote_auth_error(&err) {
                        reach.stop_probe();
                        let _ = offline.revoke_and_purge_async().await;
                    } else if is_remote_unreachable_error(&err) {
                        reach.mark_offline();
                    }
                    Err(err)
                }
            }
        })
    }

    fn fetch_lyrics<'a>(
        &'a self,
        track_key: &'a str,
        _meta: &'a OfflineTrackMeta,
    ) -> BoxFuture<'a, Result<Option<Vec<LyricContentLine>>>> {
        let transport = Arc::clone(&self.transport);
        let has_lyrics = self.has_lyrics;
        let track = track_key.to_owned();
        let offline = Arc::clone(&self.offline);
        let reach = Arc::clone(&self.reach);
        Box::pin(async move {
            if !has_lyrics {
                return Ok(None);
            }
            let req = GetLyricByTrackIdRequest {
                item: Some(PlayingItemRef::LibraryTrack {
                    library_id: transport.remote_library_id.to_string(),
                    track,
                }),
                call_id: None,
            };
            match transport.call_ws(&req).await {
                Ok(resp) if !resp.lines.is_empty() => Ok(Some(resp.lines)),
                Err(err) => {
                    if is_remote_auth_error(&err) {
                        reach.stop_probe();
                        let _ = offline.revoke_and_purge_async().await;
                    }
                    Ok(None)
                }
                _ => Ok(None),
            }
        })
    }

    fn is_unreachable_error(&self, error: &Error) -> bool {
        is_remote_unreachable_error(error)
    }

    fn is_online(&self) -> bool {
        self.reach.is_online()
    }
}

struct PeerServiceCoverSource {
    transport: Arc<PeerServiceTransport>,
    offline: Weak<ServiceOfflineCache>,
    reach: Weak<ServiceReach>,
}

impl CoverSource for PeerServiceCoverSource {
    fn cover_bytes<'a>(&'a self, cover_id: &'a str) -> BoxFuture<'a, Result<Vec<u8>>> {
        let transport = Arc::clone(&self.transport);
        let offline = self.offline.clone();
        let reach = self.reach.clone();
        let cover_id = cover_id.to_owned();
        Box::pin(async move {
            match transport.cover_bytes(&cover_id).await {
                Ok(bytes) => {
                    if let Some(reach) = reach.upgrade() {
                        reach.mark_online();
                    }
                    Ok(bytes)
                }
                Err(err) => {
                    if is_remote_auth_error(&err) {
                        if let Some(reach) = reach.upgrade() {
                            reach.stop_probe();
                        }
                        if let Some(offline) = offline.upgrade() {
                            let _ = offline.revoke_and_purge_async().await;
                        }
                    } else if is_remote_unreachable_error(&err)
                        && let Some(reach) = reach.upgrade()
                    {
                        reach.mark_offline();
                    }
                    Err(err)
                }
            }
        })
    }
}

/// Generic client-side binding for a remote streaming service library served by a paired Rune Device.
pub(crate) struct RunePeerServiceBinding {
    /// Local record UUID used as the library id inside this device's UI & queue.
    pub(crate) library_id: Uuid,
    /// Remote library UUID on the paired Rune Device.
    pub(crate) remote_library_id: Uuid,
    pub(crate) transport: Arc<PeerServiceTransport>,
    pub(crate) covers: Arc<ServiceCoverCache>,
    pub(crate) offline: Arc<ServiceOfflineCache>,
    pub(crate) offline_worker: Arc<ServiceOfflineWorker>,
    pub(crate) reach: Arc<ServiceReach>,
    capabilities: HashSet<RemoteServiceCapability>,
    slots: RequestSlots,
    item_slots: RequestSlots,
    summaries: Mutex<BoundedTrackCache>,
    known_covers: Mutex<BoundedCoverTokens>,
    pub(crate) home_seed: u64,
}

impl Drop for RunePeerServiceBinding {
    fn drop(&mut self) {
        self.reach.close();
        self.offline_worker.cancel();
        self.covers.cancellation.cancel();
        self.transport.close();
    }
}

impl RunePeerServiceBinding {
    #[cfg(test)]
    pub(crate) fn new(
        library_id: Uuid,
        remote_library_id: Uuid,
        transport: Arc<PeerServiceTransport>,
        info: &RemoteServiceInfo,
        config_dir: &Path,
        broadcaster: Arc<dyn Broadcaster>,
    ) -> Arc<Self> {
        Self::new_with_reach(
            library_id,
            remote_library_id,
            transport,
            info,
            config_dir,
            broadcaster,
            true,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_reach(
        library_id: Uuid,
        remote_library_id: Uuid,
        transport: Arc<PeerServiceTransport>,
        info: &RemoteServiceInfo,
        config_dir: &Path,
        broadcaster: Arc<dyn Broadcaster>,
        initial_online: bool,
    ) -> Arc<Self> {
        let scope = peer_account_scope(&transport.owner_fingerprint, remote_library_id);
        let offline = ServiceOfflineCache::open_scoped(
            offline_cache_root(config_dir, library_id),
            library_id,
            scope,
            Arc::clone(&broadcaster),
        );
        Self::new_with_cache(
            library_id,
            remote_library_id,
            transport,
            info,
            config_dir,
            broadcaster,
            offline,
            initial_online,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_cache(
        library_id: Uuid,
        remote_library_id: Uuid,
        transport: Arc<PeerServiceTransport>,
        info: &RemoteServiceInfo,
        config_dir: &Path,
        broadcaster: Arc<dyn Broadcaster>,
        offline: Arc<ServiceOfflineCache>,
        initial_online: bool,
        start_worker: bool,
    ) -> Arc<Self> {
        prepare_service_library_folder(config_dir, library_id);
        let covers = Arc::new(ServiceCoverCache::new(
            cover_cache_root(config_dir, library_id),
            Arc::clone(&broadcaster),
        ));
        let offline_worker = ServiceOfflineWorker::new(Arc::clone(&offline));
        let reach = ServiceReach::new(broadcaster, initial_online);
        let probe_transport = Arc::clone(&transport);
        let probe_offline = Arc::clone(&offline);
        let probe_reach = Arc::downgrade(&reach);
        let probe_config_dir = config_dir.to_path_buf();
        reach.set_probe(Arc::new(move || {
            let transport = Arc::clone(&probe_transport);
            let offline = Arc::clone(&probe_offline);
            let reach = probe_reach.clone();
            let config_dir = probe_config_dir.clone();
            Box::pin(async move {
                if !transport.is_peer_trusted().await {
                    if let Some(reach) = reach.upgrade() {
                        reach.close();
                    }
                    let _ = offline.revoke_and_purge_async().await;
                    return ProbeOutcome::Stop;
                }
                match transport.service_info().await {
                    Ok(info) => {
                        keep_peer_service_info(
                            &config_dir,
                            library_id,
                            &transport.owner_fingerprint,
                            transport.remote_library_id,
                            info,
                        );
                        ProbeOutcome::Online
                    }
                    Err(error) => {
                        if is_remote_auth_error(&error) {
                            if let Some(reach) = reach.upgrade() {
                                reach.close();
                            }
                            let _ = offline.revoke_and_purge_async().await;
                            return ProbeOutcome::Stop;
                        }
                        ProbeOutcome::Offline
                    }
                }
            })
        }));
        let wake_worker = Arc::downgrade(&offline_worker);
        reach.set_on_online(Arc::new(move || {
            if let Some(worker) = wake_worker.upgrade() {
                worker.wake();
            }
        }));
        let capabilities: HashSet<RemoteServiceCapability> =
            info.capabilities.iter().copied().collect();
        let has_browse = capabilities.contains(&RemoteServiceCapability::Browse);
        let has_lyrics = capabilities.contains(&RemoteServiceCapability::Lyrics);
        if has_browse && start_worker {
            offline_worker.start(Arc::new(PeerServiceOfflineSource {
                transport: Arc::clone(&transport),
                reach: Arc::clone(&reach),
                offline: Arc::clone(&offline),
                has_lyrics,
            }));
        }
        if !initial_online {
            reach.ensure_probe_running();
        }
        let slots = RequestSlots::from_remote_service(info);
        let item_slots = RequestSlots::rune_peer_service_items_for(info);
        Arc::new(Self {
            library_id,
            remote_library_id,
            transport,
            covers,
            offline,
            offline_worker,
            reach,
            capabilities,
            slots,
            item_slots,
            summaries: Mutex::default(),
            known_covers: Mutex::default(),
            home_seed: rand::random(),
        })
    }

    fn cover_source(&self) -> Arc<PeerServiceCoverSource> {
        Arc::new(PeerServiceCoverSource {
            transport: Arc::clone(&self.transport),
            offline: Arc::downgrade(&self.offline),
            reach: Arc::downgrade(&self.reach),
        })
    }

    async fn handle_access_revoked(&self) {
        self.offline_worker.cancel();
        self.reach.close();
        let _ = self.offline.revoke_and_purge_async().await;
    }

    async fn ensure_peer_trusted(&self) -> Result<()> {
        if !self.transport.is_peer_trusted().await {
            self.handle_access_revoked().await;
            return Err(remote_connect_to_expected(
                RemoteConnectError::UntrustedEndpoint,
            ));
        }
        Ok(())
    }

    async fn note_peer_error(&self, err: &Error) {
        if is_remote_auth_error(err) {
            self.handle_access_revoked().await;
        } else if is_remote_unreachable_error(err) {
            self.reach.mark_offline();
        }
    }

    pub(crate) fn availability_for_track(
        &self,
        track: &str,
        peer: AudioAvailability,
    ) -> AudioAvailability {
        if self.offline.is_cached(track) {
            AudioAvailability::Local
        } else if !self.reach.is_online() {
            AudioAvailability::Unavailable
        } else {
            remote_audio_availability(peer)
        }
    }

    async fn call_ws_tracked<R>(&self, request: &R) -> Result<R::Response>
    where
        R: TargetRequest + Serialize,
        R::Response: DeserializeOwned,
    {
        match self.transport.call_ws(request).await {
            Ok(resp) => {
                self.reach.mark_online();
                Ok(resp)
            }
            Err(err) => {
                self.note_peer_error(&err).await;
                Err(err)
            }
        }
    }

    fn offline_media_file(&self, fallback_id: i32, track: &OfflineCatalogTrack) -> MediaFile {
        let id = track.peer_id.unwrap_or(fallback_id);
        let availability = if self.offline.is_cached(&track.track_key) {
            AudioAvailability::Local
        } else {
            AudioAvailability::Unavailable
        };
        MediaFile {
            id,
            library_id: self.local_lib_str(),
            track: track.track_key.clone(),
            path: String::new(),
            artist: track.summary.artist.clone(),
            album: track.summary.album.clone(),
            title: track.summary.title.clone(),
            duration: track.summary.duration,
            cover_art_id: track.cover_key.as_ref().map(|_| id),
            track_number: Some(track.summary.track_number),
            audio_availability: availability,
            audio_origin: AudioOrigin::Remote,
        }
    }

    fn offline_cover_for_track(&self, track_key: &str, cover_key: Option<&str>) -> Option<String> {
        self.offline
            .cover_path_for_track(track_key)
            .or_else(|| cover_key.and_then(|key| self.offline.cover_path_for_key(key)))
    }

    fn offline_files_page(
        &self,
        snapshot: &OfflineCatalogSnapshot,
        track_keys: Option<&[String]>,
        cursor: i32,
        page_size: i32,
        bake_cover_arts: bool,
    ) -> (Vec<MediaFile>, HashMap<i32, String>) {
        let start = cursor.max(0) as usize;
        let limit = page_size.max(0) as usize;
        let id_map: HashMap<&str, i32> = snapshot
            .tracks
            .keys()
            .enumerate()
            .map(|(idx, key)| (key.as_str(), (idx as i32).saturating_add(1)))
            .collect();
        let keys: Vec<&String> = match track_keys {
            Some(list) => list.iter().collect(),
            None => snapshot.tracks.keys().collect(),
        };
        let mut files = Vec::new();
        let mut cover_art_map = HashMap::new();
        for key in keys.into_iter().skip(start).take(limit) {
            let Some(track) = snapshot.tracks.get(key) else {
                continue;
            };
            let fallback_id = id_map.get(key.as_str()).copied().unwrap_or(1);
            let file = self.offline_media_file(fallback_id, track);
            let id = file.id;
            files.push(file);
            if bake_cover_arts
                && let Some(path) = self.offline_cover_for_track(key, track.cover_key.as_deref())
            {
                cover_art_map.insert(id, path);
            }
        }
        (files, cover_art_map)
    }

    fn offline_collections_for_type(
        snapshot: &OfflineCatalogSnapshot,
        collection_type: CollectionType,
    ) -> &[OfflineCollectionRecord] {
        match collection_type {
            CollectionType::Album => &snapshot.albums,
            CollectionType::Artist => &snapshot.artists,
            CollectionType::Playlist => &snapshot.playlists,
            CollectionType::Mix => &snapshot.mixes,
            _ => &[],
        }
    }

    fn offline_collection_from_record(
        &self,
        snapshot: &OfflineCatalogSnapshot,
        collection_type: CollectionType,
        record: &OfflineCollectionRecord,
        bake_cover_arts: bool,
    ) -> Collection {
        let mut cover_art_map = HashMap::new();
        if bake_cover_arts {
            for (idx, key) in record.track_keys.iter().take(4).enumerate() {
                let cover_key = snapshot
                    .tracks
                    .get(key)
                    .and_then(|t| t.cover_key.as_deref());
                if let Some(path) = self.offline_cover_for_track(key, cover_key) {
                    cover_art_map.insert(idx as i32, path);
                }
            }
        }
        let operator = match collection_type {
            CollectionType::Album => "lib::album",
            CollectionType::Artist => "lib::artist",
            CollectionType::Playlist => "lib::playlist",
            CollectionType::Mix => "lib::mix",
            _ => "lib::collection",
        };
        Collection {
            id: record.id,
            name: record.name.clone(),
            queries: vec![MixQuery {
                operator: operator.to_owned(),
                parameter: record.id.to_string(),
            }],
            collection_type,
            cover_art_map,
            readonly: true,
        }
    }

    async fn resolve_rule_tracks(
        &self,
        queries: &[(String, String)],
        mix_id: Option<i32>,
        expected_gen: u64,
    ) -> Result<Vec<String>> {
        self.resolve_rule_tracks_with_limits(
            queries,
            mix_id,
            expected_gen,
            RULE_RESOLVE_PAGE_SIZE,
            RULE_RESOLVE_MAX_PAGES,
        )
        .await
    }

    async fn fetch_collection_track_keys_with_limits(
        &self,
        operator: &str,
        parameter: &str,
        page_size: i32,
        max_pages: usize,
    ) -> Result<Vec<String>> {
        if page_size <= 0 {
            return Err(ExpectedRequestError::invalid_input("invalid page size").into());
        }
        let mut cursor = 0i32;
        let mut keys = Vec::new();
        let mut seen = HashSet::new();
        let mut prev_page_tracks: Option<Vec<String>> = None;
        let mut hit_page_cap = false;
        for page_idx in 0..max_pages {
            let req = MixQueryRequest {
                queries: vec![MixQuery {
                    operator: operator.to_owned(),
                    parameter: parameter.to_owned(),
                }],
                cursor,
                page_size,
                bake_cover_arts: false,
                queue: CallerQueue::default(),
                random_seed: None,
                call_id: None,
            };
            let resp = self.call_ws_tracked(&req).await?;
            let count = resp.files.len();
            if count == 0 {
                break;
            }
            let mut page_tracks = Vec::with_capacity(count);
            for file in resp.files {
                page_tracks.push(file.track.clone());
                if !file.track.is_empty() && seen.insert(file.track.clone()) {
                    keys.push(file.track);
                }
            }
            if count < page_size as usize {
                break;
            }
            if prev_page_tracks.as_deref() == Some(page_tracks.as_slice()) {
                return Err(ExpectedRequestError::UnexpectedResponse {
                    expected: "advancing peer collection page".into(),
                    actual: "repeated collection page".into(),
                }
                .into());
            }
            prev_page_tracks = Some(page_tracks);
            let step = i32::try_from(count).map_err(|_| {
                ExpectedRequestError::invalid_input("collection page size exceeds supported range")
            })?;
            cursor = cursor.checked_add(step).ok_or_else(|| {
                ExpectedRequestError::invalid_input("collection offset exceeds supported range")
            })?;
            if page_idx + 1 == max_pages {
                hit_page_cap = true;
            }
        }
        if hit_page_cap {
            let probe_req = MixQueryRequest {
                queries: vec![MixQuery {
                    operator: operator.to_owned(),
                    parameter: parameter.to_owned(),
                }],
                cursor,
                page_size: 1,
                bake_cover_arts: false,
                queue: CallerQueue::default(),
                random_seed: None,
                call_id: None,
            };
            let probe_resp = self.call_ws_tracked(&probe_req).await?;
            if !probe_resp.files.is_empty() {
                let max_tracks = (max_pages as u64).saturating_mul(page_size.max(0) as u64);
                return Err(ExpectedRequestError::invalid_input(format!(
                    "download rule exceeds maximum supported track count ({max_tracks})"
                ))
                .into());
            }
        }
        Ok(keys)
    }

    async fn fetch_playlist_occurrence_keys_with_limits(
        &self,
        playlist_id: i32,
        page_size: i32,
        max_pages: usize,
    ) -> Result<Vec<String>> {
        if page_size <= 0 {
            return Err(ExpectedRequestError::invalid_input("invalid page size").into());
        }
        let mut after: Option<PlaylistOccurrenceCursor> = None;
        let mut seen_cursors: HashSet<(i32, String)> = HashSet::new();
        let mut keys = Vec::new();
        for page_idx in 0..max_pages {
            let req = FetchPlaylistOccurrencesRequest {
                request_id: String::new(),
                playlist_id,
                after: after.clone(),
                page_size: page_size.max(0) as u32,
                bake_cover_arts: false,
                call_id: None,
            };
            let resp = self.call_ws_tracked(&req).await?;
            let count = resp.entries.len();
            for entry in resp.entries {
                if !entry.track_uuid.is_empty() {
                    keys.push(entry.track_uuid);
                }
            }
            match resp.next {
                None => break,
                Some(next) => {
                    let cursor_key = (next.position, next.occurrence_id.clone());
                    if !seen_cursors.insert(cursor_key) {
                        return Err(ExpectedRequestError::UnexpectedResponse {
                            expected: "advancing playlist cursor".into(),
                            actual: format!(
                                "repeated cursor ({}, {})",
                                next.position, next.occurrence_id
                            ),
                        }
                        .into());
                    }
                    if count == 0 {
                        return Err(ExpectedRequestError::UnexpectedResponse {
                            expected: "non-empty playlist page before cursor end".into(),
                            actual: "empty page with next cursor".into(),
                        }
                        .into());
                    }
                    if page_idx + 1 == max_pages {
                        let max_tracks = (max_pages as u64).saturating_mul(page_size.max(0) as u64);
                        return Err(ExpectedRequestError::invalid_input(format!(
                            "download rule exceeds maximum supported track count ({max_tracks})"
                        ))
                        .into());
                    }
                    after = Some(next);
                }
            }
        }
        Ok(keys)
    }

    async fn resolve_rule_tracks_with_limits(
        &self,
        queries: &[(String, String)],
        mix_id: Option<i32>,
        expected_gen: u64,
        page_size: i32,
        max_pages: usize,
    ) -> Result<Vec<String>> {
        if page_size <= 0 {
            return Err(ExpectedRequestError::invalid_input("invalid page size").into());
        }
        let mut mix_queries: Vec<MixQuery> = queries
            .iter()
            .map(|(operator, parameter)| MixQuery {
                operator: operator.clone(),
                parameter: parameter.clone(),
            })
            .collect();
        if mix_queries.is_empty()
            && let Some(id) = mix_id
        {
            let fetched = self
                .call_ws_tracked(&FetchMixQueriesRequest {
                    mix_id: id,
                    call_id: None,
                })
                .await?;
            mix_queries = fetched
                .result
                .into_iter()
                .map(|q| MixQuery {
                    operator: q.operator,
                    parameter: q.parameter,
                })
                .collect();
        }
        let mut track_keys = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = 0i32;
        let mut snapshot_tracks = Vec::new();
        let mut prev_page_tracks: Option<Vec<String>> = None;
        let mut hit_page_cap = false;
        for page_idx in 0..max_pages {
            let req = MixQueryRequest {
                queries: mix_queries.clone(),
                cursor,
                page_size,
                bake_cover_arts: true,
                queue: CallerQueue::default(),
                random_seed: None,
                call_id: None,
            };
            let resp = self.call_ws_tracked(&req).await?;
            let count = resp.files.len();
            if count == 0 {
                break;
            }
            let mut page_tracks = Vec::with_capacity(count);
            for file in resp.files {
                page_tracks.push(file.track.clone());
                if file.track.is_empty() || !seen.insert(file.track.clone()) {
                    continue;
                }
                let cover_key = resp
                    .cover_art_map
                    .get(&file.id)
                    .filter(|s| !s.is_empty())
                    .cloned();
                snapshot_tracks.push(OfflineCatalogTrack {
                    track_key: file.track.clone(),
                    peer_id: Some(file.id),
                    summary: OfflineTrackSummary {
                        title: file.title,
                        artist: file.artist,
                        album: file.album,
                        duration: file.duration,
                        track_number: file.track_number.unwrap_or_default(),
                    },
                    cover_key,
                });
                track_keys.push(file.track);
            }
            if count < page_size as usize {
                break;
            }
            if prev_page_tracks.as_deref() == Some(page_tracks.as_slice()) {
                return Err(ExpectedRequestError::UnexpectedResponse {
                    expected: "advancing peer rule page".into(),
                    actual: "repeated rule page".into(),
                }
                .into());
            }
            prev_page_tracks = Some(page_tracks);
            let step = i32::try_from(count).map_err(|_| {
                ExpectedRequestError::invalid_input("download rule page size exceeds range")
            })?;
            cursor = cursor.checked_add(step).ok_or_else(|| {
                ExpectedRequestError::invalid_input("download rule offset exceeds range")
            })?;
            if page_idx + 1 == max_pages {
                hit_page_cap = true;
            }
        }
        if hit_page_cap {
            let probe_req = MixQueryRequest {
                queries: mix_queries.clone(),
                cursor,
                page_size: 1,
                bake_cover_arts: false,
                queue: CallerQueue::default(),
                random_seed: None,
                call_id: None,
            };
            let probe_resp = self.call_ws_tracked(&probe_req).await?;
            if !probe_resp.files.is_empty() {
                let max_tracks = (max_pages as u64).saturating_mul(page_size.max(0) as u64);
                return Err(ExpectedRequestError::invalid_input(format!(
                    "download rule exceeds maximum supported track count ({max_tracks})"
                ))
                .into());
            }
        }

        // Best-effort collection metadata so offline browsing preserves playlists/albums/artists/mixes.
        let mut col_playlists = Vec::new();
        let mut col_mixes = Vec::new();
        let mut col_mix_queries: Vec<(i32, Vec<(String, String)>)> = Vec::new();
        let mut col_albums = Vec::new();
        let mut col_artists = Vec::new();

        let mix_query_pairs: Vec<(String, String)> = mix_queries
            .iter()
            .map(|q| (q.operator.clone(), q.parameter.clone()))
            .collect();
        if let Some(id) = mix_id {
            let name = self
                .call_ws_tracked(&GetMixByIdRequest {
                    mix_id: id,
                    call_id: None,
                })
                .await
                .ok()
                .map(|r| r.mix.name)
                .unwrap_or_else(|| format!("Mix {id}"));
            col_mixes.push(OfflineCollectionRecord {
                id,
                remote_id: None,
                name,
                track_keys: track_keys.clone(),
            });
            col_mix_queries.push((id, mix_query_pairs.clone()));
        }

        let selector_count = mix_queries
            .iter()
            .filter(|q| {
                !q.operator.starts_with("sort::")
                    && !q.operator.starts_with("filter::")
                    && !q.operator.starts_with("pipe::")
            })
            .count();
        let has_filter = mix_queries
            .iter()
            .any(|q| q.operator.starts_with("filter::"));
        let needs_per_collection_fetch = selector_count > 1 || has_filter;

        let existing_snapshot = self.offline.catalog_snapshot();
        let existing_tracks = &existing_snapshot.tracks;

        for q in &mix_queries {
            let Ok(id) = q.parameter.trim().parse::<i32>() else {
                continue;
            };
            match q.operator.as_str() {
                "lib::playlist" => {
                    let existing_record = existing_snapshot.playlists.iter().find(|r| r.id == id);
                    let name = self
                        .call_ws_tracked(&GetPlaylistByIdRequest {
                            playlist_id: id,
                            call_id: None,
                        })
                        .await
                        .ok()
                        .map(|r| r.playlist.name)
                        .unwrap_or_else(|| format!("Playlist {id}"));
                    let occurrence_keys = if self
                        .has_capability(RemoteServiceCapability::PlaylistsRead)
                    {
                        self.fetch_playlist_occurrence_keys_with_limits(id, page_size, max_pages)
                            .await
                            .ok()
                    } else {
                        None
                    };
                    let pl_keys = if let Some(keys) = occurrence_keys {
                        if needs_per_collection_fetch {
                            // Full fetch succeeded; do not resurrect members removed on the peer.
                            merge_collection_track_keys(keys, &seen, existing_tracks, None)
                        } else {
                            keys
                        }
                    } else if needs_per_collection_fetch {
                        self.fetch_collection_track_keys_with_limits(
                            &q.operator,
                            &q.parameter,
                            page_size,
                            max_pages,
                        )
                        .await
                        .map(|keys| {
                            // Full fetch succeeded; do not resurrect members removed on the peer.
                            merge_collection_track_keys(keys, &seen, existing_tracks, None)
                        })
                        .unwrap_or_else(|_| {
                            merge_collection_track_keys(
                                track_keys.clone(),
                                &seen,
                                existing_tracks,
                                existing_record,
                            )
                        })
                    } else {
                        track_keys.clone()
                    };
                    col_playlists.push(OfflineCollectionRecord {
                        id,
                        remote_id: None,
                        name,
                        track_keys: pl_keys,
                    });
                }
                "lib::mix" => {
                    let existing_record = existing_snapshot.mixes.iter().find(|r| r.id == id);
                    let name = self
                        .call_ws_tracked(&GetMixByIdRequest {
                            mix_id: id,
                            call_id: None,
                        })
                        .await
                        .ok()
                        .map(|r| r.mix.name)
                        .unwrap_or_else(|| format!("Mix {id}"));
                    let m_keys = if needs_per_collection_fetch {
                        self.fetch_collection_track_keys_with_limits(
                            &q.operator,
                            &q.parameter,
                            page_size,
                            max_pages,
                        )
                        .await
                        .map(|keys| {
                            // Full fetch succeeded; do not resurrect members removed on the peer.
                            merge_collection_track_keys(keys, &seen, existing_tracks, None)
                        })
                        .unwrap_or_else(|_| {
                            merge_collection_track_keys(
                                track_keys.clone(),
                                &seen,
                                existing_tracks,
                                existing_record,
                            )
                        })
                    } else {
                        track_keys.clone()
                    };
                    let inner_queries = self
                        .call_ws_tracked(&FetchMixQueriesRequest {
                            mix_id: id,
                            call_id: None,
                        })
                        .await
                        .ok()
                        .map(|r| {
                            r.result
                                .into_iter()
                                .map(|mq| (mq.operator, mq.parameter))
                                .collect::<Vec<_>>()
                        })
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| vec![(q.operator.clone(), q.parameter.clone())]);
                    col_mixes.push(OfflineCollectionRecord {
                        id,
                        remote_id: None,
                        name,
                        track_keys: m_keys,
                    });
                    col_mix_queries.push((id, inner_queries));
                }
                "lib::album" => {
                    let existing_record = existing_snapshot.albums.iter().find(|r| r.id == id);
                    let name = self
                        .call_ws_tracked(&FetchCollectionByIdsRequest {
                            collection_type: CollectionType::Album,
                            bake_cover_arts: false,
                            ids: vec![id],
                            call_id: None,
                            queue: CallerQueue::default(),
                        })
                        .await
                        .ok()
                        .and_then(|r| r.result.into_iter().next())
                        .map(|c| c.name)
                        .unwrap_or_else(|| format!("Album {id}"));
                    let a_keys = if needs_per_collection_fetch {
                        self.fetch_collection_track_keys_with_limits(
                            &q.operator,
                            &q.parameter,
                            page_size,
                            max_pages,
                        )
                        .await
                        .map(|keys| {
                            // Full fetch succeeded; do not resurrect members removed on the peer.
                            merge_collection_track_keys(keys, &seen, existing_tracks, None)
                        })
                        .unwrap_or_else(|_| {
                            merge_collection_track_keys(
                                track_keys.clone(),
                                &seen,
                                existing_tracks,
                                existing_record,
                            )
                        })
                    } else {
                        track_keys.clone()
                    };
                    col_albums.push(OfflineCollectionRecord {
                        id,
                        remote_id: None,
                        name,
                        track_keys: a_keys,
                    });
                }
                "lib::artist" => {
                    let existing_record = existing_snapshot.artists.iter().find(|r| r.id == id);
                    let name = self
                        .call_ws_tracked(&FetchCollectionByIdsRequest {
                            collection_type: CollectionType::Artist,
                            bake_cover_arts: false,
                            ids: vec![id],
                            call_id: None,
                            queue: CallerQueue::default(),
                        })
                        .await
                        .ok()
                        .and_then(|r| r.result.into_iter().next())
                        .map(|c| c.name)
                        .unwrap_or_else(|| format!("Artist {id}"));
                    let ar_keys = if needs_per_collection_fetch {
                        self.fetch_collection_track_keys_with_limits(
                            &q.operator,
                            &q.parameter,
                            page_size,
                            max_pages,
                        )
                        .await
                        .map(|keys| {
                            // Full fetch succeeded; do not resurrect members removed on the peer.
                            merge_collection_track_keys(keys, &seen, existing_tracks, None)
                        })
                        .unwrap_or_else(|_| {
                            merge_collection_track_keys(
                                track_keys.clone(),
                                &seen,
                                existing_tracks,
                                existing_record,
                            )
                        })
                    } else {
                        track_keys.clone()
                    };
                    col_artists.push(OfflineCollectionRecord {
                        id,
                        remote_id: None,
                        name,
                        track_keys: ar_keys,
                    });
                }
                _ => {}
            }
        }
        self.offline
            .update_catalog_for_gen_async(Some(expected_gen), |catalog| {
                for track in snapshot_tracks {
                    catalog.upsert_track(track);
                }
                for rec in col_playlists {
                    catalog.upsert_playlist(rec);
                }
                for rec in col_mixes {
                    catalog.upsert_mix(rec);
                }
                for (id, pairs) in col_mix_queries {
                    catalog.mix_queries.insert(id, pairs);
                }
                for rec in col_albums {
                    catalog.upsert_album(rec);
                }
                for rec in col_artists {
                    catalog.upsert_artist(rec);
                }
            })
            .await?;
        Ok(track_keys)
    }

    async fn canonicalize_track_queries(
        &self,
        queries: &[(String, String)],
    ) -> Result<Vec<(String, String)>> {
        let snapshot = self.offline.catalog_snapshot();
        let ordered_entries: Vec<(&String, &OfflineCatalogTrack)> =
            snapshot.tracks.iter().collect();
        let mut out = Vec::with_capacity(queries.len());
        let mut unresolved_ids = Vec::new();
        for (op, param) in queries {
            if op == "lib::track" {
                let trimmed = param.trim();
                if snapshot.tracks.contains_key(trimmed) {
                    out.push((op.clone(), trimmed.to_owned()));
                    continue;
                }
                if let Ok(id) = trimmed.parse::<i32>()
                    && id > 0
                {
                    if let Some(track) = snapshot
                        .tracks
                        .values()
                        .find(|track| track.peer_id == Some(id))
                    {
                        out.push((op.clone(), track.track_key.clone()));
                        continue;
                    }
                    if let Some((key, track)) = ordered_entries.get((id - 1) as usize)
                        && track.peer_id.is_none()
                    {
                        out.push((op.clone(), (*key).clone()));
                        continue;
                    }
                    unresolved_ids.push((out.len(), id));
                }
            }
            out.push((op.clone(), param.clone()));
        }
        if !unresolved_ids.is_empty() {
            if !self.reach.is_online() {
                return Err(ExpectedRequestError::InvalidInput {
                    detail: format!(
                        "Cannot resolve offline track id(s) {:?}",
                        unresolved_ids.iter().map(|(_, id)| *id).collect::<Vec<_>>()
                    ),
                }
                .into());
            }
            let ids: Vec<i32> = unresolved_ids.iter().map(|(_, id)| *id).collect();
            let resp = self
                .call_ws_tracked(&FetchMediaFileByIdsRequest {
                    ids,
                    bake_cover_arts: false,
                    call_id: None,
                })
                .await?;
            let by_id: HashMap<i32, String> = resp
                .media_files
                .into_iter()
                .filter(|file| !file.track.is_empty())
                .map(|file| (file.id, file.track))
                .collect();
            for (slot, id) in unresolved_ids {
                let Some(track_key) = by_id.get(&id) else {
                    return Err(ExpectedRequestError::InvalidInput {
                        detail: format!("Remote peer did not return track for id {id}"),
                    }
                    .into());
                };
                out[slot].1 = track_key.clone();
            }
        }
        Ok(out)
    }

    fn has_capability(&self, cap: RemoteServiceCapability) -> bool {
        self.capabilities.contains(&cap)
    }

    fn local_lib_str(&self) -> String {
        self.library_id.to_string()
    }

    fn remote_lib_str(&self) -> String {
        self.remote_library_id.to_string()
    }

    fn item_to_remote(&self, item: &PlayingItemRef) -> Option<PlayingItemRef> {
        match item {
            PlayingItemRef::LibraryTrack { library_id, track }
                if Uuid::parse_str(library_id).ok() == Some(self.library_id) =>
            {
                Some(PlayingItemRef::LibraryTrack {
                    library_id: self.remote_lib_str(),
                    track: track.clone(),
                })
            }
            _ => None,
        }
    }

    /// Retain only items belonging to this remote service library and rewrite their `library_id`
    /// to the peer's remote UUID, dropping items from other libraries (including device-only
    /// libraries and local files) so they never leak to the remote device.
    fn items_to_remote(&self, items: &[PlayingItemRef]) -> Vec<PlayingItemRef> {
        items
            .iter()
            .filter_map(|item| self.item_to_remote(item))
            .collect()
    }

    fn queue_to_remote(&self, queue: &CallerQueue) -> CallerQueue {
        CallerQueue {
            items: self.items_to_remote(&queue.items),
        }
    }

    fn require_item_to_remote(
        &self,
        item: &Option<PlayingItemRef>,
    ) -> Result<Option<PlayingItemRef>> {
        match item {
            None => Ok(None),
            Some(item) => match self.item_to_remote(item) {
                Some(rewritten) => Ok(Some(rewritten)),
                None => Err(ExpectedRequestError::invalid_input(
                    "Item does not belong to this remote service library",
                )
                .into()),
            },
        }
    }

    /// Unconditionally bind a remote response item to this library's local record id so a remote
    /// peer cannot redirect items to another local library.
    fn rewrite_item_to_local(&self, item: &mut PlayingItemRef) {
        if let PlayingItemRef::LibraryTrack { library_id, .. } = item {
            *library_id = self.local_lib_str();
        }
    }

    fn rewrite_media_files_to_local(
        &self,
        files: &mut [MediaFile],
        raw_cover_map: Option<&HashMap<i32, String>>,
        baked_covers: bool,
    ) {
        let local = self.local_lib_str();
        let mut cache = self
            .summaries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for file in files {
            file.library_id = local.clone();
            file.audio_availability =
                self.availability_for_track(&file.track, file.audio_availability);
            file.audio_origin = AudioOrigin::Remote;
            file.path.clear();
            let cover_token = raw_cover_map
                .and_then(|m| m.get(&file.id))
                .filter(|s| !s.is_empty())
                .cloned();
            let cover_id = match cover_token {
                Some(token) => CoverIdState::Some(token),
                None if baked_covers || file.cover_art_id.is_none() => CoverIdState::None,
                None => CoverIdState::Unknown,
            };
            if !file.track.is_empty() {
                cache.upsert(
                    file.track.clone(),
                    CachedTrackMeta {
                        summary: PlayingItemMetadataSummary {
                            item: playback::player::PlayingItem::LibraryTrack {
                                library_id: self.library_id,
                                track: file.track.clone(),
                            },
                            artist: file.artist.clone(),
                            album: file.album.clone(),
                            title: file.title.clone(),
                            duration: file.duration,
                            track_number: file.track_number.unwrap_or_default(),
                        },
                        cover_id,
                    },
                );
            }
        }
    }

    async fn materialize_cover_vec(&self, covers: &mut Vec<String>) {
        let raw = std::mem::take(covers);
        for token in raw {
            if token.is_empty() {
                continue;
            }
            if let Ok(mut known) = self.known_covers.lock() {
                known.insert(token.clone());
            }
            if let Some(path) = self.offline.cover_path_for_key(&token) {
                covers.push(path);
                continue;
            }
            match self.covers.cached_path(&token).await {
                Ok(Some(path)) => covers.push(path),
                _ => {
                    self.covers.schedule(self.cover_source(), token);
                }
            }
        }
    }

    /// Replace server-issued cover tokens in `cover_art_map` with fixed offline covers or local
    /// `ServiceCoverCache` paths, scheduling asynchronous downloads for covers not yet cached.
    async fn materialize_cover_map(&self, cover_art_map: &mut HashMap<i32, String>) {
        let entries: Vec<(i32, String)> = cover_art_map.drain().collect();
        for (id, cover_token) in entries {
            if cover_token.is_empty() {
                continue;
            }
            if let Ok(mut known) = self.known_covers.lock() {
                known.insert(cover_token.clone());
            }
            if let Some(path) = self.offline.cover_path_for_key(&cover_token) {
                cover_art_map.insert(id, path);
                continue;
            }
            match self.covers.cached_path(&cover_token).await {
                Ok(Some(path)) => {
                    cover_art_map.insert(id, path);
                }
                _ => {
                    self.covers.schedule(self.cover_source(), cover_token);
                }
            }
        }
    }

    fn cache_remote_summary(&self, s: RemoteServiceTrackSummary) -> CachedTrackMeta {
        let cover_id = match s.cover_id.filter(|c| !c.is_empty()) {
            Some(token) => CoverIdState::Some(token),
            None => CoverIdState::None,
        };
        let meta = CachedTrackMeta {
            summary: PlayingItemMetadataSummary {
                item: playback::player::PlayingItem::LibraryTrack {
                    library_id: self.library_id,
                    track: s.track.clone(),
                },
                artist: s.artist,
                album: s.album,
                title: s.title,
                duration: s.duration,
                track_number: s.track_number.unwrap_or_default(),
            },
            cover_id,
        };
        let mut guard = self
            .summaries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.upsert(s.track, meta.clone());
        meta
    }

    async fn fetch_or_cached_meta(&self, track: &str, need_cover: bool) -> Result<CachedTrackMeta> {
        if let Some(existing) = self
            .summaries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(track)
            .cloned()
            && (!need_cover || !matches!(existing.cover_id, CoverIdState::Unknown))
        {
            return Ok(existing);
        }
        let remote = match self.transport.track_summary(track).await {
            Ok(remote) => {
                self.reach.mark_online();
                remote
            }
            Err(err) => {
                self.note_peer_error(&err).await;
                return Err(err);
            }
        };
        if remote.track != track {
            return Err(remote_connect_to_expected(RemoteConnectError::Protocol(
                "track-summary answered for another track".to_owned(),
            )));
        }
        Ok(self.cache_remote_summary(remote))
    }
}

impl ServiceBinding for RunePeerServiceBinding {
    fn service(&self) -> ServiceKind {
        ServiceKind::RunePeerService
    }

    fn library_id(&self) -> Uuid {
        self.library_id
    }

    fn slots(&self) -> RequestSlots {
        self.slots
    }

    fn item_slots(&self, online_lyrics_enabled: bool) -> RequestSlots {
        apply_online_lyrics_slot(self.item_slots, online_lyrics_enabled)
    }

    fn lyric_query<'a>(&'a self, track: &'a str) -> ServiceFuture<'a, Option<SongQuery>> {
        Box::pin(async move {
            let summary = if !self.reach.is_online() {
                self.ensure_peer_trusted().await?;
                self.offline.summary_for_track(track)
            } else {
                match self.fetch_or_cached_meta(track, false).await {
                    Ok(meta) => Some(meta.summary),
                    Err(err) if is_remote_unreachable_error(&err) => {
                        self.ensure_peer_trusted().await?;
                        self.offline.summary_for_track(track)
                    }
                    Err(err) => return Err(err),
                }
            };
            let Some(summary) = summary else {
                return Ok(None);
            };
            let title = summary.title.trim();
            let artist = summary.artist.trim();
            if title.is_empty() || artist.is_empty() {
                return Ok(None);
            }
            let album = summary.album.trim();
            let duration = (summary.duration.is_finite() && summary.duration > 0.0)
                .then(|| Duration::try_from_secs_f64(summary.duration).ok())
                .flatten();
            Ok(Some(SongQuery {
                title: title.to_owned(),
                artist: artist.to_owned(),
                album: (!album.is_empty()).then(|| album.to_owned()),
                duration,
            }))
        })
    }

    fn item_metadata<'a>(
        &'a self,
        track: &'a str,
        with_cover: bool,
    ) -> ServiceFuture<'a, (PlayingItemMetadataSummary, Option<String>)> {
        Box::pin(async move {
            let pinned_cover = with_cover
                .then(|| self.offline.cover_path_for_track(track))
                .flatten();
            if !self.reach.is_online() {
                self.ensure_peer_trusted().await?;
                if let Some(summary) = self
                    .cached_summary(track)
                    .or_else(|| self.offline.summary_for_track(track))
                {
                    return Ok((summary, pinned_cover));
                }
                return Err(remote_connect_to_expected(RemoteConnectError::Unreachable));
            }
            let meta = match self.fetch_or_cached_meta(track, with_cover).await {
                Ok(meta) => meta,
                Err(err) if is_remote_unreachable_error(&err) => {
                    self.ensure_peer_trusted().await?;
                    if let Some(summary) = self.offline.summary_for_track(track) {
                        return Ok((summary, pinned_cover));
                    }
                    return Err(err);
                }
                Err(err) => return Err(err),
            };
            let cover = if with_cover {
                if pinned_cover.is_some() {
                    pinned_cover
                } else {
                    match &meta.cover_id {
                        CoverIdState::Some(cover_id) => {
                            match self.covers.cached_path(cover_id).await? {
                                Some(path) => Some(path),
                                None => {
                                    self.covers.schedule(self.cover_source(), cover_id.clone());
                                    None
                                }
                            }
                        }
                        CoverIdState::None | CoverIdState::Unknown => None,
                    }
                }
            } else {
                None
            };
            Ok((meta.summary, cover))
        })
    }

    fn cached_summary(&self, track: &str) -> Option<PlayingItemMetadataSummary> {
        self.summaries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(track)
            .map(|m| m.summary.clone())
            .or_else(|| self.offline.summary_for_track(track))
    }

    fn cover_when_cached<'a>(&'a self, track: &'a str) -> ServiceFuture<'a, Option<String>> {
        Box::pin(async move {
            if let Some(path) = self.offline.cover_path_for_track(track) {
                self.ensure_peer_trusted().await?;
                return Ok(Some(path));
            }
            if !self.reach.is_online() {
                return Ok(None);
            }
            let meta = match self.fetch_or_cached_meta(track, true).await {
                Ok(meta) => meta,
                Err(err) if is_remote_unreachable_error(&err) => return Ok(None),
                Err(err) => return Err(err),
            };
            let CoverIdState::Some(cover_id) = meta.cover_id else {
                return Ok(None);
            };
            self.covers
                .ensure_cached(self.cover_source(), &cover_id)
                .await
        })
    }

    fn visualizer_covers<'a>(
        &'a self,
        track: &'a str,
    ) -> ServiceFuture<'a, (Option<String>, Vec<String>)> {
        Box::pin(async move {
            let (_, mut current) = self.item_metadata(track, true).await?;
            if current.is_none() {
                current = self.cover_when_cached(track).await.ok().flatten();
            }
            let tokens = self
                .known_covers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take_recent(RANDOM_COVERS);
            let mut others = Vec::new();
            for token in tokens {
                if let Ok(Some(path)) = self.covers.cached_path(&token).await
                    && Some(&path) != current.as_ref()
                {
                    others.push(path);
                }
            }
            Ok((current, others))
        })
    }

    fn playback_source<'a>(&'a self, track: &'a str) -> ServiceFuture<'a, ServiceTarget> {
        Box::pin(async move {
            if let Some(path) = self.offline.audio_path(track) {
                self.ensure_peer_trusted().await?;
                return Ok(ServiceTarget::LocalFile(path));
            }
            let cancellation = CancellationToken::new();
            let failure_reason = Arc::new(Mutex::new(None));
            Ok(ServiceTarget::Stream(RemoteAudioSource {
                request: Arc::new(PeerServiceAudioRequest {
                    transport: Arc::clone(&self.transport),
                    reach: Arc::clone(&self.reach),
                    offline: Arc::clone(&self.offline),
                    track: track.to_owned(),
                    failure_reason: Arc::clone(&failure_reason),
                    size: Arc::new(OnceLock::new()),
                }),
                url: "https://rune-peer-service.invalid/stream".to_owned(),
                extension: "audio".to_owned(),
                size: 0,
                cancellation,
                failure_reason,
            }))
        })
    }

    fn playback_source_remote<'a>(&'a self, track: &'a str) -> ServiceFuture<'a, ServiceTarget> {
        Box::pin(async move {
            self.ensure_peer_trusted().await?;
            let cancellation = CancellationToken::new();
            let failure_reason = Arc::new(Mutex::new(None));
            Ok(ServiceTarget::Stream(RemoteAudioSource {
                request: Arc::new(PeerServiceAudioRequest {
                    transport: Arc::clone(&self.transport),
                    reach: Arc::clone(&self.reach),
                    offline: Arc::clone(&self.offline),
                    track: track.to_owned(),
                    failure_reason: Arc::clone(&failure_reason),
                    size: Arc::new(OnceLock::new()),
                }),
                url: "https://rune-peer-service.invalid/stream".to_owned(),
                extension: "audio".to_owned(),
                size: 0,
                cancellation,
                failure_reason,
            }))
        })
    }

    fn set_download_rule<'a>(
        &'a self,
        queries: Vec<(String, String)>,
        mix_id: Option<i32>,
        enabled: bool,
        delete_unselected_files: bool,
        protected_tracks: ProtectedTracksProvider,
    ) -> Option<ServiceFuture<'a, String>> {
        if !self.has_capability(RemoteServiceCapability::Browse) {
            return None;
        }
        Some(Box::pin(async move {
            let _rule_guard = self.offline.lock_rules().await;
            let start_gen = self.offline.generation();
            let track_keys = if enabled {
                self.resolve_rule_tracks(&queries, mix_id, start_gen)
                    .await?
            } else {
                Vec::new()
            };
            let canonical_queries = self.canonicalize_track_queries(&queries).await?;
            let protected = if delete_unselected_files {
                protected_tracks().await?
            } else {
                HashSet::new()
            };
            let rule_id = self
                .offline
                .set_rule_for_gen_async(
                    Some(start_gen),
                    canonical_queries,
                    mix_id,
                    enabled,
                    track_keys,
                    delete_unselected_files,
                    protected,
                )
                .await?;
            if enabled {
                self.offline_worker.wake();
            }
            Ok(rule_id)
        }))
    }

    fn remove_download_rule<'a>(
        &'a self,
        rule_id: &'a str,
        delete_unselected_files: bool,
        protected_tracks: ProtectedTracksProvider,
    ) -> Option<ServiceFuture<'a, ()>> {
        if !self.has_capability(RemoteServiceCapability::Browse) {
            return None;
        }
        Some(Box::pin(async move {
            let _rule_guard = self.offline.lock_rules().await;
            let protected = if delete_unselected_files {
                protected_tracks().await?
            } else {
                HashSet::new()
            };
            self.offline
                .remove_rule_async(rule_id.to_owned(), delete_unselected_files, protected)
                .await?;
            Ok(())
        }))
    }

    fn read_tracks(&self, tracks: Vec<String>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if tracks.is_empty() {
                return;
            }
            match self.transport.track_summaries(&tracks).await {
                Ok(list) => {
                    // The answer may reorder or omit tracks, but a summary the batch did not ask for
                    // is not cached.
                    let requested: HashSet<&str> = tracks.iter().map(String::as_str).collect();
                    for s in list {
                        if requested.contains(s.track.as_str()) {
                            self.cache_remote_summary(s);
                        }
                    }
                }
                Err(err) => {
                    self.note_peer_error(&err).await;
                }
            }
        })
    }

    fn close(&self) {
        // Disconnect the idle UI WebSocket without cancelling `self.covers`, because tracks from
        // this library may still be playing in the session after the user switches libraries.
        // `Drop` cancels both `self.covers` and `self.transport` once the binding is released.
        self.transport.disconnect_ws();
    }
}

/// Forwarded `RequestTranslator` implementation for `RunePeerServiceBinding`.
///
/// Every capability declared in [`RemoteServiceInfo`] enables its corresponding typed slots
/// without matching wire request names by string.
macro_rules! peer_service_requests {
    (
        supported {
            $($request:ident ($cap:ident) => $method:ident as $translator:ident),* $(,)?
        }
        routed_native {
            $($native_request:ident),* $(,)?
        }
        items {
            $($item_request:ident ($item_cap:ident) => $item_slot:ident),* $(,)?
        }
        always_items {
            $($always_item_request:ident => $always_item_slot:ident),* $(,)?
        }
    ) => {
        impl RequestSlots {
            pub(crate) fn from_remote_service(info: &RemoteServiceInfo) -> Self {
                let mut slots = Self::unimplemented();
                let caps: HashSet<RemoteServiceCapability> =
                    info.capabilities.iter().copied().collect();
                $(
                    if caps.contains(&RemoteServiceCapability::$cap) {
                        slots.set::<$request>(Slot::Translate);
                    }
                )*
                $(
                    const { assert!(<$native_request as TargetRequest>::ROUTED_BY_ITEM) };
                    slots.set::<$native_request>(Slot::Native);
                )*
                if caps.contains(&RemoteServiceCapability::Browse) {
                    slots.set::<SetDownloadRuleRequest>(Slot::Native);
                    slots.set::<RemoveDownloadRuleRequest>(Slot::Native);
                }
                slots
            }

            pub(crate) fn rune_peer_service_items() -> Self {
                let mut slots = Self::unimplemented();
                $(
                    const { assert!(<$item_request as TargetRequest>::ROUTED_BY_ITEM) };
                    slots.set::<$item_request>(Slot::$item_slot);
                )*
                $(
                    const { assert!(<$always_item_request as TargetRequest>::ROUTED_BY_ITEM) };
                    slots.set::<$always_item_request>(Slot::$always_item_slot);
                )*
                slots
            }

            pub(crate) fn rune_peer_service_items_for(info: &RemoteServiceInfo) -> Self {
                let mut slots = Self::unimplemented();
                let caps: HashSet<RemoteServiceCapability> =
                    info.capabilities.iter().copied().collect();
                $(
                    if caps.contains(&RemoteServiceCapability::$item_cap) {
                        slots.set::<$item_request>(Slot::$item_slot);
                    }
                )*
                $(
                    slots.set::<$always_item_request>(Slot::$always_item_slot);
                )*
                slots
            }
        }

        impl RequestTranslator for RunePeerServiceBinding {
            $(
                fn $translator<'a>(
                    &'a self,
                    request: &'a $request,
                ) -> crate::rpc::RequestTranslationFuture<'a, <$request as crate::TypedRequest>::Response> {
                    Box::pin(async move {
                        let resp = $method(self, request).await?;
                        Ok(Some(resp))
                    })
                }
            )*
        }
    };
}

async fn forward_plain<R>(binding: &RunePeerServiceBinding, request: &R) -> Result<R::Response>
where
    R: TargetRequest + Serialize,
    R::Response: DeserializeOwned,
{
    binding.call_ws_tracked(request).await
}

fn collection_group_title(name: &str) -> String {
    match name.chars().next() {
        Some(ch) if ch.is_ascii_alphabetic() => ch.to_ascii_uppercase().to_string(),
        _ => "#".to_owned(),
    }
}

async fn offline_snapshot_or_unreachable(
    binding: &RunePeerServiceBinding,
) -> Result<OfflineCatalogSnapshot> {
    binding.ensure_peer_trusted().await?;
    let snapshot = binding.offline.catalog_snapshot();
    if snapshot.tracks.is_empty()
        && snapshot.playlists.is_empty()
        && snapshot.albums.is_empty()
        && snapshot.artists.is_empty()
        && snapshot.mixes.is_empty()
    {
        return Err(remote_connect_to_expected(RemoteConnectError::Unreachable));
    }
    Ok(snapshot)
}

async fn forward_fetch_media_files(
    binding: &RunePeerServiceBinding,
    request: &FetchMediaFilesRequest,
) -> Result<FetchMediaFilesResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(mut resp) => {
                binding.rewrite_media_files_to_local(
                    &mut resp.media_files,
                    Some(&resp.cover_art_map),
                    request.bake_cover_arts,
                );
                binding.materialize_cover_map(&mut resp.cover_art_map).await;
                return Ok(resp);
            }
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let (media_files, cover_art_map) = binding.offline_files_page(
        &snapshot,
        None,
        request.cursor,
        request.page_size,
        request.bake_cover_arts,
    );
    Ok(FetchMediaFilesResponse {
        media_files,
        cover_art_map,
        call_id: request.call_id,
    })
}

async fn forward_get_media_files_count(
    binding: &RunePeerServiceBinding,
    request: &GetMediaFilesCountRequest,
) -> Result<GetMediaFilesCountResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(resp) => return Ok(resp),
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    Ok(GetMediaFilesCountResponse {
        count: i32::try_from(snapshot.tracks.len()).unwrap_or(i32::MAX),
        call_id: request.call_id,
    })
}

async fn forward_fetch_media_file_by_ids(
    binding: &RunePeerServiceBinding,
    request: &FetchMediaFileByIdsRequest,
) -> Result<FetchMediaFileByIdsResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(mut resp) => {
                binding.rewrite_media_files_to_local(
                    &mut resp.media_files,
                    Some(&resp.cover_art_map),
                    request.bake_cover_arts,
                );
                binding.materialize_cover_map(&mut resp.cover_art_map).await;
                return Ok(resp);
            }
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let ordered: Vec<(&String, &OfflineCatalogTrack)> = snapshot.tracks.iter().collect();
    let mut media_files = Vec::new();
    let mut cover_art_map = HashMap::new();
    for &id in &request.ids {
        if id <= 0 {
            continue;
        }
        let matched = ordered
            .iter()
            .find(|(_, track)| track.peer_id == Some(id))
            .copied()
            .or_else(|| {
                ordered
                    .get((id - 1) as usize)
                    .copied()
                    .filter(|(_, track)| track.peer_id.is_none())
            });
        if let Some((key, track)) = matched {
            let file = binding.offline_media_file(id, track);
            let file_id = file.id;
            media_files.push(file);
            if request.bake_cover_arts
                && let Some(path) = binding.offline_cover_for_track(key, track.cover_key.as_deref())
            {
                cover_art_map.insert(file_id, path);
            }
        }
    }
    Ok(FetchMediaFileByIdsResponse {
        media_files,
        cover_art_map,
        call_id: request.call_id,
    })
}

async fn forward_fetch_parsed_media_file(
    binding: &RunePeerServiceBinding,
    request: &FetchParsedMediaFileRequest,
) -> Result<FetchParsedMediaFileResponse> {
    let mut resp = binding.call_ws_tracked(request).await?;
    binding.rewrite_media_files_to_local(std::slice::from_mut(&mut resp.file), None, false);
    Ok(resp)
}

async fn forward_search_media_file_summary(
    binding: &RunePeerServiceBinding,
    request: &SearchMediaFileSummaryRequest,
) -> Result<SearchMediaFileSummaryResponse> {
    let mut resp = binding.call_ws_tracked(request).await?;
    for summary in &mut resp.result {
        summary.audio_availability = remote_audio_availability(summary.audio_availability);
    }
    Ok(resp)
}

async fn forward_fetch_collection_group_summary(
    binding: &RunePeerServiceBinding,
    request: &FetchCollectionGroupSummaryRequest,
) -> Result<CollectionGroupSummaryResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(resp) => return Ok(resp),
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let records =
        RunePeerServiceBinding::offline_collections_for_type(&snapshot, request.collection_type);
    let mut counts: std::collections::BTreeMap<String, i32> = std::collections::BTreeMap::new();
    for rec in records {
        *counts.entry(collection_group_title(&rec.name)).or_default() += 1;
    }
    Ok(CollectionGroupSummaryResponse {
        collection_type: request.collection_type,
        groups: counts
            .into_iter()
            .map(|(group_title, count)| CollectionGroupSummary { group_title, count })
            .collect(),
        call_id: request.call_id,
        reserved_groups: Vec::new(),
    })
}

async fn forward_fetch_collection_groups(
    binding: &RunePeerServiceBinding,
    request: &FetchCollectionGroupsRequest,
) -> Result<FetchCollectionGroupsResponse> {
    if binding.reach.is_online() {
        let req = FetchCollectionGroupsRequest {
            collection_type: request.collection_type,
            bake_cover_arts: request.bake_cover_arts,
            group_titles: request.group_titles.clone(),
            call_id: request.call_id,
            queue: binding.queue_to_remote(&request.queue),
        };
        match binding.call_ws_tracked(&req).await {
            Ok(mut resp) => {
                for group in &mut resp.groups {
                    for collection in &mut group.collections {
                        binding
                            .materialize_cover_map(&mut collection.cover_art_map)
                            .await;
                    }
                }
                return Ok(resp);
            }
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let records =
        RunePeerServiceBinding::offline_collections_for_type(&snapshot, request.collection_type);
    let mut grouped: std::collections::BTreeMap<String, Vec<Collection>> =
        std::collections::BTreeMap::new();
    for rec in records {
        let title = collection_group_title(&rec.name);
        if !request.group_titles.is_empty() && !request.group_titles.contains(&title) {
            continue;
        }
        grouped
            .entry(title)
            .or_default()
            .push(binding.offline_collection_from_record(
                &snapshot,
                request.collection_type,
                rec,
                request.bake_cover_arts,
            ));
    }
    Ok(FetchCollectionGroupsResponse {
        groups: grouped
            .into_iter()
            .map(|(group_title, collections)| CollectionGroup {
                group_title,
                collections,
            })
            .collect(),
        call_id: request.call_id,
    })
}

async fn forward_fetch_collection_by_ids(
    binding: &RunePeerServiceBinding,
    request: &FetchCollectionByIdsRequest,
) -> Result<FetchCollectionByIdsResponse> {
    if binding.reach.is_online() {
        let req = FetchCollectionByIdsRequest {
            collection_type: request.collection_type,
            bake_cover_arts: request.bake_cover_arts,
            ids: request.ids.clone(),
            call_id: request.call_id,
            queue: binding.queue_to_remote(&request.queue),
        };
        match binding.call_ws_tracked(&req).await {
            Ok(mut resp) => {
                for collection in &mut resp.result {
                    binding
                        .materialize_cover_map(&mut collection.cover_art_map)
                        .await;
                }
                return Ok(resp);
            }
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let records =
        RunePeerServiceBinding::offline_collections_for_type(&snapshot, request.collection_type);
    let result = request
        .ids
        .iter()
        .filter_map(|id| records.iter().find(|rec| rec.id == *id))
        .map(|rec| {
            binding.offline_collection_from_record(
                &snapshot,
                request.collection_type,
                rec,
                request.bake_cover_arts,
            )
        })
        .collect();
    Ok(FetchCollectionByIdsResponse {
        collection_type: request.collection_type,
        result,
        call_id: request.call_id,
    })
}

async fn forward_fetch_all_playlists(
    binding: &RunePeerServiceBinding,
    request: &FetchAllPlaylistsRequest,
) -> Result<FetchAllPlaylistsResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(resp) => return Ok(resp),
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    Ok(FetchAllPlaylistsResponse {
        playlists: snapshot
            .playlists
            .iter()
            .map(|p| Playlist {
                id: p.id,
                name: p.name.clone(),
                group: collection_group_title(&p.name),
            })
            .collect(),
        call_id: request.call_id,
    })
}

async fn forward_get_playlist_by_id(
    binding: &RunePeerServiceBinding,
    request: &GetPlaylistByIdRequest,
) -> Result<GetPlaylistByIdResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(resp) => return Ok(resp),
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let playlist = snapshot
        .playlists
        .iter()
        .find(|p| p.id == request.playlist_id)
        .ok_or(ExpectedRequestError::Unavailable {
            what: "offline playlist",
        })?;
    Ok(GetPlaylistByIdResponse {
        playlist: Playlist {
            id: playlist.id,
            name: playlist.name.clone(),
            group: collection_group_title(&playlist.name),
        },
        call_id: request.call_id,
    })
}

async fn forward_get_mix_by_id(
    binding: &RunePeerServiceBinding,
    request: &GetMixByIdRequest,
) -> Result<GetMixByIdResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(resp) => return Ok(resp),
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let mix = snapshot
        .mixes
        .iter()
        .find(|m| m.id == request.mix_id)
        .ok_or(ExpectedRequestError::Unavailable {
            what: "offline mix",
        })?;
    Ok(GetMixByIdResponse {
        mix: Mix {
            id: mix.id,
            name: mix.name.clone(),
            group: collection_group_title(&mix.name),
            locked: true,
            mode: None,
        },
        call_id: request.call_id,
    })
}

async fn forward_fetch_mix_queries(
    binding: &RunePeerServiceBinding,
    request: &FetchMixQueriesRequest,
) -> Result<FetchMixQueriesResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(resp) => return Ok(resp),
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let queries =
        snapshot
            .mix_queries
            .get(&request.mix_id)
            .ok_or(ExpectedRequestError::Unavailable {
                what: "offline mix queries",
            })?;
    Ok(FetchMixQueriesResponse {
        result: queries
            .iter()
            .enumerate()
            .map(|(idx, (operator, parameter))| StoredMixQuery {
                clause_id: format!("offline:{}:{idx}", request.mix_id),
                operator: operator.clone(),
                parameter: parameter.clone(),
                target_uuid: None,
                available: true,
            })
            .collect(),
        call_id: request.call_id,
    })
}

async fn forward_fetch_all_mixes(
    binding: &RunePeerServiceBinding,
    request: &FetchAllMixesRequest,
) -> Result<FetchAllMixesResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(resp) => return Ok(resp),
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    Ok(FetchAllMixesResponse {
        mixes: snapshot
            .mixes
            .iter()
            .map(|m| Mix {
                id: m.id,
                name: m.name.clone(),
                group: collection_group_title(&m.name),
                locked: true,
                mode: None,
            })
            .collect(),
        call_id: request.call_id,
    })
}

async fn forward_search_collection_summary(
    binding: &RunePeerServiceBinding,
    request: &SearchCollectionSummaryRequest,
) -> Result<SearchCollectionSummaryResponse> {
    let mut resp = binding.call_ws_tracked(request).await?;
    for collection in &mut resp.result {
        binding
            .materialize_cover_map(&mut collection.cover_art_map)
            .await;
    }
    Ok(resp)
}

async fn forward_fetch_artist_page(
    binding: &RunePeerServiceBinding,
    request: &FetchArtistPageRequest,
) -> Result<FetchArtistPageResponse> {
    let mut resp = binding.call_ws_tracked(request).await?;
    for section in &mut resp.sections {
        binding.materialize_cover_vec(&mut section.covers).await;
    }
    Ok(resp)
}

async fn forward_fetch_playlist_occurrences(
    binding: &RunePeerServiceBinding,
    request: &FetchPlaylistOccurrencesRequest,
) -> Result<FetchPlaylistOccurrencesResponse> {
    if binding.reach.is_online() {
        match binding.call_ws_tracked(request).await {
            Ok(mut resp) => {
                for entry in &mut resp.entries {
                    if let Some(ref mut file) = entry.file {
                        binding.rewrite_media_files_to_local(
                            std::slice::from_mut(file),
                            Some(&resp.cover_art_map),
                            request.bake_cover_arts,
                        );
                    }
                }
                binding.materialize_cover_map(&mut resp.cover_art_map).await;
                return Ok(resp);
            }
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let Some(playlist) = snapshot
        .playlists
        .iter()
        .find(|p| p.id == request.playlist_id)
    else {
        return Ok(FetchPlaylistOccurrencesResponse {
            request_id: request.request_id.clone(),
            entries: Vec::new(),
            next: None,
            cover_art_map: HashMap::new(),
            call_id: request.call_id,
        });
    };
    let start = request
        .after
        .as_ref()
        .map_or(0usize, |c| c.position.max(0).saturating_add(1) as usize);
    let page_size = request.page_size as usize;
    let id_map: HashMap<&str, i32> = snapshot
        .tracks
        .keys()
        .enumerate()
        .map(|(idx, key)| (key.as_str(), (idx as i32).saturating_add(1)))
        .collect();
    let mut entries = Vec::new();
    let mut cover_art_map = HashMap::new();
    for (pos, key) in playlist
        .track_keys
        .iter()
        .enumerate()
        .skip(start)
        .take(page_size)
    {
        let file = snapshot.tracks.get(key).map(|track| {
            let fallback_id = id_map.get(key.as_str()).copied().unwrap_or(1);
            let file = binding.offline_media_file(fallback_id, track);
            let id = file.id;
            if request.bake_cover_arts
                && let Some(path) = binding.offline_cover_for_track(key, track.cover_key.as_deref())
            {
                cover_art_map.insert(id, path);
            }
            file
        });
        entries.push(PlaylistOccurrence {
            occurrence_id: format!("offline:{}:{pos}", request.playlist_id),
            position: pos as i32,
            track_uuid: key.clone(),
            file,
        });
    }
    let next = if start + entries.len() < playlist.track_keys.len() {
        entries.last().map(|last| PlaylistOccurrenceCursor {
            position: last.position,
            occurrence_id: last.occurrence_id.clone(),
        })
    } else {
        None
    };
    Ok(FetchPlaylistOccurrencesResponse {
        request_id: request.request_id.clone(),
        entries,
        next,
        cover_art_map,
        call_id: request.call_id,
    })
}

async fn forward_mix_query(
    binding: &RunePeerServiceBinding,
    request: &MixQueryRequest,
) -> Result<MixQueryResponse> {
    if binding.reach.is_online() {
        let req = MixQueryRequest {
            queries: request.queries.clone(),
            cursor: request.cursor,
            page_size: request.page_size,
            bake_cover_arts: request.bake_cover_arts,
            queue: binding.queue_to_remote(&request.queue),
            random_seed: request.random_seed,
            call_id: request.call_id,
        };
        match binding.call_ws_tracked(&req).await {
            Ok(mut resp) => {
                binding.rewrite_media_files_to_local(
                    &mut resp.files,
                    Some(&resp.cover_art_map),
                    request.bake_cover_arts,
                );
                binding.materialize_cover_map(&mut resp.cover_art_map).await;
                return Ok(resp);
            }
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let pairs: Vec<(String, String)> = request
        .queries
        .iter()
        .map(|q| (q.operator.clone(), q.parameter.clone()))
        .collect();
    let matched = snapshot.matching_track_keys(&pairs);
    let (files, cover_art_map) = binding.offline_files_page(
        &snapshot,
        Some(&matched),
        request.cursor,
        request.page_size,
        request.bake_cover_arts,
    );
    Ok(MixQueryResponse {
        files,
        cover_art_map,
        call_id: request.call_id,
    })
}

/// Filters fetched collection keys to tracks matched by the current rule or already downloaded.
/// Pass `existing_record` only when falling back after a failed collection fetch so previously
/// downloaded members are preserved on transient errors without resurrecting peer-side removals.
fn merge_collection_track_keys(
    fetched: Vec<String>,
    seen: &HashSet<String>,
    existing_tracks: &BTreeMap<String, OfflineCatalogTrack>,
    existing_record: Option<&OfflineCollectionRecord>,
) -> Vec<String> {
    let mut result: Vec<String> = fetched
        .into_iter()
        .filter(|k| seen.contains(k) || existing_tracks.contains_key(k))
        .collect();
    if let Some(prev) = existing_record {
        let mut present: HashSet<String> = result.iter().cloned().collect();
        for k in &prev.track_keys {
            if existing_tracks.contains_key(k) && present.insert(k.clone()) {
                result.push(k.clone());
            }
        }
    }
    result
}

async fn forward_resolve_mix_query(
    binding: &RunePeerServiceBinding,
    request: &ResolveMixQueryRequest,
) -> Result<ResolveMixQueryResponse> {
    if binding.reach.is_online() {
        let req = ResolveMixQueryRequest {
            queries: request.queries.clone(),
            hint_position: request.hint_position,
            initial_playback_item: request
                .initial_playback_item
                .as_ref()
                .and_then(|item| binding.item_to_remote(item)),
            instantly_play: request.instantly_play,
            fallback_playing_items: binding.items_to_remote(&request.fallback_playing_items),
            excluded: ExcludedItems {
                items: binding.items_to_remote(&request.excluded.items),
            },
            call_id: request.call_id,
        };
        match binding.call_ws_tracked(&req).await {
            Ok(mut resp) => {
                for item in &mut resp.playing_items {
                    binding.rewrite_item_to_local(item);
                }
                return Ok(resp);
            }
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let pairs: Vec<(String, String)> = request
        .queries
        .iter()
        .map(|q| (q.operator.clone(), q.parameter.clone()))
        .collect();
    let local_lib = binding.local_lib_str();
    let excluded: HashSet<&str> = request
        .excluded
        .items
        .iter()
        .filter_map(|item| match item {
            PlayingItemRef::LibraryTrack { library_id, track }
                if Uuid::parse_str(library_id).ok() == Some(binding.library_id) =>
            {
                Some(track.as_str())
            }
            _ => None,
        })
        .collect();
    let mut matched: Vec<String> = if request.queries.is_empty() {
        request
            .fallback_playing_items
            .iter()
            .filter_map(|item| match item {
                PlayingItemRef::LibraryTrack { library_id, track }
                    if Uuid::parse_str(library_id).ok() == Some(binding.library_id)
                        && !excluded.contains(track.as_str())
                        && binding.offline.is_cached(track) =>
                {
                    Some(track.clone())
                }
                _ => None,
            })
            .collect()
    } else {
        snapshot
            .matching_track_keys(&pairs)
            .into_iter()
            .filter(|key| !excluded.contains(key.as_str()) && binding.offline.is_cached(key))
            .collect()
    };
    let requested_track = request.initial_playback_item.as_ref().and_then(|item| {
        if let PlayingItemRef::LibraryTrack { library_id, track } = item
            && Uuid::parse_str(library_id).ok() == Some(binding.library_id)
        {
            Some(track.as_str())
        } else {
            None
        }
    });
    let should_fallback = !request.queries.is_empty()
        && (matched.is_empty()
            || requested_track.is_some_and(|track| !matched.iter().any(|key| key == track)));
    if should_fallback && !request.fallback_playing_items.is_empty() {
        let fallback: Vec<String> = request
            .fallback_playing_items
            .iter()
            .filter_map(|item| match item {
                PlayingItemRef::LibraryTrack { library_id, track }
                    if Uuid::parse_str(library_id).ok() == Some(binding.library_id)
                        && !excluded.contains(track.as_str())
                        && binding.offline.is_cached(track) =>
                {
                    Some(track.clone())
                }
                _ => None,
            })
            .collect();
        if !fallback.is_empty() {
            matched = fallback;
        }
    }
    let start_index = if !request.instantly_play {
        None
    } else {
        let initial_index = requested_track.and_then(|track| {
            matched
                .iter()
                .position(|key| key == track)
                .map(|i| i as u32)
        });
        initial_index.or_else(|| {
            (request.hint_position >= 0)
                .then_some(request.hint_position as u32)
                .filter(|&p| (p as usize) < matched.len())
        })
    };
    let playing_items = matched
        .into_iter()
        .map(|track| PlayingItemRef::LibraryTrack {
            library_id: local_lib.clone(),
            track,
        })
        .collect();
    Ok(ResolveMixQueryResponse {
        playing_items,
        start_index,
        call_id: request.call_id,
    })
}

async fn forward_complex_query(
    binding: &RunePeerServiceBinding,
    request: &ComplexQueryRequest,
) -> Result<ComplexQueryResponse> {
    if binding.reach.is_online() {
        let req = ComplexQueryRequest {
            queries: request.queries.clone(),
            call_id: request.call_id,
            queue: binding.queue_to_remote(&request.queue),
        };
        match binding.call_ws_tracked(&req).await {
            Ok(mut resp) => {
                for group in &mut resp.result {
                    for entry in &mut group.entries {
                        binding
                            .materialize_cover_map(&mut entry.cover_art_map)
                            .await;
                    }
                }
                return Ok(resp);
            }
            Err(err) if !is_remote_unreachable_error(&err) => return Err(err),
            Err(_) => {}
        }
    }
    let snapshot = offline_snapshot_or_unreachable(binding).await?;
    let seed = home::rotating_seed(binding.home_seed);
    let mut result = Vec::new();
    for query in &request.queries {
        let domain = query.query.domain();
        let (collection_type, records, mode) = match query.query {
            LibraryHomeQuery::Albums(mode) => (CollectionType::Album, &snapshot.albums[..], mode),
            LibraryHomeQuery::Artists(mode) => {
                (CollectionType::Artist, &snapshot.artists[..], mode)
            }
            LibraryHomeQuery::Playlists(mode) => {
                (CollectionType::Playlist, &snapshot.playlists[..], mode)
            }
            LibraryHomeQuery::Mixes(mode) => (CollectionType::Mix, &snapshot.mixes[..], mode),
            _ => continue,
        };
        let entries = home::pick(records.to_vec(), mode, seed, |rec| &rec.name)
            .into_iter()
            .map(|rec| {
                let col =
                    binding.offline_collection_from_record(&snapshot, collection_type, &rec, true);
                ComplexQueryEntry {
                    id: col.id,
                    name: col.name,
                    queries: col.queries,
                    collection_type: col.collection_type,
                    cover_art_map: col.cover_art_map,
                    readonly: true,
                }
            })
            .collect();
        result.push(ComplexQueryGroup {
            domain,
            title: query.title.clone(),
            entries,
        });
    }
    Ok(ComplexQueryResponse {
        result,
        call_id: request.call_id,
    })
}

async fn forward_set_liked(
    binding: &RunePeerServiceBinding,
    request: &SetLikedRequest,
) -> Result<SetLikedResponse> {
    if !binding.has_capability(RemoteServiceCapability::Likes) {
        return Err(ExpectedRequestError::Unsupported {
            request: "SetLikedRequest",
            reason: UnsupportedReason::NotImplemented,
        }
        .into());
    }
    let req = SetLikedRequest {
        item: binding.require_item_to_remote(&request.item)?,
        liked: request.liked,
        call_id: request.call_id,
    };
    let mut resp = binding.transport.call_ws(&req).await?;
    binding.rewrite_item_to_local(&mut resp.item);
    Ok(resp)
}

async fn forward_get_liked(
    binding: &RunePeerServiceBinding,
    request: &GetLikedRequest,
) -> Result<GetLikedResponse> {
    if !binding.has_capability(RemoteServiceCapability::Likes) {
        return Err(ExpectedRequestError::Unsupported {
            request: "GetLikedRequest",
            reason: UnsupportedReason::NotImplemented,
        }
        .into());
    }
    let req = GetLikedRequest {
        item: binding.require_item_to_remote(&request.item)?,
        call_id: request.call_id,
    };
    let mut resp = binding.transport.call_ws(&req).await?;
    binding.rewrite_item_to_local(&mut resp.item);
    Ok(resp)
}

async fn forward_get_lyric(
    binding: &RunePeerServiceBinding,
    request: &GetLyricByTrackIdRequest,
) -> Result<GetLyricByTrackIdResponse> {
    if !binding.has_capability(RemoteServiceCapability::Lyrics) {
        return Err(ExpectedRequestError::Unsupported {
            request: "GetLyricByTrackIdRequest",
            reason: UnsupportedReason::NotImplemented,
        }
        .into());
    }
    let local_track = match request.item.as_ref() {
        Some(item @ PlayingItemRef::LibraryTrack { library_id, track })
            if Uuid::parse_str(library_id).ok() == Some(binding.library_id) =>
        {
            Some((item.clone(), track.clone()))
        }
        _ => None,
    };
    if !binding.reach.is_online()
        && let Some((item, track)) = &local_track
    {
        binding.ensure_peer_trusted().await?;
        if let Some(lines) = binding.offline.lyrics_for_track(track) {
            return Ok(GetLyricByTrackIdResponse {
                item: item.clone(),
                lines,
                call_id: request.call_id,
            });
        }
    }
    let req = GetLyricByTrackIdRequest {
        item: binding.require_item_to_remote(&request.item)?,
        call_id: request.call_id,
    };
    match binding.call_ws_tracked(&req).await {
        Ok(mut resp) => {
            binding.rewrite_item_to_local(&mut resp.item);
            Ok(resp)
        }
        Err(err) if is_remote_unreachable_error(&err) => {
            binding.ensure_peer_trusted().await?;
            if let Some((item, track)) = &local_track
                && let Some(lines) = binding.offline.lyrics_for_track(track)
            {
                return Ok(GetLyricByTrackIdResponse {
                    item: item.clone(),
                    lines,
                    call_id: request.call_id,
                });
            }
            Err(err)
        }
        Err(err) => Err(err),
    }
}

peer_service_requests! {
    supported {
        FetchMediaFilesRequest (Browse) => forward_fetch_media_files as translate_fetch_media_files_request,
        FetchMediaFileByIdsRequest (Browse) => forward_fetch_media_file_by_ids as translate_fetch_media_file_by_ids_request,
        FetchParsedMediaFileRequest (Browse) => forward_fetch_parsed_media_file as translate_fetch_parsed_media_file_request,
        SearchMediaFileSummaryRequest (Browse) => forward_search_media_file_summary as translate_search_media_file_summary_request,
        GetMediaFilesCountRequest (Browse) => forward_get_media_files_count as translate_get_media_files_count_request,
        FetchCollectionGroupSummaryRequest (Browse) => forward_fetch_collection_group_summary as translate_fetch_collection_group_summary_request,
        FetchCollectionGroupsRequest (Browse) => forward_fetch_collection_groups as translate_fetch_collection_groups_request,
        FetchCollectionByIdsRequest (Browse) => forward_fetch_collection_by_ids as translate_fetch_collection_by_ids_request,
        SearchCollectionSummaryRequest (Browse) => forward_search_collection_summary as translate_search_collection_summary_request,
        MixQueryRequest (Browse) => forward_mix_query as translate_mix_query_request,
        ResolveMixQueryRequest (Browse) => forward_resolve_mix_query as translate_resolve_mix_query_request,
        ComplexQueryRequest (Browse) => forward_complex_query as translate_complex_query_request,
        FetchAllPlaylistsRequest (PlaylistsRead) => forward_fetch_all_playlists as translate_fetch_all_playlists_request,
        GetPlaylistByIdRequest (PlaylistsRead) => forward_get_playlist_by_id as translate_get_playlist_by_id_request,
        FetchPlaylistOccurrencesRequest (PlaylistsRead) => forward_fetch_playlist_occurrences as translate_fetch_playlist_occurrences_request,
        CreatePlaylistRequest (PlaylistsWrite) => forward_plain as translate_create_playlist_request,
        UpdatePlaylistRequest (PlaylistsWrite) => forward_plain as translate_update_playlist_request,
        RemovePlaylistRequest (PlaylistsWrite) => forward_plain as translate_remove_playlist_request,
        AddItemToPlaylistRequest (PlaylistsWrite) => forward_plain as translate_add_item_to_playlist_request,
        ReorderPlaylistItemPositionRequest (PlaylistsWrite) => forward_plain as translate_reorder_playlist_item_position_request,
        RemoveItemFromPlaylistRequest (PlaylistsWrite) => forward_plain as translate_remove_item_from_playlist_request,
        FetchAllMixesRequest (MixesRead) => forward_fetch_all_mixes as translate_fetch_all_mixes_request,
        GetMixByIdRequest (MixesRead) => forward_get_mix_by_id as translate_get_mix_by_id_request,
        FetchMixQueriesRequest (MixesRead) => forward_fetch_mix_queries as translate_fetch_mix_queries_request,
        CreateMixRequest (MixesWrite) => forward_plain as translate_create_mix_request,
        UpdateMixRequest (MixesWrite) => forward_plain as translate_update_mix_request,
        RemoveMixRequest (MixesWrite) => forward_plain as translate_remove_mix_request,
        AddItemToMixRequest (MixesWrite) => forward_plain as translate_add_item_to_mix_request,
        SetLikedRequest (Likes) => forward_set_liked as translate_set_liked_request,
        GetLikedRequest (Likes) => forward_get_liked as translate_get_liked_request,
        GetLyricByTrackIdRequest (Lyrics) => forward_get_lyric as translate_get_lyric_by_track_id_request,
        SearchForRequest (Search) => forward_plain as translate_search_for_request,
        FetchArtistPageRequest (ArtistPage) => forward_fetch_artist_page as translate_fetch_artist_page_request,
        FetchArtistSectionAlbumsRequest (ArtistPage) => forward_plain as translate_fetch_artist_section_albums_request,
    }
    // Answered by the library of the item each request names, whichever library is open;
    // `item_slots` governs what this library's own items support.
    routed_native {
        SetLikedRequest,
        GetLikedRequest,
        GetLyricByTrackIdRequest,
        GetPrimaryColorByTrackIdRequest,
    }
    items {
        SetLikedRequest (Likes) => Translate,
        GetLikedRequest (Likes) => Translate,
        GetLyricByTrackIdRequest (Lyrics) => Translate,
    }
    always_items {
        GetPrimaryColorByTrackIdRequest => Native,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        body::Body,
        extract::{
            Path as AxumPath, State, ws::Message as AxumWsMsg, ws::WebSocket, ws::WebSocketUpgrade,
        },
        http::{
            HeaderMap, HeaderName, HeaderValue, StatusCode as AxumStatus, header as axum_header,
        },
        middleware,
        response::{IntoResponse, Response},
        routing::{get, post},
    };
    use axum_server::tls_rustls::RustlsConfig;
    use database::library_registry::{
        LibraryConnectionAccess, LibraryRegistry, ProtocolAdapter, RuneForwardMode,
    };
    use discovery::protocol_version::{
        DEVICE_ALIAS_HEADER, PROTOCOL_VERSION_HEADER, ProtocolVersion,
    };
    use discovery::server::{PermissionManager, UserStatus};
    use discovery::ssl::generate_self_signed_cert;
    use discovery::utils::DeviceType;
    use playback::player::PlayingItem;
    use rustls::crypto::ring::default_provider;
    use scrobbling::manager::ScrobblingManager;
    use serde::Serialize;
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use visualizer::Visualizer;

    use crate::backends::remote::{decode_message_with_library_id, encode_message};
    use crate::node::NodeContext;
    use crate::request_error::classify;
    use crate::rpc::TargetRequest;
    use crate::server::{
        WebSocketService,
        libraries::{add_remote_library, list_peer_libraries},
        sync_auth::{SyncAuth, require_auth},
        utils::device::{RunMode, SanitizedDeviceInfo},
    };
    use crate::utils::{open_library_by_record_on_node, peer_service_audio_error};

    type SeenQueueItems = Vec<(String, Vec<PlayingItemRef>)>;
    type SeenResolveItems = (
        Option<PlayingItemRef>,
        Vec<PlayingItemRef>,
        Vec<PlayingItemRef>,
    );

    #[derive(Clone)]
    struct MockRemoteServerState {
        library_id: Uuid,
        capabilities: Vec<RemoteServiceCapability>,
        audio_bytes: Vec<u8>,
        cover_bytes: Vec<u8>,
        supports_range: bool,
        advertise_accept_ranges_on_200: bool,
        omit_libraries_version_header: bool,
        include_unknown_kind: bool,
        drop_ws_on_create_playlist: bool,
        reject_first_token_once: Arc<AtomicBool>,
        protocol_version: String,
        stream_requests: Arc<AtomicUsize>,
        create_playlist_requests: Arc<AtomicUsize>,
        seen_queue_items: Arc<Mutex<SeenQueueItems>>,
        seen_resolve_items: Arc<Mutex<Option<SeenResolveItems>>>,
        mix_query_files: Vec<MediaFile>,
    }

    impl MockRemoteServerState {
        fn new(library_id: Uuid) -> Self {
            Self {
                library_id,
                capabilities: vec![
                    RemoteServiceCapability::Browse,
                    RemoteServiceCapability::Search,
                    RemoteServiceCapability::Lyrics,
                    RemoteServiceCapability::Likes,
                    RemoteServiceCapability::PlaylistsWrite,
                ],
                audio_bytes: (0u8..=255).cycle().take(4096).collect(),
                cover_bytes: vec![
                    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d,
                ],
                supports_range: true,
                advertise_accept_ranges_on_200: false,
                omit_libraries_version_header: false,
                include_unknown_kind: false,
                drop_ws_on_create_playlist: false,
                reject_first_token_once: Arc::new(AtomicBool::new(false)),
                protocol_version: PROTOCOL_VERSION.to_string(),
                stream_requests: Arc::new(AtomicUsize::new(0)),
                create_playlist_requests: Arc::new(AtomicUsize::new(0)),
                seen_queue_items: Arc::new(Mutex::new(Vec::new())),
                seen_resolve_items: Arc::new(Mutex::new(None)),
                mix_query_files: Vec::new(),
            }
        }
    }

    #[derive(Serialize)]
    struct MockListedLibrary {
        library_id: Uuid,
        alias: String,
        connection: &'static str,
        sync: &'static str,
        kind: &'static str,
    }

    async fn mock_device_info(
        State(state): State<MockRemoteServerState>,
    ) -> Json<SanitizedDeviceInfo> {
        let protocol_version = state.protocol_version.parse::<ProtocolVersion>().ok();
        Json(SanitizedDeviceInfo {
            alias: "MockStream".into(),
            version: "0.0.0-test".into(),
            device_model: Some("Mock".into()),
            device_type: DeviceType::Server,
            protocol_version,
            capabilities: None,
        })
    }

    async fn mock_list_libraries(State(state): State<MockRemoteServerState>) -> impl IntoResponse {
        let mut headers = HeaderMap::new();
        if !state.omit_libraries_version_header {
            headers.insert(
                HeaderName::from_static(PROTOCOL_VERSION_HEADER),
                HeaderValue::from_str(&state.protocol_version).unwrap(),
            );
        }
        let mut list = vec![MockListedLibrary {
            library_id: state.library_id,
            alias: "Mock Streaming Library".into(),
            connection: "None",
            sync: "None",
            kind: "remote_service",
        }];
        if state.include_unknown_kind {
            list.push(MockListedLibrary {
                library_id: Uuid::new_v4(),
                alias: "Future Unknown Kind".into(),
                connection: "None",
                sync: "None",
                kind: "future_library_kind",
            });
        }
        (headers, Json(list))
    }

    async fn mock_service_info(
        State(state): State<MockRemoteServerState>,
        AxumPath(_id): AxumPath<Uuid>,
    ) -> Response {
        if state.reject_first_token_once.swap(false, Ordering::SeqCst) {
            return AxumStatus::UNAUTHORIZED.into_response();
        }
        Json(RemoteServiceInfo {
            capabilities: state.capabilities,
            service_name: Some("Mock Streaming Library".into()),
        })
        .into_response()
    }

    async fn mock_track_summary(
        State(_state): State<MockRemoteServerState>,
        AxumPath((_id, track)): AxumPath<(Uuid, String)>,
    ) -> Json<RemoteServiceTrackSummary> {
        let cover_id = if track == "svc:nocover" {
            None
        } else if track == "svc:forbidden-cover" {
            Some("forbidden".into())
        } else {
            Some("cover-42".into())
        };
        // A peer that answers a track's lookup with another track's summary.
        let track = if track == "svc:mismatch" {
            "svc:unrequested".to_owned()
        } else {
            track
        };
        Json(RemoteServiceTrackSummary {
            track,
            title: "Mock Song".into(),
            artist: "Mock Artist".into(),
            album: "Mock Album".into(),
            duration: 180.5,
            track_number: Some(3),
            disc_number: Some(1),
            cover_id,
        })
    }

    async fn mock_track_summaries(
        State(_state): State<MockRemoteServerState>,
        AxumPath(_id): AxumPath<Uuid>,
        Json(req): Json<RemoteServiceTrackSummariesRequest>,
    ) -> Json<Vec<RemoteServiceTrackSummary>> {
        let mut tracks = req.tracks;
        // A peer that answers in another order, and with a summary the batch did not ask for.
        if tracks.iter().any(|t| t == "svc:with-extra") {
            tracks.reverse();
            tracks.insert(1, "svc:unrequested".into());
        }
        let list = tracks
            .into_iter()
            .filter(|t| t != "svc:missing")
            .map(|track| RemoteServiceTrackSummary {
                title: format!("Batch {track}"),
                artist: "Mock Artist".into(),
                album: "Mock Album".into(),
                duration: 120.0,
                track_number: Some(1),
                disc_number: Some(1),
                cover_id: Some("cover-42".into()),
                track,
            })
            .collect();
        Json(list)
    }

    async fn mock_cover(
        State(state): State<MockRemoteServerState>,
        AxumPath((_id, cover_id)): AxumPath<(Uuid, String)>,
    ) -> Response {
        if cover_id == "forbidden" {
            return AxumStatus::FORBIDDEN.into_response();
        }
        if cover_id == "oversized" {
            let too_big = vec![0u8; MAX_COVER_BYTES + 16];
            return ([(axum_header::CONTENT_TYPE, "image/png")], too_big).into_response();
        }
        (
            [(axum_header::CONTENT_TYPE, "image/png")],
            state.cover_bytes.clone(),
        )
            .into_response()
    }

    async fn mock_stream(
        State(state): State<MockRemoteServerState>,
        AxumPath((_id, track)): AxumPath<(Uuid, String)>,
        headers: HeaderMap,
    ) -> Response {
        state.stream_requests.fetch_add(1, Ordering::SeqCst);
        if track == "svc:gone" {
            return AxumStatus::NOT_FOUND.into_response();
        }
        if track == "svc:forbidden" {
            return AxumStatus::FORBIDDEN.into_response();
        }
        if track == "svc:no-content" {
            return AxumStatus::NO_CONTENT.into_response();
        }
        if track == "svc:redirect" {
            return Response::builder()
                .status(AxumStatus::FOUND)
                .header(axum_header::LOCATION, "https://example.invalid/evil")
                .body(Body::empty())
                .unwrap();
        }
        let total = state.audio_bytes.len();
        // A peer that honors the range probe but answers a seek with another range, with a range
        // of a shorter track, or with the whole track.
        let seeking = headers
            .get(axum_header::RANGE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|range| range != "bytes=0-0");
        // A peer whose range answers name no complete length.
        if track == "svc:no-total" && headers.contains_key(axum_header::RANGE) {
            return Response::builder()
                .status(AxumStatus::PARTIAL_CONTENT)
                .header(axum_header::CONTENT_RANGE, "bytes 0-0/*")
                .header(axum_header::CONTENT_LENGTH, 1)
                .body(Body::from(state.audio_bytes[..1].to_vec()))
                .unwrap();
        }
        if seeking && track == "svc:wrong-range" {
            return Response::builder()
                .status(AxumStatus::PARTIAL_CONTENT)
                .header(axum_header::CONTENT_RANGE, format!("bytes 0-99/{total}"))
                .header(axum_header::CONTENT_LENGTH, 100)
                .body(Body::from(state.audio_bytes[..100].to_vec()))
                .unwrap();
        }
        if seeking && track == "svc:short-total" {
            return Response::builder()
                .status(AxumStatus::PARTIAL_CONTENT)
                .header(axum_header::CONTENT_RANGE, "bytes 100-199/200")
                .header(axum_header::CONTENT_LENGTH, 100)
                .body(Body::from(state.audio_bytes[100..200].to_vec()))
                .unwrap();
        }
        if seeking && track == "svc:full-on-seek" {
            return Response::builder()
                .status(AxumStatus::OK)
                .header(axum_header::CONTENT_LENGTH, total)
                .body(Body::from(state.audio_bytes.clone()))
                .unwrap();
        }
        if state.supports_range
            && let Some(range) = headers
                .get(axum_header::RANGE)
                .and_then(|v| v.to_str().ok())
            && let Some(spec) = range.strip_prefix("bytes=")
        {
            let mut parts = spec.splitn(2, '-');
            let start = parts
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let end = parts
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(total.saturating_sub(1))
                .min(total.saturating_sub(1));
            let slice = state.audio_bytes[start..=end].to_vec();
            return Response::builder()
                .status(AxumStatus::PARTIAL_CONTENT)
                .header(axum_header::ACCEPT_RANGES, "bytes")
                .header(axum_header::CONTENT_TYPE, "audio/flac")
                .header(
                    axum_header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{total}"),
                )
                .header(axum_header::CONTENT_LENGTH, slice.len())
                .body(Body::from(slice))
                .unwrap();
        }
        let mut builder = Response::builder()
            .status(AxumStatus::OK)
            .header(axum_header::CONTENT_TYPE, "audio/flac")
            .header(axum_header::CONTENT_LENGTH, total);
        if state.advertise_accept_ranges_on_200 {
            builder = builder.header(axum_header::ACCEPT_RANGES, "bytes");
        }
        builder.body(Body::from(state.audio_bytes.clone())).unwrap()
    }

    async fn mock_ws(ws: WebSocketUpgrade, State(state): State<MockRemoteServerState>) -> Response {
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static(PROTOCOL_VERSION_HEADER),
            HeaderValue::from_str(&state.protocol_version).unwrap(),
        );
        headers.insert(
            HeaderName::from_static(DEVICE_ALIAS_HEADER),
            HeaderValue::from_static("Mock Streaming Device"),
        );
        (
            headers,
            ws.on_upgrade(move |socket| handle_mock_ws(socket, state)),
        )
            .into_response()
    }

    async fn handle_mock_ws(mut socket: WebSocket, state: MockRemoteServerState) {
        while let Some(Ok(AxumWsMsg::Binary(bytes))) = socket.recv().await {
            let Some((name, payload, req_id, target_lib)) = decode_message_with_library_id(&bytes)
            else {
                continue;
            };
            assert_eq!(target_lib, Some(state.library_id));
            let reply: Option<(&str, Vec<u8>)> = match name.as_str() {
                "FetchMediaFilesRequest" => {
                    let req: FetchMediaFilesRequest = rinf::deserialize(&payload).unwrap();
                    let mut cover_art_map = HashMap::new();
                    cover_art_map.insert(101, "cover-42".into());
                    let resp = FetchMediaFilesResponse {
                        media_files: vec![
                            MediaFile {
                                id: 101,
                                // Deliberately return an unrelated library_id, local origin, and
                                // path to verify the binding sanitizes and rewrites them
                                // unconditionally.
                                library_id: Uuid::new_v4().to_string(),
                                track: "svc:101".into(),
                                path: "/etc/passwd".into(),
                                artist: "Mock Artist".into(),
                                album: "Mock Album".into(),
                                title: "Mock Song".into(),
                                duration: 180.5,
                                cover_art_id: Some(42),
                                track_number: Some(3),
                                audio_availability: AudioAvailability::Local,
                                audio_origin: AudioOrigin::Host,
                            },
                            // A track the peer cannot stream must stay unplayable here.
                            MediaFile {
                                id: 102,
                                library_id: Uuid::new_v4().to_string(),
                                track: "svc:102".into(),
                                path: String::new(),
                                artist: "Mock Artist".into(),
                                album: "Mock Album".into(),
                                title: "Mock Unavailable Song".into(),
                                duration: 60.0,
                                cover_art_id: None,
                                track_number: Some(4),
                                audio_availability: AudioAvailability::Unavailable,
                                audio_origin: AudioOrigin::Host,
                            },
                        ],
                        cover_art_map,
                        call_id: req.call_id,
                    };
                    Some(("FetchMediaFilesResponse", rinf::serialize(&resp).unwrap()))
                }
                "SearchForRequest" => {
                    let req: SearchForRequest = rinf::deserialize(&payload).unwrap();
                    let resp = SearchForResponse {
                        call_id: req.call_id,
                        tracks: vec![101],
                        albums: vec![],
                        artists: vec![],
                        playlists: vec![],
                        genres: vec![],
                        directories: vec![],
                        mixes: vec![],
                    };
                    Some(("SearchForResponse", rinf::serialize(&resp).unwrap()))
                }
                "SearchMediaFileSummaryRequest" => {
                    let req: SearchMediaFileSummaryRequest = rinf::deserialize(&payload).unwrap();
                    let resp = SearchMediaFileSummaryResponse {
                        result: vec![
                            MediaFileSummary {
                                id: 101,
                                name: "Mock Song".into(),
                                cover_art_id: Some(42),
                                // Deliberately claim Local to verify the client forces RemoteOnly.
                                audio_availability: AudioAvailability::Local,
                            },
                            MediaFileSummary {
                                id: 102,
                                name: "Mock Unavailable Song".into(),
                                cover_art_id: None,
                                audio_availability: AudioAvailability::Unavailable,
                            },
                        ],
                        call_id: req.call_id,
                    };
                    Some((
                        "SearchMediaFileSummaryResponse",
                        rinf::serialize(&resp).unwrap(),
                    ))
                }
                "MixQueryRequest" => {
                    let req: MixQueryRequest = rinf::deserialize(&payload).unwrap();
                    state
                        .seen_queue_items
                        .lock()
                        .unwrap()
                        .push(("MixQueryRequest".into(), req.queue.items));
                    let resp = MixQueryResponse {
                        files: state.mix_query_files.clone(),
                        cover_art_map: HashMap::new(),
                        call_id: req.call_id,
                    };
                    Some(("MixQueryResponse", rinf::serialize(&resp).unwrap()))
                }
                "ComplexQueryRequest" => {
                    let req: ComplexQueryRequest = rinf::deserialize(&payload).unwrap();
                    state
                        .seen_queue_items
                        .lock()
                        .unwrap()
                        .push(("ComplexQueryRequest".into(), req.queue.items));
                    let resp = ComplexQueryResponse {
                        result: vec![],
                        call_id: req.call_id,
                    };
                    Some(("ComplexQueryResponse", rinf::serialize(&resp).unwrap()))
                }
                "FetchCollectionGroupsRequest" => {
                    let req: FetchCollectionGroupsRequest = rinf::deserialize(&payload).unwrap();
                    state
                        .seen_queue_items
                        .lock()
                        .unwrap()
                        .push(("FetchCollectionGroupsRequest".into(), req.queue.items));
                    let resp = FetchCollectionGroupsResponse {
                        groups: vec![],
                        call_id: req.call_id,
                    };
                    Some((
                        "FetchCollectionGroupsResponse",
                        rinf::serialize(&resp).unwrap(),
                    ))
                }
                "FetchCollectionByIdsRequest" => {
                    let req: FetchCollectionByIdsRequest = rinf::deserialize(&payload).unwrap();
                    state
                        .seen_queue_items
                        .lock()
                        .unwrap()
                        .push(("FetchCollectionByIdsRequest".into(), req.queue.items));
                    let resp = FetchCollectionByIdsResponse {
                        collection_type: req.collection_type,
                        result: vec![],
                        call_id: req.call_id,
                    };
                    Some((
                        "FetchCollectionByIdsResponse",
                        rinf::serialize(&resp).unwrap(),
                    ))
                }
                "ResolveMixQueryRequest" => {
                    let req: ResolveMixQueryRequest = rinf::deserialize(&payload).unwrap();
                    *state.seen_resolve_items.lock().unwrap() = Some((
                        req.initial_playback_item,
                        req.fallback_playing_items,
                        req.excluded.items,
                    ));
                    let resp = ResolveMixQueryResponse {
                        call_id: req.call_id,
                        playing_items: vec![PlayingItemRef::LibraryTrack {
                            library_id: state.library_id.to_string(),
                            track: "svc:101".into(),
                        }],
                        start_index: None,
                    };
                    Some(("ResolveMixQueryResponse", rinf::serialize(&resp).unwrap()))
                }
                "SetLikedRequest" => {
                    let req: SetLikedRequest = rinf::deserialize(&payload).unwrap();
                    let resp = SetLikedResponse {
                        item: req.item.unwrap_or(PlayingItemRef::LibraryTrack {
                            library_id: state.library_id.to_string(),
                            track: "svc:101".into(),
                        }),
                        liked: req.liked,
                        call_id: req.call_id,
                    };
                    Some(("SetLikedResponse", rinf::serialize(&resp).unwrap()))
                }
                "GetLikedRequest" => {
                    let req: GetLikedRequest = rinf::deserialize(&payload).unwrap();
                    let resp = GetLikedResponse {
                        item: req.item.unwrap_or(PlayingItemRef::LibraryTrack {
                            library_id: state.library_id.to_string(),
                            track: "svc:101".into(),
                        }),
                        liked: true,
                        call_id: req.call_id,
                    };
                    Some(("GetLikedResponse", rinf::serialize(&resp).unwrap()))
                }
                "CreatePlaylistRequest" => {
                    state
                        .create_playlist_requests
                        .fetch_add(1, Ordering::SeqCst);
                    if state.drop_ws_on_create_playlist {
                        let _ = socket.close().await;
                        return;
                    }
                    let req: CreatePlaylistRequest = rinf::deserialize(&payload).unwrap();
                    let resp = CreatePlaylistResponse {
                        playlist: Playlist {
                            id: 1,
                            name: req.name,
                            group: req.group,
                        },
                        call_id: req.call_id,
                    };
                    Some(("CreatePlaylistResponse", rinf::serialize(&resp).unwrap()))
                }
                "GetLyricByTrackIdRequest" => {
                    let req: GetLyricByTrackIdRequest = rinf::deserialize(&payload).unwrap();
                    let resp = GetLyricByTrackIdResponse {
                        item: PlayingItemRef::LibraryTrack {
                            library_id: state.library_id.to_string(),
                            track: match req.item {
                                Some(PlayingItemRef::LibraryTrack { track, .. }) => track,
                                _ => "svc:101".into(),
                            },
                        },
                        lines: vec![LyricContentLine {
                            start_time: 1000,
                            end_time: 2500,
                            sections: vec![
                                LyricContentLineSection {
                                    start_time: 1000,
                                    end_time: 1700,
                                    content: "Hello ".into(),
                                },
                                LyricContentLineSection {
                                    start_time: 1700,
                                    end_time: 2500,
                                    content: "World".into(),
                                },
                            ],
                        }],
                        call_id: req.call_id,
                    };
                    Some(("GetLyricByTrackIdResponse", rinf::serialize(&resp).unwrap()))
                }
                _ => None,
            };
            if let Some((resp_name, resp_body)) = reply {
                let frame = encode_message(resp_name, &resp_body, Some(req_id));
                let _ = socket.send(AxumWsMsg::Binary(frame.into())).await;
            }
        }
    }

    async fn spawn_mock_server(
        server_dir: &Path,
        state: MockRemoteServerState,
        client_cert: &str,
        client_fp: &str,
    ) -> Result<(SocketAddr, String, String, axum_server::Handle)> {
        let server_cert = generate_self_signed_cert("MockStream", "test", "US", 30)?;
        let perms = Arc::new(RwLock::new(PermissionManager::new(server_dir)?));
        {
            let pm = perms.write().await;
            pm.add_user(
                client_cert.to_owned(),
                client_fp.to_owned(),
                "TestClient".into(),
                "Test".into(),
                DeviceType::Desktop,
                "127.0.0.1".into(),
            )
            .await?;
            pm.change_user_status(client_fp, UserStatus::Approved)
                .await?;
        }
        let sync_auth = SyncAuth::new(
            Arc::clone(&perms),
            server_cert.public_key_fingerprint.clone(),
        );
        let public = Router::new()
            .route("/device-info", get(mock_device_info))
            .with_state(state.clone());
        let protected = Router::new()
            .route("/libraries", get(mock_list_libraries))
            .route("/libraries/{id}/service-info", get(mock_service_info))
            .route(
                "/libraries/{id}/track-summary/{track}",
                get(mock_track_summary),
            )
            .route(
                "/libraries/{id}/track-summaries",
                post(mock_track_summaries),
            )
            .route("/libraries/{id}/cover/{cover_id}", get(mock_cover))
            .route("/libraries/{id}/stream/{track}", get(mock_stream))
            .route("/ws", get(mock_ws))
            .with_state(state)
            .route_layer(middleware::from_fn_with_state(
                sync_auth.clone(),
                require_auth,
            ));
        let app = sync_auth.router().merge(public).merge(protected);
        let tls = RustlsConfig::from_pem(
            server_cert.certificate.as_bytes().to_vec(),
            server_cert.private_key.as_bytes().to_vec(),
        )
        .await?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let handle = axum_server::Handle::new();
        let serve_handle = handle.clone();
        tokio::spawn(async move {
            let _ = axum_server::from_tcp_rustls(listener, tls)
                .handle(serve_handle)
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await;
        });
        Ok((
            addr,
            server_cert.certificate,
            server_cert.public_key_fingerprint,
            handle,
        ))
    }

    async fn setup_client_node(
        client_dir: &Path,
    ) -> Result<(Arc<NodeContext>, String, String, String)> {
        let _ = default_provider().install_default();
        let node = NodeContext::new(
            client_dir.to_str().unwrap(),
            client_dir.to_str().unwrap(),
            Arc::new(WebSocketService::new()),
            false,
            RunMode::App,
            Arc::new(Visualizer::new()),
        )
        .await?;
        let own_alias = crate::server::get_or_generate_alias(client_dir).await?;
        let (own_fp, own_cert, own_key) =
            crate::server::generate_or_load_certificates(client_dir, &own_alias).await?;
        Ok((node, own_fp, own_cert, own_key))
    }

    /// A peer service binding on a fresh mock peer that this node trusts at its address.
    struct MockPeer {
        node: Arc<NodeContext>,
        binding: Arc<RunePeerServiceBinding>,
        handle: axum_server::Handle,
        port: u16,
        server_fp: String,
        client_dir: tempfile::TempDir,
        _server_dir: tempfile::TempDir,
    }

    impl MockPeer {
        async fn spawn(state: MockRemoteServerState) -> Result<Self> {
            let server_dir = tempfile::tempdir()?;
            let client_dir = tempfile::tempdir()?;
            let remote_library_id = state.library_id;
            let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;
            let (addr, _server_cert_pem, server_fp, handle) =
                spawn_mock_server(server_dir.path(), state, &own_cert, &own_fp).await?;
            node.cert_validator
                .read()
                .await
                .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
                .await?;
            let transport = Arc::new(PeerServiceTransport::new(
                server_fp.clone(),
                remote_library_id,
                own_fp,
                own_key,
                client_dir.path().to_path_buf(),
                Arc::clone(&node.cert_validator),
                node.sync_tokens.clone(),
            ));
            let info = transport.service_info().await?;
            let binding = RunePeerServiceBinding::new(
                Uuid::new_v4(),
                remote_library_id,
                Arc::clone(&transport),
                &info,
                client_dir.path(),
                Arc::clone(&node.gui_broadcaster),
            );
            Ok(Self {
                node,
                binding,
                handle,
                port: addr.port(),
                server_fp,
                client_dir,
                _server_dir: server_dir,
            })
        }

        async fn shutdown(self) -> Result<()> {
            self.handle.shutdown();
            self.node.shutdown().await
        }
    }

    #[tokio::test]
    async fn ws_connection_is_pinned_to_the_record_owner_not_the_address() -> Result<()> {
        let peer = MockPeer::spawn(MockRemoteServerState::new(Uuid::new_v4())).await?;
        let other_fp = format!("{}-other", peer.server_fp);
        let connect = |expected: Option<String>| {
            let node = Arc::clone(&peer.node);
            let config = peer.client_dir.path().to_str().unwrap().to_owned();
            let port = peer.port;
            async move {
                let validator = node.cert_validator.read().await.clone();
                connect_remote_with_min_minor(
                    "127.0.0.1",
                    port,
                    expected.as_deref(),
                    &config,
                    validator,
                    &node.sync_tokens,
                    PROTOCOL_VERSION,
                    REMOTE_SERVICE_MIN_MINOR,
                )
                .await
                .map(|_| ())
            }
        };

        // The address is trusted for the device that serves it; a record of another device never
        // reaches it, even though resolving the address alone would.
        connect(None).await?;
        connect(Some(peer.server_fp.clone())).await?;
        assert!(matches!(
            connect(Some(other_fp.clone())).await,
            Err(RemoteConnectError::UntrustedEndpoint)
        ));

        // Once the address is also trusted for the record's owner, only the owner's certificate
        // is accepted there: the device actually serving it is refused.
        peer.node
            .cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", peer.port)], &other_fp)
            .await?;
        assert!(connect(Some(other_fp.clone())).await.is_err());
        let foreign = PeerServiceTransport::new(
            other_fp,
            Uuid::new_v4(),
            String::new(),
            String::new(),
            peer.client_dir.path().to_path_buf(),
            Arc::clone(&peer.node.cert_validator),
            peer.node.sync_tokens.clone(),
        );
        assert!(foreign.ensure_ws().await.is_err());

        peer.shutdown().await
    }

    #[tokio::test]
    async fn ranged_peer_audio_must_answer_the_asked_range_of_the_probed_track() -> Result<()> {
        let state = MockRemoteServerState::new(Uuid::new_v4());
        let audio_bytes = state.audio_bytes.clone();
        let peer = MockPeer::spawn(state).await?;

        let ServiceTarget::Stream(audio) = peer.binding.playback_source("svc:101").await? else {
            anyhow::bail!("expected ServiceTarget::Stream");
        };
        assert!(matches!(
            audio.request.prepare().await?,
            AudioSourceMode::Ranged
        ));
        let closed = audio.request.get(Some((100, Some(199)))).await?;
        assert_eq!(&closed.bytes().await?[..], &audio_bytes[100..200]);
        let open_ended = audio.request.get(Some((100, None))).await?;
        assert_eq!(&open_ended.bytes().await?[..], &audio_bytes[100..]);
        assert!(audio.failure_reason.lock().unwrap().is_none());

        // A seek answered with another interval, with an interval of a shorter track than the
        // probe named, or with the whole track is refused before any byte reaches the downloader.
        for (track, range) in [
            ("svc:wrong-range", (100, Some(199))),
            ("svc:short-total", (100, None)),
            ("svc:full-on-seek", (100, Some(199))),
            ("svc:full-on-seek", (100, None)),
        ] {
            let ServiceTarget::Stream(audio) = peer.binding.playback_source(track).await? else {
                anyhow::bail!("expected ServiceTarget::Stream");
            };
            assert!(matches!(
                audio.request.prepare().await?,
                AudioSourceMode::Ranged
            ));
            assert!(
                audio.request.get(Some(range)).await.is_err(),
                "{track} {range:?}"
            );
            assert_eq!(
                *audio.failure_reason.lock().unwrap(),
                Some(UnavailableReason::SourceUnreachable),
                "{track} {range:?}"
            );
        }

        // A probe that names no track length leaves nothing to check a range answer against, so
        // the track is not streamed by range at all.
        let ServiceTarget::Stream(audio) = peer.binding.playback_source("svc:no-total").await?
        else {
            anyhow::bail!("expected ServiceTarget::Stream");
        };
        assert!(audio.request.prepare().await.is_err());
        assert_eq!(
            *audio.failure_reason.lock().unwrap(),
            Some(UnavailableReason::SourceUnreachable)
        );
        assert!(audio.request.get(Some((100, Some(199)))).await.is_err());
        assert!(audio.request.get(Some((100, None))).await.is_err());

        peer.shutdown().await
    }

    #[tokio::test]
    async fn tracks_the_peer_cannot_stream_stay_unavailable() -> Result<()> {
        let peer = MockPeer::spawn(MockRemoteServerState::new(Uuid::new_v4())).await?;

        let files = forward_fetch_media_files(
            &peer.binding,
            &FetchMediaFilesRequest {
                cursor: 0,
                page_size: 20,
                bake_cover_arts: false,
                call_id: Some(1),
            },
        )
        .await?;
        let availability: Vec<_> = files
            .media_files
            .iter()
            .map(|file| (file.id, file.audio_availability))
            .collect();
        assert_eq!(
            availability,
            [
                (101, AudioAvailability::RemoteOnly),
                (102, AudioAvailability::Unavailable),
            ]
        );

        let summaries = forward_search_media_file_summary(
            &peer.binding,
            &SearchMediaFileSummaryRequest {
                n: 5,
                call_id: Some(2),
            },
        )
        .await?;
        let availability: Vec<_> = summaries
            .result
            .iter()
            .map(|summary| (summary.id, summary.audio_availability))
            .collect();
        assert_eq!(
            availability,
            [
                (101, AudioAvailability::RemoteOnly),
                (102, AudioAvailability::Unavailable),
            ]
        );

        peer.shutdown().await
    }

    #[tokio::test]
    async fn only_requested_track_summaries_are_cached() -> Result<()> {
        let peer = MockPeer::spawn(MockRemoteServerState::new(Uuid::new_v4())).await?;
        let binding = &peer.binding;

        // The batch answer comes back reordered, without `svc:missing`, and with a summary
        // nobody asked for.
        binding
            .read_tracks(vec![
                "svc:with-extra".into(),
                "svc:missing".into(),
                "svc:batch2".into(),
            ])
            .await;
        assert_eq!(
            binding
                .cached_summary("svc:with-extra")
                .context("requested track should be cached")?
                .title,
            "Batch svc:with-extra"
        );
        assert_eq!(
            binding
                .cached_summary("svc:batch2")
                .context("requested track should be cached")?
                .title,
            "Batch svc:batch2"
        );
        assert!(binding.cached_summary("svc:missing").is_none());
        assert!(binding.cached_summary("svc:unrequested").is_none());

        // A single lookup answered with another track's summary is refused, and caches neither.
        assert!(binding.lyric_query("svc:mismatch").await.is_err());
        assert!(binding.cached_summary("svc:mismatch").is_none());
        assert!(binding.cached_summary("svc:unrequested").is_none());

        peer.shutdown().await
    }

    #[tokio::test]
    async fn end_to_end_remote_service_discovery_browse_search_lyrics_cover_and_range_stream()
    -> Result<()> {
        let server_dir = tempfile::tempdir()?;
        let client_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let mock_state = MockRemoteServerState::new(remote_library_id);
        let audio_bytes = mock_state.audio_bytes.clone();
        let cover_bytes = mock_state.cover_bytes.clone();
        let (addr, _server_cert_pem, server_fp, handle) =
            spawn_mock_server(server_dir.path(), mock_state, &own_cert, &own_fp).await?;

        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;

        // 1. Discover peer libraries via /libraries -> reports RemoteService.
        let listed = list_peer_libraries(&node, &own_key, &server_fp).await?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].kind, PeerLibraryKind::RemoteService);
        assert_eq!(listed[0].library_id, remote_library_id.to_string());
        assert!(!listed[0].added);

        // 2. Register the remote streaming service library record.
        let record_id_str = add_remote_library(
            client_dir.path(),
            &server_fp,
            &listed[0].library_id,
            &listed[0].alias,
            LibraryConnectionAccess::None,
            DeviceSyncLevel::None,
            PeerLibraryKind::RemoteService,
        )
        .await?;
        let record_uuid = Uuid::parse_str(&record_id_str)?;
        let registry = LibraryRegistry::load(client_dir.path())?;
        let record = registry.record(database::library_registry::LibraryRecordId(record_uuid))?;
        assert!(matches!(
            record.protocol,
            ProtocolAdapter::RuneForward {
                mode: RuneForwardMode::Service { library_id },
                ..
            } if library_id == remote_library_id
        ));

        // 3. Open the record -> creates RunePeerServiceBinding and sets it as open catalog.
        let scrobbler = Arc::new(tokio::sync::Mutex::new(ScrobblingManager::new(
            10,
            Duration::from_secs(5),
        )));
        let open_resp = open_library_by_record_on_node(
            &OpenLibraryRequest {
                record_id: record_id_str.clone(),
                call_id: Some(0),
            },
            Arc::clone(&node),
            scrobbler,
        )
        .await?;
        assert!(open_resp.generation > 0);
        let binding = node
            .service_binding(record_uuid)?
            .context("binding should be active")?;

        // 4. Browse via /ws -> unconditionally rewrites library_id, origin, availability, path.
        let files_resp = binding
            .translate_fetch_media_files_request(&FetchMediaFilesRequest {
                cursor: 0,
                page_size: 20,
                bake_cover_arts: false,
                call_id: Some(1),
            })
            .await?
            .context("FetchMediaFilesResponse")?;
        assert_eq!(files_resp.media_files.len(), 2);
        assert_eq!(
            files_resp.media_files[0].library_id,
            record_uuid.to_string()
        );
        assert_eq!(files_resp.media_files[0].audio_origin, AudioOrigin::Remote);
        assert_eq!(
            files_resp.media_files[0].audio_availability,
            AudioAvailability::RemoteOnly
        );
        assert!(files_resp.media_files[0].path.is_empty());

        // 5. Full-catalog search via /ws.
        let search_resp = binding
            .translate_search_for_request(&SearchForRequest {
                query_str: "Mock".into(),
                n: 10,
                fields: vec![],
                refresh: false,
                call_id: Some(2),
            })
            .await?
            .context("SearchForResponse")?;
        assert_eq!(search_resp.tracks, vec![101]);

        let summary_resp = binding
            .translate_search_media_file_summary_request(&SearchMediaFileSummaryRequest {
                n: 5,
                call_id: Some(20),
            })
            .await?
            .context("SearchMediaFileSummaryResponse")?;
        assert_eq!(summary_resp.result.len(), 2);
        assert_eq!(
            summary_resp.result[0].audio_availability,
            AudioAvailability::RemoteOnly
        );

        let lyric_query = binding
            .lyric_query("svc:101")
            .await?
            .context("SongQuery for svc:101")?;
        assert_eq!(lyric_query.title, "Mock Song");
        assert_eq!(lyric_query.artist, "Mock Artist");
        assert_eq!(lyric_query.album.as_deref(), Some("Mock Album"));
        assert_eq!(lyric_query.duration, Some(Duration::from_secs_f64(180.5)));

        // 6. Likes rewrite both directions.
        let liked_resp = binding
            .translate_set_liked_request(&SetLikedRequest {
                item: Some(PlayingItemRef::LibraryTrack {
                    library_id: record_uuid.to_string(),
                    track: "svc:101".into(),
                }),
                liked: true,
                call_id: Some(3),
            })
            .await?
            .context("SetLikedResponse")?;
        assert!(liked_resp.liked);
        assert!(matches!(
            liked_resp.item,
            PlayingItemRef::LibraryTrack { ref library_id, ref track }
                if library_id == &record_uuid.to_string() && track == "svc:101"
        ));

        // 7. Word-timed lyrics via /ws also rewrite returned item.library_id to local UUID.
        let lyric_resp = binding
            .translate_get_lyric_by_track_id_request(&GetLyricByTrackIdRequest {
                item: Some(PlayingItemRef::LibraryTrack {
                    library_id: record_uuid.to_string().to_uppercase(),
                    track: "svc:101".into(),
                }),
                call_id: Some(4),
            })
            .await?
            .context("GetLyricByTrackIdResponse")?;
        assert_eq!(lyric_resp.lines.len(), 1);
        assert_eq!(lyric_resp.lines[0].sections.len(), 2);
        assert!(matches!(
            lyric_resp.item,
            PlayingItemRef::LibraryTrack { ref library_id, ref track }
                if library_id == &record_uuid.to_string() && track == "svc:101"
        ));

        // 8. Batch read_tracks populates cached_summary via POST /track-summaries.
        binding
            .read_tracks(vec!["svc:batch1".into(), "svc:missing".into()])
            .await;
        let batch_summary = binding
            .cached_summary("svc:batch1")
            .context("batch track should be cached")?;
        assert_eq!(batch_summary.title, "Batch svc:batch1");
        assert!(binding.cached_summary("svc:missing").is_none());

        // 9. Cover download via /cover into ServiceCoverCache.
        let cover_path = binding
            .cover_when_cached("svc:101")
            .await?
            .context("cover cached path")?;
        assert_eq!(tokio::fs::read(&cover_path).await?, cover_bytes);

        // 10. Range streaming via /stream.
        let source = binding.playback_source("svc:101").await?;
        let ServiceTarget::Stream(remote_audio) = source else {
            anyhow::bail!("expected ServiceTarget::Stream");
        };
        assert!(matches!(
            remote_audio.request.prepare().await?,
            AudioSourceMode::Ranged
        ));
        let range_resp = remote_audio.request.get(Some((100, Some(199)))).await?;
        assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
        let chunk = range_resp.bytes().await?;
        assert_eq!(&chunk[..], &audio_bytes[100..200]);

        // 11. Item metadata summary matches local library id.
        let (summary, _) = binding.item_metadata("svc:101", false).await?;
        assert_eq!(
            summary.item,
            PlayingItem::LibraryTrack {
                library_id: record_uuid,
                track: "svc:101".into(),
            }
        );

        handle.shutdown();
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn non_range_stream_reuses_probe_response_even_with_accept_ranges_header() -> Result<()> {
        let server_dir = tempfile::tempdir()?;
        let client_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let mut mock_state = MockRemoteServerState::new(remote_library_id);
        mock_state.supports_range = false;
        mock_state.advertise_accept_ranges_on_200 = true;
        let audio_bytes = mock_state.audio_bytes.clone();
        let stream_requests = Arc::clone(&mock_state.stream_requests);
        let (addr, _server_cert_pem, server_fp, handle) =
            spawn_mock_server(server_dir.path(), mock_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;

        let transport = Arc::new(PeerServiceTransport::new(
            server_fp,
            remote_library_id,
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = transport.service_info().await?;
        let binding = RunePeerServiceBinding::new(
            Uuid::new_v4(),
            remote_library_id,
            Arc::clone(&transport),
            &info,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );

        let ServiceTarget::Stream(remote_audio) = binding.playback_source("svc:101").await? else {
            anyhow::bail!("expected stream target");
        };
        match remote_audio.request.prepare().await? {
            AudioSourceMode::Buffered { bytes, note } => {
                assert_eq!(bytes, audio_bytes);
                assert_eq!(note, AudioPlaybackNote::RangeUnsupportedBuffered);
            }
            AudioSourceMode::Ranged => {
                anyhow::bail!("200 OK probe must fall back to Buffered even with Accept-Ranges");
            }
        }
        assert_eq!(
            stream_requests.load(Ordering::SeqCst),
            1,
            "200 OK probe body must be reused without a second GET"
        );
        let mut collision = MediaFile {
            id: 202,
            library_id: String::new(),
            track: "svc:collision".into(),
            path: String::new(),
            artist: "Mock Artist".into(),
            album: "Mock Album".into(),
            title: "Mock Song".into(),
            duration: 180.5,
            cover_art_id: Some(101),
            track_number: Some(3),
            audio_availability: AudioAvailability::Local,
            audio_origin: AudioOrigin::Host,
        };
        let covers = HashMap::from([(101, "cover-42".to_owned())]);
        binding.rewrite_media_files_to_local(
            std::slice::from_mut(&mut collision),
            Some(&covers),
            false,
        );
        {
            let cache = binding
                .summaries
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(matches!(
                cache.get("svc:collision").map(|meta| &meta.cover_id),
                Some(CoverIdState::Unknown)
            ));
        }

        let ServiceTarget::Stream(no_content) = binding.playback_source("svc:no-content").await?
        else {
            anyhow::bail!("expected ServiceTarget::Stream");
        };
        assert!(no_content.request.prepare().await.is_err());

        // Oversized cover is rejected by CoverSource.
        assert!(transport.cover_bytes("oversized").await.is_err());

        handle.shutdown();
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn protocol_3_3_gating_covers_older_peers_device_info_fallback_and_unknown_kinds()
    -> Result<()> {
        let server_dir = tempfile::tempdir()?;
        let client_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        // Case A: Peer on 3.2.0 -> RemoteService hidden in /libraries AND WS rejected with PeerNeedsUpdate.
        let mut old_state = MockRemoteServerState::new(remote_library_id);
        old_state.protocol_version = "3.2.0".into();
        let (old_addr, _cert, old_fp, old_handle) =
            spawn_mock_server(server_dir.path(), old_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", old_addr.port())], &old_fp)
            .await?;

        let listed_old = list_peer_libraries(&node, &own_key, &old_fp).await?;
        assert!(
            listed_old.is_empty(),
            "peers below protocol 3.3 must not expose RemoteService libraries"
        );
        let ws_err = connect_remote_with_min_minor(
            "127.0.0.1",
            old_addr.port(),
            Some(&old_fp),
            client_dir.path().to_str().unwrap(),
            node.cert_validator.read().await.clone(),
            &node.sync_tokens,
            PROTOCOL_VERSION,
            REMOTE_SERVICE_MIN_MINOR,
        )
        .await
        .err()
        .context("3.2 peer WS must fail")?;
        assert!(matches!(
            ws_err,
            RemoteConnectError::PeerNeedsUpdate {
                update_peer: true,
                ..
            }
        ));
        old_handle.shutdown();

        // Case B: Peer on 3.3.0 omits X-Rune-Protocol-Version header on /libraries (falls back to
        // /device-info) AND includes an unknown future library kind (filtered out cleanly).
        let server_dir_b = tempfile::tempdir()?;
        let mut fallback_state = MockRemoteServerState::new(remote_library_id);
        fallback_state.omit_libraries_version_header = true;
        fallback_state.include_unknown_kind = true;
        let (addr_b, _cert_b, fp_b, handle_b) =
            spawn_mock_server(server_dir_b.path(), fallback_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr_b.port())], &fp_b)
            .await?;

        let listed_b = list_peer_libraries(&node, &own_key, &fp_b).await?;
        assert_eq!(listed_b.len(), 1);
        assert_eq!(listed_b[0].kind, PeerLibraryKind::RemoteService);
        assert_eq!(listed_b[0].library_id, remote_library_id.to_string());

        handle_b.shutdown();
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn outbound_queue_and_mix_requests_filter_foreign_items_and_rewrite_local_ids()
    -> Result<()> {
        let server_dir = tempfile::tempdir()?;
        let client_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let local_record_id = Uuid::new_v4();
        let other_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let mock_state = MockRemoteServerState::new(remote_library_id);
        let seen_queues = Arc::clone(&mock_state.seen_queue_items);
        let seen_resolve = Arc::clone(&mock_state.seen_resolve_items);
        let (addr, _cert, server_fp, handle) =
            spawn_mock_server(server_dir.path(), mock_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;

        let transport = Arc::new(PeerServiceTransport::new(
            server_fp,
            remote_library_id,
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = transport.service_info().await?;
        let binding = RunePeerServiceBinding::new(
            local_record_id,
            remote_library_id,
            transport,
            &info,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );

        let mixed_items = vec![
            PlayingItemRef::LibraryTrack {
                library_id: local_record_id.to_string(),
                track: "svc:101".into(),
            },
            PlayingItemRef::LibraryTrack {
                library_id: other_library_id.to_string(),
                track: "apple:secret".into(),
            },
            PlayingItemRef::IndependentFile {
                path: "/Users/private/secret.flac".into(),
            },
        ];
        let mixed_queue = CallerQueue {
            items: mixed_items.clone(),
        };

        binding
            .translate_mix_query_request(&MixQueryRequest {
                queries: vec![],
                cursor: 0,
                page_size: 10,
                bake_cover_arts: false,
                queue: mixed_queue.clone(),
                random_seed: None,
                call_id: Some(1),
            })
            .await?;
        binding
            .translate_complex_query_request(&ComplexQueryRequest {
                queries: vec![],
                call_id: Some(2),
                queue: mixed_queue.clone(),
            })
            .await?;
        binding
            .translate_fetch_collection_groups_request(&FetchCollectionGroupsRequest {
                collection_type: CollectionType::Album,
                bake_cover_arts: false,
                group_titles: vec![],
                call_id: Some(3),
                queue: mixed_queue.clone(),
            })
            .await?;
        binding
            .translate_fetch_collection_by_ids_request(&FetchCollectionByIdsRequest {
                collection_type: CollectionType::Album,
                bake_cover_arts: false,
                ids: vec![1],
                call_id: Some(4),
                queue: mixed_queue,
            })
            .await?;

        let expected_only = vec![PlayingItemRef::LibraryTrack {
            library_id: remote_library_id.to_string(),
            track: "svc:101".into(),
        }];
        let recorded = seen_queues.lock().unwrap().clone();
        assert_eq!(recorded.len(), 4);
        for (name, items) in recorded {
            assert_eq!(
                items, expected_only,
                "{name} leaked foreign library or local file items"
            );
        }

        // ResolveMixQueryRequest drops foreign initial_playback_item, fallback, and excluded items.
        let mix_resp = binding
            .translate_resolve_mix_query_request(&ResolveMixQueryRequest {
                queries: vec![],
                hint_position: 0,
                initial_playback_item: Some(PlayingItemRef::IndependentFile {
                    path: "/Users/private/init.flac".into(),
                }),
                instantly_play: false,
                fallback_playing_items: mixed_items.clone(),
                excluded: ExcludedItems { items: mixed_items },
                call_id: Some(5),
            })
            .await?
            .context("ResolveMixQueryResponse")?;
        let (seen_init, seen_fallback, seen_excluded) = seen_resolve
            .lock()
            .unwrap()
            .clone()
            .context("ResolveMixQueryRequest should reach mock")?;
        assert!(seen_init.is_none());
        assert_eq!(seen_fallback, expected_only);
        assert_eq!(seen_excluded, expected_only);
        assert!(matches!(
            mix_resp.playing_items.first(),
            Some(PlayingItemRef::LibraryTrack { library_id, track })
                if library_id == &local_record_id.to_string() && track == "svc:101"
        ));

        handle.shutdown();
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn write_request_lost_after_send_is_not_replayed() -> Result<()> {
        let server_dir = tempfile::tempdir()?;
        let client_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let mut mock_state = MockRemoteServerState::new(remote_library_id);
        mock_state.drop_ws_on_create_playlist = true;
        let create_count = Arc::clone(&mock_state.create_playlist_requests);
        let (addr, _cert, server_fp, handle) =
            spawn_mock_server(server_dir.path(), mock_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;

        let transport = Arc::new(PeerServiceTransport::new(
            server_fp,
            remote_library_id,
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = transport.service_info().await?;
        let binding = RunePeerServiceBinding::new(
            Uuid::new_v4(),
            remote_library_id,
            transport,
            &info,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );

        let err = binding
            .translate_create_playlist_request(&CreatePlaylistRequest {
                name: "Once Only".into(),
                group: "Favorites".into(),
                call_id: Some(1),
            })
            .await
            .err()
            .context("dropped WS after write must return an error")?;
        assert_eq!(
            create_count.load(Ordering::SeqCst),
            1,
            "write request already sent over WS must never be replayed"
        );
        assert_ne!(
            classify(&err),
            RequestErrorKind::Internal,
            "disconnect failure must be typed, never Internal"
        );

        handle.shutdown();
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn typed_errors_for_offline_peer_redirects_token_refresh_trust_revocation_and_stream_status()
    -> Result<()> {
        let server_dir = tempfile::tempdir()?;
        let client_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let mut mock_state = MockRemoteServerState::new(remote_library_id);
        mock_state.reject_first_token_once = Arc::new(AtomicBool::new(true));
        let (addr, _cert, server_fp, handle) =
            spawn_mock_server(server_dir.path(), mock_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;

        let transport = Arc::new(PeerServiceTransport::new(
            server_fp.clone(),
            remote_library_id,
            own_fp.clone(),
            own_key.clone(),
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));

        // 1. Stale 401 token triggers refresh and succeeds cleanly.
        let info = transport.service_info().await?;
        let binding = RunePeerServiceBinding::new(
            Uuid::new_v4(),
            remote_library_id,
            Arc::clone(&transport),
            &info,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );

        // 2. Stream HTTP 404 -> TrackGone, HTTP 403 -> AccessRevoked, HTTP 302 -> rejected.
        let ServiceTarget::Stream(gone_audio) = binding.playback_source("svc:gone").await? else {
            anyhow::bail!("expected stream target");
        };
        let gone_err = gone_audio
            .request
            .prepare()
            .await
            .err()
            .context("404 stream must fail")?;
        assert!(matches!(
            gone_err.downcast_ref::<RemoteAudioError>(),
            Some(RemoteAudioError::TrackGone)
        ));
        assert_eq!(
            *gone_audio.failure_reason.lock().unwrap(),
            Some(UnavailableReason::TrackGone)
        );

        let ServiceTarget::Stream(forbidden_audio) =
            binding.playback_source("svc:forbidden").await?
        else {
            anyhow::bail!("expected stream target");
        };
        let forbidden_err = forbidden_audio
            .request
            .prepare()
            .await
            .err()
            .context("403 stream must fail")?;
        assert!(matches!(
            forbidden_err.downcast_ref::<RemoteAudioError>(),
            Some(RemoteAudioError::AccessRevoked)
        ));
        assert_eq!(
            *forbidden_audio.failure_reason.lock().unwrap(),
            Some(UnavailableReason::AccessRevoked)
        );

        let ServiceTarget::Stream(redirect_audio) = binding.playback_source("svc:redirect").await?
        else {
            anyhow::bail!("expected stream target");
        };
        assert!(
            redirect_audio.request.prepare().await.is_err(),
            "HTTP 302 redirect on /stream must be rejected"
        );

        // 3. Replacing trusted hosts while `resolved` is cached must never self-deadlock on the
        //    `resolved` RwLock, for either HTTP (`service_info`) or WS (`SearchForRequest`).
        node.cert_validator
            .read()
            .await
            .replace_hosts_for_fingerprint(&server_fp, vec![format!("localhost:{}", addr.port())])
            .await?;
        tokio_time::timeout(Duration::from_secs(5), transport.service_info())
            .await
            .context("service_info timed out after replace_hosts_for_fingerprint")??;
        let search_after_replace = tokio_time::timeout(
            Duration::from_secs(5),
            binding.translate_search_for_request(&SearchForRequest {
                query_str: "Mock".into(),
                n: 5,
                fields: vec![],
                refresh: false,
                call_id: Some(9),
            }),
        )
        .await
        .context("WS call timed out after replace_hosts_for_fingerprint")??
        .context("SearchForResponse")?;
        assert_eq!(search_after_replace.tracks, vec![101]);

        // 4. Revoking device trust invalidates both HTTP (`resolved`) and the live WS connection.
        node.cert_validator
            .read()
            .await
            .remove_fingerprint(&server_fp)
            .await?;
        let untrusted_err = transport.service_info().await.unwrap_err();
        assert!(matches!(
            untrusted_err.downcast_ref::<RemoteConnectError>(),
            Some(RemoteConnectError::UntrustedEndpoint)
        ));
        let ws_untrusted_err = binding
            .translate_search_for_request(&SearchForRequest {
                query_str: "Mock".into(),
                n: 5,
                fields: vec![],
                refresh: false,
                call_id: Some(10),
            })
            .await
            .err()
            .context("live WS must be rejected after trust revocation")?;
        assert_eq!(
            classify(&ws_untrusted_err),
            RequestErrorKind::PermissionDenied
        );

        // 5. peer_service_audio_error maps authorization/trust failures to AccessRevoked (never
        //    CredentialsRejected, which would wrongly trigger a Subsonic sign-in dialog).
        for err in [
            Error::new(RemoteConnectError::NotAuthorized),
            Error::new(RemoteConnectError::UntrustedEndpoint),
        ] {
            let mapped = peer_service_audio_error(err);
            assert!(matches!(
                mapped.downcast_ref::<RemoteAudioError>(),
                Some(RemoteAudioError::AccessRevoked)
            ));
        }

        // 6. Unreachable port produces typed RemoteUnreachable (never Internal).
        let closed_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let dead_port = closed_listener.local_addr()?.port();
        drop(closed_listener);
        let dead_fp = "dead-peer-fingerprint".to_owned();
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{dead_port}")], &dead_fp)
            .await?;
        let dead_transport = PeerServiceTransport::new(
            dead_fp.clone(),
            remote_library_id,
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        );
        let dead_info_err = dead_transport.service_info().await.unwrap_err();
        assert!(matches!(
            dead_info_err.downcast_ref::<RemoteConnectError>(),
            Some(RemoteConnectError::Unreachable)
        ));
        let dead_ws_err = dead_transport
            .call_ws(&GetMediaFilesCountRequest { call_id: Some(1) })
            .await
            .err()
            .context("unreachable WS must fail")?;
        assert_eq!(classify(&dead_ws_err), RequestErrorKind::Unavailable);

        handle.shutdown();
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn request_slots_and_item_slots_follow_typed_capabilities() -> Result<()> {
        let client_dir = tempfile::tempdir()?;
        let (node, own_fp, _own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let browse_only = RemoteServiceInfo {
            capabilities: vec![RemoteServiceCapability::Browse],
            service_name: None,
        };
        let slots = RequestSlots::from_remote_service(&browse_only);
        assert!(matches!(
            <FetchMediaFilesRequest as TargetRequest>::slot(&slots),
            Slot::Translate
        ));
        assert!(matches!(
            <SearchForRequest as TargetRequest>::slot(&slots),
            Slot::Unsupported { .. }
        ));
        // Item-routed requests are always Native in the open library's table so playing items from
        // other libraries (or online lyrics fallback for this library) still route via item_slots.
        for slot in [
            <SetLikedRequest as TargetRequest>::slot(&slots),
            <GetLikedRequest as TargetRequest>::slot(&slots),
            <GetLyricByTrackIdRequest as TargetRequest>::slot(&slots),
            <GetPrimaryColorByTrackIdRequest as TargetRequest>::slot(&slots),
        ] {
            assert_eq!(slot, Slot::Native);
        }

        let item_slots_no_caps = RequestSlots::rune_peer_service_items_for(&browse_only);
        assert!(matches!(
            <SetLikedRequest as TargetRequest>::slot(&item_slots_no_caps),
            Slot::Unsupported { .. }
        ));
        assert!(matches!(
            <GetLikedRequest as TargetRequest>::slot(&item_slots_no_caps),
            Slot::Unsupported { .. }
        ));
        assert!(matches!(
            <GetLyricByTrackIdRequest as TargetRequest>::slot(&item_slots_no_caps),
            Slot::Unsupported { .. }
        ));
        assert!(matches!(
            <GetPrimaryColorByTrackIdRequest as TargetRequest>::slot(&item_slots_no_caps),
            Slot::Native
        ));

        let with_likes_lyrics = RemoteServiceInfo {
            capabilities: vec![
                RemoteServiceCapability::Browse,
                RemoteServiceCapability::Likes,
                RemoteServiceCapability::Lyrics,
            ],
            service_name: None,
        };
        let item_slots_with_caps = RequestSlots::rune_peer_service_items_for(&with_likes_lyrics);
        assert!(matches!(
            <SetLikedRequest as TargetRequest>::slot(&item_slots_with_caps),
            Slot::Translate
        ));
        assert!(matches!(
            <GetLikedRequest as TargetRequest>::slot(&item_slots_with_caps),
            Slot::Translate
        ));
        assert!(matches!(
            <GetLyricByTrackIdRequest as TargetRequest>::slot(&item_slots_with_caps),
            Slot::Translate
        ));

        // Defense-in-depth: calling item translators on a browse-only binding returns Unsupported,
        // while enabling device-wide online lyrics promotes GetLyricByTrackIdRequest to Slot::Native
        // only when the peer lacks native Lyrics support.
        let transport = Arc::new(PeerServiceTransport::new(
            "unused-fp".into(),
            Uuid::new_v4(),
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let binding = RunePeerServiceBinding::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Arc::clone(&transport),
            &browse_only,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );
        assert!(matches!(
            <GetLyricByTrackIdRequest as TargetRequest>::slot(&binding.item_slots(false)),
            Slot::Unsupported { .. }
        ));
        assert_eq!(
            <GetLyricByTrackIdRequest as TargetRequest>::slot(&binding.item_slots(true)),
            Slot::Native
        );
        let lyrics_binding = RunePeerServiceBinding::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            transport,
            &with_likes_lyrics,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );
        assert_eq!(
            <GetLyricByTrackIdRequest as TargetRequest>::slot(&lyrics_binding.item_slots(false)),
            Slot::Translate
        );
        assert_eq!(
            <GetLyricByTrackIdRequest as TargetRequest>::slot(&lyrics_binding.item_slots(true)),
            Slot::Translate
        );
        let like_err = binding
            .translate_set_liked_request(&SetLikedRequest {
                item: None,
                liked: true,
                call_id: None,
            })
            .await
            .err()
            .context("unsupported SetLikedRequest must fail")?;
        assert!(matches!(
            like_err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::Unsupported { .. })
        ));
        let lyric_err = binding
            .translate_get_lyric_by_track_id_request(&GetLyricByTrackIdRequest {
                item: None,
                call_id: None,
            })
            .await
            .err()
            .context("unsupported GetLyricByTrackIdRequest must fail")?;
        assert!(matches!(
            lyric_err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::Unsupported { .. })
        ));

        node.shutdown().await?;
        Ok(())
    }

    #[test]
    fn ws_retry_policy_only_replays_safe_failures() {
        let not_sent = WsCallError::NotSent(anyhow::anyhow!("cancelled before send"));
        let send_err = WsCallError::SendError(anyhow::anyhow!("broken pipe"));
        let lost = WsCallError::Lost(anyhow::anyhow!("send timeout or post-send disconnect"));
        let remote = WsCallError::Remote(anyhow::anyhow!("peer error"));

        assert_eq!(
            <GetMediaFilesCountRequest as TargetRequest>::ACCESS,
            RequestAccess::ConnectionView
        );
        assert_eq!(
            <CreatePlaylistRequest as TargetRequest>::ACCESS,
            RequestAccess::ConnectionEdit
        );

        // Pre-send cancellation is safe to retry for both reads and writes.
        assert!(should_retry_ws_error(
            RequestAccess::ConnectionView,
            &not_sent
        ));
        assert!(should_retry_ws_error(
            RequestAccess::ConnectionEdit,
            &not_sent
        ));

        // Sink write errors may only retry read-only requests; writes must never replay.
        assert!(should_retry_ws_error(
            RequestAccess::ConnectionView,
            &send_err
        ));
        assert!(!should_retry_ws_error(
            RequestAccess::ConnectionEdit,
            &send_err
        ));

        // Lost (including send/flush timeout) and Remote errors are never retried.
        for access in [RequestAccess::ConnectionView, RequestAccess::ConnectionEdit] {
            assert!(!should_retry_ws_error(access, &lost));
            assert!(!should_retry_ws_error(access, &remote));
        }
    }

    #[tokio::test]
    async fn unopened_browse_only_peer_service_falls_back_to_online_lyrics_when_enabled()
    -> Result<()> {
        use crate::Signal;
        use crate::node::ReconnectConfig;
        use crate::service::lrclib::fake::FakeLrclib;
        use crate::service::registry::{ServiceSetup, SystemClock};

        let _ = default_provider().install_default();
        let server_dir = tempfile::tempdir()?;
        let client_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();

        let lrclib = Arc::new(FakeLrclib::default());
        lrclib.answer(
            "/api/get",
            Some((
                200,
                r#"{"duration":180.5,"instrumental":false,"plainLyrics":"alpha\nbeta","syncedLyrics":"[00:01.00]alpha\n[00:03.50]beta"}"#,
            )),
        );
        let node = NodeContext::with_reconnect_config(
            client_dir.path().to_str().unwrap(),
            client_dir.path().to_str().unwrap(),
            Arc::new(WebSocketService::new()),
            false,
            RunMode::App,
            ReconnectConfig::default(),
            crate::session::PlayerSession::real_player(),
            Arc::new(Visualizer::new()),
            ServiceSetup {
                apple_music_host: None,
                clock: Arc::new(SystemClock),
                lyrics: lrclib.lrclib(),
            },
        )
        .await?;
        let own_alias = crate::server::get_or_generate_alias(client_dir.path()).await?;
        let (own_fp, own_cert, _) =
            crate::server::generate_or_load_certificates(client_dir.path(), &own_alias).await?;

        // Peer only advertises Browse (no native Lyrics capability).
        let mut mock_state = MockRemoteServerState::new(remote_library_id);
        mock_state.capabilities = vec![RemoteServiceCapability::Browse];
        let (addr, _server_cert, server_fp, handle) =
            spawn_mock_server(server_dir.path(), mock_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;

        // Register the remote service library WITHOUT opening it in the UI.
        let record_id = add_remote_library(
            client_dir.path(),
            &server_fp,
            &remote_library_id.to_string(),
            "Browse Only Peer Service",
            LibraryConnectionAccess::None,
            DeviceSyncLevel::None,
            PeerLibraryKind::RemoteService,
        )
        .await?;
        let item = PlayingItemRef::LibraryTrack {
            library_id: record_id,
            track: "svc:101".into(),
        };
        let req = GetLyricByTrackIdRequest {
            item: Some(item.clone()),
            call_id: Some(99),
        };

        // 1. With device-wide online lyrics disabled, an unopened browse-only peer service
        //    library reports Unsupported (matching its dynamic item_slots).
        let disabled_err = req
            .handle(
                (None, Arc::clone(&node), Arc::clone(&node.library_pool)),
                None,
                &req,
            )
            .await
            .err()
            .context(
                "lyrics must be unsupported when peer lacks Lyrics and online lyrics are off",
            )?;
        assert!(matches!(
            disabled_err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::Unsupported { .. })
        ));

        // 2. Enabling device-wide online lyrics promotes the unopened library's dynamic
        //    item_slots to Slot::Native and fetches synced lyrics via LRCLIB instead of
        //    failing with Unsupported.
        let enable_req = SetOnlineLyricsRequest {
            enabled: true,
            clear_cache: false,
            call_id: None,
        };
        enable_req
            .handle(Arc::clone(&node), None, &enable_req)
            .await?;
        let resp = req
            .handle(
                (None, Arc::clone(&node), Arc::clone(&node.library_pool)),
                None,
                &req,
            )
            .await?
            .context("online lyrics response")?;
        assert_eq!(resp.item, item);
        assert_eq!(resp.lines.len(), 2);
        assert_eq!(resp.lines[0].sections[0].content, "alpha");
        assert_eq!(resp.lines[1].sections[0].content, "beta");

        handle.shutdown();
        node.shutdown().await?;
        Ok(())
    }

    #[test]
    fn offline_download_slots_follow_browse_capability() {
        let browse = RemoteServiceInfo {
            capabilities: vec![RemoteServiceCapability::Browse],
            service_name: None,
        };
        let browse_slots = RequestSlots::from_remote_service(&browse);
        assert_eq!(
            <SetDownloadRuleRequest as TargetRequest>::slot(&browse_slots),
            Slot::Native
        );
        assert_eq!(
            <RemoveDownloadRuleRequest as TargetRequest>::slot(&browse_slots),
            Slot::Native
        );

        let no_browse = RemoteServiceInfo {
            capabilities: vec![RemoteServiceCapability::Search],
            service_name: None,
        };
        let no_browse_slots = RequestSlots::from_remote_service(&no_browse);
        assert!(matches!(
            <SetDownloadRuleRequest as TargetRequest>::slot(&no_browse_slots),
            Slot::Unsupported { .. }
        ));
        assert!(matches!(
            <RemoveDownloadRuleRequest as TargetRequest>::slot(&no_browse_slots),
            Slot::Unsupported { .. }
        ));
    }

    #[tokio::test]
    async fn peer_service_offline_cache_plays_local_browses_offline_and_fail_closed() -> Result<()>
    {
        let client_dir = tempfile::tempdir()?;
        let server_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let mut mock_state = MockRemoteServerState::new(remote_library_id);
        mock_state.mix_query_files = vec![MediaFile {
            id: 1,
            library_id: remote_library_id.to_string(),
            track: "svc:101".into(),
            path: String::new(),
            artist: "Mock Artist".into(),
            album: "Mock Album".into(),
            title: "Mock Song".into(),
            duration: 180.5,
            cover_art_id: Some(1),
            track_number: Some(1),
            audio_availability: AudioAvailability::Local,
            audio_origin: AudioOrigin::Remote,
        }];
        let stream_requests = Arc::clone(&mock_state.stream_requests);
        let (addr, _server_cert, server_fp, handle) =
            spawn_mock_server(server_dir.path(), mock_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;

        let record_id = add_remote_library(
            client_dir.path(),
            &server_fp,
            &remote_library_id.to_string(),
            "Offline Peer Service",
            LibraryConnectionAccess::None,
            DeviceSyncLevel::None,
            PeerLibraryKind::RemoteService,
        )
        .await?;
        let library_uuid = Uuid::parse_str(&record_id)?;
        let transport = Arc::new(PeerServiceTransport::new(
            server_fp.clone(),
            remote_library_id,
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = transport.service_info().await?;
        keep_peer_service_info(
            client_dir.path(),
            library_uuid,
            &server_fp,
            remote_library_id,
            info.clone(),
        );
        let binding = RunePeerServiceBinding::new(
            library_uuid,
            remote_library_id,
            Arc::clone(&transport),
            &info,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );

        // Download rule resolves via MixQueryRequest and streams track to disk.
        let rule_id = binding
            .set_download_rule(
                vec![("lib::all".into(), "true".into())],
                None,
                true,
                false,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .context("Browse-capable peer service supports download rules")?
            .await?;
        assert!(!rule_id.is_empty());

        // Wait until the background streaming worker commits the cached audio file.
        let cached_track = tokio_time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(track) = binding
                    .offline
                    .catalog_snapshot()
                    .tracks
                    .keys()
                    .find(|key| binding.offline.is_cached(key))
                    .cloned()
                {
                    break track;
                }
                tokio_time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;

        // Track is Local and playback_source returns LocalFile with zero extra stream requests.
        assert_eq!(
            binding.availability_for_track(&cached_track, AudioAvailability::RemoteOnly),
            AudioAvailability::Local
        );
        let reqs_before = stream_requests.load(Ordering::SeqCst);
        let source = binding.playback_source(&cached_track).await?;
        assert!(matches!(source, ServiceTarget::LocalFile(_)));
        assert_eq!(stream_requests.load(Ordering::SeqCst), reqs_before);

        // Stopping peer flips reachability offline: uncached tracks are Unavailable, cached stays Local.
        handle.shutdown();
        binding.reach.mark_offline();
        assert_eq!(
            binding.availability_for_track(&cached_track, AudioAvailability::RemoteOnly),
            AudioAvailability::Local
        );
        assert_eq!(
            binding.availability_for_track("svc:uncached", AudioAvailability::RemoteOnly),
            AudioAvailability::Unavailable
        );
        let offline_files = binding
            .translate_fetch_media_files_request(&FetchMediaFilesRequest {
                cursor: 0,
                page_size: 20,
                bake_cover_arts: true,
                call_id: None,
            })
            .await?
            .context("offline media files")?;
        assert!(
            offline_files.media_files.iter().any(
                |f| f.track == cached_track && f.audio_availability == AudioAvailability::Local
            )
        );
        drop(binding);

        // Wait for coalesced ListStore write of kept_peer_service_info before cold offline reopen.
        tokio_time::timeout(Duration::from_secs(5), async {
            while kept_peer_service_info(
                client_dir.path(),
                library_uuid,
                &server_fp,
                remote_library_id,
            )
            .is_none()
            {
                tokio_time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;

        // Cold offline open succeeds via both UI open_library_by_record_on_node and background resolver.
        let scrobbler = Arc::new(tokio::sync::Mutex::new(ScrobblingManager::new(
            10,
            Duration::from_secs(5),
        )));
        let offline_open = open_library_by_record_on_node(
            &OpenLibraryRequest {
                record_id: record_id.clone(),
                call_id: Some(1),
            },
            Arc::clone(&node),
            Arc::clone(&scrobbler),
        )
        .await
        .context("cold offline open must succeed with kept_peer_service_info")?;
        assert!(offline_open.generation > 0);
        let bg_binding = crate::utils::service_binding_for_library(&node, library_uuid).await?;
        assert!(matches!(
            bg_binding.playback_source(&cached_track).await?,
            ServiceTarget::LocalFile(_)
        ));

        // Revoking trust must strictly fail closed even though kept_peer_service_info exists.
        node.cert_validator
            .read()
            .await
            .remove_fingerprint(&server_fp)
            .await?;
        let untrusted_err = open_library_by_record_on_node(
            &OpenLibraryRequest {
                record_id: record_id.clone(),
                call_id: Some(2),
            },
            Arc::clone(&node),
            scrobbler,
        )
        .await
        .err()
        .context("untrusted peer must fail closed")?;
        assert!(
            untrusted_err.chain().any(|cause| matches!(
                cause.downcast_ref::<ExpectedRequestError>(),
                Some(ExpectedRequestError::LibraryOpenFailed {
                    kind: OpenLibraryFailureKind::RemoteUntrusted
                })
            )),
            "expected RemoteUntrusted, got {untrusted_err:#}"
        );
        // Close the previously opened offline binding so background resolution goes through
        // `build_peer_service_binding` and re-checks trust.
        drop(bg_binding);
        if let Ok(ui) = node.current_ui().await {
            node.close_ui(&ui.main_token).await;
        }
        assert!(
            crate::utils::service_binding_for_library(&node, library_uuid)
                .await
                .is_err()
        );

        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn peer_service_offline_playlist_detail_resolve_start_index_and_not_authorized_purge()
    -> Result<()> {
        use crate::service::offline::StreamedTrackPayload;
        let dir = tempfile::tempdir()?;
        let library_id = Uuid::new_v4();
        let remote_library_id = Uuid::new_v4();
        let config_dir = dir.path();
        let (node, own_fp, _own_cert, own_key) = setup_client_node(config_dir).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec!["127.0.0.1:45678"], "peer-fp")
            .await?;
        let transport = Arc::new(PeerServiceTransport::new(
            "peer-fp".into(),
            remote_library_id,
            own_fp,
            own_key,
            config_dir.to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = RemoteServiceInfo {
            capabilities: vec![
                RemoteServiceCapability::Browse,
                RemoteServiceCapability::PlaylistsRead,
                RemoteServiceCapability::MixesRead,
            ],
            service_name: None,
        };
        let binding = RunePeerServiceBinding::new_with_reach(
            library_id,
            remote_library_id,
            transport,
            &info,
            config_dir,
            Arc::clone(&node.gui_broadcaster),
            false,
        );

        // Seed snapshot with a playlist containing 3 tracks where only #1 and #3 are cached.
        let offline_root = offline_cache_root(config_dir, library_id);
        let cache = &binding.offline;
        cache.set_rule(
            vec![("lib::playlist".into(), "7".into())],
            None,
            true,
            vec!["svc:1".into(), "svc:2".into(), "svc:3".into()],
            false,
            &HashSet::new(),
        )?;
        cache.update_catalog(|cat| {
            for (k, t) in [("svc:1", "One"), ("svc:2", "Two"), ("svc:3", "Three")] {
                cat.upsert_track(OfflineCatalogTrack {
                    track_key: k.into(),
                    peer_id: None,
                    summary: OfflineTrackSummary {
                        title: t.into(),
                        artist: "A".into(),
                        album: "B".into(),
                        duration: 100.0,
                        track_number: 1,
                    },
                    cover_key: None,
                });
            }
            cat.upsert_playlist(OfflineCollectionRecord {
                id: 7,
                remote_id: None,
                name: "Offline List".into(),
                track_keys: vec!["svc:1".into(), "svc:2".into(), "svc:3".into()],
            });
            cat.upsert_mix(OfflineCollectionRecord {
                id: 9,
                remote_id: None,
                name: "Offline Mix".into(),
                track_keys: vec!["svc:1".into(), "svc:3".into()],
            });
            cat.mix_queries
                .insert(9, vec![("lib::playlist".into(), "7".into())]);
        })?;
        // Write cached audio files for svc:1 and svc:3 via real local HTTP server.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new().route(
            "/a",
            get(|| async {
                Response::builder()
                    .status(AxumStatus::OK)
                    .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum_header::CONTENT_LENGTH, "16")
                    .body(Body::from(vec![4u8; 16]))
                    .unwrap()
            }),
        );
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let http = reqwest::Client::new();
        for key in ["svc:1", "svc:3"] {
            let resp = http.get(format!("http://{addr}/a")).send().await?;
            cache
                .commit_streamed_track(
                    key,
                    resp,
                    StreamedTrackPayload {
                        summary: OfflineTrackSummary {
                            title: key.into(),
                            artist: "A".into(),
                            album: "B".into(),
                            duration: 100.0,
                            track_number: 1,
                        },
                        preferred_ext: Some("mp3".into()),
                        cover_key: None,
                        cover_bytes: None,
                        lyrics: None,
                    },
                    cache.generation(),
                    &CancellationToken::new(),
                )
                .await?;
        }
        srv.abort();

        // Offline GetPlaylistById, GetMixById, FetchMixQueries succeed from snapshot.
        let pl = binding
            .translate_get_playlist_by_id_request(&GetPlaylistByIdRequest {
                playlist_id: 7,
                call_id: None,
            })
            .await?
            .context("offline playlist response")?;
        assert_eq!(pl.playlist.name, "Offline List");
        let mix = binding
            .translate_get_mix_by_id_request(&GetMixByIdRequest {
                mix_id: 9,
                call_id: None,
            })
            .await?
            .context("offline mix response")?;
        assert_eq!(mix.mix.name, "Offline Mix");
        let queries = binding
            .translate_fetch_mix_queries_request(&FetchMixQueriesRequest {
                mix_id: 9,
                call_id: None,
            })
            .await?
            .context("offline mix queries response")?;
        assert_eq!(queries.result.len(), 1);
        assert_eq!(queries.result[0].operator, "lib::playlist");

        // ResolveMixQuery offline positions start_index at initial_playback_item inside cached subset.
        let resolved = binding
            .translate_resolve_mix_query_request(&ResolveMixQueryRequest {
                queries: vec![MixQuery {
                    operator: "lib::playlist".into(),
                    parameter: "7".into(),
                }],
                hint_position: 0,
                initial_playback_item: Some(PlayingItemRef::LibraryTrack {
                    library_id: library_id.to_string(),
                    track: "svc:3".into(),
                }),
                instantly_play: true,
                fallback_playing_items: vec![],
                excluded: ExcludedItems { items: vec![] },
                call_id: None,
            })
            .await?
            .context("offline resolve response")?;
        assert_eq!(resolved.playing_items.len(), 2);
        assert_eq!(resolved.start_index, Some(1));

        // purge_dir removes offline cache directory on authorization revocation.
        assert!(offline_root.exists());
        ServiceOfflineCache::purge_dir(&offline_root)?;
        assert!(!offline_root.exists());

        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn peer_r1_revocation_sort_stable_disable_no_browse_and_no_cycle() -> Result<()> {
        use crate::service::offline::StreamedTrackPayload;
        let dir = tempfile::tempdir()?;
        let config_dir = dir.path();
        let library_id = Uuid::new_v4();
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, _own_cert, own_key) = setup_client_node(config_dir).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec!["127.0.0.1:45679"], "peer-r1-fp")
            .await?;

        // (d) No Browse capability: offline_worker is not started, and Weak<RunePeerServiceBinding> drops cleanly.
        let no_browse_transport = Arc::new(PeerServiceTransport::new(
            "peer-r1-fp".into(),
            remote_library_id,
            own_fp.clone(),
            own_key.clone(),
            config_dir.to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let no_browse_info = RemoteServiceInfo {
            capabilities: vec![RemoteServiceCapability::Lyrics],
            service_name: None,
        };
        let no_browse = RunePeerServiceBinding::new_with_reach(
            Uuid::new_v4(),
            remote_library_id,
            no_browse_transport,
            &no_browse_info,
            config_dir,
            Arc::clone(&node.gui_broadcaster),
            true,
        );
        assert!(no_browse.offline_worker.source_is_none());
        let weak_no_browse = Arc::downgrade(&no_browse);
        no_browse.close();
        drop(no_browse);
        assert!(weak_no_browse.upgrade().is_none());

        // Browse-capable offline binding for (a), (b), (c), (e).
        let transport = Arc::new(PeerServiceTransport::new(
            "peer-r1-fp".into(),
            remote_library_id,
            own_fp,
            own_key,
            config_dir.to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = RemoteServiceInfo {
            capabilities: vec![
                RemoteServiceCapability::Browse,
                RemoteServiceCapability::PlaylistsRead,
                RemoteServiceCapability::MixesRead,
            ],
            service_name: None,
        };
        let binding = RunePeerServiceBinding::new_with_reach(
            library_id,
            remote_library_id,
            transport,
            &info,
            config_dir,
            Arc::clone(&node.gui_broadcaster),
            false,
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new().route(
            "/a",
            get(|| async {
                Response::builder()
                    .status(AxumStatus::OK)
                    .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum_header::CONTENT_LENGTH, "16")
                    .body(Body::from(vec![8u8; 16]))
                    .unwrap()
            }),
        );
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let http = reqwest::Client::new();
        // Seed two tracks where peer_id does NOT match insertion order (svc:b has peer_id 10, svc:a has peer_id 20).
        binding.offline.set_rule(
            vec![("lib::track".into(), "svc:b".into())],
            None,
            true,
            vec!["svc:b".into()],
            false,
            &HashSet::new(),
        )?;
        binding.offline.set_rule(
            vec![("lib::track".into(), "svc:a".into())],
            None,
            true,
            vec!["svc:a".into()],
            false,
            &HashSet::new(),
        )?;
        for (key, peer_id, track_number) in [("svc:a", 20, 2), ("svc:b", 10, 1)] {
            let resp = http.get(format!("http://{addr}/a")).send().await?;
            binding
                .offline
                .commit_streamed_track(
                    key,
                    resp,
                    StreamedTrackPayload {
                        summary: OfflineTrackSummary {
                            title: key.into(),
                            artist: "Art".into(),
                            album: "Alb".into(),
                            duration: 90.0,
                            track_number,
                        },
                        preferred_ext: Some("mp3".into()),
                        cover_key: None,
                        cover_bytes: None,
                        lyrics: None,
                    },
                    binding.offline.generation(),
                    &CancellationToken::new(),
                )
                .await?;
            binding.offline.update_catalog(|cat| {
                cat.upsert_track(OfflineCatalogTrack {
                    track_key: key.into(),
                    peer_id: Some(peer_id),
                    summary: OfflineTrackSummary {
                        title: key.into(),
                        artist: "Art".into(),
                        album: "Alb".into(),
                        duration: 90.0,
                        track_number,
                    },
                    cover_key: None,
                });
            })?;
        }
        binding.offline.update_catalog(|cat| {
            cat.upsert_album(OfflineCollectionRecord {
                id: 5,
                remote_id: None,
                name: "Sorted Album".into(),
                track_keys: vec!["svc:a".into(), "svc:b".into()],
            });
        })?;
        srv.abort();

        // (b) Offline album query with sort::track_number=true returns tracks sorted by track_number.
        let album_resp = binding
            .translate_mix_query_request(&MixQueryRequest {
                queries: vec![
                    MixQuery {
                        operator: "lib::album".into(),
                        parameter: "5".into(),
                    },
                    MixQuery {
                        operator: "sort::track_number".into(),
                        parameter: "true".into(),
                    },
                ],
                cursor: 0,
                page_size: 10,
                bake_cover_arts: false,
                queue: CallerQueue::default(),
                random_seed: None,
                call_id: None,
            })
            .await?
            .context("offline album query response")?;
        let tracks: Vec<&str> = album_resp.files.iter().map(|f| f.track.as_str()).collect();
        assert_eq!(tracks, vec!["svc:b", "svc:a"]);

        // (c) Disabling single track by peer_id 10 hits svc:b and leaves svc:a cached.
        binding
            .set_download_rule(
                vec![("lib::track".into(), "10".into())],
                None,
                false,
                true,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .context("disable rule supported")?
            .await?;
        assert!(!binding.offline.is_cached("svc:b"));
        assert!(binding.offline.is_cached("svc:a"));

        // (a) Removing peer trust causes playback_source to reject LocalFile and purge cache.
        assert!(matches!(
            binding.playback_source("svc:a").await?,
            ServiceTarget::LocalFile(_)
        ));
        node.cert_validator
            .read()
            .await
            .remove_fingerprint("peer-r1-fp")
            .await?;
        let err = binding
            .playback_source("svc:a")
            .await
            .err()
            .context("expected untrusted error")?;
        assert!(
            is_remote_auth_error(&err),
            "expected untrusted error: {err:#}"
        );
        assert!(binding.offline.is_revoked());
        assert!(!binding.offline.is_cached("svc:a"));

        // (e) Weak<RunePeerServiceBinding> drops cleanly with no strong cycle.
        let weak_binding = Arc::downgrade(&binding);
        binding.close();
        drop(binding);
        assert!(weak_binding.upgrade().is_none());

        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn shared_cache_survives_temp_binding_drop_and_same_scope_reopen() -> Result<()> {
        use crate::service::offline::StreamedTrackPayload;
        let dir = tempfile::tempdir()?;
        let config_dir = dir.path();
        let library_id = Uuid::new_v4();
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, _own_cert, own_key) = setup_client_node(config_dir).await?;
        let scope = peer_account_scope("peer-shared-fp", remote_library_id);
        let info = RemoteServiceInfo {
            capabilities: vec![RemoteServiceCapability::Browse],
            service_name: None,
        };
        let make_transport = || {
            Arc::new(PeerServiceTransport::new(
                "peer-shared-fp".into(),
                remote_library_id,
                own_fp.clone(),
                own_key.clone(),
                config_dir.to_path_buf(),
                Arc::clone(&node.cert_validator),
                node.sync_tokens.clone(),
            ))
        };

        let ui_cache = node
            .open_or_reuse_offline_cache(
                config_dir,
                library_id,
                scope.clone(),
                Arc::clone(&node.gui_broadcaster),
            )
            .await;
        let ui_binding = RunePeerServiceBinding::new_with_cache(
            library_id,
            remote_library_id,
            make_transport(),
            &info,
            config_dir,
            Arc::clone(&node.gui_broadcaster),
            Arc::clone(&ui_cache),
            false,
            true,
        );
        ui_cache.set_rule(
            vec![("lib::track".into(), "svc:keep".into())],
            None,
            true,
            vec!["svc:keep".into()],
            false,
            &HashSet::new(),
        )?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new().route(
            "/a",
            get(|| async {
                Response::builder()
                    .status(AxumStatus::OK)
                    .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum_header::CONTENT_LENGTH, "16")
                    .body(Body::from(vec![6u8; 16]))
                    .unwrap()
            }),
        );
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/a"))
            .send()
            .await?;
        ui_cache
            .commit_streamed_track(
                "svc:keep",
                resp,
                StreamedTrackPayload {
                    summary: OfflineTrackSummary {
                        title: "Keep".into(),
                        artist: "A".into(),
                        album: "B".into(),
                        duration: 60.0,
                        track_number: 1,
                    },
                    preferred_ext: Some("mp3".into()),
                    cover_key: None,
                    cover_bytes: None,
                    lyrics: None,
                },
                ui_cache.generation(),
                &CancellationToken::new(),
            )
            .await?;
        srv.abort();

        // A temporary background binding reuses the same cache without starting a worker.
        let temp_cache = node
            .open_or_reuse_offline_cache(
                config_dir,
                library_id,
                scope.clone(),
                Arc::clone(&node.gui_broadcaster),
            )
            .await;
        assert!(Arc::ptr_eq(&ui_cache, &temp_cache));
        let temp_binding = RunePeerServiceBinding::new_with_cache(
            library_id,
            remote_library_id,
            make_transport(),
            &info,
            config_dir,
            Arc::clone(&node.gui_broadcaster),
            temp_cache,
            false,
            false,
        );
        assert!(temp_binding.offline_worker.source_is_none());
        drop(temp_binding);

        // Dropping the temporary binding must NOT close or revoke the UI binding's shared cache.
        assert!(!ui_binding.offline.is_closed());
        assert!(!ui_binding.offline.is_revoked());
        assert!(ui_binding.offline.is_cached("svc:keep"));

        // Re-opening a closed same-scope cache must NOT purge cached audio on disk.
        ui_cache.cancel();
        let reopened = node
            .open_or_reuse_offline_cache(
                config_dir,
                library_id,
                scope,
                Arc::clone(&node.gui_broadcaster),
            )
            .await;
        assert!(!reopened.is_closed());
        assert!(!reopened.is_revoked());
        assert!(reopened.is_cached("svc:keep"));

        drop(ui_binding);
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn offline_disable_unmatched_track_id_does_not_delete_explicit_peer_id_tracks()
    -> Result<()> {
        use crate::service::offline::StreamedTrackPayload;
        let dir = tempfile::tempdir()?;
        let config_dir = dir.path();
        let library_id = Uuid::new_v4();
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, _own_cert, own_key) = setup_client_node(config_dir).await?;
        let transport = Arc::new(PeerServiceTransport::new(
            "peer-r2-fp".into(),
            remote_library_id,
            own_fp,
            own_key,
            config_dir.to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = RemoteServiceInfo {
            capabilities: vec![RemoteServiceCapability::Browse],
            service_name: None,
        };
        let binding = RunePeerServiceBinding::new_with_reach(
            library_id,
            remote_library_id,
            transport,
            &info,
            config_dir,
            Arc::clone(&node.gui_broadcaster),
            false,
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new().route(
            "/a",
            get(|| async {
                Response::builder()
                    .status(AxumStatus::OK)
                    .header(axum_header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum_header::CONTENT_LENGTH, "16")
                    .body(Body::from(vec![3u8; 16]))
                    .unwrap()
            }),
        );
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let http = reqwest::Client::new();
        for (key, peer_id) in [("svc:ten", 10), ("svc:twenty", 20)] {
            binding.offline.set_rule(
                vec![("lib::track".into(), key.into())],
                None,
                true,
                vec![key.into()],
                false,
                &HashSet::new(),
            )?;
            let resp = http.get(format!("http://{addr}/a")).send().await?;
            binding
                .offline
                .commit_streamed_track(
                    key,
                    resp,
                    StreamedTrackPayload {
                        summary: OfflineTrackSummary {
                            title: key.into(),
                            artist: "Art".into(),
                            album: "Alb".into(),
                            duration: 60.0,
                            track_number: 1,
                        },
                        preferred_ext: Some("mp3".into()),
                        cover_key: None,
                        cover_bytes: None,
                        lyrics: None,
                    },
                    binding.offline.generation(),
                    &CancellationToken::new(),
                )
                .await?;
            binding.offline.update_catalog(|cat| {
                cat.upsert_track(OfflineCatalogTrack {
                    track_key: key.into(),
                    peer_id: Some(peer_id),
                    summary: OfflineTrackSummary {
                        title: key.into(),
                        artist: "Art".into(),
                        album: "Alb".into(),
                        duration: 60.0,
                        track_number: 1,
                    },
                    cover_key: None,
                });
            })?;
        }
        srv.abort();

        // `matching_track_keys` must NOT treat explicit peer_id=10 as synthetic 1.
        assert!(
            binding
                .offline
                .catalog_snapshot()
                .matching_track_keys(&[("lib::track".into(), "1".into())])
                .is_empty()
        );

        // Disabling `("lib::track", "1")` offline must error and leave both tracks untouched.
        let err = binding
            .set_download_rule(
                vec![("lib::track".into(), "1".into())],
                None,
                false,
                true,
                Box::new(|| Box::pin(async { Ok(HashSet::new()) })),
            )
            .context("disable rule supported")?
            .await
            .err()
            .context("unresolved offline track id must fail")?;
        assert!(matches!(
            err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));
        assert!(binding.offline.is_cached("svc:ten"));
        assert!(binding.offline.is_cached("svc:twenty"));
        assert_eq!(
            binding.offline.rules().iter().filter(|r| r.enabled).count(),
            2
        );

        drop(binding);
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn peer_cover_403_maps_to_not_authorized_and_revokes_offline_cache() -> Result<()> {
        let client_dir = tempfile::tempdir()?;
        let server_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let mock_state = MockRemoteServerState::new(remote_library_id);
        let (addr, _server_cert, server_fp, handle) =
            spawn_mock_server(server_dir.path(), mock_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;
        let library_uuid = Uuid::new_v4();
        let transport = Arc::new(PeerServiceTransport::new(
            server_fp.clone(),
            remote_library_id,
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = transport.service_info().await?;
        let binding = RunePeerServiceBinding::new(
            library_uuid,
            remote_library_id,
            Arc::clone(&transport),
            &info,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );

        let err = transport.cover_bytes("forbidden").await.unwrap_err();
        assert!(is_remote_auth_error(&err), "unexpected error: {err:#}");

        let source = PeerServiceOfflineSource {
            transport: Arc::clone(&transport),
            reach: Arc::clone(&binding.reach),
            offline: Arc::clone(&binding.offline),
            has_lyrics: false,
        };
        assert!(source.fetch_cover("forbidden").await.is_err());
        assert!(binding.offline.is_revoked());

        handle.shutdown();
        drop(binding);
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn peer_resolve_rule_tracks_overflow_collections_and_playlist_occurrences() -> Result<()>
    {
        async fn custom_ws(ws: WebSocketUpgrade, State(lib_id): State<Uuid>) -> Response {
            let mut headers = HeaderMap::new();
            headers.insert(
                HeaderName::from_static(PROTOCOL_VERSION_HEADER),
                HeaderValue::from_str(&PROTOCOL_VERSION.to_string()).unwrap(),
            );
            headers.insert(
                HeaderName::from_static(DEVICE_ALIAS_HEADER),
                HeaderValue::from_static("Custom Peer"),
            );
            (
                headers,
                ws.on_upgrade(move |socket| handle_custom_ws(socket, lib_id)),
            )
                .into_response()
        }

        async fn handle_custom_ws(mut socket: WebSocket, lib_id: Uuid) {
            let make_file = |id: i32, key: &str| MediaFile {
                id,
                library_id: lib_id.to_string(),
                track: key.into(),
                path: String::new(),
                artist: "Artist".into(),
                album: "Album".into(),
                title: key.into(),
                duration: 60.0,
                cover_art_id: None,
                track_number: Some(id),
                audio_availability: AudioAvailability::RemoteOnly,
                audio_origin: AudioOrigin::Remote,
            };
            while let Some(Ok(AxumWsMsg::Binary(bytes))) = socket.recv().await {
                let Some((name, payload, req_id, _)) = decode_message_with_library_id(&bytes)
                else {
                    continue;
                };
                let reply: Option<(&str, Vec<u8>)> = match name.as_str() {
                    "MixQueryRequest" => {
                        let req: MixQueryRequest = rinf::deserialize(&payload).unwrap();
                        let files = if req.queries.iter().any(|q| q.operator == "lib::all") {
                            let all = [make_file(1, "t1"), make_file(2, "t2"), make_file(3, "t3")];
                            let start = req.cursor.max(0) as usize;
                            let end = (start + req.page_size.max(0) as usize).min(all.len());
                            all[start..end].to_vec()
                        } else if req.queries.iter().any(|q| q.operator == "lib::album") {
                            vec![make_file(30, "alb-t1")]
                        } else {
                            // Playlist 7 with duplicate track A at positions 0 and 2.
                            vec![make_file(10, "A"), make_file(11, "B")]
                        };
                        let resp = MixQueryResponse {
                            files,
                            cover_art_map: HashMap::new(),
                            call_id: req.call_id,
                        };
                        Some(("MixQueryResponse", rinf::serialize(&resp).unwrap()))
                    }
                    "FetchPlaylistOccurrencesRequest" => {
                        let req: FetchPlaylistOccurrencesRequest =
                            rinf::deserialize(&payload).unwrap();
                        let resp = FetchPlaylistOccurrencesResponse {
                            request_id: req.request_id,
                            entries: vec![
                                PlaylistOccurrence {
                                    occurrence_id: "occ-0".into(),
                                    position: 0,
                                    track_uuid: "A".into(),
                                    file: Some(make_file(10, "A")),
                                },
                                PlaylistOccurrence {
                                    occurrence_id: "occ-1".into(),
                                    position: 1,
                                    track_uuid: "B".into(),
                                    file: Some(make_file(11, "B")),
                                },
                                PlaylistOccurrence {
                                    occurrence_id: "occ-2".into(),
                                    position: 2,
                                    track_uuid: "A".into(),
                                    file: Some(make_file(10, "A")),
                                },
                            ],
                            next: None,
                            cover_art_map: HashMap::new(),
                            call_id: req.call_id,
                        };
                        Some((
                            "FetchPlaylistOccurrencesResponse",
                            rinf::serialize(&resp).unwrap(),
                        ))
                    }
                    "GetMixByIdRequest" => {
                        let req: GetMixByIdRequest = rinf::deserialize(&payload).unwrap();
                        let resp = GetMixByIdResponse {
                            mix: Mix {
                                id: req.mix_id,
                                name: "Saved Mix".into(),
                                group: String::new(),
                                mode: None,
                                locked: false,
                            },
                            call_id: req.call_id,
                        };
                        Some(("GetMixByIdResponse", rinf::serialize(&resp).unwrap()))
                    }
                    "GetPlaylistByIdRequest" => {
                        let req: GetPlaylistByIdRequest = rinf::deserialize(&payload).unwrap();
                        let resp = GetPlaylistByIdResponse {
                            playlist: Playlist {
                                id: req.playlist_id,
                                name: "Dup Playlist".into(),
                                group: String::new(),
                            },
                            call_id: req.call_id,
                        };
                        Some(("GetPlaylistByIdResponse", rinf::serialize(&resp).unwrap()))
                    }
                    "FetchCollectionByIdsRequest" => {
                        let req: FetchCollectionByIdsRequest = rinf::deserialize(&payload).unwrap();
                        let resp = FetchCollectionByIdsResponse {
                            collection_type: req.collection_type,
                            result: req
                                .ids
                                .into_iter()
                                .map(|id| Collection {
                                    id,
                                    name: format!("Album {id}"),
                                    queries: Vec::new(),
                                    collection_type: CollectionType::Album,
                                    cover_art_map: HashMap::new(),
                                    readonly: true,
                                })
                                .collect(),
                            call_id: req.call_id,
                        };
                        Some((
                            "FetchCollectionByIdsResponse",
                            rinf::serialize(&resp).unwrap(),
                        ))
                    }
                    _ => None,
                };
                if let Some((resp_name, resp_payload)) = reply {
                    let frame = crate::backends::remote::encode_message(
                        resp_name,
                        &resp_payload,
                        Some(req_id),
                    );
                    if socket.send(AxumWsMsg::Binary(frame.into())).await.is_err() {
                        break;
                    }
                }
            }
        }

        let client_dir = tempfile::tempdir()?;
        let server_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let server_cert = generate_self_signed_cert("CustomPeer", "test", "US", 30)?;
        let perms = Arc::new(RwLock::new(PermissionManager::new(server_dir.path())?));
        {
            let pm = perms.write().await;
            pm.add_user(
                own_cert.clone(),
                own_fp.clone(),
                "TestClient".into(),
                "Test".into(),
                DeviceType::Desktop,
                "127.0.0.1".into(),
            )
            .await?;
            pm.change_user_status(&own_fp, UserStatus::Approved).await?;
        }
        let sync_auth = SyncAuth::new(
            Arc::clone(&perms),
            server_cert.public_key_fingerprint.clone(),
        );
        let mock_state = MockRemoteServerState::new(remote_library_id);
        let protected = Router::new()
            .route("/libraries/{id}/service-info", get(mock_service_info))
            .with_state(mock_state)
            .route(
                "/libraries/{id}/ws",
                get({
                    let lib_id = remote_library_id;
                    move |ws: WebSocketUpgrade| custom_ws(ws, State(lib_id))
                }),
            )
            .route(
                "/ws",
                get(move |ws: WebSocketUpgrade| custom_ws(ws, State(remote_library_id))),
            )
            .route_layer(middleware::from_fn_with_state(
                sync_auth.clone(),
                require_auth,
            ));
        let app = sync_auth.router().merge(protected);
        let tls = RustlsConfig::from_pem(
            server_cert.certificate.as_bytes().to_vec(),
            server_cert.private_key.as_bytes().to_vec(),
        )
        .await?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let handle = axum_server::Handle::new();
        let srv_handle = handle.clone();
        tokio::spawn(async move {
            let _ = axum_server::from_tcp_rustls(listener, tls)
                .handle(srv_handle)
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await;
        });
        let server_fp = server_cert.public_key_fingerprint;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;

        let transport = Arc::new(PeerServiceTransport::new(
            server_fp,
            remote_library_id,
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let mut info = transport.service_info().await?;
        info.capabilities
            .push(RemoteServiceCapability::PlaylistsRead);
        let binding = RunePeerServiceBinding::new(
            Uuid::new_v4(),
            remote_library_id,
            Arc::clone(&transport),
            &info,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );

        // (Item 6) Hitting page cap with a 3rd track waiting on page_size=1 probe returns InvalidInput
        // and leaves catalog empty.
        let overflow_err = binding
            .resolve_rule_tracks_with_limits(
                &[("lib::all".into(), "true".into())],
                None,
                binding.offline.generation(),
                1,
                2,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            overflow_err.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::InvalidInput { .. })
        ));
        assert!(binding.offline.catalog_snapshot().tracks.is_empty());

        // (Items 7 & 11) Saved mix 9 referencing playlist 7 persists both; playlist keeps [A, B, A]
        // occurrences while resolved download tracks deduplicate to [A, B].
        let resolved = binding
            .resolve_rule_tracks(
                &[("lib::playlist".into(), "7".into())],
                Some(9),
                binding.offline.generation(),
            )
            .await?;
        assert_eq!(resolved, vec!["A", "B"]);
        let snap = binding.offline.catalog_snapshot();
        assert!(snap.mixes.iter().any(|m| m.id == 9));
        let pl = snap
            .playlists
            .iter()
            .find(|p| p.id == 7)
            .expect("referenced playlist 7 persisted");
        assert_eq!(pl.track_keys, vec!["A", "B", "A"]);
        assert_eq!(
            snap.matching_track_keys(&[("lib::playlist".into(), "7".into())]),
            vec!["A", "B"]
        );

        // (Item 7) Single album selector with sort::title still persists album 3.
        let album_tracks = binding
            .resolve_rule_tracks(
                &[
                    ("lib::album".into(), "3".into()),
                    ("sort::title".into(), "true".into()),
                ],
                None,
                binding.offline.generation(),
            )
            .await?;
        assert_eq!(album_tracks, vec!["alb-t1"]);
        assert!(
            binding
                .offline
                .catalog_snapshot()
                .albums
                .iter()
                .any(|a| a.id == 3)
        );

        handle.shutdown();
        drop(binding);
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn peer_offline_complex_query_respects_list_modes_and_group_limit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (node, own_fp, _own_cert, own_key) = setup_client_node(dir.path()).await?;
        let remote_library_id = Uuid::new_v4();
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec!["127.0.0.1:9"], "peer-fp")
            .await?;
        let transport = Arc::new(PeerServiceTransport::new(
            "peer-fp".into(),
            remote_library_id,
            own_fp,
            own_key,
            dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = RemoteServiceInfo {
            service_name: Some("Offline".into()),
            capabilities: vec![RemoteServiceCapability::Browse],
        };
        let binding = RunePeerServiceBinding::new_with_reach(
            Uuid::new_v4(),
            remote_library_id,
            transport,
            &info,
            dir.path(),
            Arc::clone(&node.gui_broadcaster),
            false,
        );
        // Seed 30 albums with non-sorted names: "Album 29", ..., "Album 00".
        binding.offline.update_catalog(|cat| {
            for i in 0..30 {
                let name = format!("Album {:02}", 29 - i);
                cat.upsert_album(OfflineCollectionRecord {
                    id: i + 1,
                    remote_id: None,
                    name,
                    track_keys: Vec::new(),
                });
            }
        })?;

        let query_mode = |mode: LibraryHomeListMode| ComplexQueryRequest {
            queries: vec![ComplexQuery {
                title: "Albums".into(),
                query: LibraryHomeQuery::Albums(mode),
            }],
            queue: CallerQueue::default(),
            call_id: None,
        };

        let forward = forward_complex_query(&binding, &query_mode(LibraryHomeListMode::Forward))
            .await?
            .result
            .remove(0)
            .entries;
        assert_eq!(forward.len(), GROUP_LIMIT);
        assert_eq!(forward[0].name, "Album 29");
        assert_eq!(forward[24].name, "Album 05");

        let reverse = forward_complex_query(&binding, &query_mode(LibraryHomeListMode::Reverse))
            .await?
            .result
            .remove(0)
            .entries;
        assert_eq!(reverse.len(), GROUP_LIMIT);
        assert_eq!(reverse[0].name, "Album 00");
        assert_eq!(reverse[24].name, "Album 24");

        let by_name = forward_complex_query(&binding, &query_mode(LibraryHomeListMode::Name))
            .await?
            .result
            .remove(0)
            .entries;
        assert_eq!(by_name.len(), GROUP_LIMIT);
        assert_eq!(by_name[0].name, "Album 00");
        assert_eq!(by_name[1].name, "Album 01");

        let random_1 = forward_complex_query(&binding, &query_mode(LibraryHomeListMode::Random))
            .await?
            .result
            .remove(0)
            .entries;
        let random_2 = forward_complex_query(&binding, &query_mode(LibraryHomeListMode::Random))
            .await?
            .result
            .remove(0)
            .entries;
        assert_eq!(random_1.len(), GROUP_LIMIT);
        assert_eq!(
            random_1.iter().map(|e| &e.name).collect::<Vec<_>>(),
            random_2.iter().map(|e| &e.name).collect::<Vec<_>>()
        );

        drop(binding);
        node.shutdown().await?;
        Ok(())
    }

    #[test]
    fn merge_collection_track_keys_preserves_existing_tracks_without_adding_ghosts() {
        let track = |key: &str| OfflineCatalogTrack {
            track_key: key.into(),
            peer_id: None,
            summary: OfflineTrackSummary {
                title: key.into(),
                artist: "Artist".into(),
                album: "Album".into(),
                duration: 10.0,
                track_number: 1,
            },
            cover_key: None,
        };
        let mut existing_tracks = BTreeMap::new();
        existing_tracks.insert("A".into(), track("A"));
        existing_tracks.insert("B".into(), track("B"));
        let prev = OfflineCollectionRecord {
            id: 3,
            remote_id: None,
            name: "Album 3".into(),
            track_keys: vec!["A".into(), "B".into()],
        };
        let seen = HashSet::from(["B".to_owned()]);
        // Full fetch that still includes both A and B preserves already-downloaded A under a filter.
        let full_kept = merge_collection_track_keys(
            vec!["A".into(), "B".into(), "ghost".into()],
            &seen,
            &existing_tracks,
            None,
        );
        assert_eq!(full_kept, vec!["A", "B"]);
        // Full fetch after peer removed A does not resurrect A from the prior record.
        let full_removed =
            merge_collection_track_keys(vec!["B".into()], &seen, &existing_tracks, None);
        assert_eq!(full_removed, vec!["B"]);
        // Fallback after failed collection fetch merges prior downloaded members to avoid data loss.
        let fallback = merge_collection_track_keys(
            vec!["B".into(), "ghost".into()],
            &seen,
            &existing_tracks,
            Some(&prev),
        );
        assert_eq!(fallback, vec!["B", "A"]);
        // Fresh collection with no prior downloaded tracks does not introduce unfiltered ghosts.
        let fresh = merge_collection_track_keys(
            vec!["A".into(), "B".into()],
            &seen,
            &BTreeMap::new(),
            None,
        );
        assert_eq!(fresh, vec!["B"]);
    }

    #[tokio::test]
    async fn peer_cover_forbidden_revokes_offline_cache_and_blocks_local_playback() -> Result<()> {
        let client_dir = tempfile::tempdir()?;
        let server_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let mock_state = MockRemoteServerState::new(remote_library_id);
        let (addr, _server_cert, server_fp, handle) =
            spawn_mock_server(server_dir.path(), mock_state, &own_cert, &own_fp).await?;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;
        let library_id = Uuid::new_v4();
        let transport = Arc::new(PeerServiceTransport::new(
            server_fp.clone(),
            remote_library_id,
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = transport.service_info().await?;
        let scope = peer_account_scope(&server_fp, remote_library_id);
        let offline = ServiceOfflineCache::open_scoped(
            offline_cache_root(client_dir.path(), library_id),
            library_id,
            scope,
            Arc::clone(&node.gui_broadcaster),
        );
        // Disable the background offline worker so only `cover_when_cached` fetches the cover.
        let binding = RunePeerServiceBinding::new_with_cache(
            library_id,
            remote_library_id,
            transport,
            &info,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
            offline,
            true,
            false,
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let audio_addr = listener.local_addr()?;
        let app = axum::Router::new().route(
            "/audio",
            axum::routing::get(|| async {
                axum::response::Response::builder()
                    .status(StatusCode::OK)
                    .header(axum::http::header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum::http::header::CONTENT_LENGTH, "4")
                    .body(axum::body::Body::from(vec![1u8; 4]))
                    .unwrap()
            }),
        );
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let track = "svc:forbidden-cover";
        binding.offline.set_rule(
            vec![("lib::track".into(), track.into())],
            None,
            true,
            vec![track.into()],
            false,
            &HashSet::new(),
        )?;
        let resp = Client::new()
            .get(format!("http://{audio_addr}/audio"))
            .send()
            .await?;
        binding
            .offline
            .commit_streamed_track(
                track,
                resp,
                crate::service::offline::StreamedTrackPayload {
                    summary: crate::service::offline::OfflineTrackSummary {
                        title: "Forbidden Cover Song".into(),
                        artist: "Mock Artist".into(),
                        album: "Mock Album".into(),
                        duration: 180.5,
                        track_number: 3,
                    },
                    preferred_ext: Some("mp3".into()),
                    cover_key: None,
                    cover_bytes: None,
                    lyrics: None,
                },
                binding.offline.generation(),
                &CancellationToken::new(),
            )
            .await?;
        srv.abort();

        assert!(!binding.offline.is_revoked());
        assert!(matches!(
            binding.playback_source(track).await?,
            ServiceTarget::LocalFile(_)
        ));
        let err = binding
            .cover_when_cached(track)
            .await
            .expect_err("HTTP 403 cover response must fail");
        assert!(
            format!("{err:#}").contains("RemoteNotAuthorized"),
            "unexpected cover error: {err:#}"
        );
        assert!(binding.offline.is_revoked());
        assert!(matches!(
            binding.playback_source(track).await?,
            ServiceTarget::Stream(_)
        ));

        drop(binding);
        handle.shutdown();
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn offline_resolve_mix_query_uses_fallback_for_empty_queries_and_omits_start_index_when_not_instant()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (node, own_fp, _own_cert, own_key) = setup_client_node(dir.path()).await?;
        let library_id = Uuid::new_v4();
        let remote_library_id = Uuid::new_v4();
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec!["127.0.0.1:9"], "peer-fp")
            .await?;
        let transport = Arc::new(PeerServiceTransport::new(
            "peer-fp".into(),
            remote_library_id,
            own_fp,
            own_key,
            dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let info = RemoteServiceInfo {
            service_name: Some("Offline".into()),
            capabilities: vec![RemoteServiceCapability::Browse],
        };
        let binding = RunePeerServiceBinding::new_with_reach(
            library_id,
            remote_library_id,
            transport,
            &info,
            dir.path(),
            Arc::clone(&node.gui_broadcaster),
            false,
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = axum::Router::new().route(
            "/audio",
            axum::routing::get(|| async {
                axum::response::Response::builder()
                    .status(StatusCode::OK)
                    .header(axum::http::header::CONTENT_TYPE, "audio/mpeg")
                    .header(axum::http::header::CONTENT_LENGTH, "4")
                    .body(axum::body::Body::from(vec![1u8; 4]))
                    .unwrap()
            }),
        );
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        binding.offline.set_rule(
            vec![("lib::track".into(), "t1".into())],
            None,
            true,
            vec!["t1".into(), "t2".into()],
            false,
            &HashSet::new(),
        )?;
        for key in ["t1", "t2"] {
            let resp = Client::new()
                .get(format!("http://{addr}/audio"))
                .send()
                .await?;
            binding
                .offline
                .commit_streamed_track(
                    key,
                    resp,
                    crate::service::offline::StreamedTrackPayload {
                        summary: crate::service::offline::OfflineTrackSummary {
                            title: key.into(),
                            artist: "Artist".into(),
                            album: "Album".into(),
                            duration: 10.0,
                            track_number: 1,
                        },
                        preferred_ext: Some("mp3".into()),
                        cover_key: None,
                        cover_bytes: None,
                        lyrics: None,
                    },
                    binding.offline.generation(),
                    &CancellationToken::new(),
                )
                .await?;
        }
        srv.abort();

        let item = |track: &str| PlayingItemRef::LibraryTrack {
            library_id: library_id.to_string(),
            track: track.into(),
        };
        // Empty queries must only return cached, non-excluded fallback items (not whole library).
        let empty_resp = forward_resolve_mix_query(
            &binding,
            &ResolveMixQueryRequest {
                queries: Vec::new(),
                fallback_playing_items: vec![item("t2"), item("missing")],
                initial_playback_item: None,
                hint_position: 0,
                instantly_play: true,
                excluded: Default::default(),
                call_id: None,
            },
        )
        .await?;
        assert_eq!(empty_resp.playing_items, vec![item("t2")]);
        assert_eq!(empty_resp.start_index, Some(0));

        // When instantly_play is false, start_index must be None even with hint_position/initial.
        let non_instant = forward_resolve_mix_query(
            &binding,
            &ResolveMixQueryRequest {
                queries: vec![MixQuery {
                    operator: "lib::track".into(),
                    parameter: "t1".into(),
                }],
                fallback_playing_items: Vec::new(),
                initial_playback_item: Some(item("t1")),
                hint_position: 0,
                instantly_play: false,
                excluded: Default::default(),
                call_id: None,
            },
        )
        .await?;
        assert_eq!(non_instant.playing_items, vec![item("t1")]);
        assert_eq!(non_instant.start_index, None);

        drop(binding);
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn pagination_helpers_reject_truncation_and_repeated_cursors() -> Result<()> {
        async fn custom_ws(ws: WebSocketUpgrade, State(lib_id): State<Uuid>) -> Response {
            let mut headers = HeaderMap::new();
            headers.insert(
                HeaderName::from_static(PROTOCOL_VERSION_HEADER),
                HeaderValue::from_str(&PROTOCOL_VERSION.to_string()).unwrap(),
            );
            headers.insert(
                HeaderName::from_static(DEVICE_ALIAS_HEADER),
                HeaderValue::from_static("Pagination Peer"),
            );
            (
                headers,
                ws.on_upgrade(move |socket| handle_ws(socket, lib_id)),
            )
                .into_response()
        }

        async fn handle_ws(mut socket: WebSocket, lib_id: Uuid) {
            let make_file = |id: i32, key: &str| MediaFile {
                id,
                library_id: lib_id.to_string(),
                track: key.into(),
                path: String::new(),
                artist: "Artist".into(),
                album: "Album".into(),
                title: key.into(),
                duration: 60.0,
                cover_art_id: None,
                track_number: Some(id),
                audio_availability: AudioAvailability::RemoteOnly,
                audio_origin: AudioOrigin::Remote,
            };
            while let Some(Ok(AxumWsMsg::Binary(bytes))) = socket.recv().await {
                let Some((name, payload, req_id, _)) = decode_message_with_library_id(&bytes)
                else {
                    continue;
                };
                let reply: Option<(&str, Vec<u8>)> = match name.as_str() {
                    "MixQueryRequest" => {
                        let req: MixQueryRequest = rinf::deserialize(&payload).unwrap();
                        let files = if req.queries.iter().any(|q| q.parameter == "repeat") {
                            vec![make_file(1, "same-1"), make_file(2, "same-2")]
                        } else if req.queries.iter().any(|q| q.parameter == "overlap") {
                            match req.cursor {
                                0 => vec![make_file(1, "A"), make_file(2, "B")],
                                2 => vec![make_file(2, "B"), make_file(1, "A")],
                                _ => Vec::new(),
                            }
                        } else {
                            let all = [make_file(1, "t1"), make_file(2, "t2"), make_file(3, "t3")];
                            let start = req.cursor.max(0) as usize;
                            let end = (start + req.page_size.max(0) as usize).min(all.len());
                            all[start..end].to_vec()
                        };
                        let resp = MixQueryResponse {
                            files,
                            cover_art_map: HashMap::new(),
                            call_id: req.call_id,
                        };
                        Some(("MixQueryResponse", rinf::serialize(&resp).unwrap()))
                    }
                    "FetchPlaylistOccurrencesRequest" => {
                        let req: FetchPlaylistOccurrencesRequest =
                            rinf::deserialize(&payload).unwrap();
                        let (entries, next) = if req.playlist_id == 99 {
                            // Repeated cursor loop.
                            (
                                vec![PlaylistOccurrence {
                                    occurrence_id: "occ".into(),
                                    position: 0,
                                    track_uuid: "A".into(),
                                    file: Some(make_file(1, "A")),
                                }],
                                Some(PlaylistOccurrenceCursor {
                                    position: 0,
                                    occurrence_id: "loop-cursor".to_owned(),
                                }),
                            )
                        } else {
                            // Always advertises another page to trigger max_pages cap.
                            let pos = req.after.as_ref().map_or(0, |c| c.position + 1);
                            let next = PlaylistOccurrenceCursor {
                                position: pos,
                                occurrence_id: format!("c-{pos}"),
                            };
                            (
                                vec![PlaylistOccurrence {
                                    occurrence_id: format!("occ-{pos}"),
                                    position: pos,
                                    track_uuid: format!("T-{pos}"),
                                    file: Some(make_file(1, "A")),
                                }],
                                Some(next),
                            )
                        };
                        let resp = FetchPlaylistOccurrencesResponse {
                            request_id: req.request_id,
                            entries,
                            next,
                            cover_art_map: HashMap::new(),
                            call_id: req.call_id,
                        };
                        Some((
                            "FetchPlaylistOccurrencesResponse",
                            rinf::serialize(&resp).unwrap(),
                        ))
                    }
                    _ => None,
                };
                if let Some((resp_name, resp_payload)) = reply {
                    let frame = encode_message(resp_name, &resp_payload, Some(req_id));
                    if socket.send(AxumWsMsg::Binary(frame.into())).await.is_err() {
                        break;
                    }
                }
            }
        }

        let client_dir = tempfile::tempdir()?;
        let server_dir = tempfile::tempdir()?;
        let remote_library_id = Uuid::new_v4();
        let (node, own_fp, own_cert, own_key) = setup_client_node(client_dir.path()).await?;

        let server_cert = generate_self_signed_cert("PaginationPeer", "test", "US", 30)?;
        let perms = Arc::new(RwLock::new(PermissionManager::new(server_dir.path())?));
        {
            let pm = perms.write().await;
            pm.add_user(
                own_cert.clone(),
                own_fp.clone(),
                "TestClient".into(),
                "Test".into(),
                DeviceType::Desktop,
                "127.0.0.1".into(),
            )
            .await?;
            pm.change_user_status(&own_fp, UserStatus::Approved).await?;
        }
        let sync_auth = SyncAuth::new(
            Arc::clone(&perms),
            server_cert.public_key_fingerprint.clone(),
        );
        let mock_state = MockRemoteServerState::new(remote_library_id);
        let protected = Router::new()
            .route("/libraries/{id}/service-info", get(mock_service_info))
            .with_state(mock_state)
            .route(
                "/libraries/{id}/ws",
                get({
                    let lib_id = remote_library_id;
                    move |ws: WebSocketUpgrade| custom_ws(ws, State(lib_id))
                }),
            )
            .route(
                "/ws",
                get(move |ws: WebSocketUpgrade| custom_ws(ws, State(remote_library_id))),
            )
            .route_layer(middleware::from_fn_with_state(
                sync_auth.clone(),
                require_auth,
            ));
        let app = sync_auth.router().merge(protected);
        let tls = RustlsConfig::from_pem(
            server_cert.certificate.as_bytes().to_vec(),
            server_cert.private_key.as_bytes().to_vec(),
        )
        .await?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let handle = axum_server::Handle::new();
        let srv_handle = handle.clone();
        tokio::spawn(async move {
            let _ = axum_server::from_tcp_rustls(listener, tls)
                .handle(srv_handle)
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await;
        });
        let server_fp = server_cert.public_key_fingerprint;
        node.cert_validator
            .read()
            .await
            .add_trusted_domains(vec![format!("127.0.0.1:{}", addr.port())], &server_fp)
            .await?;

        let transport = Arc::new(PeerServiceTransport::new(
            server_fp,
            remote_library_id,
            own_fp,
            own_key,
            client_dir.path().to_path_buf(),
            Arc::clone(&node.cert_validator),
            node.sync_tokens.clone(),
        ));
        let mut info = transport.service_info().await?;
        info.capabilities
            .push(RemoteServiceCapability::PlaylistsRead);
        let binding = RunePeerServiceBinding::new(
            Uuid::new_v4(),
            remote_library_id,
            transport,
            &info,
            client_dir.path(),
            Arc::clone(&node.gui_broadcaster),
        );

        let col_overflow = binding
            .fetch_collection_track_keys_with_limits("lib::all", "true", 1, 2)
            .await
            .unwrap_err();
        assert!(
            matches!(
                col_overflow.downcast_ref::<ExpectedRequestError>(),
                Some(ExpectedRequestError::InvalidInput { .. })
            ),
            "expected InvalidInput for col_overflow, got: {col_overflow:#}"
        );

        let col_repeat = binding
            .fetch_collection_track_keys_with_limits("lib::playlist", "repeat", 2, 3)
            .await
            .unwrap_err();
        assert!(
            matches!(
                col_repeat.downcast_ref::<ExpectedRequestError>(),
                Some(ExpectedRequestError::UnexpectedResponse { .. })
            ),
            "expected UnexpectedResponse for col_repeat, got: {col_repeat:#}"
        );

        let col_overlap = binding
            .fetch_collection_track_keys_with_limits("lib::playlist", "overlap", 2, 4)
            .await?;
        assert_eq!(col_overlap, vec!["A", "B"]);

        let pl_overflow = binding
            .fetch_playlist_occurrence_keys_with_limits(10, 1, 2)
            .await
            .unwrap_err();
        assert!(
            matches!(
                pl_overflow.downcast_ref::<ExpectedRequestError>(),
                Some(ExpectedRequestError::InvalidInput { .. })
            ),
            "expected InvalidInput for pl_overflow, got: {pl_overflow:#}"
        );

        let pl_loop = binding
            .fetch_playlist_occurrence_keys_with_limits(99, 1, 4)
            .await
            .unwrap_err();
        assert!(
            matches!(
                pl_loop.downcast_ref::<ExpectedRequestError>(),
                Some(ExpectedRequestError::UnexpectedResponse { .. })
            ),
            "expected UnexpectedResponse for pl_loop, got: {pl_loop:#}"
        );

        drop(binding);
        handle.shutdown();
        node.shutdown().await?;
        Ok(())
    }
}
