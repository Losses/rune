use super::libraries::ListedLibrary;
use super::sync::client::LibrarySession;
use super::sync::client::SessionDirection;
use super::sync::client::fetch_missing;
use super::sync::downloads::{
    DownloadAudioContext, DownloadPassOutcome, DownloadProgress, download_audio_pass,
};
use super::sync::{library_base, library_notification};
use super::sync_auth::{Authorization, Challenge, TOKEN_TTL, Token, message};
use crate::access_policy::{Action, ConnectionLevel, SyncLevel};
use crate::messages::{
    LibrarySyncStatusUpdated, PeerMetadataSyncActivityChanged, PeerMetadataSyncProgressUpdated,
    PeerMetadataSyncStatusUpdated, ShareSyncFailure,
};
use crate::request_error::ExpectedRequestError;
use crate::service::playback_source_without_binding;
#[cfg(test)]
use crate::utils::GlobalParams;
use crate::utils::{held_service_binding, load_registry, service_binding_for_library};
use crate::{library_pool::LibraryHandle, node::NodeContext};
use anyhow::Error;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use database::actions::cover_art::BodyIntegritySweep;
use database::actions::file::{
    ManagedAudioVerifier, file_ids_by_uuid, materialized_path, materialized_path_with_size,
};
use database::actions::library::clean_local_orphans;
use database::actions::logging::{LogLevel, insert_log};
use database::credentials::CredentialStore;
use database::library_registry::{
    CatalogPlacement, FsAdapter, LibraryAccess, LibraryConnectionAccess, LibraryRecord,
    LibraryRecordId, LibraryRegistry, ProtocolAdapter, RuneForwardMode,
};
use database::sync::Maintenance;
use database::sync::model::RuneModel;
use database::sync::share::{ShareCapabilities, ShareHeadCache, SharePullError, SharePushError};
use database::sync::{LibrarySyncStore, replica::PendingShareChange};
use discovery::access_policy::{AccessPolicy, PeerIdentity};
use discovery::client;
use discovery::endpoint::{DeviceAddress, DeviceScheme, device_url};
use discovery::server::UserStatus;
use discovery::ssl;
use fsio::{OpenDalConfig, OpenDalObjectStore};
use futures::future;
use futures::future::BoxFuture;
use futures::future::{AbortHandle, Abortable, Aborted};
use http_request::sync as http_request_sync;
use http_request::sync::PageCursor;
use playback::player;
use playback::player::{
    LibraryPlaybackSource, LibraryTrackKey, PlaybackSourceResolver, RemoteAudioError,
    RemoteAudioSource, ServiceItem, ServiceTarget, validate_audio_response,
};
use reqwest::Client;
use reqwest::StatusCode as ReqwestStatusCode;
use reqwest::header;
use reqwest::header::HeaderMap;
use reqwest::redirect::Policy;
use rsa::rand_core::OsRng;
use rsa::{Pss, RsaPrivateKey, pkcs8::DecodePrivateKey};
use rustls::ClientConfig;
use rustls::Error as RustlsError;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types;
use serde::de;
use sha2::{Digest, Sha256};
use std::future as std_future;
use std::path::PathBuf;
use std::result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time as std_time;
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    future::Future,
    hash::Hash,
    path::Path,
};
use std::{
    sync::{Arc, Mutex as StdMutex, Weak},
    time::Duration,
};
use sync::SyncPeer;
use sync::protocol;
use sync::protocol::SyncError;
use sync::share::{ObjectStore, StoreError};
use tokio::sync as tokio_sync;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, oneshot};
use tokio::task;
use tokio::time as tokio_time;
use tokio::time::Instant;
use tokio::{sync::Mutex, task::JoinSet};
use tokio_util::sync as tokio_util_sync;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const PEER_CONCURRENCY: usize = 4;
const PEER_RETRY_START: Duration = Duration::from_secs(1);
const PEER_RETRY_CAP: Duration = Duration::from_secs(30);
const PEER_ACTIVE_DISCOVERY_INTERVAL: Duration = Duration::from_secs(5);
const PEER_IDLE_SAFETY_INTERVAL: Duration = if cfg!(any(target_os = "android", target_os = "ios")) {
    Duration::from_secs(180)
} else {
    Duration::from_secs(60)
};
const SHARE_IDLE_SAFETY_INTERVAL: Duration = Duration::from_secs(300);
const METADATA_IDLE_SAFETY_INTERVAL: Duration = Duration::from_secs(300);
const TOKEN_SAFETY_MARGIN: Duration = Duration::from_secs(30);
const SHARE_RETRY_START: Duration = Duration::from_secs(1);
const SHARE_RETRY_CAP: Duration = Duration::from_secs(30);
const SHARE_TRANSIENT_FAILURE_THRESHOLD: u32 = 3;
const MAX_MANUAL_RETRYABLE_ATTEMPTS: usize = 3;

#[derive(Clone, Copy, Debug)]
struct ShareWorkerTimers {
    tick: Duration,
    foreground_pull: Duration,
    background_pull: Duration,
    push_debounce: Duration,
    statistics_push: Duration,
    idle_push: Duration,
    transient_failure_threshold: u32,
}

impl Default for ShareWorkerTimers {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
            foreground_pull: Duration::from_secs(60),
            background_pull: Duration::from_secs(15 * 60),
            push_debounce: Duration::from_secs(10),
            statistics_push: Duration::from_secs(30 * 60),
            idle_push: Duration::from_secs(24 * 60 * 60),
            transient_failure_threshold: SHARE_TRANSIENT_FAILURE_THRESHOLD,
        }
    }
}

#[derive(Clone)]
struct ShareStoreSession {
    store: Arc<dyn ObjectStore>,
    capabilities: ShareCapabilities,
}

trait ShareStoreFactory: Send + Sync {
    fn open<'a>(
        &'a self,
        record: &'a LibraryRecord,
        prefix: &'a str,
        credentials: &'a CredentialStore,
    ) -> future::BoxFuture<'a, Result<ShareStoreSession, ShareSyncFailure>>;
}

struct OpenDalShareStoreFactory;

impl ShareStoreFactory for OpenDalShareStoreFactory {
    fn open<'a>(
        &'a self,
        record: &'a LibraryRecord,
        prefix: &'a str,
        credentials: &'a CredentialStore,
    ) -> future::BoxFuture<'a, Result<ShareStoreSession, ShareSyncFailure>> {
        Box::pin(async move {
            let config = match record.fs.as_slice() {
                [
                    FsAdapter::WebDav {
                        endpoint,
                        root,
                        username,
                        credential,
                    },
                ] => {
                    let credential = credentials
                        .get(*credential)
                        .await
                        .map_err(|_| ShareSyncFailure::CredentialsRejected)?;
                    if credential.username != *username {
                        return Err(ShareSyncFailure::CredentialsRejected);
                    }
                    let password = String::from_utf8(credential.secret.as_bytes().to_vec())
                        .map_err(|_| ShareSyncFailure::CredentialsRejected)?;
                    OpenDalConfig::WebDav {
                        endpoint: endpoint.clone(),
                        root: root.clone(),
                        username: username.clone(),
                        password,
                    }
                }
                [
                    FsAdapter::S3 {
                        endpoint,
                        bucket,
                        region,
                        root,
                        access_key_id,
                        credential,
                    },
                ] => {
                    let credential = credentials
                        .get(*credential)
                        .await
                        .map_err(|_| ShareSyncFailure::CredentialsRejected)?;
                    if credential.username != *access_key_id {
                        return Err(ShareSyncFailure::CredentialsRejected);
                    }
                    let secret_access_key =
                        String::from_utf8(credential.secret.as_bytes().to_vec())
                            .map_err(|_| ShareSyncFailure::CredentialsRejected)?;
                    OpenDalConfig::S3 {
                        endpoint: endpoint.clone(),
                        bucket: bucket.clone(),
                        region: region.clone(),
                        root: root.clone(),
                        access_key_id: access_key_id.clone(),
                        secret_access_key,
                    }
                }
                _ => return Err(ShareSyncFailure::ProbeFailed),
            };
            let store = OpenDalObjectStore::new(config).map_err(|error| {
                log::warn!("Failed to initialize OpenDAL share store: {error:?}");
                ShareSyncFailure::ProbeFailed
            })?;
            // `prefix` is this device's `<stream>.<generation>`; probe in its own folder.
            let probed = store
                .probe(&format!("devices/{prefix}"))
                .await
                .map_err(classify_share_store_error)?;
            Ok(ShareStoreSession {
                store: Arc::new(store),
                capabilities: ShareCapabilities {
                    conditional_create: probed.conditional_create,
                    conditional_head_write: probed.conditional_put,
                    conditional_get: probed.conditional_get,
                    list_etag: probed.list_etag,
                    stat_etag: probed.stat_etag,
                },
            })
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShareSyncStep {
    Completed { pulled: bool },
    Retryable,
    Cancelled,
}

#[allow(clippy::too_many_arguments)]
async fn share_sync_pass(
    library_sync: &LibrarySyncStore,
    library_id: Uuid,
    cache_path: PathBuf,
    session: &ShareStoreSession,
    pass: SharePass,
    head_cache: Option<&ShareHeadCache>,
    pull_succeeded: &AtomicBool,
    notify: impl Fn(),
) -> Result<ShareSyncStep, ShareSyncFailure> {
    let committed = AtomicBool::new(false);
    match pass {
        SharePass::PullOnly => {
            let pulled = match library_sync
                .pull_share_with_cache(
                    session.store.clone(),
                    library_id,
                    cache_path,
                    session.capabilities,
                    Some(&committed),
                    head_cache,
                )
                .await
            {
                Ok(pulled) => pulled,
                Err(error) => {
                    if committed.load(Ordering::Acquire) {
                        notify();
                    }
                    if matches!(error, SharePullError::Cancelled) {
                        log::debug!("Share pull for {library_id} cancelled");
                        return Ok(ShareSyncStep::Cancelled);
                    }
                    return Err(share_pull_failure(error));
                }
            };
            pull_succeeded.store(true, Ordering::Release);
            let did_pull = !pulled.is_empty() || committed.swap(false, Ordering::AcqRel);
            if did_pull {
                notify();
            }
            Ok(ShareSyncStep::Completed { pulled: did_pull })
        }
        SharePass::PullAndPush => {
            let push_result = library_sync
                .push_share_with_cache(
                    session.store.clone(),
                    library_id,
                    cache_path,
                    session.capabilities,
                    Some(&committed),
                    Some(pull_succeeded),
                    head_cache,
                )
                .await;
            let did_pull = committed.load(Ordering::Acquire);
            if did_pull {
                notify();
            }
            match push_result {
                Ok(_) => Ok(ShareSyncStep::Completed { pulled: did_pull }),
                Err(SharePushError::Cancelled) => {
                    log::debug!("Share push for {library_id} cancelled");
                    Ok(ShareSyncStep::Cancelled)
                }
                Err(error @ (SharePushError::StaleHead | SharePushError::NeedsBase)) => {
                    log::debug!("Share push for {library_id} requires retry: {error}");
                    Ok(ShareSyncStep::Retryable)
                }
                Err(error) => Err(share_push_failure(error)),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SharePass {
    PullOnly,
    PullAndPush,
}

struct ShareSchedule {
    last_pull: Option<Instant>,
    observed_head: Option<u64>,
    last_change: Option<Instant>,
    last_push: Instant,
    pending_change: Option<PendingShareChange>,
}

impl Default for ShareSchedule {
    fn default() -> Self {
        Self {
            last_pull: None,
            observed_head: None,
            last_change: None,
            last_push: Instant::now(),
            pending_change: None,
        }
    }
}

async fn select_share_cancellation<T>(
    cancel: CancellationToken,
    operation: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        _ = cancel.cancelled() => None,
        result = operation => Some(result),
    }
}

fn next_share_backoff(previous: Option<Duration>) -> (Duration, Duration) {
    let wait = previous.unwrap_or(SHARE_RETRY_START);
    (wait, wait.saturating_mul(2).min(SHARE_RETRY_CAP))
}

fn classify_share_store_error(error: StoreError) -> ShareSyncFailure {
    log::warn!("Share store error: {error:?}");
    match error {
        StoreError::PermissionDenied => ShareSyncFailure::ReadOnlyShare,
        StoreError::Unauthorized => ShareSyncFailure::CredentialsRejected,
        StoreError::NotFound => ShareSyncFailure::ObjectMissing,
        StoreError::Transient(_) => ShareSyncFailure::StoreUnavailable,
        StoreError::Permanent(_) | StoreError::ClockSkew | StoreError::PreconditionFailed => {
            ShareSyncFailure::ProbeFailed
        }
    }
}

/// A peer endpoint: its fingerprint and base URL.
type PeerKey = (String, String);

#[derive(Clone, Default)]
pub struct SyncTokenStore {
    tokens: Arc<StdMutex<HashMap<PeerKey, StoredSyncToken>>>,
    authorization_locks: Arc<StdMutex<HashMap<PeerKey, Arc<Mutex<()>>>>>,
}

struct StoredSyncToken {
    value: String,
    obtained_at: std_time::Instant,
}

impl SyncTokenStore {
    /// Serializes authorization per peer endpoint, so concurrent passes against one
    /// peer share a single challenge round trip while other peers are not blocked.
    fn authorization_lock(&self, fingerprint: &str, base: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .authorization_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry((fingerprint.to_owned(), base.to_owned()))
            .or_default()
            .clone()
    }

    fn get(&self, fingerprint: &str, base: &str) -> Option<String> {
        let mut tokens = self.tokens.lock().ok()?;
        let key = (fingerprint.to_owned(), base.to_owned());
        let elapsed = tokens.get(&key)?.obtained_at.elapsed();
        if elapsed >= TOKEN_TTL {
            tokens.remove(&key);
            return None;
        }
        (elapsed < TOKEN_TTL.saturating_sub(TOKEN_SAFETY_MARGIN))
            .then(|| tokens.get(&key).map(|token| token.value.clone()))
            .flatten()
    }

    fn insert(&self, fingerprint: &str, base: &str, value: String) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.retain(|_, token| token.obtained_at.elapsed() < TOKEN_TTL);
            tokens.insert(
                (fingerprint.to_owned(), base.to_owned()),
                StoredSyncToken {
                    value,
                    obtained_at: std_time::Instant::now(),
                },
            );
        }
    }

    pub(crate) fn invalidate(&self, fingerprint: &str, base: &str) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.remove(&(fingerprint.to_owned(), base.to_owned()));
        }
    }

    pub(crate) fn remove_peer(&self, fingerprint: &str) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.retain(|(peer, _), _| peer != fingerprint);
        }
        if let Ok(mut locks) = self.authorization_locks.lock() {
            locks.retain(|(peer, _), _| peer != fingerprint);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PeerHttpProfile {
    Sync,
    RemoteFile,
}

#[derive(Clone, Default)]
pub(crate) struct PeerHttpClientPool {
    clients: Arc<StdMutex<HashMap<(String, PeerHttpProfile), reqwest::Client>>>,
    auth_clients: Arc<StdMutex<HashMap<String, (String, reqwest::Client)>>>,
}

impl PeerHttpClientPool {
    pub(crate) fn get_or_create(
        &self,
        fingerprint: &str,
        profile: PeerHttpProfile,
        validator: client::CertValidator,
    ) -> Result<reqwest::Client> {
        let key = (fingerprint.to_owned(), profile);
        if let Some(existing) = self
            .clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
            .cloned()
        {
            return Ok(existing);
        }
        let mut builder = Client::builder()
            .use_preconfigured_tls(tls_config(validator, fingerprint))
            .tcp_nodelay(true)
            .redirect(Policy::none());
        if profile == PeerHttpProfile::Sync {
            builder = builder
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(30));
        }
        let client = builder.build()?;
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(clients.entry(key).or_insert(client).clone())
    }

    pub(crate) fn get_or_create_authenticated(
        &self,
        fingerprint: &str,
        validator: client::CertValidator,
        token: &str,
    ) -> Result<reqwest::Client> {
        if let Some((cached_token, client)) = self
            .auth_clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(fingerprint)
            && cached_token == token
        {
            return Ok(client.clone());
        }
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, format!("Bearer {token}").parse()?);
        let client = Client::builder()
            .use_preconfigured_tls(tls_config(validator, fingerprint))
            .tcp_nodelay(true)
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .redirect(Policy::none())
            .build()?;
        self.auth_clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(fingerprint.to_owned(), (token.to_owned(), client.clone()));
        Ok(client)
    }

    pub(crate) fn remove_peer(&self, fingerprint: &str) {
        self.clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|(peer, _), _| peer != fingerprint);
        self.auth_clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(fingerprint);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

#[derive(Clone, Debug)]
pub(super) struct PeerEndpoint {
    pub fingerprint: String,
    pub trusted_host: String,
    pub host: String,
    pub port: u16,
}

pub(crate) async fn trusted_fingerprint(
    validator: &client::CertValidator,
    host: &str,
    port: u16,
) -> Result<String> {
    let entries = validator.clone_trusted_entries().await;
    let mut matches = entries.into_iter().filter_map(|(fingerprint, hosts)| {
        hosts
            .iter()
            .any(|candidate| {
                candidate
                    .parse::<DeviceAddress>()
                    .is_ok_and(|address| address.host() == host && address.port() == port)
            })
            .then_some(fingerprint)
    });
    let fingerprint = matches
        .next()
        .ok_or_else(|| anyhow::anyhow!("peer endpoint is not trusted"))?;
    ensure!(
        matches.next().is_none(),
        "peer endpoint has multiple trusted identities"
    );
    Ok(fingerprint)
}

pub(super) async fn peer_endpoints(global: &NodeContext, own: &str) -> Vec<Vec<PeerEndpoint>> {
    let trusted = global
        .cert_validator
        .read()
        .await
        .clone_trusted_entries()
        .await;
    let mut peers = Vec::new();
    for (fingerprint, hosts) in trusted {
        if fingerprint == own {
            continue;
        }
        let status = global
            .permission_manager
            .read()
            .await
            .verify_by_fingerprint(&fingerprint)
            .await
            .map(|u| u.status);
        if !outbound_eligible(status) {
            continue;
        }
        let endpoints: Vec<_> = hosts
            .into_iter()
            .filter_map(|trusted_host| {
                let address = trusted_host.parse::<DeviceAddress>().ok()?;
                Some(PeerEndpoint {
                    fingerprint: fingerprint.clone(),
                    trusted_host,
                    host: address.host().to_owned(),
                    port: address.port(),
                })
            })
            .collect();
        if !endpoints.is_empty() {
            peers.push(endpoints);
        }
    }
    peers
}

type PeerLibraryKey = (String, Uuid);
type ReplicaLocks = Arc<Mutex<HashMap<PeerLibraryKey, Arc<Mutex<PeerSession>>>>>;

struct PeerSession {
    session: Option<LibrarySession>,
    library: Option<LibraryHandle>,
    client: Option<(String, reqwest::Client)>,
    identity: Option<(uuid::Uuid, uuid::Uuid, uuid::Uuid)>,
    artwork_cursor: http_request_sync::PageCursor,
    last_used: std_time::Instant,
    advertised_level: Option<SyncLevel>,
    push_forbidden: bool,
    direction: SessionDirection,
    read_only_logged: bool,
}

#[derive(Clone)]
struct LocalCredentials {
    fingerprint: String,
    private_key: String,
}
impl Default for PeerSession {
    fn default() -> Self {
        Self {
            session: None,
            library: None,
            client: None,
            identity: None,
            artwork_cursor: PageCursor::default(),
            last_used: std_time::Instant::now(),
            advertised_level: None,
            push_forbidden: false,
            direction: SessionDirection::Both,
            read_only_logged: false,
        }
    }
}

pub async fn run(
    global: Weak<NodeContext>,
    notify: Arc<dyn Fn(Uuid) + Send + Sync>,
    own_fingerprint: String,
    private_key: String,
    cancel: CancellationToken,
) {
    let locks: ReplicaLocks = Arc::default();
    let credentials = LocalCredentials {
        fingerprint: own_fingerprint,
        private_key,
    };
    let metadata = run_loop(
        global.clone(),
        notify.clone(),
        credentials.clone(),
        cancel.clone(),
        true,
        locks.clone(),
    );
    let audio = run_loop(
        global.clone(),
        notify.clone(),
        credentials,
        cancel.clone(),
        false,
        locks,
    );
    tokio::join!(
        join_workers(metadata, audio),
        verify_managed_audio(global.clone(), notify.clone(), cancel.clone()),
        maintain_metadata(global.clone(), cancel.clone()),
        run_share_worker(
            global,
            notify,
            cancel,
            Arc::new(OpenDalShareStoreFactory),
            ShareWorkerTimers::default(),
        )
    );
}

/// A request to sync one share library now, with where its answer goes. The outer error is a
/// request that could not be run at all; the inner one is the pass failing.
type ShareSyncRequest = (Uuid, oneshot::Sender<Result<Result<(), ShareSyncFailure>>>);

/// Requests for a manual share sync. They are queued on the node and not on the worker, so a
/// request made while the worker restarts is run by the next worker.
pub struct ShareSyncRequests {
    sender: mpsc::UnboundedSender<ShareSyncRequest>,
    receiver: Arc<Mutex<mpsc::UnboundedReceiver<ShareSyncRequest>>>,
}

impl Default for ShareSyncRequests {
    fn default() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            sender,
            receiver: Arc::new(Mutex::new(receiver)),
        }
    }
}

impl ShareSyncRequests {
    /// Sync a library with its shared folder and wait for the pass to end, or for `shutdown`:
    /// a request still queued when the node stops is never taken by a worker.
    pub async fn sync(
        &self,
        library_id: Uuid,
        shutdown: &CancellationToken,
    ) -> Result<Result<(), ShareSyncFailure>> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send((library_id, reply))
            .map_err(|_| anyhow::anyhow!("The share sync request queue is closed"))?;
        tokio::select! {
            answer = answer => {
                answer.context("The sync worker stopped before the share sync ended")?
            }
            _ = shutdown.cancelled() => {
                Err(anyhow::anyhow!("The node stopped before the share sync ended"))
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TransientFailureState {
    consecutive: u32,
    first_failure_at: Instant,
    reported: bool,
}

#[derive(Default)]
struct ShareWorkerState {
    sessions: HashMap<Uuid, ShareStoreSession>,
    head_caches: HashMap<Uuid, ShareHeadCache>,
    retry: HashMap<Uuid, (Duration, Instant)>,
    transient_failures: HashMap<Uuid, TransientFailureState>,
    schedules: HashMap<Uuid, ShareSchedule>,
}

impl ShareWorkerState {
    fn forget(&mut self, id: Uuid) {
        self.sessions.remove(&id);
        self.head_caches.remove(&id);
        self.retry.remove(&id);
        self.transient_failures.remove(&id);
        self.schedules.remove(&id);
    }

    fn retain(&mut self, ids: &[Uuid]) {
        self.sessions.retain(|id, _| ids.contains(id));
        self.head_caches.retain(|id, _| ids.contains(id));
        self.retry.retain(|id, _| ids.contains(id));
        self.transient_failures.retain(|id, _| ids.contains(id));
        self.schedules.retain(|id, _| ids.contains(id));
    }

    fn in_backoff(&self, id: Uuid) -> bool {
        self.retry
            .get(&id)
            .is_some_and(|(_, due)| *due > Instant::now())
    }

    fn record_failure(&mut self, id: Uuid) {
        let previous = self.retry.get(&id).map(|(delay, _)| *delay);
        let (wait, next_delay) = next_share_backoff(previous);
        self.retry.insert(id, (next_delay, Instant::now() + wait));
    }

    /// Clear only transient failure debounce state without dropping retry backoff.
    /// Returns `true` if a transient unavailability error had previously been broadcast to the UI.
    fn clear_transient_failures(&mut self, id: Uuid) -> bool {
        self.transient_failures
            .remove(&id)
            .is_some_and(|entry| entry.reported)
    }

    /// Clear retry and transient failure state after a healthy pass.
    /// Returns `true` if a transient unavailability error had previously been broadcast to the UI.
    fn clear_failures(&mut self, id: Uuid) -> bool {
        self.retry.remove(&id);
        self.clear_transient_failures(id)
    }

    fn should_broadcast_failure(
        &mut self,
        id: Uuid,
        failure: ShareSyncFailure,
        threshold: u32,
    ) -> bool {
        if failure != ShareSyncFailure::StoreUnavailable {
            self.transient_failures.remove(&id);
            return true;
        }
        let threshold = threshold.max(1);
        let entry = self
            .transient_failures
            .entry(id)
            .or_insert_with(|| TransientFailureState {
                consecutive: 0,
                first_failure_at: Instant::now(),
                reported: false,
            });
        entry.consecutive = entry.consecutive.saturating_add(1);
        if entry.consecutive >= threshold {
            entry.reported = true;
            true
        } else {
            log::debug!(
                "Suppressing transient share unavailability for library {id} ({}/{threshold} consecutive failures over {:?})",
                entry.consecutive,
                entry.first_failure_at.elapsed()
            );
            false
        }
    }
}

/// One pass over one library. `None` means it is not a library stored in a shared folder on
/// this node; otherwise whether the pass pulled or pushed anything.
///
/// With `force`, the pass pulls and pushes whatever the schedule says. The caller decides
/// whether a backoff holds the pass back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SharePassOutcome {
    NotInShare,
    Deferred,
    LocalError,
    Cancelled,
    Retryable,
    Completed(bool),
}

#[allow(clippy::too_many_arguments)]
async fn share_library_pass(
    global: &Arc<NodeContext>,
    id: Uuid,
    registry: Option<&LibraryRegistry>,
    state: &mut ShareWorkerState,
    factory: &dyn ShareStoreFactory,
    timers: &ShareWorkerTimers,
    notify: &Arc<dyn Fn(Uuid) + Send + Sync>,
    force: bool,
) -> Result<SharePassOutcome, ShareSyncFailure> {
    // Asked of the registry before acquiring, so that this worker never opens a library that
    // is not stored in a shared folder.
    let in_share = match registry {
        Some(registry) => registry
            .catalog(id)
            .is_ok_and(|record| matches!(record.catalog, CatalogPlacement::InShare(_))),
        None => {
            let loaded = match global.library_pool.registry().await {
                Ok(registry) => registry,
                Err(error) => {
                    log::warn!(
                        "Could not read local library registry for share sync {id}: {error:#}"
                    );
                    state.record_failure(id);
                    return Ok(SharePassOutcome::LocalError);
                }
            };
            loaded
                .catalog(id)
                .is_ok_and(|record| matches!(record.catalog, CatalogPlacement::InShare(_)))
        }
    };
    if !in_share {
        state.forget(id);
        return Ok(SharePassOutcome::NotInShare);
    }
    if global.library_pool.is_scanning(id) {
        log::debug!("Deferring share sync for library {id} while scan is active");
        return Ok(SharePassOutcome::Deferred);
    }
    let library = match global.library_pool.acquire_served_background(id).await {
        Ok(Some(library)) => library,
        Ok(None) => {
            state.forget(id);
            return Ok(SharePassOutcome::NotInShare);
        }
        Err(error) => {
            log::warn!("Could not acquire local library {id} for share sync: {error:#}");
            state.record_failure(id);
            return Ok(SharePassOutcome::LocalError);
        }
    };
    let cache_path = PathBuf::from(global.config_path.as_str())
        .join("share-cache")
        .join(id.to_string());
    let prefix = library
        .library_sync
        .share_prefix(cache_path.clone())
        .await
        .map_err(|error| {
            log::warn!("Could not resolve share prefix for library {id}: {error:#}");
            ShareSyncFailure::ProbeFailed
        })?;
    if let Entry::Vacant(entry) = state.sessions.entry(id) {
        let session = factory
            .open(&library.descriptor, &prefix, &global.credentials)
            .await?;
        entry.insert(session);
    }
    let session = state
        .sessions
        .get(&id)
        .cloned()
        .ok_or(ShareSyncFailure::ProbeFailed)?;
    let pending = match library
        .library_sync
        .share_pending_changes(cache_path.clone())
        .await
    {
        Ok(pending) => pending,
        Err(error) => {
            log::warn!("Could not read local pending share changes for library {id}: {error:#}");
            state.record_failure(id);
            return Ok(SharePassOutcome::LocalError);
        }
    };
    let schedule = state.schedules.entry(id).or_default();
    let now = Instant::now();
    if let Some(pending) = pending {
        if schedule.observed_head != Some(pending.journal_head) {
            schedule.observed_head = Some(pending.journal_head);
            schedule.last_change = Some(now);
        }
        schedule.pending_change = Some(pending.change);
    }
    let foreground = global
        .current_ui()
        .await
        .ok()
        .and_then(|params| params.library_id)
        == Some(id);
    let poll_interval = if foreground {
        timers.foreground_pull
    } else {
        timers.background_pull
    };
    let pull_due = force
        || schedule
            .last_pull
            .is_none_or(|last| last.elapsed() >= poll_interval);
    let push_due = force
        || schedule.last_pull.is_none()
        || schedule.last_push.elapsed() >= timers.idle_push
        || pending.is_some_and(|_| match schedule.pending_change {
            Some(PendingShareChange::StatisticsOnly) => {
                schedule.last_push.elapsed() >= timers.statistics_push
            }
            Some(PendingShareChange::Content) => schedule
                .last_change
                .is_some_and(|last| last.elapsed() >= timers.push_debounce),
            None => false,
        });
    if !pull_due && !push_due {
        return Ok(SharePassOutcome::Completed(false));
    }
    let head_cache = state.head_caches.entry(id).or_default().clone();
    let pull_succeeded = AtomicBool::new(false);
    let pass_notify = pass_notification(global, &library, notify);
    let step = match share_sync_pass(
        &library.library_sync,
        library.library_id,
        cache_path,
        &session,
        if push_due {
            SharePass::PullAndPush
        } else {
            SharePass::PullOnly
        },
        Some(&head_cache),
        &pull_succeeded,
        || pass_notify(),
    )
    .await
    {
        Ok(step) => step,
        Err(failure) => {
            if matches!(
                failure,
                ShareSyncFailure::ShareChanged | ShareSyncFailure::SchemaMismatch
            ) {
                state.head_caches.remove(&id);
            }
            if pull_succeeded.load(Ordering::Acquire) {
                state.schedules.entry(id).or_default().last_pull = Some(now);
            }
            return Err(failure);
        }
    };
    let pulled = match step {
        ShareSyncStep::Completed { pulled } => pulled,
        ShareSyncStep::Retryable => {
            if pull_succeeded.load(Ordering::Acquire) {
                schedule.last_pull = Some(now);
            }
            return Ok(SharePassOutcome::Retryable);
        }
        ShareSyncStep::Cancelled => {
            if pull_succeeded.load(Ordering::Acquire) {
                schedule.last_pull = Some(now);
            }
            return Ok(SharePassOutcome::Cancelled);
        }
    };
    schedule.last_pull = Some(now);
    if push_due {
        schedule.last_push = now;
    }
    Ok(SharePassOutcome::Completed(pulled || push_due))
}

fn report_share_sync_success(global: &NodeContext, id: Uuid) {
    global.gui_broadcaster.broadcast(&LibrarySyncStatusUpdated {
        library_id: id.to_string(),
        share_failure: None,
    });
}

async fn run_share_worker(
    global: Weak<NodeContext>,
    notify: Arc<dyn Fn(Uuid) + Send + Sync>,
    cancel: CancellationToken,
    factory: Arc<dyn ShareStoreFactory>,
    timers: ShareWorkerTimers,
) {
    let (requests, mut registry_changes, library_opened, scan_finished) = match global.upgrade() {
        Some(global) => (
            global.share_sync_requests.receiver.clone(),
            global.library_pool.subscribe_registry_changes(),
            global.library_pool.library_opened_notify(),
            global.library_pool.scan_finished_notify(),
        ),
        None => return,
    };
    // Held for as long as this worker runs: a restarted worker takes the queue over only when
    // this one has ended.
    let mut requests = tokio::select! {
        _ = cancel.cancelled() => return,
        requests = requests.lock_owned() => requests,
    };
    let mut state = ShareWorkerState::default();
    let mut first_pass = true;
    let mut idle = false;
    loop {
        // Manual and scheduled passes are both run from this loop, one at a time, so they
        // never work on the same library at once.
        let request = if first_pass {
            first_pass = false;
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    flush_share_worker(&global, &state.sessions, &notify).await;
                    return;
                }
                Some(request) = requests.recv() => Some(request),
                _ = std_future::ready(()) => None,
            }
        } else {
            let wait = if idle {
                SHARE_IDLE_SAFETY_INTERVAL
            } else {
                timers.tick
            };
            tokio::select! {
                // A stop wins over a request that is ready at the same moment, so the worker
                // never starts opening a library for a pass it is about to abandon. A request
                // comes before the timer: when passes take longer than a tick, a timer is
                // always ready, and a request behind it would never be taken.
                biased;
                _ = cancel.cancelled() => {
                    flush_share_worker(&global, &state.sessions, &notify).await;
                    return;
                }
                Some(request) = requests.recv() => Some(request),
                changed = registry_changes.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    None
                }
                _ = library_opened.notified(), if idle => None,
                _ = scan_finished.notified() => None,
                _ = tokio_time::sleep(wait) => None,
            }
        };
        let Some(global) = global.upgrade() else {
            return;
        };
        if let Some((id, reply)) = request {
            let mut attempt = 0;
            let answer = loop {
                attempt += 1;
                let operation = share_library_pass(
                    &global, id, None, &mut state, &*factory, &timers, &notify, true,
                );
                let Some(result) = select_share_cancellation(cancel.clone(), operation).await
                else {
                    return;
                };
                match result {
                    Ok(SharePassOutcome::Completed(did_work)) => {
                        let recovered = state.clear_failures(id);
                        if did_work || recovered {
                            report_share_sync_success(&global, id);
                        }
                        break Ok(Ok(()));
                    }
                    Ok(SharePassOutcome::Deferred | SharePassOutcome::Cancelled) => {
                        break Ok(Ok(()));
                    }
                    Ok(SharePassOutcome::Retryable) => {
                        if attempt < MAX_MANUAL_RETRYABLE_ATTEMPTS {
                            log::debug!(
                                "Retrying manual share sync for {id} after Retryable outcome (attempt {attempt}/{MAX_MANUAL_RETRYABLE_ATTEMPTS})"
                            );
                            continue;
                        }
                        state.record_failure(id);
                        break Ok(Err(ShareSyncFailure::StoreUnavailable));
                    }
                    Ok(SharePassOutcome::LocalError) => {
                        break Err(anyhow::anyhow!(
                            "share sync failed due to a local database or library registry error"
                        ));
                    }
                    Ok(SharePassOutcome::NotInShare) => {
                        if state.clear_failures(id) {
                            report_share_sync_success(&global, id);
                        }
                        break Err(ExpectedRequestError::invalid_input(
                            "the library is not stored in a shared folder",
                        )
                        .into());
                    }
                    // The answer is the report, so the failure is not broadcast as well: the UI
                    // would show it twice.
                    Err(failure) => {
                        if failure != ShareSyncFailure::StoreUnavailable {
                            state.transient_failures.remove(&id);
                        }
                        state.record_failure(id);
                        break Ok(Err(failure));
                    }
                }
            };
            // The requester may have stopped waiting.
            let _ = reply.send(answer);
            continue;
        }
        let registry = match global.library_pool.registry().await {
            Ok(registry) => registry,
            Err(error) => {
                log::warn!("Could not discover share libraries: {error:#}");
                idle = false;
                continue;
            }
        };
        let mut served: Vec<_> = registry
            .catalogs()
            .filter_map(LibraryRecord::catalog_library_id)
            .collect();
        for id in global.library_pool.ui_library_ids().await {
            if !served.contains(&id) {
                served.push(id);
            }
        }
        // State is kept for every served library, not only the scheduled ones, so that
        // switching automatic sync off does not drop open store sessions.
        state.retain(&served);
        let scheduled = scheduled_share_libraries(&global, served).await;
        let has_share_library = scheduled.iter().any(|id| {
            registry
                .catalog(*id)
                .is_ok_and(|record| matches!(record.catalog, CatalogPlacement::InShare(_)))
        });
        idle = !has_share_library;
        for id in scheduled {
            if state.in_backoff(id) {
                continue;
            }
            let operation = share_library_pass(
                &global,
                id,
                Some(&registry),
                &mut state,
                &*factory,
                &timers,
                &notify,
                false,
            );
            let Some(result) = select_share_cancellation(cancel.clone(), operation).await else {
                return;
            };
            match result {
                Ok(SharePassOutcome::Completed(did_work)) => {
                    let recovered = state.clear_failures(id);
                    if did_work || recovered {
                        report_share_sync_success(&global, id);
                    }
                }
                Ok(SharePassOutcome::NotInShare) => {
                    if state.clear_failures(id) {
                        report_share_sync_success(&global, id);
                    }
                }
                Ok(SharePassOutcome::Retryable) => {
                    if state.clear_transient_failures(id) {
                        report_share_sync_success(&global, id);
                    }
                    state.record_failure(id);
                }
                Ok(
                    SharePassOutcome::Cancelled
                    | SharePassOutcome::Deferred
                    | SharePassOutcome::LocalError,
                ) => {}
                Err(failure) => {
                    state.record_failure(id);
                    if state.should_broadcast_failure(
                        id,
                        failure,
                        timers.transient_failure_threshold,
                    ) {
                        global.gui_broadcaster.broadcast(&LibrarySyncStatusUpdated {
                            library_id: id.to_string(),
                            share_failure: Some(failure),
                        });
                    }
                }
            }
        }
    }
}

/// The libraries a scheduled share pass works on: every served one while automatic share sync
/// is on, and only the ones open in the UI while it is off.
async fn scheduled_share_libraries(global: &NodeContext, served: Vec<Uuid>) -> Vec<Uuid> {
    if global.sync_settings.read().await.auto_share_sync {
        served
    } else {
        global.library_pool.ui_library_ids().await
    }
}

async fn flush_share_worker(
    global: &Weak<NodeContext>,
    sessions: &HashMap<Uuid, ShareStoreSession>,
    notify: &Arc<dyn Fn(Uuid) + Send + Sync>,
) {
    let Some(global) = global.upgrade() else {
        return;
    };
    let Ok(served) = global.library_pool.served_library_ids().await else {
        return;
    };
    // The last publication is a scheduled pass like any other: a library that was only synced
    // on request keeps its store session, and must not be published without one.
    for id in scheduled_share_libraries(&global, served).await {
        let Some(session) = sessions.get(&id) else {
            continue;
        };
        let Ok(Some(library)) = global.library_pool.acquire_served_background(id).await else {
            continue;
        };
        if !matches!(library.descriptor.catalog, CatalogPlacement::InShare(_)) {
            continue;
        }
        let cache_path = PathBuf::from(global.config_path.as_str())
            .join("share-cache")
            .join(id.to_string());
        let pass_notify = pass_notification(&global, &library, notify);
        let pull_succeeded = AtomicBool::new(false);
        if let Err(error) = share_sync_pass(
            &library.library_sync,
            library.library_id,
            cache_path,
            session,
            SharePass::PullAndPush,
            None,
            &pull_succeeded,
            || pass_notify(),
        )
        .await
        {
            log::warn!("Final share publication failed: {error:?}");
        }
    }
}

fn share_pull_failure(error: SharePullError) -> ShareSyncFailure {
    log::warn!("Share pull failed: {error}");
    match error {
        SharePullError::ShareChanged => ShareSyncFailure::ShareChanged,
        SharePullError::SchemaMismatch { .. } => ShareSyncFailure::SchemaMismatch,
        SharePullError::ReadOnly => ShareSyncFailure::ReadOnlyShare,
        SharePullError::CredentialsRejected => ShareSyncFailure::CredentialsRejected,
        SharePullError::MissingObject(_) => ShareSyncFailure::ObjectMissing,
        SharePullError::Transient(_) | SharePullError::Store(_) => {
            ShareSyncFailure::StoreUnavailable
        }
        SharePullError::Invalid(_) | SharePullError::Cancelled => ShareSyncFailure::ProbeFailed,
    }
}

fn share_push_failure(error: SharePushError) -> ShareSyncFailure {
    log::warn!("Share push failed: {error}");
    match error {
        SharePushError::ShareChanged => ShareSyncFailure::ShareChanged,
        SharePushError::SchemaMismatch { .. } => ShareSyncFailure::SchemaMismatch,
        SharePushError::ReadOnly => ShareSyncFailure::ReadOnlyShare,
        SharePushError::CredentialsRejected => ShareSyncFailure::CredentialsRejected,
        SharePushError::MissingObject => ShareSyncFailure::ObjectMissing,
        SharePushError::Transient(_) | SharePushError::Failed(_) => {
            ShareSyncFailure::StoreUnavailable
        }
        SharePushError::NeedsBase | SharePushError::StaleHead | SharePushError::Cancelled => {
            ShareSyncFailure::ProbeFailed
        }
    }
}

#[cfg(test)]
#[path = "sync_worker_tests.rs"]
pub(super) mod share_worker_tests;

async fn served_libraries(global: &NodeContext) -> Option<Vec<Uuid>> {
    match global.library_pool.served_library_ids().await {
        Ok(ids) => Some(ids),
        Err(error) => {
            log::warn!("Could not load the served libraries: {error:#}");
            None
        }
    }
}

/// The libraries this node syncs with paired devices on its own: every served library, or
/// only the ones open in the UI while automatic device sync is off.
async fn device_sync_libraries(global: &NodeContext) -> Option<Vec<Uuid>> {
    if global.sync_settings.read().await.auto_device_sync {
        served_libraries(global).await
    } else {
        Some(global.library_pool.ui_library_ids().await)
    }
}

async fn maintain_metadata(global: Weak<NodeContext>, cancel: tokio_util_sync::CancellationToken) {
    let (mut registry_changes, library_opened) = match global.upgrade() {
        Some(global) => (
            global.library_pool.subscribe_registry_changes(),
            global.library_pool.library_opened_notify(),
        ),
        None => return,
    };
    let mut maintenance = HashMap::<Uuid, Maintenance>::new();
    let mut integrity = HashMap::<Uuid, BodyIntegritySweep>::new();
    // Full-body verification is a backstop behind the cheap identity check, so it
    // rotates slowly instead of reading every library's artwork on every tick.
    let mut ticks_until_sweep = 2u32;
    let mut first_pass = true;
    let mut had_open = true;
    loop {
        if first_pass {
            first_pass = false;
            if cancel.is_cancelled() {
                return;
            }
        } else {
            let wait = if had_open {
                Duration::from_secs(30)
            } else {
                METADATA_IDLE_SAFETY_INTERVAL
            };
            tokio::select! {
                _ = cancel.cancelled() => return,
                changed = registry_changes.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                _ = library_opened.notified(), if !had_open => {}
                _ = tokio_time::sleep(wait) => {}
            }
        }
        ticks_until_sweep = ticks_until_sweep.saturating_sub(1);
        let sweep_due = ticks_until_sweep == 0;
        if sweep_due {
            ticks_until_sweep = 2;
        }
        let Some(global) = global.upgrade() else {
            return;
        };
        let Some(ids) = served_libraries(&global).await else {
            had_open = false;
            continue;
        };
        // Kept for every served library, so that a library closing does not reset its pass.
        maintenance.retain(|id, _| ids.contains(id));
        integrity.retain(|id, _| ids.contains(id));
        let mut any_open = false;
        for id in ids {
            // Maintenance alone is no reason to open a library, or to keep one open.
            let library = tokio::select! {
                _ = cancel.cancelled() => return,
                library = global.library_pool.acquire_open_background(id) => library,
            };
            let Some(library) = library else {
                continue;
            };
            any_open = true;
            let state = maintenance.entry(id).or_default();
            let mut worked = true;
            let mut did_work = false;
            for _ in 0..32 {
                if !worked {
                    break;
                }
                let result = tokio::select! {
                    _ = cancel.cancelled() => return,
                    result = library.library_sync.maintain(state) => result,
                };
                match result {
                    Ok(pending) => {
                        worked = pending;
                        did_work |= pending;
                    }
                    Err(error) => {
                        log::warn!("Metadata maintenance failed: {error:#}");
                        break;
                    }
                }
                if worked {
                    if let Err(error) = clean_local_orphans(&library.main_db).await {
                        log::warn!("Local metadata cleanup failed: {error:#}");
                        break;
                    }
                    task::yield_now().await;
                }
            }
            if !did_work
                && sweep_due
                && let Err(error) = clean_local_orphans(&library.main_db).await
            {
                log::warn!("Local metadata cleanup failed: {error:#}");
            }
            if sweep_due {
                let sweep = integrity.entry(id).or_default();
                let result = tokio::select! {
                    _ = cancel.cancelled() => return,
                    result = sweep.step(&library.main_db, 16 * 1024 * 1024) => result,
                };
                match result {
                    Ok(step) => {
                        for failed in step.failed {
                            log::warn!(
                                "Artwork {failed} failed integrity verification; queued for refetch"
                            );
                        }
                    }
                    Err(error) => log::warn!("Artwork integrity sweep failed: {error:#}"),
                }
            }
        }
        had_open = any_open;
    }
}

fn pass_notification(
    global: &Arc<NodeContext>,
    library: &LibraryHandle,
    ui_notify: &Arc<dyn Fn(Uuid) + Send + Sync>,
) -> Arc<dyn Fn() + Send + Sync> {
    let weak = Arc::downgrade(global);
    let library_id = library.library_id;
    let ui_notify = ui_notify.clone();
    let fallback = library_notification(global, library);
    Arc::new(move || {
        let Some(node) = weak.upgrade() else {
            return;
        };
        let ui_notify = ui_notify.clone();
        let fallback = fallback.clone();
        tokio::spawn(async move {
            if node
                .current_ui()
                .await
                .ok()
                .and_then(|params| params.library_id)
                == Some(library_id)
            {
                ui_notify(library_id);
            } else {
                fallback();
            }
        });
    })
}

const MANAGED_AUDIO_CYCLE_COOLDOWN: Duration = Duration::from_secs(300);
const MANAGED_AUDIO_IDLE_POLL: Duration = if cfg!(any(target_os = "android", target_os = "ios")) {
    Duration::from_secs(120)
} else {
    Duration::from_secs(30)
};
const MANAGED_AUDIO_ACTIVE_POLL: Duration = Duration::from_secs(1);

async fn verify_managed_audio(
    global: Weak<NodeContext>,
    notify: Arc<dyn Fn(Uuid) + Send + Sync>,
    cancel: tokio_util_sync::CancellationToken,
) {
    let (mut registry_changes, library_opened) = match global.upgrade() {
        Some(global) => (
            global.library_pool.subscribe_registry_changes(),
            global.library_pool.library_opened_notify(),
        ),
        None => return,
    };
    let mut verifiers = HashMap::<Uuid, ManagedAudioVerifier>::new();
    let mut cooldown_until = HashMap::<Uuid, Instant>::new();
    let mut next_delay = MANAGED_AUDIO_ACTIVE_POLL;
    let mut idle_wait = false;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            changed = registry_changes.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            _ = library_opened.notified(), if idle_wait => {}
            _ = tokio_time::sleep(next_delay) => {}
        }
        let Some(global) = global.upgrade() else {
            return;
        };
        let Some(ids) = served_libraries(&global).await else {
            next_delay = MANAGED_AUDIO_CYCLE_COOLDOWN;
            idle_wait = true;
            continue;
        };
        // Kept for every served library, so that a library closing does not reset its pass.
        verifiers.retain(|id, _| ids.contains(id));
        cooldown_until.retain(|id, _| ids.contains(id));
        let now = Instant::now();
        let mut any_active = false;
        let mut any_open = false;
        for id in ids {
            if cooldown_until
                .get(&id)
                .is_some_and(|deadline| *deadline > now)
            {
                any_open = true;
                continue;
            }
            let result = async {
                // Verification alone is no reason to open a library, or to keep one open.
                let Some(library) = global.library_pool.acquire_open_background(id).await else {
                    return Ok(None);
                };
                let step = verifiers
                    .entry(id)
                    .or_default()
                    .step(
                        &library.main_db,
                        &library.fsio,
                        Path::new(&library.media_root),
                        4 * 1024 * 1024,
                    )
                    .await?;
                if step.invalidated {
                    (pass_notification(&global, &library, &notify))();
                }
                Ok::<_, anyhow::Error>(Some(step))
            };
            let result = tokio::select! {
                _ = cancel.cancelled() => return,
                result = result => result,
            };
            match result {
                Ok(Some(step)) => {
                    any_open = true;
                    if step.cycle_complete {
                        cooldown_until.insert(id, Instant::now() + MANAGED_AUDIO_CYCLE_COOLDOWN);
                    } else {
                        any_active = true;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    any_open = true;
                    log::warn!("Managed audio verification failed: {error:#}");
                }
            }
        }
        if any_active {
            next_delay = MANAGED_AUDIO_ACTIVE_POLL;
            idle_wait = false;
        } else if !any_open {
            next_delay = MANAGED_AUDIO_CYCLE_COOLDOWN;
            idle_wait = true;
        } else {
            let now = Instant::now();
            next_delay = cooldown_until
                .values()
                .filter_map(|deadline| deadline.checked_duration_since(now))
                .min()
                .unwrap_or(MANAGED_AUDIO_IDLE_POLL);
            idle_wait = true;
        }
    }
}

async fn join_workers<M, A>(metadata: M, audio: A)
where
    M: std_future::Future<Output = ()>,
    A: std_future::Future<Output = ()>,
{
    tokio::join!(metadata, audio);
}

fn publish_peer_metadata_status(global: &NodeContext, key: &PeerLibraryKey, retrying: bool) {
    global
        .gui_broadcaster
        .broadcast(&PeerMetadataSyncStatusUpdated {
            library_id: key.1.to_string(),
            owner_fingerprint: key.0.clone(),
            retrying,
        });
}

/// Publishes the worker's lifetime even when the scheduler aborts the pass.
struct PeerMetadataActivity<'a> {
    global: &'a NodeContext,
    library_id: Uuid,
}

impl<'a> PeerMetadataActivity<'a> {
    fn start(global: &'a NodeContext, library_id: Uuid) -> Self {
        let activity = Self { global, library_id };
        activity.publish(true);
        activity
    }

    fn publish(&self, active: bool) {
        self.global
            .gui_broadcaster
            .broadcast(&PeerMetadataSyncActivityChanged {
                library_id: self.library_id.to_string(),
                active,
            });
    }
}

impl Drop for PeerMetadataActivity<'_> {
    fn drop(&mut self) {
        self.publish(false);
    }
}

fn publish_peer_metadata_progress(
    global: &NodeContext,
    key: &PeerLibraryKey,
    work: protocol::ReconcileWork,
) {
    // Nothing has been measured yet: an idle or journal-only pass must not
    // report a fabricated 0/0.
    if work.total.is_none() && work.applied == 0 {
        return;
    }
    global
        .gui_broadcaster
        .broadcast(&PeerMetadataSyncProgressUpdated {
            library_id: key.1.to_string(),
            owner_fingerprint: key.0.clone(),
            applied: work.applied,
            total: work.total,
        });
}

async fn run_loop(
    global: Weak<NodeContext>,
    notify: Arc<dyn Fn(Uuid) + Send + Sync>,
    credentials: LocalCredentials,
    cancel: tokio_util_sync::CancellationToken,
    metadata: bool,
    locks: ReplicaLocks,
) {
    let downloads = Arc::new(Mutex::new(HashMap::<
        PeerLibraryKey,
        Arc<Mutex<DownloadProgress>>,
    >::new()));
    let retrying = Arc::new(StdMutex::new(HashSet::<PeerLibraryKey>::new()));
    let discover = || async {
        let Some(global) = global.upgrade() else {
            return Some(Vec::new());
        };
        let ids = device_sync_libraries(&global).await?;
        let peers = peer_endpoints(&global, &credentials.fingerprint).await;
        if metadata {
            let owners: HashSet<_> = peers.iter().map(|hosts| &hosts[0].fingerprint).collect();
            retrying.lock().unwrap().retain(|key| {
                let eligible = owners.contains(&key.0) && ids.contains(&key.1);
                if !eligible {
                    publish_peer_metadata_status(&global, key, false);
                }
                eligible
            });
        } else {
            let fingerprints: HashSet<_> =
                peers.iter().map(|hosts| &hosts[0].fingerprint).collect();
            downloads.lock().await.retain(|(fingerprint, id), _| {
                ids.contains(id) && fingerprints.contains(fingerprint)
            });
        }
        Some(
            ids.into_iter()
                .flat_map(|id| peers.iter().cloned().map(move |hosts| (id, hosts)))
                .collect(),
        )
    };
    let work = |(id, hosts): (Uuid, Vec<PeerEndpoint>)| {
        let global = global.clone();
        let notify = notify.clone();
        let credentials = credentials.clone();
        let cancel = cancel.clone();
        let locks = locks.clone();
        let downloads = downloads.clone();
        let retrying = retrying.clone();
        async move {
            let key = (hosts[0].fingerprint.clone(), id);
            let Some(global) = global.upgrade() else {
                return (key, Duration::from_secs(30), false);
            };
            let library_cancel = global.sync_library_token(id).await;
            let library = tokio::select! {
                _ = cancel.cancelled() => return (key, Duration::from_secs(30), false),
                _ = library_cancel.cancelled() => return (key, Duration::from_secs(30), false),
                library = global.library_pool.acquire_served_background(id) => library,
            };
            let library = match library {
                Ok(Some(library)) => library,
                Ok(None) => return (key, Duration::from_secs(30), true),
                Err(error) => {
                    log::warn!("Could not acquire background library: {error:#}");
                    return (key, Duration::from_secs(30), true);
                }
            };
            let notify = pass_notification(&global, &library, &notify);
            // Keep the sweep in the map while the pass runs so cancellation and
            // endpoint failures release the guard without discarding progress.
            let progress = if metadata {
                Arc::default()
            } else {
                downloads
                    .lock()
                    .await
                    .entry(key.clone())
                    .or_default()
                    .clone()
            };
            let mut download_progress = progress.lock().await;
            let replica_metadata = metadata
                && matches!(
                    &library.descriptor.protocol,
                    ProtocolAdapter::RuneForward {
                        owner_fingerprint,
                        mode: RuneForwardMode::Replica { .. },
                    } if owner_fingerprint == &key.0
                );
            // Only the owner pass imports a remote Rune catalog. Keep its
            // notification lifecycle independent of the retry state.
            let _activity = replica_metadata.then(|| PeerMetadataActivity::start(&global, id));
            let mut failed = false;
            for endpoint in hosts {
                let mut revoked = false;
                let result = tokio::select! {
                    _ = cancel.cancelled() => return (key, Duration::from_secs(30), false),
                    _ = library_cancel.cancelled() => {
                        locks.lock().await.remove(&key);
                        if !metadata {
                            downloads.lock().await.remove(&key);
                        }
                        return (key, Duration::from_secs(30), false);
                    },
                    _ = wait_for_revocation(Arc::downgrade(&global), &endpoint.fingerprint, &endpoint.trusted_host) => {
                        revoked = true;
                        Err(anyhow::anyhow!("peer permission revoked"))
                    },
                    result = async {
                        let outer_deadline =
                            metadata.then(|| tokio_time::Instant::now() + Duration::from_secs(60));
                        let options = PassOptions {
                            credentials: &credentials,
                            metadata,
                            outer_deadline,
                            replica: replica_metadata,
                            locks: &locks,
                            cancel: &cancel,
                            download_progress: &mut download_progress,
                        };
                        let operation = sync_one(&global, &library, &notify, &endpoint, options);
                        if metadata {
                            // The coordinator yields on its own bounded time slice
                            // well before this outer guard; if the guard still fires,
                            // resume the preserved session on the next sweep instead
                            // of failing a healthy large-library sync.
                            metadata_pass_bounded(Duration::from_secs(60), operation).await
                        } else {
                            operation.await
                        }
                    } => result,
                };
                match classify_peer_pass(result) {
                    Ok(complete) => {
                        if !metadata && complete == PeerPass::Complete {
                            downloads.lock().await.remove(&key);
                        }
                        if replica_metadata && complete == PeerPass::Complete {
                            retrying.lock().unwrap().remove(&key);
                            publish_peer_metadata_status(&global, &key, false);
                        }
                        return (key, complete.retry_delay(), false);
                    }
                    Err(error) => {
                        failed |= !revoked;
                        log::warn!(
                            "Background {} with paired device failed: {error:#}",
                            if metadata {
                                "metadata synchronization"
                            } else {
                                "audio download"
                            }
                        );
                    }
                }
            }
            if replica_metadata && failed {
                let first_failure = {
                    let mut retrying = retrying.lock().unwrap();
                    let inserted = retrying.insert(key.clone());
                    if inserted {
                        publish_peer_metadata_status(&global, &key, true);
                    }
                    inserted
                };
                if first_failure
                    && let Err(error) = insert_log(
                        &*library.main_db,
                        LogLevel::Warning,
                        "Peer library synchronization".to_owned(),
                        "Metadata synchronization with the paired device failed. Rune will retry."
                            .to_owned(),
                    )
                    .await
                {
                    log::warn!("Could not log the paired library metadata retry: {error:#}");
                }
            }
            (key, Duration::from_secs(30), true)
        }
    };
    let wake = Arc::new(tokio_sync::Notify::new());
    let wake_task = if let Some(node) = global.upgrade() {
        let mut registry_changes = node.library_pool.subscribe_registry_changes();
        let mut permission_changes = node.permission_manager.read().await.changes();
        let mut policy_changes = node.access_policy.changes();
        let wake = Arc::clone(&wake);
        let cancel = cancel.clone();
        Some(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    res = registry_changes.changed() => {
                        if res.is_err() { return; }
                        wake.notify_one();
                    }
                    res = permission_changes.changed() => {
                        if res.is_err() { return; }
                        wake.notify_one();
                    }
                    res = policy_changes.changed() => {
                        if res.is_err() { return; }
                        wake.notify_one();
                    }
                }
            }
        }))
    } else {
        None
    };
    schedule_peers_with_wake(
        discover,
        work,
        |(id, hosts)| (hosts[0].fingerprint.clone(), *id),
        if metadata { PEER_CONCURRENCY } else { 1 },
        cancel.clone(),
        Some(wake),
        || async {
            if metadata {
                let Some(global) = global.upgrade() else {
                    return;
                };
                let Some(ids) = device_sync_libraries(&global).await else {
                    return;
                };
                locks.lock().await.retain(|(_, id), entry| {
                    ids.contains(id)
                        && (Arc::strong_count(entry) > 1
                            || entry.try_lock().map_or(true, |state| {
                                state.last_used.elapsed() < Duration::from_secs(900)
                            }))
                });
            }
        },
    )
    .await;
    if let Some(handle) = wake_task {
        handle.abort();
    }
    if let Some(global) = global.upgrade() {
        for key in retrying.lock().unwrap().drain() {
            publish_peer_metadata_status(&global, &key, false);
        }
    }
}

type PeerWorkResult<Q> = (Q, Duration, bool);
type PeerTaskResult<Q> = (Q, Result<PeerWorkResult<Q>, Aborted>);

#[cfg(test)]
async fn schedule_peers<P, Q, D, DF, W, WF, K, C, CF>(
    discover: D,
    work: W,
    key: K,
    limit: usize,
    cancel: tokio_util_sync::CancellationToken,
    cleanup: C,
) where
    D: Fn() -> DF,
    DF: Future<Output = Option<Vec<P>>>,
    W: Fn(P) -> WF,
    WF: Future<Output = PeerWorkResult<Q>> + Send + 'static,
    K: Fn(&P) -> Q,
    Q: Clone + Eq + Hash + Send + 'static,
    C: Fn() -> CF,
    CF: Future<Output = ()>,
{
    schedule_peers_with_wake(discover, work, key, limit, cancel, None, cleanup).await;
}

async fn schedule_peers_with_wake<P, Q, D, DF, W, WF, K, C, CF>(
    discover: D,
    work: W,
    key: K,
    limit: usize,
    cancel: tokio_util_sync::CancellationToken,
    wake: Option<Arc<tokio_sync::Notify>>,
    cleanup: C,
) where
    D: Fn() -> DF,
    DF: Future<Output = Option<Vec<P>>>,
    W: Fn(P) -> WF,
    WF: Future<Output = PeerWorkResult<Q>> + Send + 'static,
    K: Fn(&P) -> Q,
    Q: Clone + Eq + Hash + Send + 'static,
    C: Fn() -> CF,
    CF: Future<Output = ()>,
{
    let mut due = HashMap::<Q, Instant>::new();
    let mut backoff = HashMap::<Q, PeerFailureBackoff>::new();
    let mut running = HashMap::<Q, AbortHandle>::new();
    // Discovery and cleanup may await locks held by an in-flight peer pass.
    let mut tasks: JoinSet<PeerTaskResult<Q>> = JoinSet::new();
    let mut next_due: Option<Instant> = None;
    let mut first_pass = true;
    let mut discovery_retry_delay: Option<Duration> = None;
    loop {
        let mut should_cleanup = first_pass;
        if first_pass {
            first_pass = false;
            if cancel.is_cancelled() {
                tasks.shutdown().await;
                return;
            }
        } else {
            let sleep_deadline = if !tasks.is_empty() {
                let safety = Instant::now() + PEER_ACTIVE_DISCOVERY_INTERVAL;
                next_due.map_or(safety, |deadline| deadline.min(safety))
            } else if let Some(retry_delay) = discovery_retry_delay {
                let retry_deadline = Instant::now() + retry_delay;
                next_due.map_or(retry_deadline, |deadline| deadline.min(retry_deadline))
            } else {
                let safety = Instant::now() + PEER_IDLE_SAFETY_INTERVAL;
                next_due.map_or(safety, |deadline| deadline.min(safety))
            };
            tokio::select! {
                _ = cancel.cancelled() => {
                    tasks.shutdown().await;
                    return;
                },
                _ = tokio_time::sleep_until(sleep_deadline) => {},
                _ = async {
                    match &wake {
                        Some(notify) => notify.notified().await,
                        None => std_future::pending().await,
                    }
                } => {
                    should_cleanup = true;
                },
                Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                    should_cleanup = true;
                    let (key, result) = match result {
                        Ok(result) => result,
                        Err(error) => {
                            log::error!("Background peer task failed: {error}");
                            tasks.shutdown().await;
                            return;
                        }
                    };
                    running.remove(&key);
                    if let Ok((key, wait, failed)) = result {
                        let policy = backoff.entry(key.clone()).or_default();
                        let wait = if failed {
                            policy.next_failure_delay()
                        } else {
                            policy.reset();
                            wait
                        };
                        due.insert(key, Instant::now() + wait);
                    }
                }
            }
        }
        let peers = tokio::select! {
            _ = cancel.cancelled() => {
                tasks.shutdown().await;
                return;
            },
            peers = discover() => peers,
        };
        let Some(peers) = peers else {
            // A failed discovery does not invalidate the previous snapshot.
            next_due = None;
            discovery_retry_delay = Some(
                discovery_retry_delay.map_or(PEER_ACTIVE_DISCOVERY_INTERVAL, |delay| {
                    delay.saturating_mul(2).min(PEER_IDLE_SAFETY_INTERVAL)
                }),
            );
            continue;
        };
        discovery_retry_delay = None;
        let eligible: HashSet<_> = peers.iter().map(&key).collect();
        due.retain(|fingerprint, _| eligible.contains(fingerprint));
        backoff.retain(|fingerprint, _| eligible.contains(fingerprint));
        for (key, handle) in &running {
            if !eligible.contains(key) {
                handle.abort();
            }
        }
        for peer in peers {
            if tasks.len() >= limit {
                break;
            }
            let fingerprint = key(&peer);
            if !running.contains_key(&fingerprint)
                && due
                    .get(&fingerprint)
                    .is_none_or(|deadline| *deadline <= Instant::now())
            {
                let (handle, registration) = AbortHandle::new_pair();
                running.insert(fingerprint.clone(), handle);
                let future = work(peer);
                tasks.spawn(
                    async move { (fingerprint, Abortable::new(future, registration).await) },
                );
            }
        }
        next_due = if tasks.len() < limit {
            due.iter()
                .filter(|(fingerprint, deadline)| {
                    eligible.contains(*fingerprint)
                        && !running.contains_key(*fingerprint)
                        && **deadline > Instant::now()
                })
                .map(|(_, deadline)| *deadline)
                .min()
        } else {
            None
        };
        if should_cleanup {
            cleanup().await;
        }
    }
}

#[derive(Default)]
struct PeerFailureBackoff {
    next_delay: Option<Duration>,
}

impl PeerFailureBackoff {
    fn next_failure_delay(&mut self) -> Duration {
        let delay = self.next_delay.unwrap_or(PEER_RETRY_START);
        self.next_delay = Some(delay.saturating_mul(2).min(PEER_RETRY_CAP));
        delay
    }

    fn reset(&mut self) {
        self.next_delay = None;
    }
}

/// A trusted server is eligible for outbound calls unless this device holds it as an
/// unapproved client (`Pending` or `Blocked`). A peer that never registered here (`None`)
/// is eligible so one-way pairing works for sync, streaming, and remote control.
fn outbound_eligible(status: Option<UserStatus>) -> bool {
    matches!(status, None | Some(UserStatus::Approved))
}

/// Whether a peer may exchange `action`-direction changes of `library` with this node:
/// the library's authority always may; any other peer needs the matching grant here.
async fn peer_may_sync(
    global: &NodeContext,
    library: &LibraryHandle,
    fingerprint: &str,
    action: Action,
) -> bool {
    let is_authority = matches!(
        &library.descriptor.protocol,
        ProtocolAdapter::RuneForward { owner_fingerprint: authority, mode: RuneForwardMode::Replica { .. } } if authority == fingerprint
    );
    let peer = global
        .permission_manager
        .read()
        .await
        .verify_by_fingerprint(fingerprint)
        .await
        .map(|user| PeerIdentity {
            fingerprint: user.fingerprint,
            public_key: user.public_key,
        });
    is_authority || peer.is_some_and(|peer| global.access_policy.check(&peer, &action).is_ok())
}

/// Returns once the peer `fingerprint` is no longer approved here, or `host` is no longer one of
/// its trusted hosts. It follows the permission and trusted-host changes (as the websocket does
/// with the grants) instead of asking on a timer, so it ends the moment the change is made, and
/// when the node is gone.
pub(super) async fn wait_for_revocation(global: Weak<NodeContext>, fingerprint: &str, host: &str) {
    let Some(node) = global.upgrade() else {
        return;
    };
    // Subscribe before the first check, so that no change between them is missed.
    let mut permissions = node.permission_manager.read().await.changes();
    let mut hosts = node.cert_validator.read().await.subscribe_changes();
    drop(node);
    loop {
        let Some(node) = global.upgrade() else {
            return;
        };
        let status = node
            .permission_manager
            .read()
            .await
            .verify_by_fingerprint(fingerprint)
            .await
            .map(|user| user.status);
        let trusted = node
            .cert_validator
            .read()
            .await
            .get_hosts_for_fingerprint(fingerprint)
            .await;
        drop(node);
        if !outbound_eligible(status) || !trusted.iter().any(|candidate| candidate == host) {
            return;
        }
        tokio::select! {
            result = permissions.changed() => if result.is_err() { return; },
            result = hosts.recv() => if matches!(result, Err(RecvError::Closed)) { return; },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PeerPass {
    Complete,
    Incomplete,
    LibraryNotServed,
}
impl PeerPass {
    pub(super) fn retry_delay(self) -> Duration {
        if self == Self::Incomplete {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(30)
        }
    }
}

fn classify_peer_pass(result: Result<bool>) -> Result<PeerPass> {
    match result {
        Ok(true) => Ok(PeerPass::Complete),
        Ok(false) => Ok(PeerPass::Incomplete),
        Err(error) if error.downcast_ref::<SyncError>() == Some(&SyncError::NamespaceNotServed) => {
            Ok(PeerPass::LibraryNotServed)
        }
        Err(error) => Err(error),
    }
}

/// A resumable metadata pass yields on slice expiry rather than reporting a
/// peer failure; the preserved session continues on the next sweep.
async fn metadata_pass_bounded(
    slice: Duration,
    operation: impl std::future::Future<Output = Result<bool>>,
) -> Result<bool> {
    match tokio_time::timeout(slice, operation).await {
        Ok(result) => result,
        Err(_) => Ok(false),
    }
}

struct PassOptions<'a> {
    credentials: &'a LocalCredentials,
    metadata: bool,
    outer_deadline: Option<tokio_time::Instant>,
    replica: bool,
    locks: &'a ReplicaLocks,
    cancel: &'a tokio_util_sync::CancellationToken,
    download_progress: &'a mut DownloadProgress,
}

async fn sync_one(
    global: &Arc<NodeContext>,
    library: &LibraryHandle,
    notify: &Arc<dyn Fn() + Send + Sync>,
    endpoint: &PeerEndpoint,
    options: PassOptions<'_>,
) -> Result<bool> {
    let PassOptions {
        credentials,
        metadata,
        outer_deadline,
        replica,
        locks,
        cancel,
        download_progress,
    } = options;
    if metadata {
        let lock = {
            let mut locks = locks.lock().await;
            locks
                .entry((endpoint.fingerprint.clone(), library.library_id))
                .or_insert_with(|| Arc::new(Mutex::new(PeerSession::default())))
                .clone()
        };
        let mut state = lock.lock().await;
        state.last_used = std_time::Instant::now();
        let expected_base = peer_base(&endpoint.host, endpoint.port)?;
        if state
            .client
            .as_ref()
            .is_some_and(|(base, _)| *base != expected_base)
        {
            state.client = None;
        }
        for attempt in 0..2 {
            if state.client.is_none() {
                state.client = Some(
                    authenticated_client(
                        global,
                        &credentials.fingerprint,
                        &credentials.private_key,
                        &endpoint.fingerprint,
                        &endpoint.host,
                        endpoint.port,
                    )
                    .await?,
                );
            }
            let (base, client) = state
                .client
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("missing authenticated client"))?
                .clone();
            let mut grant_changes = global.access_policy.changes();
            let user = global
                .permission_manager
                .read()
                .await
                .verify_by_fingerprint(&endpoint.fingerprint)
                .await;
            if user
                .as_ref()
                .is_some_and(|user| user.status != UserStatus::Approved)
            {
                return Ok(true);
            }
            let library_id = library.library_id;
            // Their changes are applied here only from the authority or a SyncPush grant;
            // ours are sent only to the authority or a peer granted SyncPull.
            let may_receive = peer_may_sync(
                global,
                library,
                &endpoint.fingerprint,
                Action::SyncPush { library_id },
            )
            .await;
            let may_send = peer_may_sync(
                global,
                library,
                &endpoint.fingerprint,
                Action::SyncPull { library_id },
            )
            .await;
            let target = MetadataTarget {
                global,
                fingerprint: &endpoint.fingerprint,
                may_receive,
                may_send,
                replica,
                outer_deadline: outer_deadline
                    .unwrap_or_else(|| tokio_time::Instant::now() + Duration::from_secs(60)),
                cancel,
            };
            let operation = metadata_pass(target, library, notify, &mut state, &base, &client);
            let result = tokio::select! {
                biased;
                _ = grant_changes.changed() => { state.session = None; state.library = None; return Ok(false); },
                result = operation => result,
            };
            if replica && let Some(session) = state.session.as_ref() {
                publish_peer_metadata_progress(
                    global,
                    &(endpoint.fingerprint.clone(), library.library_id),
                    session.receive_work(),
                );
            }
            if result.as_ref().err().is_some_and(metadata_unauthorized) {
                invalidate_sync_token(
                    global,
                    &endpoint.fingerprint,
                    &endpoint.host,
                    endpoint.port,
                )?;
                state.client = None;
                if attempt == 0 {
                    continue;
                }
            }
            return result;
        }
        unreachable!()
    } else {
        let local = library.library_sync.identity().await?;
        let playback_queue = global
            .own_player_queue_for_library(library.library_id)
            .await?;
        for attempt in 0..2 {
            let (base, client) = authenticated_client(
                global,
                &credentials.fingerprint,
                &credentials.private_key,
                &endpoint.fingerprint,
                &endpoint.host,
                endpoint.port,
            )
            .await?;
            let base = library_base(&base, local.namespace);
            let peer = http_request_sync::MetadataPeer::<RuneModel>::new(&base, client);
            let result = async {
                let remote = peer.identity().await?;
                ensure!(
                    local.namespace == remote.namespace,
                    "paired catalog namespace mismatch"
                );
                let pass = download_audio_pass(
                    (*library.main_db).clone(),
                    &library.recommend_db,
                    library.fsio.clone(),
                    library.media_root.clone().into(),
                    DownloadAudioContext {
                        rules: &library.download_rules,
                        node_id: global.node_id.parse()?,
                        remote: &peer,
                        notify: notify.clone(),
                        playback_queue: &playback_queue,
                    },
                    tokio_time::Instant::now() + Duration::from_secs(60),
                    download_progress,
                )
                .await?;
                ensure!(
                    pass.outcome != DownloadPassOutcome::RuleQueryFailed,
                    "could not finish evaluating offline download rules"
                );
                Ok(pass.outcome == DownloadPassOutcome::Complete)
            }
            .await;
            if result.as_ref().err().is_some_and(metadata_unauthorized) {
                invalidate_sync_token(
                    global,
                    &endpoint.fingerprint,
                    &endpoint.host,
                    endpoint.port,
                )?;
                if attempt == 0 {
                    continue;
                }
            }
            return result;
        }
        unreachable!()
    }
}

fn metadata_unauthorized(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<protocol::SyncError>()
            .is_some_and(|error| matches!(error, SyncError::Unauthorized))
            || cause
                .downcast_ref::<reqwest::Error>()
                .is_some_and(|error| error.status() == Some(ReqwestStatusCode::UNAUTHORIZED))
    })
}

struct MetadataTarget<'a> {
    global: &'a NodeContext,
    fingerprint: &'a str,
    may_receive: bool,
    may_send: bool,
    replica: bool,
    outer_deadline: tokio_time::Instant,
    cancel: &'a tokio_util_sync::CancellationToken,
}

async fn metadata_pass(
    target: MetadataTarget<'_>,
    library: &LibraryHandle,
    notify: &Arc<dyn Fn() + Send + Sync>,
    state: &mut PeerSession,
    base: &str,
    client: &reqwest::Client,
) -> Result<bool> {
    let MetadataTarget {
        global,
        fingerprint,
        may_receive,
        may_send,
        replica,
        outer_deadline,
        cancel,
    } = target;
    let local = library.library_sync.identity().await?;
    let listings: Vec<ListedLibrary> = client
        .get(format!("{base}/libraries"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let advertised = listings
        .iter()
        .find(|entry| entry.library_id == local.namespace)
        .map(|entry| entry.sync);
    let level = advertised
        // Hosted replicas are not advertised. Probe their authenticated routes;
        // a push denial below switches this peer to pull-only.
        .unwrap_or(SyncLevel::PullPush);
    if state.advertised_level != Some(level) {
        state.push_forbidden = false;
        state.advertised_level = Some(level);
    }
    if let Some(level) = advertised {
        let access = if state.push_forbidden {
            LibraryAccess::Read
        } else {
            match level {
                SyncLevel::None => LibraryAccess::NotShared,
                SyncLevel::Pull => LibraryAccess::Read,
                SyncLevel::PullPush => LibraryAccess::ReadWrite,
            }
        };
        if LibraryRegistry::set_access_level(
            Path::new(&*global.config_path),
            local.namespace,
            fingerprint,
            access,
        )
        .await?
        {
            notify();
        }
        let connection_access = match listings
            .iter()
            .find(|entry| entry.library_id == local.namespace)
            .map(|entry| entry.connection)
        {
            Some(ConnectionLevel::None) | None => LibraryConnectionAccess::None,
            Some(ConnectionLevel::View) => LibraryConnectionAccess::View,
            Some(ConnectionLevel::ViewEdit) => LibraryConnectionAccess::ViewEdit,
        };
        if LibraryRegistry::set_connection_access(
            Path::new(&*global.config_path),
            local.namespace,
            fingerprint,
            connection_access,
        )
        .await?
        {
            notify();
        }
    }
    if level == SyncLevel::None {
        state.session = None;
        state.library = None;
        return Err(SyncError::NamespaceNotServed.into());
    }
    let read_only = level == SyncLevel::Pull || state.push_forbidden || !may_send;
    if read_only && !state.read_only_logged {
        log::info!(
            "Library {} is read-only on peer; synchronization is pull-only",
            local.namespace
        );
        state.read_only_logged = true;
    }
    if !read_only {
        state.read_only_logged = false;
    }
    if !may_receive {
        log::info!(
            "Skipping changes from peer {fingerprint} for library {}: peer is not the authority and has no SyncPush grant",
            local.namespace
        );
    }
    if read_only && !may_receive {
        state.session = None;
        state.library = None;
        return Ok(true);
    }
    let direction = if read_only {
        SessionDirection::Pull
    } else if !may_receive {
        SessionDirection::Push
    } else {
        SessionDirection::Both
    };
    if direction != state.direction {
        state.session = None;
        state.direction = direction;
    }

    let base = library_base(base, local.namespace);
    let peer = http_request_sync::MetadataPeer::<RuneModel>::new(&base, client.clone())
        .with_response_compression(true)
        .with_request_compression(true);
    let remote = peer.identity().await?;
    ensure!(
        local.namespace == remote.namespace,
        "paired catalog namespace mismatch"
    );
    let identity = (remote.namespace, remote.replica, remote.generation);
    if state.identity != Some(identity) {
        state.session = None;
        state.artwork_cursor = PageCursor::default();
        state.identity = Some(identity);
    }
    if state.session.is_none() {
        let mut session = LibrarySession::new(library.library_sync.clone())?;
        session.set_direction(direction);
        state.session = Some(session);
        state.library = Some(library.clone());
    }
    const OUTER_MARGIN: Duration = Duration::from_secs(5);
    const MIN_ARTWORK_WINDOW: Duration = Duration::from_secs(2);
    let safe_outer = outer_deadline
        .checked_sub(OUTER_MARGIN)
        .unwrap_or(outer_deadline);
    let pass_deadline = (tokio_time::Instant::now() + Duration::from_secs(20)).min(safe_outer);
    let mut complete = false;
    loop {
        let result = state
            .session
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing metadata session"))?
            .advance_cancellable(&peer, notify.clone(), cancel)
            .await;
        match result {
            Ok(true) => {
                if replica && let Some(session) = state.session.as_ref() {
                    publish_peer_metadata_progress(
                        global,
                        &(fingerprint.to_owned(), library.library_id),
                        session.receive_work(),
                    );
                }
                complete = true;
                break;
            }
            Ok(false) => {
                if replica && let Some(session) = state.session.as_ref() {
                    publish_peer_metadata_progress(
                        global,
                        &(fingerprint.to_owned(), library.library_id),
                        session.receive_work(),
                    );
                }
                if cancel.is_cancelled() || tokio_time::Instant::now() >= pass_deadline {
                    break;
                }
                task::yield_now().await;
            }
            Err(error)
                if error
                    .downcast_ref::<SyncError>()
                    .is_some_and(|error| matches!(error, SyncError::Forbidden))
                    && direction != SessionDirection::Pull =>
            {
                state.push_forbidden = true;
                if LibraryRegistry::set_access_level(
                    Path::new(&*global.config_path),
                    local.namespace,
                    fingerprint,
                    LibraryAccess::Read,
                )
                .await?
                {
                    notify();
                }
                state.session = None;
                state.library = None;
                if !state.read_only_logged {
                    log::info!(
                        "Library {} refused push; synchronization is pull-only",
                        local.namespace
                    );
                    state.read_only_logged = true;
                }
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
    }
    if !complete {
        return Ok(false);
    }
    state.session = None;
    state.library = None;
    let now = tokio_time::Instant::now();
    if safe_outer.saturating_duration_since(now) < MIN_ARTWORK_WINDOW {
        // Leave enough margin before the outer sync_one timeout to avoid aborting a
        // pass mid-chunk; resume artwork fetching on the next pass with a fresh budget.
        return Ok(false);
    }
    let deadline = (now + Duration::from_secs(30)).min(safe_outer);
    let (attached, _) = fetch_missing(
        &library.main_db,
        &library.library_sync.record_store(),
        &base,
        client,
        &mut state.artwork_cursor,
        deadline,
    )
    .await?;
    if attached > 0 {
        notify();
    }
    if state.artwork_cursor.is_complete() {
        state.artwork_cursor = PageCursor::default();
        return Ok(true);
    }
    Ok(false)
}

pub(super) async fn authenticated_client(
    global: &NodeContext,
    own: &str,
    private_key: &str,
    fingerprint: &str,
    host: &str,
    peer_port: u16,
) -> Result<(String, reqwest::Client)> {
    let validator = global.cert_validator.read().await.clone();
    let trusted = validator.get_hosts_for_fingerprint(fingerprint).await;
    ensure!(
        trusted.iter().any(|candidate| {
            candidate
                .parse::<DeviceAddress>()
                .is_ok_and(|address| address.host() == host && address.port() == peer_port)
        }),
        "peer endpoint is not trusted"
    );
    let base = peer_base(host, peer_port)?;
    let pooled_client = global.peer_http_clients.get_or_create(
        fingerprint,
        PeerHttpProfile::Sync,
        validator.clone(),
    )?;
    let token = obtain_or_reuse_token(
        &global.sync_tokens,
        &pooled_client,
        &base,
        own,
        private_key,
        fingerprint,
    )
    .await?;
    let client =
        global
            .peer_http_clients
            .get_or_create_authenticated(fingerprint, validator, &token)?;
    Ok((base, client))
}

/// Send one authenticated peer request using the pooled peer HTTP client and
/// per-request bearer authorization, renewing a cached token once on 401.
pub(super) async fn send_authenticated_request<F>(
    global: &NodeContext,
    own: &str,
    private_key: &str,
    fingerprint: &str,
    host: &str,
    peer_port: u16,
    request: F,
) -> Result<reqwest::Response>
where
    F: Fn(&str, &reqwest::Client) -> reqwest::RequestBuilder,
{
    let validator = global.cert_validator.read().await.clone();
    let trusted = validator.get_hosts_for_fingerprint(fingerprint).await;
    ensure!(
        trusted.iter().any(|candidate| {
            candidate
                .parse::<DeviceAddress>()
                .is_ok_and(|address| address.host() == host && address.port() == peer_port)
        }),
        "peer endpoint is not trusted"
    );
    let base = peer_base(host, peer_port)?;
    let client =
        global
            .peer_http_clients
            .get_or_create(fingerprint, PeerHttpProfile::Sync, validator)?;
    let token = obtain_or_reuse_token(
        &global.sync_tokens,
        &client,
        &base,
        own,
        private_key,
        fingerprint,
    )
    .await?;
    let response = request(&base, &client).bearer_auth(&token).send().await?;
    if response.status() != ReqwestStatusCode::UNAUTHORIZED {
        return Ok(response);
    }

    invalidate_sync_token(global, fingerprint, host, peer_port)?;
    let refreshed = obtain_or_reuse_token(
        &global.sync_tokens,
        &client,
        &base,
        own,
        private_key,
        fingerprint,
    )
    .await?;
    Ok(request(&base, &client)
        .bearer_auth(&refreshed)
        .send()
        .await?)
}

pub(crate) async fn obtain_or_reuse_token(
    store: &SyncTokenStore,
    client: &reqwest::Client,
    base: &str,
    own: &str,
    private_key: &str,
    fingerprint: &str,
) -> Result<String> {
    let token = match store.get(fingerprint, base) {
        Some(token) => token,
        None => {
            let lock = store.authorization_lock(fingerprint, base);
            let _authorization = lock.lock().await;
            match store.get(fingerprint, base) {
                Some(token) => token,
                None => {
                    let token = obtain_token(client, base, own, private_key, fingerprint).await?;
                    store.insert(fingerprint, base, token.clone());
                    token
                }
            }
        }
    };
    Ok(token)
}

pub(crate) async fn obtain_or_reuse_token_with_key(
    store: &SyncTokenStore,
    client: &reqwest::Client,
    base: &str,
    own: &str,
    private_key: &RsaPrivateKey,
    fingerprint: &str,
) -> Result<String> {
    let token = match store.get(fingerprint, base) {
        Some(token) => token,
        None => {
            let lock = store.authorization_lock(fingerprint, base);
            let _authorization = lock.lock().await;
            match store.get(fingerprint, base) {
                Some(token) => token,
                None => {
                    let token =
                        obtain_token_with_key(client, base, own, private_key, fingerprint).await?;
                    store.insert(fingerprint, base, token.clone());
                    token
                }
            }
        }
    };
    Ok(token)
}

pub(crate) fn invalidate_sync_token(
    global: &NodeContext,
    fingerprint: &str,
    host: &str,
    port: u16,
) -> Result<()> {
    let base = peer_base(host, port)?;
    global.sync_tokens.invalidate(fingerprint, &base);
    Ok(())
}

/// The base URL of a peer's HTTPS server, bracketing IPv6 hosts.
pub(crate) fn peer_base(host: &str, port: u16) -> Result<String> {
    let url = device_url(host, port, DeviceScheme::Https, "/").map_err(Error::msg)?;
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

pub(crate) async fn obtain_token(
    client: &reqwest::Client,
    base: &str,
    own: &str,
    private_key: &str,
    fingerprint: &str,
) -> Result<String> {
    let private = RsaPrivateKey::from_pkcs8_pem(private_key)?;
    obtain_token_with_key(client, base, own, &private, fingerprint).await
}

pub(crate) async fn obtain_token_with_key(
    client: &reqwest::Client,
    base: &str,
    own: &str,
    private: &RsaPrivateKey,
    fingerprint: &str,
) -> Result<String> {
    let mut retries = 0;
    loop {
        match obtain_token_once(client, base, own, private, fingerprint).await {
            Ok(token) => return Ok(token),
            Err(error) if is_too_many_requests(&error) && retries < 2 => {
                retries += 1;
                tokio_time::sleep(Duration::from_secs(1)).await;
            }
            Err(error) => return Err(error),
        }
    }
}

async fn obtain_token_once(
    client: &reqwest::Client,
    base: &str,
    own: &str,
    private: &RsaPrivateKey,
    fingerprint: &str,
) -> Result<String> {
    let challenge: Challenge =
        bounded_json(client.get(format!("{base}/sync/challenge")).send().await?).await?;
    ensure!(
        challenge.server_fingerprint == fingerprint,
        "peer identity mismatch"
    );
    let digest = Sha256::digest(message(fingerprint, &challenge.nonce));
    let signature = private.sign_with_rng(&mut OsRng, Pss::new::<Sha256>(), &digest)?;
    let token: Token = bounded_json(
        client
            .post(format!("{base}/sync/authorize"))
            .json(&Authorization {
                nonce: challenge.nonce,
                fingerprint: own.into(),
                signature: URL_SAFE_NO_PAD.encode(signature),
            })
            .send()
            .await?,
    )
    .await?;
    Ok(token.token)
}

fn is_too_many_requests(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|error| error.status() == Some(ReqwestStatusCode::TOO_MANY_REQUESTS))
    })
}

fn is_authentication_denied(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<reqwest::Error>().is_some_and(|error| {
            matches!(
                error.status(),
                Some(ReqwestStatusCode::UNAUTHORIZED | ReqwestStatusCode::FORBIDDEN)
            )
        })
    })
}
pub(super) struct AudioCredentials {
    pub client: reqwest::Client,
    pub generation: u64,
}

/// Caller-owned, pinned request capability for one immutable content address.
#[derive(Clone)]
pub(super) struct RenewableAudio {
    pub global: Weak<NodeContext>,
    pub own: String,
    pub private_key: String,
    pub endpoint: PeerEndpoint,
    pub url: String,
    pub access_url: String,
    pub size: u64,
    pub client: Arc<tokio_sync::Mutex<AudioCredentials>>,
    pub cancel: tokio_util_sync::CancellationToken,
    /// The playback failure slot of the track this audio serves: an error boxed into the
    /// transport's io errors loses its typed cause, so validation failures reach the player
    /// through this channel instead.
    pub failure_reason: Option<Arc<std::sync::Mutex<Option<player::UnavailableReason>>>>,
}

impl RenewableAudio {
    async fn check_authorization(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            anyhow::bail!(RemoteAudioError::AccessRevoked);
        }
        let global = self.global.upgrade().context("Node has shut down")?;
        let status = global
            .permission_manager
            .read()
            .await
            .verify_by_fingerprint(&self.endpoint.fingerprint)
            .await
            .map(|user| user.status);
        let trusted = global
            .cert_validator
            .read()
            .await
            .get_hosts_for_fingerprint(&self.endpoint.fingerprint)
            .await;
        if !outbound_eligible(status) || !trusted.contains(&self.endpoint.trusted_host) {
            self.cancel.cancel();
            anyhow::bail!(RemoteAudioError::AccessRevoked);
        }
        Ok(())
    }

    pub(super) async fn check_library_access(&self) -> Result<()> {
        self.check_authorization().await?;
        let (client, generation) = {
            let credentials = tokio::select! {
                _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked),
                credentials = self.client.lock() => credentials,
            };
            (credentials.client.clone(), credentials.generation)
        };
        let response = tokio::select! {
            _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked),
            response = client.head(&self.access_url).send() => response.map_err(RemoteAudioError::unreachable)?,
        };
        let response = if matches!(
            response.status(),
            ReqwestStatusCode::UNAUTHORIZED
                | ReqwestStatusCode::FORBIDDEN
                | ReqwestStatusCode::NOT_FOUND
        ) {
            self.refresh_if_current(generation).await?;
            let client = self.client.lock().await.client.clone();
            tokio::select! {
                _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked),
                response = client.head(&self.access_url).send() => response.map_err(RemoteAudioError::unreachable)?,
            }
        } else {
            response
        };
        if matches!(
            response.status(),
            ReqwestStatusCode::UNAUTHORIZED
                | ReqwestStatusCode::FORBIDDEN
                | ReqwestStatusCode::NOT_FOUND
        ) {
            self.cancel.cancel();
            anyhow::bail!(RemoteAudioError::AccessRevoked);
        }
        if response.status() != ReqwestStatusCode::OK {
            anyhow::bail!(RemoteAudioError::unreachable(format!(
                "unexpected status {}",
                response.status()
            )));
        }
        Ok(())
    }
    pub(super) async fn refresh_if_current(&self, observed_generation: u64) -> Result<()> {
        let mut client = tokio::select! {
            _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked),
            client = self.client.lock() => client,
        };
        if client.generation != observed_generation {
            return Ok(());
        }
        self.refresh_locked(&mut client).await
    }
    async fn refresh_locked(&self, credentials: &mut AudioCredentials) -> Result<()> {
        self.check_authorization().await?;
        let global = self.global.upgrade().context("Node has shut down")?;
        invalidate_sync_token(
            &global,
            &self.endpoint.fingerprint,
            &self.endpoint.host,
            self.endpoint.port,
        )?;
        let result = tokio::select! {
            _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked),
            result = authenticated_client(&global, &self.own, &self.private_key, &self.endpoint.fingerprint, &self.endpoint.host, self.endpoint.port) => result,
        };
        let result = match result {
            Err(error) if is_authentication_denied(&error) => tokio::select! {
                _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked),
                result = authenticated_client(&global, &self.own, &self.private_key, &self.endpoint.fingerprint, &self.endpoint.host, self.endpoint.port) => result,
            },
            result => result,
        };
        match result {
            Ok((_, renewed)) => {
                credentials.client = renewed;
                credentials.generation = credentials.generation.wrapping_add(1);
                Ok(())
            }
            Err(error) => {
                if is_authentication_denied(&error) {
                    self.cancel.cancel();
                    anyhow::bail!(RemoteAudioError::AccessRevoked);
                }
                self.check_authorization()
                    .await
                    .context("audio authorization check failed during renewal")?;
                Err(error)
            }
        }
    }
    async fn request(&self, range: Option<(u64, Option<u64>)>) -> Result<reqwest::Response> {
        self.check_authorization().await?;
        let (client, generation) = {
            let credentials = tokio::select! {
                _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked),
                credentials = self.client.lock() => credentials,
            };
            (credentials.client.clone(), credentials.generation)
        };
        let send = |client: reqwest::Client| {
            let mut request = client.get(&self.url);
            if let Some((start, end)) = range {
                request = request.header(
                    header::RANGE,
                    format!(
                        "bytes={start}-{}",
                        end.map(|v| v.to_string()).unwrap_or_default()
                    ),
                );
            }
            request.send()
        };
        let response = tokio::select! { _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked), result = send(client.clone()) => result.map_err(RemoteAudioError::unreachable)? };
        let response = if matches!(
            response.status(),
            ReqwestStatusCode::UNAUTHORIZED
                | ReqwestStatusCode::FORBIDDEN
                | ReqwestStatusCode::NOT_FOUND
        ) {
            let renewed = {
                let mut credentials = tokio::select! {
                    _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked),
                    credentials = self.client.lock() => credentials,
                };
                if credentials.generation == generation {
                    self.refresh_locked(&mut credentials).await?;
                }
                credentials.client.clone()
            };
            tokio::select! { _ = self.cancel.cancelled() => anyhow::bail!(RemoteAudioError::AccessRevoked), result = send(renewed) => result.map_err(RemoteAudioError::unreachable)? }
        } else {
            response
        };
        if matches!(
            response.status(),
            ReqwestStatusCode::UNAUTHORIZED
                | ReqwestStatusCode::FORBIDDEN
                | ReqwestStatusCode::NOT_FOUND
        ) {
            self.cancel.cancel();
            anyhow::bail!(RemoteAudioError::AccessRevoked);
        }
        if let Err(error) = validate_audio_response(&response, self.size, range) {
            // The answer of the peer is wrong in a way playback cannot accept. Nothing downstream
            // of this error keeps its typed cause: the transport boxes it into an io error, so
            // the failure slot of the track is what tells the player why its audio ended.
            if let Some(failure) = &self.failure_reason
                && let Ok(mut reason) = failure.lock()
            {
                reason.get_or_insert(player::UnavailableReason::classify(&error));
            }
            return Err(error);
        }
        Ok(response)
    }
}

impl player::AudioRequest for RenewableAudio {
    fn get(
        &self,
        range: Option<(u64, Option<u64>)>,
    ) -> future::BoxFuture<'static, Result<reqwest::Response>> {
        let this = self.clone();
        Box::pin(async move { this.request(range).await })
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Error;
    use axum::Router;
    use axum::routing;
    use http_request::sync as http_request_sync;
    use reqwest::Client;
    use std::future;
    use tokio::time as tokio_time_2;

    use super::*;
    use crate::test_wait::TEST_DEADLINE;
    use axum::http::StatusCode;
    use database::sync::model::RuneModel;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    use tokio::net::TcpStream;
    use tokio::sync::oneshot;
    use tokio::sync::{Notify, Semaphore};
    use tokio_util::sync::CancellationToken;

    #[derive(Clone, Copy)]
    enum ContentionPhase {
        Discovery,
        Cleanup,
    }

    #[tokio::test]
    async fn metadata_pass_slice_expiry_yields_incomplete_not_error() {
        let yielded = metadata_pass_bounded(Duration::from_millis(20), future::pending())
            .await
            .unwrap();
        assert!(!yielded);
        assert_eq!(
            classify_peer_pass(Ok(yielded)).unwrap(),
            PeerPass::Incomplete
        );
        assert_eq!(
            PeerPass::Incomplete.retry_delay(),
            Duration::from_millis(100)
        );
        assert!(
            metadata_pass_bounded(Duration::from_secs(5), async { Ok(true) })
                .await
                .unwrap()
        );
        let error = metadata_pass_bounded(Duration::from_secs(5), async {
            Err(anyhow::anyhow!("peer down"))
        })
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "peer down");
    }

    struct SchedulerContention {
        pool: Mutex<()>,
        rounds: AtomicUsize,
        started: Semaphore,
        entered: Semaphore,
        release: Semaphore,
        finished: Semaphore,
    }

    impl Default for SchedulerContention {
        fn default() -> Self {
            Self {
                pool: Mutex::new(()),
                rounds: AtomicUsize::new(0),
                started: Semaphore::new(0),
                entered: Semaphore::new(0),
                release: Semaphore::new(0),
                finished: Semaphore::new(0),
            }
        }
    }

    async fn assert_peer_progress(phase: ContentionPhase) {
        let state = Arc::new(SchedulerContention::default());
        let cancel = CancellationToken::new();
        let worker = tokio::spawn({
            let state = state.clone();
            let cancel = cancel.clone();
            async move {
                schedule_peers(
                    || {
                        let state = state.clone();
                        async move {
                            if state.rounds.fetch_add(1, Ordering::SeqCst) > 0
                                && matches!(phase, ContentionPhase::Discovery)
                            {
                                state.entered.add_permits(1);
                                let _guard = state.pool.lock().await;
                            }
                            Some(vec![0])
                        }
                    },
                    |peer| {
                        let state = state.clone();
                        async move {
                            let guard = state.pool.lock().await;
                            state.started.add_permits(2);
                            state.release.acquire().await.unwrap().forget();
                            drop(guard);
                            state.finished.add_permits(1);
                            (peer, Duration::from_secs(30), false)
                        }
                    },
                    |peer| *peer,
                    1,
                    cancel,
                    || {
                        let state = state.clone();
                        async move {
                            if matches!(phase, ContentionPhase::Cleanup) {
                                state.entered.add_permits(1);
                                state.started.acquire().await.unwrap().forget();
                                let _guard = state.pool.lock().await;
                            }
                        }
                    },
                )
                .await;
            }
        });
        let result = tokio_time::timeout(TEST_DEADLINE, async {
            state.started.acquire().await.unwrap().forget();
            state.entered.acquire().await.unwrap().forget();
            state.release.add_permits(1);
            state.finished.acquire().await.unwrap().forget();
        })
        .await;
        cancel.cancel();
        worker.abort();
        let _ = worker.await;
        assert!(
            result.is_ok(),
            "peer work stopped progressing during scheduler housekeeping"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn peer_progress_during_discovery() {
        assert_peer_progress(ContentionPhase::Discovery).await;
    }

    #[tokio::test(start_paused = true)]
    async fn peer_progress_during_cleanup() {
        assert_peer_progress(ContentionPhase::Cleanup).await;
    }

    #[test]
    fn peer_failure_backoff_doubles_caps_and_resets_after_success() {
        let mut backoff = PeerFailureBackoff::default();
        let delays = (0..7)
            .map(|_| backoff.next_failure_delay())
            .collect::<Vec<_>>();
        assert_eq!(delays, [1, 2, 4, 8, 16, 30, 30].map(Duration::from_secs));

        backoff.reset();
        assert_eq!(backoff.next_failure_delay(), PEER_RETRY_START);
    }

    #[tokio::test]
    async fn failed_discovery_keeps_running_peer_work() {
        let rounds = AtomicUsize::new(0);
        let recovered = Notify::new();
        let release = Arc::new(Notify::new());
        let finished = Arc::new(Notify::new());
        let starts = Arc::new(AtomicUsize::new(0));
        let cancel = CancellationToken::new();
        let scheduler = schedule_peers(
            || async {
                match rounds.fetch_add(1, Ordering::SeqCst) {
                    1 => None,
                    2 => {
                        recovered.notify_one();
                        Some(vec![0])
                    }
                    _ => Some(vec![0]),
                }
            },
            |peer| {
                let release = release.clone();
                let finished = finished.clone();
                let starts = starts.clone();
                async move {
                    starts.fetch_add(1, Ordering::SeqCst);
                    release.notified().await;
                    finished.notify_one();
                    (peer, Duration::from_secs(30), false)
                }
            },
            |peer| *peer,
            1,
            cancel.clone(),
            || async {},
        );
        let exercise = async {
            let result = tokio_time::timeout(TEST_DEADLINE, async {
                recovered.notified().await;
                release.notify_one();
                finished.notified().await;
            })
            .await;
            cancel.cancel();
            result
        };
        let ((), result) = tokio::join!(scheduler, exercise);
        result.expect("discovery recovery must keep the existing peer pass running");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn newly_due_peer_runs_while_another_is_stalled() {
        use std::sync::atomic::AtomicBool;
        let available = Arc::new(AtomicBool::new(false));
        let started = Arc::new(Notify::new());
        let second = Arc::new(Notify::new());
        let cancel = CancellationToken::new();
        let worker = tokio::spawn({
            let available = available.clone();
            let started = started.clone();
            let second = second.clone();
            let cancel = cancel.clone();
            async move {
                schedule_peers(
                    || {
                        let mut peers = vec![String::from("first")];
                        if available.load(Ordering::SeqCst) {
                            peers.push(String::from("second"));
                        }
                        async move { Some(peers) }
                    },
                    |peer| {
                        let started = started.clone();
                        let second = second.clone();
                        async move {
                            if peer == "first" {
                                started.notify_one();
                                future::pending::<()>().await;
                            }
                            second.notify_one();
                            (peer, Duration::from_secs(30), false)
                        }
                    },
                    |peer: &String| peer.clone(),
                    4,
                    cancel,
                    || async {},
                )
                .await;
            }
        });
        started.notified().await;
        available.store(true, Ordering::SeqCst);
        let result = tokio_time_2::timeout(TEST_DEADLINE, second.notified()).await;
        cancel.cancel();
        worker.await.unwrap();
        assert!(
            result.is_ok(),
            "second peer did not start while first was stalled"
        );
    }

    #[tokio::test]
    async fn metadata_unauthorized_is_distinct_from_other_failures() {
        let app = Router::new().route(
            "/sync/metadata",
            routing::post(|| async { StatusCode::UNAUTHORIZED }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::builder().no_proxy().build().unwrap();
        let peer = http_request_sync::MetadataPeer::<RuneModel>::new(&base, client);
        let error = Error::new(peer.identity().await.unwrap_err());
        assert!(metadata_unauthorized(&error), "{error:#}");
        assert!(!metadata_unauthorized(&anyhow::anyhow!("network failure")));
        server.abort();
    }

    #[test]
    fn trusted_endpoint_addresses_resolve_hosts_and_ports() {
        for (input, host, port) in [
            ("127.0.0.1:4321", "127.0.0.1", 4321),
            ("[::1]:5432", "::1", 5432),
            ("::1", "::1", 7863),
            ("peer.example:7654", "peer.example", 7654),
            ("peer.example", "peer.example", 7863),
        ] {
            let address = input.parse::<DeviceAddress>().unwrap();
            assert_eq!(address.host(), host);
            assert_eq!(address.port(), port);
        }
        assert!("peer.example:0".parse::<DeviceAddress>().is_err());
    }

    #[tokio::test]
    async fn audio_range_requires_expected_status_and_content_range() {
        use axum::{
            Router,
            body::Body,
            http::{
                HeaderValue,
                header::{CONTENT_LENGTH, CONTENT_RANGE},
            },
            response::Response,
            routing::get,
        };

        fn response(status: StatusCode, content_range: Option<&'static str>) -> Response {
            let mut response = Response::new(Body::from("data"));
            *response.status_mut() = status;
            response
                .headers_mut()
                .insert(CONTENT_LENGTH, HeaderValue::from_static("4"));
            if let Some(content_range) = content_range {
                response
                    .headers_mut()
                    .insert(CONTENT_RANGE, HeaderValue::from_static(content_range));
            }
            response
        }

        let app = Router::new()
            .route(
                "/wrong-status",
                get(|| async { response(StatusCode::OK, None) }),
            )
            .route(
                "/wrong-range",
                get(|| async { response(StatusCode::PARTIAL_CONTENT, Some("bytes 0-3/8")) }),
            )
            .route(
                "/valid-range",
                get(|| async { response(StatusCode::PARTIAL_CONTENT, Some("bytes 4-7/8")) }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::builder().no_proxy().build().unwrap();
        for (path, should_accept) in [
            ("/wrong-status", false),
            ("/wrong-range", false),
            ("/valid-range", true),
        ] {
            let response = client
                .get(format!("http://{address}{path}"))
                .send()
                .await
                .unwrap();
            let accepted = validate_audio_response(&response, 8, Some((4, Some(7)))).is_ok();
            let body = response.bytes().await.unwrap();
            assert_eq!(body.as_ref(), b"data");
            assert_eq!(accepted, should_accept);
        }
        server.abort();
    }

    #[tokio::test]
    async fn blocked_audio_does_not_stop_independent_metadata_worker() {
        use tokio::io::AsyncReadExt;
        let audio_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let audio_addr = audio_listener.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let audio_started = Arc::new(Notify::new());
        let audio_server = tokio::spawn({
            let cancel = cancel.clone();
            async move {
                let (_stream, _) = audio_listener.accept().await.unwrap();
                cancel.cancelled().await;
            }
        });
        let (done_tx, done_rx) = oneshot::channel();
        let audio = {
            let cancel = cancel.clone();
            let audio_started = audio_started.clone();
            async move {
                let mut stream = TcpStream::connect(audio_addr).await.unwrap();
                audio_started.notify_one();
                let mut byte = [0];
                tokio::select! { _ = cancel.cancelled() => {}, _ = stream.read_exact(&mut byte) => panic!("audio stream should remain stalled") }
            }
        };
        let metadata = {
            let audio_started = audio_started.clone();
            async move {
                audio_started.notified().await;
                done_tx.send(*b"ok").unwrap();
            }
        };
        let workers = tokio::spawn(join_workers(metadata, audio));
        assert_eq!(
            tokio_time_2::timeout(TEST_DEADLINE, done_rx)
                .await
                .unwrap()
                .unwrap(),
            *b"ok"
        );
        cancel.cancel();
        tokio_time_2::timeout(TEST_DEADLINE, workers)
            .await
            .unwrap()
            .unwrap();
        audio_server.await.unwrap();
    }

    #[test]
    fn outbound_pair_permissions() {
        assert!(outbound_eligible(None));
        assert!(outbound_eligible(Some(UserStatus::Approved)));
        assert!(!outbound_eligible(Some(UserStatus::Blocked)));
        assert!(!outbound_eligible(Some(UserStatus::Pending)));
    }

    #[tokio::test]
    async fn schedule_peers_with_wake_stays_idle_and_wakes_immediately_on_notify() {
        let cancel = CancellationToken::new();
        let wake = Arc::new(tokio::sync::Notify::new());
        let cleanup_calls = Arc::new(AtomicUsize::new(0));
        let discover_calls = Arc::new(AtomicUsize::new(0));
        let discovered_after_wake = Arc::new(tokio::sync::Notify::new());

        let cleanup_counter = cleanup_calls.clone();
        let discover_counter = discover_calls.clone();
        let wake_signal = discovered_after_wake.clone();
        let scheduler = tokio::spawn(schedule_peers_with_wake(
            move || {
                let discover_counter = discover_counter.clone();
                let wake_signal = wake_signal.clone();
                async move {
                    let count = discover_counter.fetch_add(1, Ordering::SeqCst) + 1;
                    if count >= 2 {
                        wake_signal.notify_one();
                    }
                    Some(Vec::<String>::new())
                }
            },
            |peer: String| async move { (peer, Duration::from_secs(60), true) },
            |peer: &String| peer.clone(),
            2,
            cancel.clone(),
            Some(wake.clone()),
            move || {
                let cleanup_counter = cleanup_counter.clone();
                async move {
                    cleanup_counter.fetch_add(1, Ordering::SeqCst);
                }
            },
        ));

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(discover_calls.load(Ordering::SeqCst), 1);
        assert_eq!(cleanup_calls.load(Ordering::SeqCst), 1);

        wake.notify_one();
        tokio::time::timeout(TEST_DEADLINE, discovered_after_wake.notified())
            .await
            .expect("idle scheduler should wake immediately on notify");
        assert_eq!(discover_calls.load(Ordering::SeqCst), 2);
        assert_eq!(cleanup_calls.load(Ordering::SeqCst), 2);

        cancel.cancel();
        tokio::time::timeout(TEST_DEADLINE, scheduler)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn peer_http_client_pool_reuses_clients_and_evicts_on_remove() {
        let dir = tempfile::tempdir().unwrap();
        let validator = client::CertValidator::new(dir.path().to_path_buf())
            .await
            .unwrap();
        let pool = PeerHttpClientPool::default();

        let _a1 = pool
            .get_or_create("peer-a", PeerHttpProfile::Sync, validator.clone())
            .unwrap();
        let _a2 = pool
            .get_or_create("peer-a", PeerHttpProfile::Sync, validator.clone())
            .unwrap();
        assert_eq!(pool.len(), 1);

        let _a_remote = pool
            .get_or_create("peer-a", PeerHttpProfile::RemoteFile, validator.clone())
            .unwrap();
        let _b_sync = pool
            .get_or_create("peer-b", PeerHttpProfile::Sync, validator)
            .unwrap();
        assert_eq!(pool.len(), 3);

        pool.remove_peer("peer-a");
        assert_eq!(pool.len(), 1);
    }
}

async fn bounded_json<T: de::DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let mut response = response.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() <= 8192usize.saturating_sub(bytes.len()),
            "authentication response too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Debug)]
struct PinnedPeer {
    validator: Arc<client::CertValidator>,
    fingerprint: String,
}
impl ServerCertVerifier for PinnedPeer {
    fn verify_server_cert(
        &self,
        cert: &pki_types::CertificateDer<'_>,
        intermediates: &[pki_types::CertificateDer<'_>],
        name: &pki_types::ServerName<'_>,
        ocsp: &[u8],
        now: pki_types::UnixTime,
    ) -> result::Result<ServerCertVerified, rustls::Error> {
        let (_, parsed) = x509_parser::parse_x509_certificate(cert.as_ref())
            .map_err(|_| RustlsError::General("invalid peer certificate".into()))?;
        let actual = ssl::calculate_base85_fingerprint(parsed.public_key().raw)
            .map_err(|_| RustlsError::General("invalid peer key".into()))?;
        if actual != self.fingerprint {
            return Err(RustlsError::General("peer fingerprint mismatch".into()));
        }
        let _ = (intermediates, name, ocsp, now);
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> result::Result<HandshakeSignatureValid, rustls::Error> {
        self.validator
            .verify_tls12_signature(message, cert, signature)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> result::Result<HandshakeSignatureValid, rustls::Error> {
        self.validator
            .verify_tls13_signature(message, cert, signature)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.validator.supported_verify_schemes()
    }
}
pub(crate) fn tls_config(
    validator: client::CertValidator,
    fingerprint: &str,
) -> rustls::ClientConfig {
    ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedPeer {
            validator: Arc::new(validator),
            fingerprint: fingerprint.into(),
        }))
        .with_no_client_auth()
}

/// Resolves an unmaterialized catalog track at playback time using paired peers.
pub struct PairedAudioResolver {
    pub node: Weak<NodeContext>,
    pub library_id: String,
    held_library: Option<LibraryHandle>,
}

impl PairedAudioResolver {
    pub fn new(node: Weak<NodeContext>, library_id: String) -> Self {
        Self {
            node,
            library_id,
            held_library: None,
        }
    }

    async fn acquire_library(
        node: &Weak<NodeContext>,
        library_id: &str,
        held_library: Option<LibraryHandle>,
    ) -> Result<(Arc<NodeContext>, LibraryHandle)> {
        let owner = node.upgrade().context("Node stopped")?;
        if let Some(library) = held_library {
            return Ok((owner, library));
        }
        let library = owner
            .library_pool
            .acquire(library_id.parse()?)
            .await
            .map_err(|error| {
                Error::new(RemoteAudioError::LibraryUnavailable).context(format!("{error:#}"))
            })?;
        Ok((owner, library))
    }
}

impl PlaybackSourceResolver for PairedAudioResolver {
    fn resolve_track(
        &self,
        library_id: String,
        track: String,
    ) -> BoxFuture<'static, Result<LibraryTrackKey>> {
        let node = self.node.clone();
        Box::pin(async move {
            let owner = node.upgrade().context("Node stopped")?;
            let library_id = library_id.parse()?;
            let registry = LibraryRegistry::load(Path::new(&*owner.config_path))?;
            let record = registry
                .record(LibraryRecordId(library_id))
                .or_else(|_| registry.catalog(library_id))
                .map_err(|error| {
                    Error::new(RemoteAudioError::LibraryUnavailable).context(format!("{error:#}"))
                })?;
            if record.protocol.service().is_some() {
                Ok(LibraryTrackKey::Service(track))
            } else {
                Ok(LibraryTrackKey::Rune(
                    Uuid::parse_str(&track).context("Invalid Rune library track UUID")?,
                ))
            }
        })
    }

    fn for_library(
        &self,
        library_id: String,
    ) -> BoxFuture<'static, Result<Option<LibraryPlaybackSource>>> {
        let node = self.node.clone();
        Box::pin(async move {
            let (_owner, library) =
                PairedAudioResolver::acquire_library(&node, &library_id, None).await?;
            Ok(Some(LibraryPlaybackSource {
                fsio: library.fsio.clone(),
                resolver: Arc::new(PairedAudioResolver {
                    node,
                    library_id,
                    held_library: Some(library),
                }),
            }))
        })
    }
    fn resolve_id(&self, file_uuid: Uuid) -> BoxFuture<'static, Result<Option<i32>>> {
        let node = self.node.clone();
        let library_id = self.library_id.clone();
        let held_library = self.held_library.clone();
        Box::pin(async move {
            let (_owner, library) =
                PairedAudioResolver::acquire_library(&node, &library_id, held_library).await?;
            let ids = file_ids_by_uuid(library.main_db.as_ref(), &[file_uuid]).await?;
            Ok(ids.get(&file_uuid).copied())
        })
    }
    fn local_path(&self, id: i32) -> BoxFuture<'static, Result<Option<PathBuf>>> {
        Box::pin(resolve_materialized_path(
            self.node.clone(),
            self.library_id.clone(),
            self.held_library.clone(),
            id,
        ))
    }
    fn local_path_with_size(
        &self,
        id: i32,
    ) -> BoxFuture<'static, Result<Option<playback::player::LocalPathWithSize>>> {
        Box::pin(resolve_materialized_path_with_size(
            self.node.clone(),
            self.library_id.clone(),
            self.held_library.clone(),
            id,
        ))
    }
    fn requires_stream(&self, id: i32) -> BoxFuture<'static, Result<bool>> {
        let node = self.node.clone();
        let library_id = self.library_id.clone();
        let held_library = self.held_library.clone();
        Box::pin(async move {
            let (_owner, library) =
                PairedAudioResolver::acquire_library(&node, &library_id, held_library).await?;
            Ok(materialized_path(
                library.main_db.as_ref(),
                &library.fsio,
                Path::new(&library.media_root),
                id,
            )
            .await?
            .is_none())
        })
    }
    fn resolve(&self, id: i32) -> BoxFuture<'static, Result<RemoteAudioSource>> {
        let node = self.node.clone();
        let library_id = self.library_id.clone();
        let held_library = self.held_library.clone();
        Box::pin(async move {
            let (owner, library) =
                PairedAudioResolver::acquire_library(&node, &library_id, held_library).await?;
            owner
                .manager()?
                .resolve_remote_audio(&library, owner.token.child_token(), id)
                .await
        })
    }

    fn resolve_service(&self, item: ServiceItem) -> BoxFuture<'static, Result<ServiceTarget>> {
        let node = self.node.clone();
        Box::pin(async move {
            let owner = node.upgrade().context("Node stopped")?;
            if let Some(binding) = held_service_binding(&owner, item.library_id)? {
                return binding.playback_source(&item.track).await;
            }
            // A service whose platform host plays its tracks by their keys alone needs no
            // binding, so a queue restored before its library signs in keeps its place.
            let unbound = load_registry(&owner)?
                .record(LibraryRecordId(item.library_id))
                .ok()
                .and_then(|record| record.protocol.service())
                .and_then(|service| playback_source_without_binding(service, &item.track));
            if let Some(source) = unbound {
                return source;
            }
            let binding = service_binding_for_library(&owner, item.library_id).await?;
            binding.playback_source(&item.track).await
        })
    }

    fn resolve_service_remote(
        &self,
        item: ServiceItem,
    ) -> BoxFuture<'static, Result<ServiceTarget>> {
        let node = self.node.clone();
        Box::pin(async move {
            let owner = node.upgrade().context("Node stopped")?;
            if let Some(binding) = held_service_binding(&owner, item.library_id)? {
                return binding.playback_source_remote(&item.track).await;
            }
            let unbound = load_registry(&owner)?
                .record(LibraryRecordId(item.library_id))
                .ok()
                .and_then(|record| record.protocol.service())
                .and_then(|service| playback_source_without_binding(service, &item.track));
            if let Some(source) = unbound {
                return source;
            }
            let binding = service_binding_for_library(&owner, item.library_id).await?;
            binding.playback_source_remote(&item.track).await
        })
    }
}

async fn resolve_materialized_path(
    node: Weak<NodeContext>,
    library_id: String,
    held_library: Option<LibraryHandle>,
    id: i32,
) -> Result<Option<PathBuf>> {
    Ok(
        resolve_materialized_path_with_size(node, library_id, held_library, id)
            .await?
            .map(|(path, _)| path),
    )
}

async fn resolve_materialized_path_with_size(
    node: Weak<NodeContext>,
    library_id: String,
    held_library: Option<LibraryHandle>,
    id: i32,
) -> Result<Option<(PathBuf, Option<u64>)>> {
    let (_owner, library) =
        PairedAudioResolver::acquire_library(&node, &library_id, held_library).await?;
    materialized_path_with_size(
        library.main_db.as_ref(),
        &library.fsio,
        Path::new(&library.media_root),
        id,
    )
    .await
}
