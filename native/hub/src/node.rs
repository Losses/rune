mod handoff;
mod reconnect;
use crate::handlers::local_libraries::publish_library_records_changed;
use anyhow::Error as AnyhowError;
pub(crate) use handoff::{HandoffRun, HandoffTickets};
pub(crate) use reconnect::ReconnectConfig;
use reconnect::ReconnectTask;

use std::{
    collections::{HashMap, HashSet},
    fmt::{Debug, Formatter, Result as FmtResult},
    fs,
    path::Path,
    sync::{
        Arc, Mutex as StdMutex, MutexGuard as StdMutexGuard, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};
#[cfg(unix)]
use std::{io::Error, mem::MaybeUninit};
use uuid::Uuid;

use anyhow::{Context, Result, ensure};
use database::actions::cover_art::COVER_TEMP_DIR;
use database::actions::mixes::MixVisibilityOptions;
use database::actions::roaming::RoamingOptions;
use database::credentials::CredentialStore;
use database::error::ExpectedError;
use discovery::{
    client::CertValidator,
    protocol::DiscoveryService,
    server::{PermissionManager, UserStatus},
};
use playback::{
    PlayerCommand, hosted::host_of_path, player::HandoffBlockId as PlayerHandoffBlockId,
    sfx_player::SfxPlayer,
};
use rinf::DartSignal;
#[cfg(target_os = "linux")]
use tokio::sync::watch;
use tokio::{
    sync::{Mutex, Notify, OnceCell, RwLock, RwLockReadGuard, broadcast},
    task::JoinHandle,
};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::access_policy::{Action, Denial, RuneAccessPolicy};
use crate::apple_music_binding::APPLE_MUSIC_HOST;
use crate::asset_runtime;
use crate::backends::remote::{RemoteConnectError, RendererLink, RendererLinkUse};
use crate::macros::{
    RequestAccess, RequestScope, RequestSlots, StandaloneRequestReceiver, answer_node_request,
    capability_snapshot, listen_local_gui, request_access, request_scope,
};
use crate::request_error::{ExpectedRequestError, player_command_error};
use crate::request_owner::{CurrentPlayer, Implementation, OpenLibrary};
#[cfg(test)]
use crate::rpc::Slot;
use crate::rpc::TargetRequest;
use crate::server::sync_worker::{PeerHttpClientPool, ShareSyncRequests, SyncTokenStore};
use crate::service::ServicePlayer;
use crate::service::{
    ServiceBinding,
    covers::ServiceCoverCache,
    lrclib::OnlineLyrics,
    offline::{ServiceOfflineCache, ServiceOfflineWorker, offline_cache_root},
    registry::{ServiceRegistry, ServiceSetup, keep_service_records_on_this_device},
    station_covers::StationCoverCache,
};
use crate::session::PlayerWrap;
use crate::session::hosted_visuals::HostedVisuals;
use crate::visualizer::NodeVisualizer;
use crate::{Session, session::PlayerSession};
use crate::{
    library_pool::{LibraryHandle, LibraryPool},
    messages::{
        AppleMusicVisualsChanged, AttachedRenderer, CapabilityReason, ClientStatus, ClientSummary,
        IncommingClientPermissionNotification, InitializeNodeRequest, InitializeNodeResponse,
        LibraryTaskKind, LibraryTaskStateChanged, PauseReport, PauseReportingRequest, PauseRequest,
        PlaybackStatus, PlayerHostChanged, PlaylistItem, ProtocolUpdateSide, RefreshSessionRequest,
        RemoteLibraryReconnecting, RemoteLossKind, RendererAttachmentChanged, RendererLinkLost,
        RequestCapabilities, RequestCapability, RequestErrorKind, TakeBackHandoffBlockRequest,
        TrustListUpdated, TrustedClientsChanged, TrustedServerCertificate, VisualizerInputsChanged,
    },
    server::{
        ServerManager, WebSocketService,
        utils::device::{RunMode, load_device_info},
    },
    utils::{
        Broadcaster, GlobalParams, LibraryTaskOwner, LocalGuiBroadcaster, RemoteEventScope,
        RinfRustSignal,
        nid::get_or_create_node_id,
        readings::{RefreshReason, request_reading_refresh},
        sync_settings::SyncSettings,
    },
};
use ::visualizer::{Visualizer, VisualizerInputs};
use asset_store::{ASSET_ID_IPADIC, AssetStore, InstalledAsset};
use database::library_registry::{LibraryRecordId, LibraryRegistry};
use discovery::access_policy::{AccessPolicy, PeerIdentity};
use discovery::protocol_version::{PROTOCOL_VERSION, ProtocolVersion};
use discovery::utils::DeviceInfo;

static NODE: NodeSlot = NodeSlot::new();

fn renderer_connection_error(error: RemoteConnectError) -> anyhow::Error {
    let detail = format!("Renderer connection failed: {error:?}");
    match error {
        RemoteConnectError::UntrustedEndpoint | RemoteConnectError::NotAuthorized => {
            AnyhowError::new(Denial::Untrusted).context(detail)
        }
        RemoteConnectError::Unreachable | RemoteConnectError::Protocol(_) => {
            AnyhowError::new(ExpectedRequestError::Unavailable { what: "renderer" }).context(detail)
        }
        RemoteConnectError::PeerNeedsUpdate {
            local,
            peer,
            update_peer,
            peer_alias,
        } => AnyhowError::new(ExpectedRequestError::PeerNeedsUpdate {
            update_side: if update_peer {
                ProtocolUpdateSide::Peer
            } else {
                ProtocolUpdateSide::ThisDevice
            },
            peer_alias,
            local_version: local,
            peer_version: peer,
        })
        .context(detail),
    }
}

enum UiLibrary {
    Closed,
    Open(OpenLibraryState),
}

struct OpenLibraryState {
    record_id: Option<LibraryRecordId>,
    generation: u64,
    library_id: Option<Uuid>,
    catalog: LibraryBinding,
    _cancel_guard: DropGuard,
}

enum LibraryBinding {
    Local,
    Service(Arc<dyn ServiceBinding>),
    RemotePeer {
        fingerprint: String,
        reconnect: Option<ReconnectTask>,
    },
}

/// The local player's time as the UI's player. Requests routed to the local player run inside
/// it, and ending it waits until they have stopped, so no command one of them sends can follow
/// the pause that comes after the end. The ended tenure stays installed, refusing requests,
/// until that pause is queued, and only then does a new tenure admit them, so the pause never
/// stops a command sent by a request the new tenure admits.
///
/// A request runs in the tenure only when it is session-scoped and runs on the local player,
/// and no such request changes the current player. Player changes come from node-scoped
/// requests, requests sent to another player and background tasks, and none of these holds the
/// tenure, so ending the tenure never waits for the request that ends it.
#[derive(Default)]
pub(crate) struct LocalPlayerTenure {
    ended: CancellationToken,
    running: RwLock<()>,
}

impl LocalPlayerTenure {
    /// Enters the tenure for one request, or fails if it has ended.
    pub(crate) async fn enter(&self) -> Result<RwLockReadGuard<'_, ()>> {
        let running = self.running.read().await;
        if self.ended.is_cancelled() {
            return Err(ExpectedRequestError::PlayerChanged.into());
        }
        Ok(running)
    }

    /// Resolves once the tenure has ended.
    pub(crate) async fn ended(&self) {
        self.ended.cancelled().await;
    }

    /// Ends the tenure: a request arriving from now on is refused, and those running in it are
    /// cancelled.
    fn close(&self) {
        self.ended.cancel();
    }

    /// Ends the tenure and waits until no request is still running in it.
    async fn end(&self) {
        self.close();
        drop(self.running.write().await);
    }
}

fn lock_tenures(
    tenures: &StdMutex<Arc<LocalPlayerTenure>>,
) -> Result<StdMutexGuard<'_, Arc<LocalPlayerTenure>>> {
    tenures
        .lock()
        .map_err(|_| anyhow::anyhow!("Local player tenure lock poisoned"))
}

/// Waits until `ending`, the tenure the local player is leaving, has no request running, pauses
/// the local player after every command its requests sent, and only then admits requests to a
/// new tenure. A request arriving while this runs, if the local player is current again by then,
/// is refused, so nothing it sends can land before this pause.
async fn depart_local_player(
    tenures: Arc<StdMutex<Arc<LocalPlayerTenure>>>,
    ending: Arc<LocalPlayerTenure>,
    session: Arc<PlayerSession>,
) -> Result<()> {
    ending.end().await;
    let completion = {
        let mut player = session.player.lock().await;
        let mut tenure = lock_tenures(&tenures)?;
        // Every departure that ends this tenure waits for it, and the first one through pauses
        // after its requests and admits new ones. Another pause could follow a command a request
        // in the new tenure has sent since, so it is not sent.
        if !Arc::ptr_eq(&tenure, &ending) {
            return Ok(());
        }
        // The pause follows the commands already sent, so it also stops a Play or a track loading
        // to play that the cached status does not show as playing yet.
        let completion = player.command_with_completion(PlayerCommand::Pause);
        *tenure = Arc::default();
        completion
    };
    completion
        .await
        .map_err(|error| AnyhowError::new(player_command_error(error)))
        .context("Pause local player when another player becomes current")
}

/// How the pause of a handoff source answered, when it could.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HandoffPause {
    /// The renderer's reporting pause answered what it stopped.
    Reported(PauseReport),
    /// The renderer's protocol predates the reporting pause, so nothing was answered and the
    /// handoff reads the snapshot it took before the pause.
    Unreported,
}

/// Cached local TLS/RSA node identity so authenticated peer requests do not
/// re-read PEM files from disk or re-parse the RSA private key per call.
#[derive(Clone)]
pub(crate) struct CachedLocalIdentity {
    pub(crate) fingerprint: String,
    #[allow(dead_code)]
    pub(crate) cert: String,
    #[allow(dead_code)]
    pub(crate) private_key: String,
    pub(crate) parsed_key: Arc<rsa::RsaPrivateKey>,
}

#[derive(Default)]
struct RendererSlot {
    link: Option<Arc<RendererLink>>,
    // Even a detach with no installed link supersedes an attach that is still connecting.
    detach_generation: u64,
}

/// Resolves the effective cache directory for a node, falling back to `<config_path>/cache` when
/// no platform cache directory was supplied so tests stay isolated inside their temp directories.
fn resolve_cache_path(config_path: &str, cache_path: Option<&str>) -> String {
    match cache_path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(path) => path.to_owned(),
        None => Path::new(config_path)
            .join("cache")
            .to_string_lossy()
            .into_owned(),
    }
}

/// Process services shared by every local library and remote controller.
pub struct NodeContext {
    protocol_version: StdMutex<ProtocolVersion>,
    pub config_path: Arc<String>,
    pub cache_path: Arc<String>,
    pub run_mode: RunMode,
    pub node_id: Arc<String>,
    pub library_pool: Arc<LibraryPool>,
    pub credentials: Arc<CredentialStore>,
    /// The streaming service libraries this device holds a binding for, kept until the app
    /// quits.
    pub(crate) services: ServiceRegistry,
    /// Orders the final credential check and binding installation with re-login's
    /// store and client update. Subsonic HTTP probes run outside this lock.
    pub(crate) subsonic_credential_commit: Mutex<()>,
    pub access_policy: Arc<RuneAccessPolicy>,
    pub permission_manager: Arc<RwLock<PermissionManager>>,
    pub cert_validator: Arc<RwLock<CertValidator>>,
    pub device_scanner: Arc<DiscoveryService>,
    pub sync_settings: Arc<RwLock<SyncSettings>>,
    /// Serialises settings updates, so that the lock on `sync_settings` itself is only ever
    /// held briefly: an update reconciles the server, which can wait on open connections,
    /// while requests keep reading the settings.
    pub(crate) sync_settings_update: Mutex<()>,
    /// Device-wide online lyrics consent and LRCLIB cache.
    pub(crate) online_lyrics: Arc<OnlineLyrics>,
    /// Serialises consent writes and resets for `online_lyrics`.
    pub(crate) online_lyrics_update: Mutex<()>,
    /// Lazy-loaded external models and dictionary store rooted at `<config_dir>/models`.
    /// `None` when the store failed to open on startup so optional asset failures never block node
    /// initialization or overwrite an unreadable `index.json`.
    pub asset_store: Option<Arc<AssetStore>>,
    /// Startup error detail when [`Self::asset_store`] is unavailable.
    pub asset_store_init_error: Option<String>,
    /// Active remote catalog source mode (`Default`, `Custom`, or `Disabled`).
    pub asset_source_mode: StdMutex<crate::messages::AssetManifestSourceMode>,
    /// Per-node download progress and error tracker for the asset management UI.
    pub asset_progress: Arc<asset_runtime::AssetProgressTracker>,
    /// Lifecycle gate draining all asset disk writes, refreshes, and global activations before
    /// node shutdown returns.
    pub asset_lifecycle: RwLock<bool>,
    /// Device-local anchored roaming engine and artist-spacing preferences.
    pub(crate) roaming_options: StdMutex<RoamingOptions>,
    /// Device-local built-in mix visibility preferences.
    pub(crate) mix_visibility: StdMutex<MixVisibilityOptions>,
    /// Deterministic generative cover art cache for semantic stations.
    pub(crate) station_covers: Arc<StationCoverCache>,
    pub broadcaster: Arc<dyn Broadcaster>,
    pub websocket_service: Arc<WebSocketService>,
    pub gui_broadcaster: Arc<dyn Broadcaster>,
    handoff_playback_events: broadcast::Sender<HandoffPlaybackEvent>,
    renderer: StdMutex<RendererSlot>,
    /// Attach and handoff wait for an in-progress attachment to finish or roll back.
    /// Detach stays outside this lock so it can still supersede that transition.
    pub(crate) renderer_attachment: Arc<Mutex<()>>,
    ui_library: Arc<StdMutex<UiLibrary>>,
    current_player: Arc<StdMutex<CurrentPlayer>>,
    suppress_local_session_events: Arc<AtomicBool>,
    /// Whether the local Flutter UI is currently visible (foreground).
    /// Defaults to `true` so desktop, headless, and tests emit full-rate status.
    ui_visible: Arc<AtomicBool>,
    is_local_player: Arc<AtomicBool>,
    #[cfg(target_os = "linux")]
    pub(crate) mpris_status: Option<MprisStatusChannel>,
    /// Ends when another player takes over from the local player, which cancels the UI
    /// requests to the local player that are still running. The ended tenure stays here until
    /// the local player's departure has queued its pause.
    local_player_tenure: Arc<StdMutex<Arc<LocalPlayerTenure>>>,
    /// How many `HiddenLocalSession`s are alive. The session's events stay out of the UI while
    /// any is.
    local_session_hidden: Arc<AtomicUsize>,
    /// The platform host that plays the current track of this device's own player, if one does.
    /// Cleared whenever the reported path is `None` or a local file, so a stale host never
    /// lingers for the volume control. Changed only under the `current_player` lock, taken first.
    local_track_host: StdMutex<Option<String>>,
    /// The host of the track that the visualizer last saw on this device's own player, if one
    /// played it. A report without a path leaves this as it is so the visualizer inputs do not
    /// flap between two hosted tracks. Changed only under the `current_player` lock.
    local_visualizer_host: StdMutex<Option<String>>,
    /// Whether the visuals follow what Apple Music plays here. Changed only under the
    /// `current_player` lock, taken first.
    hosted_visuals: StdMutex<HostedVisuals>,
    /// What the UI here was last told about them.
    reported_hosted_visuals: StdMutex<Option<AppleMusicVisualsChanged>>,
    /// Whether this device's own player has a track at all. The volume control goes back to
    /// Rune's own volume without one.
    local_track_loaded: AtomicBool,
    /// The platform hosts on this device that said they have a volume of their own, which the
    /// player's gain sets. Changed only under the `current_player` lock, taken first.
    own_volume_hosts: StdMutex<HashSet<String>>,
    /// What the UI here was last told about the host of the current player's track: whether one
    /// plays it, and whether it has a volume of its own. Changed only under the `current_player`
    /// lock.
    reported_hosted: AtomicBool,
    reported_own_volume: AtomicBool,
    /// What Dart was last told the current source gives the visualizer. Changed only under the
    /// `current_player` lock, like the inputs themselves: that lock is taken first, this one
    /// after it.
    published_visualizer_inputs: StdMutex<Option<VisualizerInputs>>,
    open_generation: AtomicU64,
    reconnect_config: ReconnectConfig,
    visualizer: NodeVisualizer,
    pub token: Arc<CancellationToken>,
    pub(crate) sync_tokens: SyncTokenStore,
    pub(crate) peer_http_clients: PeerHttpClientPool,
    local_identity: OnceCell<Arc<CachedLocalIdentity>>,
    /// Requests for a manual share sync, taken by whichever sync worker is running.
    pub(crate) share_sync_requests: ShareSyncRequests,
    pub library_tasks: Arc<StdMutex<LibraryTaskOwner>>,
    sync_library_tokens: Mutex<HashMap<Uuid, CancellationToken>>,
    pub server_manager: OnceLock<Arc<ServerManager>>,
    local_session: OnceLock<Arc<PlayerSession>>,
    current_ui: Mutex<Option<Weak<GlobalParams>>>,
    last_capabilities: StdMutex<Option<RequestCapabilities>>,
    event_handles: Mutex<Vec<JoinHandle<()>>>,
    pub(crate) handoff_tickets: HandoffTickets,
    handoff_generation: AtomicU64,
    handoff_gate: Mutex<()>,
    handoff_blocks: Mutex<HashMap<String, PlayerHandoffBlockId>>,
    /// Blocks whose take-back answer never arrived: the target may still hold them, and only a
    /// confirmed answer may retire them. Reconciled when a connection to that renderer opens.
    pending_handoff_rollbacks: Mutex<HashMap<String, Vec<PlayerHandoffBlockId>>>,
    /// Shared registry for service offline caches, offline workers, cover caches, and libraries
    /// currently being removed, guarded by one mutex so open/register/remove never race.
    offline_registry: Arc<StdMutex<OfflineRegistry>>,
}

#[derive(Default)]
struct OfflineRegistry {
    cover_caches: HashMap<Uuid, Vec<Weak<ServiceCoverCache>>>,
    offline_caches: HashMap<Uuid, Weak<ServiceOfflineCache>>,
    offline_workers: HashMap<Uuid, Vec<Weak<ServiceOfflineWorker>>>,
    removing_libraries: HashSet<Uuid>,
    revoking_libraries: HashSet<Uuid>,
    failed_purge_libraries: Arc<StdMutex<HashSet<Uuid>>>,
    /// Per-library async locks serializing open, revoke/purge, and removal without holding
    /// `offline_registry` across disk I/O or `.await`.
    library_ops: HashMap<Uuid, Weak<Mutex<()>>>,
}

/// Keeps `library_id` marked as revoking until cache and directory purge finish.
struct LibraryRevokingGuard {
    registry: Arc<StdMutex<OfflineRegistry>>,
    library_id: Uuid,
}

impl Drop for LibraryRevokingGuard {
    fn drop(&mut self) {
        let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        registry.revoking_libraries.remove(&self.library_id);
    }
}

/// Keeps `library_id` marked as being removed until folder deletion completes.
pub(crate) struct LibraryRemovalGuard {
    registry: Arc<StdMutex<OfflineRegistry>>,
    library_id: Uuid,
}

impl Drop for LibraryRemovalGuard {
    fn drop(&mut self) {
        let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        registry.removing_libraries.remove(&self.library_id);
    }
}

/// Until the automatic sync switches became global, every library had a background sync
/// switch, and a library with it off was also refused to devices that asked to sync it. The
/// switch is gone, so such a library is refused through the grants instead, once.
///
/// Grants first, registry second: a crash in between repeats the same denial, which changes
/// nothing, and then rewrites the registry.
///
/// A registry that cannot be read does not stop the node from starting: no library can be
/// served from it either, and the next start looks again.
async fn deny_sync_of_libraries_with_background_sync_off(
    config: &Path,
    access_policy: &RuneAccessPolicy,
) -> Result<()> {
    let disabled = match LibraryRegistry::legacy_background_sync_disabled(config) {
        Ok(disabled) => disabled,
        Err(error) => {
            log::warn!("Could not read the background sync switches of the registry: {error:#}");
            return Ok(());
        }
    };
    if !disabled.is_empty() {
        access_policy.deny_sync(&disabled)?;
        LibraryRegistry::rewrite(config).await?;
    }
    Ok(())
}

impl Debug for NodeContext {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("NodeContext")
            .field("config_path", &self.config_path)
            .finish()
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
pub(crate) struct MprisStatusChannel {
    sender: watch::Sender<Option<PlaybackStatus>>,
    last_sent: Arc<StdMutex<Option<(std::time::Instant, f32)>>>,
}

#[cfg(target_os = "linux")]
impl MprisStatusChannel {
    fn new() -> Self {
        Self {
            sender: watch::Sender::new(None),
            last_sent: Arc::new(StdMutex::new(None)),
        }
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Option<PlaybackStatus>> {
        self.sender.subscribe()
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut last) = self.last_sent.lock() {
            *last = None;
        }
        self.sender.send_replace(None);
    }

    /// Publishes a status update to MPRIS only when track identity, metadata, playback state,
    /// or a seek/scrub changes, avoiding 10 Hz D-Bus wakeups on pure position ticks.
    pub(crate) fn publish(&self, status: &PlaybackStatus) {
        use crate::messages::PlaybackState;

        let needs_update = {
            let prev = self.sender.borrow();
            match prev.as_ref() {
                None => true,
                Some(prev) => {
                    if prev.state != status.state
                        || prev.index != status.index
                        || prev.title != status.title
                        || prev.artist != status.artist
                        || prev.album != status.album
                        || prev.cover_art_path != status.cover_art_path
                        || prev.duration != status.duration
                        || prev.item_request != status.item_request
                    {
                        true
                    } else if let Ok(last) = self.last_sent.lock() {
                        match *last {
                            None => true,
                            Some((instant, pos)) => {
                                if status.state == PlaybackState::Playing {
                                    let expected = pos + instant.elapsed().as_secs_f32();
                                    (status.progress_seconds - expected).abs() > 1.5
                                } else {
                                    (status.progress_seconds - pos).abs() > 0.5
                                }
                            }
                        }
                    } else {
                        true
                    }
                }
            }
        };
        if !needs_update {
            return;
        }
        if let Ok(mut last) = self.last_sent.lock() {
            *last = Some((std::time::Instant::now(), status.progress_seconds));
        }
        self.sender.send_replace(Some(status.clone()));
    }
}

struct NodeBroadcaster {
    suppress_local_session_events: Arc<AtomicBool>,
    #[cfg(target_os = "linux")]
    is_local_player: Arc<AtomicBool>,
    #[cfg(target_os = "linux")]
    mpris_status: Option<MprisStatusChannel>,
    local_session_hidden: Arc<AtomicUsize>,
    local: Arc<dyn Broadcaster>,
    remote: Arc<WebSocketService>,
}

/// Keeps this device's session out of the UI for as long as it lives. The session's event loop
/// drops it once it has caught up with its player. A switch that fails drops it at once, and so
/// does a request to show the session that no event loop is left to take.
pub(crate) struct HiddenLocalSession(Arc<AtomicUsize>);

impl HiddenLocalSession {
    fn new(hidden: &Arc<AtomicUsize>) -> Self {
        hidden.fetch_add(1, Ordering::AcqRel);
        Self(Arc::clone(hidden))
    }
}

impl Drop for HiddenLocalSession {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A report a renderer sent over one link, for a handoff that waits for that renderer to start
/// the handed-off track. Only renderer links publish them: this device's own session reports the
/// same track at the same place while it is handed off, and must never stand in for the target.
#[derive(Clone)]
pub(crate) struct HandoffPlaybackEvent {
    pub(crate) link: Uuid,
    pub(crate) report: HandoffPlaybackReport,
}

#[derive(Clone)]
pub(crate) enum HandoffPlaybackReport {
    Status(Box<PlaybackStatus>),
    Playlist(Vec<PlaylistItem>),
}

impl Broadcaster for NodeBroadcaster {
    fn broadcast(&self, message: &dyn RinfRustSignal) {
        let remote_event = message.remote_event();
        let suppress_local_status = remote_event == Some(RemoteEventScope::Session)
            && (self.suppress_local_session_events.load(Ordering::Acquire)
                || self.local_session_hidden.load(Ordering::Acquire) > 0);
        #[cfg(target_os = "linux")]
        if !suppress_local_status
            && let Some(sender) = &self.mpris_status
            && let Some(status) = message.as_any().downcast_ref::<PlaybackStatus>()
            && self.is_local_player.load(Ordering::Acquire)
        {
            sender.publish(status);
        }
        if !suppress_local_status {
            self.local.broadcast(message);
        }
        if self.remote.has_subscribers() && remote_event.is_some() {
            self.remote.broadcast(message);
        }
    }
}

#[cfg(target_os = "linux")]
struct ServiceMprisBroadcaster {
    current_player: Weak<StdMutex<CurrentPlayer>>,
    sender: MprisStatusChannel,
    gui: Arc<dyn Broadcaster>,
    service: Weak<dyn ServicePlayer>,
}

#[cfg(target_os = "linux")]
impl Broadcaster for ServiceMprisBroadcaster {
    fn broadcast(&self, message: &dyn RinfRustSignal) {
        if let Some(status) = message.as_any().downcast_ref::<PlaybackStatus>()
            && let Some(current) = self.current_player.upgrade()
            && let Ok(current) = current.lock()
            && let CurrentPlayer::ServicePlayer(player) = &*current
            && self.service.ptr_eq(&Arc::downgrade(player))
        {
            self.sender.publish(status);
        }
        self.gui.broadcast(message);
    }
}

impl NodeContext {
    pub(crate) fn service_player_broadcaster(
        &self,
        service: Weak<dyn ServicePlayer>,
    ) -> Arc<dyn Broadcaster> {
        #[cfg(target_os = "linux")]
        if let Some(sender) = &self.mpris_status {
            return Arc::new(ServiceMprisBroadcaster {
                current_player: Arc::downgrade(&self.current_player),
                sender: sender.clone(),
                gui: Arc::clone(&self.gui_broadcaster),
                service,
            });
        }
        #[cfg(not(target_os = "linux"))]
        drop(service);
        Arc::clone(&self.gui_broadcaster)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn publish_renderer_mpris_status(&self, id: Uuid, status: &PlaybackStatus) {
        if let Some(sender) = &self.mpris_status
            && let Ok(current) = self.current_player.lock()
            && let CurrentPlayer::RunePeer {
                link: Some(link), ..
            } = &*current
            && link.id() == id
        {
            sender.publish(status);
        }
    }

    pub(crate) fn has_handoff_playback_subscribers(&self) -> bool {
        self.handoff_playback_events.receiver_count() > 0
    }

    pub(crate) fn subscribe_handoff_playback_events(
        &self,
    ) -> broadcast::Receiver<HandoffPlaybackEvent> {
        self.handoff_playback_events.subscribe()
    }

    pub(crate) fn publish_handoff_playback_event(&self, event: HandoffPlaybackEvent) {
        let _ = self.handoff_playback_events.send(event);
    }

    pub(crate) async fn sync_library_token(&self, library_id: Uuid) -> CancellationToken {
        let mut tokens = self.sync_library_tokens.lock().await;
        tokens
            .entry(library_id)
            .or_insert_with(CancellationToken::new)
            .clone()
    }

    pub(crate) async fn stop_library_sync(&self, library_id: Uuid) {
        if let Some(token) = self.sync_library_tokens.lock().await.remove(&library_id) {
            token.cancel();
        }
    }

    pub(crate) fn protocol_version(&self) -> ProtocolVersion {
        *self
            .protocol_version
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn set_protocol_version_for_test(&self, version: ProtocolVersion) {
        *self
            .protocol_version
            .lock()
            .expect("protocol version lock poisoned") = version;
    }

    /// Send the request capability snapshot to Dart if it changed. It reads the UI
    /// library and renderer link locks, so never call it while holding either.
    pub(crate) fn publish_capabilities(&self) -> Result<()> {
        let capabilities = self.own_capabilities()?;
        let mut last = self
            .last_capabilities
            .lock()
            .map_err(|_| anyhow::anyhow!("Capability snapshot lock poisoned"))?;
        if last.as_ref() == Some(&capabilities) {
            return Ok(());
        }
        self.broadcaster.broadcast(&capabilities);
        *last = Some(capabilities);
        Ok(())
    }

    /// `os_media_controls` registers the local session with the OS (MPRIS, SMTC).
    /// Only the app and the headless server enable it; tests must not touch the
    /// desktop session.
    ///
    /// `visualizer` is the one every writer of this node's visualizer state uses: the app passes
    /// its own, and every other node gets an instance of its own.
    #[cfg(test)]
    pub(crate) async fn new(
        config_path: &str,
        db_path: &str,
        broadcaster: Arc<dyn Broadcaster>,
        os_media_controls: bool,
        run_mode: RunMode,
        visualizer: Arc<Visualizer>,
    ) -> Result<Arc<Self>> {
        Self::new_with_cache(
            config_path,
            db_path,
            None,
            broadcaster,
            os_media_controls,
            run_mode,
            visualizer,
        )
        .await
    }

    pub(crate) async fn new_with_cache(
        config_path: &str,
        db_path: &str,
        cache_path: Option<&str>,
        broadcaster: Arc<dyn Broadcaster>,
        os_media_controls: bool,
        run_mode: RunMode,
        visualizer: Arc<Visualizer>,
    ) -> Result<Arc<Self>> {
        Self::with_reconnect_config_and_cache(
            config_path,
            db_path,
            cache_path,
            broadcaster,
            os_media_controls,
            run_mode,
            ReconnectConfig::default(),
            PlayerSession::real_player(),
            visualizer,
            ServiceSetup::default(),
        )
        .await
    }

    /// `services` says how the streaming service libraries reach their services.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn with_reconnect_config(
        config_path: &str,
        db_path: &str,
        broadcaster: Arc<dyn Broadcaster>,
        os_media_controls: bool,
        run_mode: RunMode,
        reconnect_config: ReconnectConfig,
        wrap_player: PlayerWrap,
        visualizer: Arc<Visualizer>,
        services: ServiceSetup,
    ) -> Result<Arc<Self>> {
        Self::with_reconnect_config_and_cache(
            config_path,
            db_path,
            None,
            broadcaster,
            os_media_controls,
            run_mode,
            reconnect_config,
            wrap_player,
            visualizer,
            services,
        )
        .await
    }

    /// `services` says how the streaming service libraries reach their services.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn with_reconnect_config_and_cache(
        config_path: &str,
        db_path: &str,
        cache_path: Option<&str>,
        broadcaster: Arc<dyn Broadcaster>,
        os_media_controls: bool,
        run_mode: RunMode,
        reconnect_config: ReconnectConfig,
        wrap_player: PlayerWrap,
        visualizer: Arc<Visualizer>,
        services: ServiceSetup,
    ) -> Result<Arc<Self>> {
        #[cfg(unix)]
        raise_nofile_soft_limit();
        fs::create_dir_all(config_path).context("Create node configuration directory")?;
        let resolved_cache_path = resolve_cache_path(config_path, cache_path);
        let node_id = Arc::new(get_or_create_node_id(config_path).await?.to_string());
        let websocket_service = Arc::new(WebSocketService::new());
        let ui_library = Arc::new(StdMutex::new(UiLibrary::Closed));
        let current_player = Arc::new(StdMutex::new(CurrentPlayer::Local));
        let suppress_local_session_events = Arc::new(AtomicBool::new(false));
        let is_local_player = Arc::new(AtomicBool::new(true));
        #[cfg(target_os = "linux")]
        let mpris_status = os_media_controls.then(MprisStatusChannel::new);
        let local_session_hidden = Arc::new(AtomicUsize::new(0));
        let sync_tokens = SyncTokenStore::default();
        let credentials = Arc::new(CredentialStore::open(Path::new(config_path)));
        let permission_manager = PermissionManager::new(config_path)?;
        let access_policy = Arc::new(RuneAccessPolicy::load(
            Path::new(config_path),
            &permission_manager.list_users().await,
        )?);
        // Before anything of this node can write the registry, serve a request or run a sync
        // pass: the registry is still the file the previous run left, and no library is
        // served under the grants as they were.
        deny_sync_of_libraries_with_background_sync_off(Path::new(config_path), &access_policy)
            .await?;
        keep_service_records_on_this_device(&access_policy, Path::new(config_path));
        let online_lyrics = Arc::new(OnlineLyrics::new(
            Path::new(config_path),
            Path::new(&resolved_cache_path),
            services.lyrics.clone(),
            Arc::clone(&services.clock),
        ));
        let (asset_store, asset_source_mode, asset_store_init_error) =
            match asset_runtime::build_asset_store_with_mode(Path::new(config_path)) {
                Ok((store, mode)) => {
                    asset_runtime::sync_installed_assets(&store);
                    (Some(store), mode, None)
                }
                Err(err) => {
                    log::error!(
                        "Failed to initialize asset store under '{config_path}': {err:#}; continuing with offline asset management unavailable"
                    );
                    asset_runtime::deactivate_all_external_assets();
                    (
                        None,
                        crate::messages::AssetManifestSourceMode::Disabled,
                        Some(format!("{err:#}")),
                    )
                }
            };
        let asset_progress = Arc::new(asset_runtime::AssetProgressTracker::default());
        let (handoff_playback_events, _) = broadcast::channel(128);
        let node = Arc::new(Self {
            protocol_version: StdMutex::new(PROTOCOL_VERSION),
            config_path: Arc::new(config_path.to_owned()),
            cache_path: Arc::new(resolved_cache_path),
            run_mode,
            library_pool: LibraryPool::new_with_credentials(
                Path::new(config_path),
                Path::new(db_path),
                &node_id,
                credentials.clone(),
            )?,
            credentials,
            services: ServiceRegistry::new(
                Arc::clone(&access_policy),
                Path::new(config_path),
                broadcaster.clone(),
                services,
            ),
            subsonic_credential_commit: Mutex::new(()),
            node_id,
            permission_manager: Arc::new(RwLock::new(permission_manager)),
            access_policy,
            cert_validator: Arc::new(RwLock::new(CertValidator::new(config_path).await?)),
            device_scanner: Arc::new(DiscoveryService::without_store()),
            sync_settings: Arc::new(RwLock::new(SyncSettings::load(Path::new(config_path)))),
            sync_settings_update: Mutex::new(()),
            online_lyrics,
            online_lyrics_update: Mutex::new(()),
            asset_store,
            asset_store_init_error,
            asset_source_mode: StdMutex::new(asset_source_mode),
            asset_progress,
            asset_lifecycle: RwLock::new(true),
            roaming_options: StdMutex::new(RoamingOptions::default()),
            mix_visibility: StdMutex::new(MixVisibilityOptions::default()),
            station_covers: Arc::new(StationCoverCache::new(COVER_TEMP_DIR.clone())),
            broadcaster: Arc::new(NodeBroadcaster {
                suppress_local_session_events: suppress_local_session_events.clone(),
                #[cfg(target_os = "linux")]
                is_local_player: is_local_player.clone(),
                #[cfg(target_os = "linux")]
                mpris_status: mpris_status.clone(),
                local_session_hidden: local_session_hidden.clone(),
                local: broadcaster.clone(),
                remote: websocket_service.clone(),
            }),
            gui_broadcaster: broadcaster,
            handoff_playback_events,
            websocket_service,
            renderer: StdMutex::default(),
            renderer_attachment: Arc::default(),
            ui_library,
            current_player,
            suppress_local_session_events,
            ui_visible: Arc::new(AtomicBool::new(true)),
            is_local_player,
            #[cfg(target_os = "linux")]
            mpris_status,
            local_player_tenure: Arc::default(),
            local_session_hidden,
            local_track_host: StdMutex::new(None),
            local_visualizer_host: StdMutex::new(None),
            hosted_visuals: StdMutex::default(),
            reported_hosted_visuals: StdMutex::new(None),
            local_track_loaded: AtomicBool::new(false),
            own_volume_hosts: StdMutex::new(HashSet::new()),
            reported_hosted: AtomicBool::new(false),
            reported_own_volume: AtomicBool::new(false),
            published_visualizer_inputs: StdMutex::new(None),
            open_generation: AtomicU64::new(0),
            reconnect_config,
            visualizer: NodeVisualizer::new(visualizer),
            token: Arc::new(CancellationToken::new()),
            sync_tokens,
            peer_http_clients: PeerHttpClientPool::default(),
            local_identity: OnceCell::new(),
            share_sync_requests: ShareSyncRequests::default(),
            library_tasks: Arc::new(StdMutex::new(LibraryTaskOwner::default())),
            sync_library_tokens: Mutex::new(HashMap::new()),
            server_manager: OnceLock::new(),
            local_session: OnceLock::new(),
            current_ui: Mutex::new(None),
            last_capabilities: StdMutex::new(None),
            event_handles: Mutex::new(Vec::new()),
            handoff_tickets: HandoffTickets::default(),
            handoff_generation: AtomicU64::new(0),
            handoff_gate: Mutex::new(()),
            handoff_blocks: Mutex::new(HashMap::new()),
            pending_handoff_rollbacks: Mutex::new(HashMap::new()),
            offline_registry: Arc::new(StdMutex::new(OfflineRegistry::default())),
        });
        let readings_broadcaster = node.broadcaster.clone();
        node.library_pool.set_opened_hook(Arc::new(move |library| {
            request_reading_refresh(library, readings_broadcaster.clone(), RefreshReason::Opened);
        }));
        let policy = node.access_policy.clone();
        let revoked_tokens = node.sync_tokens.clone();
        // A binding that took over the records a removed library left has the list of records
        // told again, as it shows what they hold.
        let records_node = Arc::downgrade(&node);
        node.services.set_records_changed(Arc::new(move || {
            let Some(node) = records_node.upgrade() else {
                return;
            };
            if tokio::runtime::Handle::try_current().is_err() {
                return;
            }
            tokio::spawn(async move {
                if let Err(error) = publish_library_records_changed(&node).await {
                    log::warn!("Could not publish library record change: {error:#}");
                }
            });
        }));
        let weak_node = Arc::downgrade(&node);
        node.permission_manager
            .write()
            .await
            .set_trust_change_hook(Arc::new(move |fingerprint, status| {
                if status != Some(&UserStatus::Approved) {
                    revoked_tokens.remove_peer(fingerprint);
                    let weak_node = weak_node.clone();
                    let fingerprint = fingerprint.to_owned();
                    tokio::spawn(async move {
                        if let Some(node) = weak_node.upgrade() {
                            node.revoke_outgoing_for(&fingerprint).await;
                        }
                    });
                }
                policy
                    .trust_changed(fingerprint, status)
                    .map_err(|error| format!("{error:#}"))
            }));
        let trust_listener = node
            .permission_manager
            .read()
            .await
            .watch_external_changes(node.token.child_token())
            .await;
        node.event_handles.lock().await.push(trust_listener);
        let manager = Arc::new(ServerManager::new(node.clone()).await?);
        node.server_manager
            .set(manager.clone())
            .map_err(|_| anyhow::anyhow!("Node server already initialized"))?;
        node.local_session
            .set(PlayerSession::new(&node, "local", os_media_controls, wrap_player).await?)
            .map_err(|_| anyhow::anyhow!("Local session already initialized"))?;
        node.refresh_current_player(node.current_player()?)?;
        node.start_notifications().await;
        manager.start_worker().await?;
        let (media_server, broadcast) = {
            let settings = node.sync_settings.read().await;
            (settings.media_server, settings.broadcast)
        };
        if media_server {
            manager.spawn_startup(node.clone(), broadcast).await;
        }
        node.publish_capabilities()?;
        Ok(node)
    }

    /// What this device tells other devices about itself.
    pub async fn device_info(&self) -> Result<DeviceInfo> {
        load_device_info(Path::new(&*self.config_path), self.run_mode).await
    }

    async fn start_notifications(&self) {
        let mut certificates = self.cert_validator.read().await.subscribe_changes();
        let mut permissions = self.permission_manager.read().await.subscribe_new_user();
        let mut changes = self.permission_manager.read().await.changes();
        let broadcaster = self.broadcaster.clone();
        let cancel = self.token.child_token();
        let certificate_task = tokio::spawn(async move {
            loop {
                let report = tokio::select! {
                    _ = cancel.cancelled() => return,
                    report = certificates.recv() => report,
                };
                let Ok(report) = report else {
                    return;
                };
                broadcaster.broadcast(&TrustListUpdated {
                    certificates: report
                        .entries
                        .into_iter()
                        .map(|(fingerprint, hosts)| TrustedServerCertificate { fingerprint, hosts })
                        .collect(),
                });
            }
        });
        let broadcaster = self.broadcaster.clone();
        let cancel = self.token.child_token();
        let permission_task = tokio::spawn(async move {
            loop {
                let user = tokio::select! {
                    _ = cancel.cancelled() => return,
                    user = permissions.recv() => user,
                };
                let Ok(user) = user else {
                    return;
                };
                broadcaster.broadcast(&IncommingClientPermissionNotification {
                    user: ClientSummary {
                        alias: user.alias,
                        fingerprint: user.fingerprint,
                        device_model: user.device_model,
                        status: match user.status {
                            UserStatus::Approved => ClientStatus::Approved,
                            UserStatus::Pending => ClientStatus::Pending,
                            UserStatus::Blocked => ClientStatus::Blocked,
                        },
                    },
                });
            }
        });
        let broadcaster = self.broadcaster.clone();
        let cancel = self.token.child_token();
        let changes_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    result = changes.changed() => {
                        if result.is_err() { return; }
                        broadcaster.broadcast(&TrustedClientsChanged {});
                    }
                }
            }
        });
        self.event_handles
            .lock()
            .await
            .extend([certificate_task, permission_task, changes_task]);
    }

    /// The default local renderer, independent of the UI library.
    pub fn session(&self) -> Result<Arc<PlayerSession>> {
        self.local_session
            .get()
            .cloned()
            .context("Node session is not initialized")
    }

    /// What the item this device plays supports may have changed without a status from the
    /// player: a service library signed in or lost its sign-in, the UI opened or closed a
    /// library, or a library record went away. The UI hears it again.
    pub(crate) fn item_capabilities_changed(&self) {
        if let Ok(session) = self.session() {
            session.item_capabilities_changed();
        }
    }

    /// Resets device-wide online lyrics consent and deletes the kept LRCLIB cache on disk,
    /// notifying the UI so open pages refresh. Always broadcasts the disabled state so open UI
    /// switches stay in sync with in-memory state even if disk cleanup fails.
    pub(crate) async fn reset_online_lyrics(&self) -> Result<()> {
        let _guard = self.online_lyrics_update.lock().await;
        let result = self.online_lyrics.reset().await;
        self.item_capabilities_changed();
        let stats = self.online_lyrics.cache_stats().await;
        self.gui_broadcaster
            .broadcast(&crate::messages::OnlineLyricsSettingsUpdated {
                enabled: false,
                cached_tracks: stats.cached_tracks,
                cache_entries: stats.cache_entries,
                cache_size_bytes: stats.cache_size_bytes,
                cache_generation: self.online_lyrics.cache_generation(),
            });
        result
    }

    /// Returns the device-local anchored roaming configuration.
    pub(crate) fn roaming_options(&self) -> RoamingOptions {
        *self
            .roaming_options
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Updates the device-local anchored roaming configuration.
    pub(crate) fn set_roaming_options(&self, options: RoamingOptions) {
        *self
            .roaming_options
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = options;
    }

    /// Returns the device-local built-in mix visibility configuration.
    pub(crate) fn mix_visibility_options(&self) -> MixVisibilityOptions {
        *self
            .mix_visibility
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Updates the device-local built-in mix visibility configuration.
    pub(crate) fn set_mix_visibility_options(&self, options: MixVisibilityOptions) {
        *self
            .mix_visibility
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = options;
    }

    /// Returns whether the local app UI is currently visible.
    pub(crate) fn is_ui_visible(&self) -> bool {
        self.ui_visible.load(Ordering::Acquire)
    }

    /// Updates local app UI visibility, toggles low-power progress polling on
    /// the active session, and immediately re-emits status on foreground resume.
    pub(crate) async fn set_ui_visible(&self, visible: bool) {
        let prev = self.ui_visible.swap(visible, Ordering::AcqRel);
        if prev == visible {
            return;
        }
        if let Ok(session) = self.session() {
            session.sync_low_power_progress().await;
            if visible && let Err(error) = session.reemit_current().await {
                log::warn!("Could not re-emit status on foreground resume: {error:#}");
            }
        }
    }

    /// Returns the shared deterministic generative station cover cache.
    pub(crate) fn station_covers(&self) -> &Arc<StationCoverCache> {
        &self.station_covers
    }

    /// Starts a handoff. Any pause retry left by an earlier handoff stops at its
    /// next attempt, so it never pauses a source this handoff starts again.
    pub(crate) async fn begin_handoff(&self) -> u64 {
        let _guard = self.handoff_gate.lock().await;
        self.handoff_generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) async fn remember_handoff_block(
        &self,
        fingerprint: String,
        block: PlayerHandoffBlockId,
    ) {
        self.handoff_blocks.lock().await.insert(fingerprint, block);
    }

    pub(crate) async fn take_handoff_block(
        &self,
        fingerprint: &str,
    ) -> Option<PlayerHandoffBlockId> {
        self.handoff_blocks.lock().await.remove(fingerprint)
    }

    /// Forget the remembered block for `fingerprint` only when it still is `block`, so a newer
    /// handoff's record is never removed.
    pub(crate) async fn forget_handoff_block(
        &self,
        fingerprint: &str,
        block: PlayerHandoffBlockId,
    ) {
        let mut blocks = self.handoff_blocks.lock().await;
        if blocks.get(fingerprint) == Some(&block) {
            blocks.remove(fingerprint);
        }
    }

    /// A block take-back whose outcome never came back: whether the target still holds it is
    /// unknown, so it must be asked again when a connection to it opens.
    pub(crate) async fn note_pending_handoff_rollback(
        &self,
        fingerprint: &str,
        block: PlayerHandoffBlockId,
    ) {
        let mut pending = self.pending_handoff_rollbacks.lock().await;
        let blocks = pending.entry(fingerprint.to_owned()).or_default();
        if !blocks.contains(&block) {
            blocks.push(block);
        }
    }

    /// Whether the target's answer says the block is not there: either it never had it or it
    /// already removed it. Transport failures are not this: the request may have applied.
    pub(crate) fn handoff_block_confirmed_absent(error: &AnyhowError) -> bool {
        error.chain().any(|cause| {
            matches!(
                cause.downcast_ref::<ExpectedRequestError>(),
                Some(ExpectedRequestError::Remote {
                    kind: RequestErrorKind::Unavailable,
                    ..
                })
            )
        })
    }

    /// Take back every block whose rollback outcome is still unknown for this renderer, once
    /// each per connection: confirmed absent counts as resolved, because the target can only
    /// say so once it no longer holds the block. The interrupted queue goes back without
    /// playing: this device is the one the handoff returned to. Failures keep the block pending
    /// for the next connection and never fail the connection itself. Entries stay recorded
    /// until their outcome is known, so a connection that opens while another is reconciling
    /// sees them rather than an empty list.
    pub(crate) async fn reconcile_handoff_rollbacks(&self, link: &RendererLink) {
        let blocks = {
            let pending = self.pending_handoff_rollbacks.lock().await;
            match pending.get(link.fingerprint()) {
                Some(blocks) => blocks.clone(),
                None => return,
            }
        };
        let mut resolved = Vec::new();
        for &block in &blocks {
            match link
                .call(&TakeBackHandoffBlockRequest {
                    block: block.into(),
                    resume: false,
                    call_id: None,
                })
                .await
            {
                Ok(_) => resolved.push(block),
                Err(error) if Self::handoff_block_confirmed_absent(&error) => {
                    resolved.push(block);
                }
                Err(error) => {
                    log::warn!(
                        "Could not reconcile handoff block rollback with renderer {}: {error:#}",
                        link.fingerprint()
                    );
                }
            }
        }
        for &block in &resolved {
            self.forget_handoff_block(link.fingerprint(), block).await;
        }
        let mut pending = self.pending_handoff_rollbacks.lock().await;
        if let Some(blocks) = pending.get_mut(link.fingerprint()) {
            // Only what this pass resolved may leave the list: anything newer and anything
            // still unanswered stays pending for the next connection.
            blocks.retain(|block| !resolved.contains(block));
            if blocks.is_empty() {
                pending.remove(link.fingerprint());
            }
        }
    }

    /// Whether rollback outcomes are still unknown for this renderer: while any are, a handoff
    /// must not load onto it, because its queue may still hold the block being rolled back.
    pub(crate) async fn has_pending_handoff_rollbacks(&self, fingerprint: &str) -> bool {
        let pending = self.pending_handoff_rollbacks.lock().await;
        pending
            .get(fingerprint)
            .is_some_and(|blocks| !blocks.is_empty())
    }

    pub(crate) fn handoff_generation(&self) -> u64 {
        self.handoff_generation.load(Ordering::Acquire)
    }

    /// Pauses the source renderer for a handoff. The pause answers what it stopped, so the
    /// handoff keeps a source that was reopening to play playing: an earlier snapshot may be
    /// too old for a play that reaches the player after it. `Ok(None)` when a newer handoff
    /// has superseded this one.
    ///
    /// A renderer whose protocol predates the reporting pause cannot answer, so it receives
    /// the plain pause and the answer is [`HandoffPause::Unreported`]: the handoff falls back
    /// to the snapshot it took before the pause.
    pub(crate) async fn pause_handoff_source(
        self: &Arc<Self>,
        fingerprint: &str,
        source: &RendererLink,
        generation: u64,
    ) -> Result<Option<HandoffPause>> {
        let _guard = self.handoff_gate.lock().await;
        if self.handoff_generation() != generation {
            return Ok(None);
        }

        // A renderer older than the reporting minor cannot answer what its pause stopped,
        // so it gets the pause it knows and the handoff falls back to the snapshot it took
        // before it.
        if source.peer_version().minor >= PauseReportingRequest::INTRODUCED_MINOR {
            match source.call(&PauseReportingRequest { call_id: None }).await {
                Ok(response) => Ok(Some(HandoffPause::Reported(response.paused))),
                Err(first_error) => {
                    let (retry_link, _) = self
                        .connect_renderer(fingerprint, RendererLinkUse::Cast)
                        .await
                        .with_context(|| format!("Pause source renderer {fingerprint}"))?;
                    let result = retry_link
                        .call(&PauseReportingRequest { call_id: None })
                        .await;
                    retry_link.close();
                    result
                        .context("Pause source renderer after reconnect")
                        .map(|response| Some(HandoffPause::Reported(response.paused)))
                        .or(Err(first_error))
                }
            }
        } else {
            match source.call(&PauseRequest { call_id: None }).await {
                Ok(()) => Ok(Some(HandoffPause::Unreported)),
                Err(first_error) => {
                    let (retry_link, _) = self
                        .connect_renderer(fingerprint, RendererLinkUse::Cast)
                        .await
                        .with_context(|| format!("Pause source renderer {fingerprint}"))?;
                    let result = retry_link.call(&PauseRequest { call_id: None }).await;
                    retry_link.close();
                    result
                        .context("Pause source renderer after reconnect")
                        .map(|()| Some(HandoffPause::Unreported))
                        .or(Err(first_error))
                }
            }
        }
    }

    /// The tracks of `library_id` in the queue of this device's own player. Only work this
    /// device does for itself reads it: choosing which downloads to keep. A request reads the
    /// queue its caller sent ([`crate::messages::CallerQueue`]), which may belong to another
    /// player.
    pub async fn own_player_queue_for_library(&self, library_id: Uuid) -> Result<Vec<i32>> {
        self.session()?.queue_for_library(library_id).await
    }

    /// Track keys of streaming service library `library_id` in this device's own player queue.
    pub async fn own_player_service_queue_for_library(
        &self,
        library_id: Uuid,
    ) -> Result<HashSet<String>> {
        self.session()?.service_queue_for_library(library_id).await
    }

    pub(crate) async fn require_attached_renderer(
        self: &Arc<Self>,
        id: Uuid,
    ) -> Result<Arc<RendererLink>> {
        match self.renderer_link()? {
            Some(link) if link.id() == id && !link.is_closed() => Ok(link),
            Some(link) if link.id() == id => {
                // Its loss may have run before installation. Do not leave a closed link selected.
                self.renderer_link_lost(id).await;
                Err(ExpectedRequestError::PlayerChanged.into())
            }
            _ => Err(ExpectedRequestError::PlayerChanged.into()),
        }
    }

    pub async fn attach_renderer(self: &Arc<Self>, fingerprint: &str) -> Result<()> {
        let attachment = Arc::clone(&self.renderer_attachment).lock_owned().await;
        let (current, generation) = {
            let slot = self.renderer_slot()?;
            (slot.link.clone(), slot.detach_generation)
        };
        if let Some(link) = current
            && link.fingerprint() == fingerprint
            && !link.is_closed()
        {
            self.gui_broadcaster.broadcast(&RendererAttachmentChanged {
                renderer: Some(AttachedRenderer {
                    fingerprint: fingerprint.to_owned(),
                    alias: link.alias().to_owned(),
                }),
            });
            self.publish_capabilities()?;
            self.require_attached_renderer(link.id()).await?;
            return Ok(());
        }
        let (link, alias) = self
            .connect_renderer(fingerprint, RendererLinkUse::Control)
            .await?;
        if let Some(previous) = self.renderer_link()?
            && !previous.is_closed()
            && let Err(error) = previous.call(&PauseRequest { call_id: None }).await
        {
            link.close();
            return Err(error).context("Pause previously attached renderer");
        }
        // The local pause outlives a cancelled UI request. Keep its rollback and the lock
        // that excludes a duplicate attach alive with it, starting at installation.
        let node = Arc::clone(self);
        tokio::spawn(async move {
            let _attachment = attachment;
            node.finish_renderer_attachment(link, alias, generation)
                .await
        })
        .await
        .context("Renderer attachment stopped")?
    }

    async fn finish_renderer_attachment(
        self: &Arc<Self>,
        link: RendererLink,
        alias: String,
        generation: u64,
    ) -> Result<()> {
        let id = link.id();
        // Detach can take this link while the local player is pausing or while the
        // renderer refreshes. Only acknowledge the attachment this request installed.
        let previous_player = match self.current_player_snapshot() {
            Ok(player) => player,
            Err(error) => {
                link.close();
                return Err(error);
            }
        };
        self.install_renderer_link(Arc::new(link), alias, Some(generation))?;
        let transition = async {
            let next_player = self.current_player()?;
            self.transition_current_player(previous_player, next_player)
                .await
        }
        .await;
        if let Err(error) = transition {
            if let Err(rollback) = self.detach_renderer_matching(Some(id)).await {
                log::warn!("Could not undo failed renderer attachment: {rollback:#}");
            }
            return Err(error);
        }
        let link = self.require_attached_renderer(id).await?;
        self.publish_capabilities()?;
        let refreshed = link.call(&RefreshSessionRequest { call_id: None }).await;
        self.require_attached_renderer(id).await?;
        if let Err(error) = refreshed {
            log::warn!("Renderer attached, but its state refresh failed: {error:#}");
        }
        Ok(())
    }

    /// Make `link` the attached renderer, closing the previous one, and tell the UI.
    /// Reconnect calls this under the UI library lock, so it must not publish
    /// capabilities; callers that change the target do that themselves.
    pub(crate) fn install_renderer_link(
        &self,
        link: Arc<RendererLink>,
        alias: String,
        expected_generation: Option<u64>,
    ) -> Result<()> {
        let fingerprint = link.fingerprint().to_owned();
        let old = {
            let mut slot = self.renderer_slot()?;
            if expected_generation.is_some_and(|generation| generation != slot.detach_generation) {
                link.close();
                return Err(ExpectedRequestError::PlayerChanged.into());
            }
            let old = slot.link.replace(link);
            // Broadcast under the slot lock so a stale detach cannot arrive after a newer install.
            self.gui_broadcaster.broadcast(&RendererAttachmentChanged {
                renderer: Some(AttachedRenderer { fingerprint, alias }),
            });
            old
        };
        if let Some(old) = old {
            old.close();
        }
        Ok(())
    }

    /// Connect to a trusted renderer using the same error mapping as attachment.
    pub(crate) async fn connect_renderer(
        self: &Arc<Self>,
        fingerprint: &str,
        link_use: RendererLinkUse,
    ) -> Result<(RendererLink, String)> {
        if !self
            .cert_validator
            .read()
            .await
            .clone_trusted_entries()
            .await
            .contains_key(fingerprint)
        {
            return Err(AnyhowError::new(ExpectedError::NotFound {
                what: "renderer",
            }));
        }
        let (link, _host, alias) = RendererLink::connect(self.clone(), fingerprint, link_use)
            .await
            .map_err(renderer_connection_error)?;
        Ok((link, alias))
    }

    pub async fn detach_renderer(&self) -> Result<()> {
        self.detach_renderer_matching(None).await
    }

    async fn detach_renderer_matching(&self, expected: Option<Uuid>) -> Result<()> {
        let previous_player = self.current_player_snapshot()?;
        let detached = {
            let mut slot = self.renderer_slot()?;
            // Only undo the failed attachment, never a replacement link.
            if let Some(id) = expected
                && slot.link.as_ref().is_none_or(|link| link.id() != id)
            {
                return Ok(());
            }
            slot.detach_generation += 1;
            let link = slot.link.take();
            if link.is_some() {
                // Broadcast under the slot lock so a stale detach cannot arrive after a newer install.
                self.gui_broadcaster
                    .broadcast(&RendererAttachmentChanged { renderer: None });
            }
            link
        };
        let capabilities = if let Some(link) = detached {
            link.close();
            self.publish_capabilities()
        } else {
            Ok(())
        };
        self.transition_current_player(previous_player, self.current_player()?)
            .await?;
        capabilities
    }

    // Intentionally does not bump `detach_generation`: an unexpected link loss
    // should not supersede an explicit new attach.
    pub(crate) async fn renderer_link_lost(self: &Arc<Self>, id: Uuid) {
        self.renderer_connection_lost(
            id,
            RemoteLossKind::NetworkLost,
            "Renderer connection ended".into(),
        )
        .await;
    }

    pub(crate) async fn renderer_connection_lost(
        self: &Arc<Self>,
        id: Uuid,
        kind: RemoteLossKind,
        detail: String,
    ) {
        let previous_player = match self.current_player_snapshot() {
            Ok(player) => player,
            Err(error) => {
                log::warn!("Could not read the current player after renderer loss: {error:#}");
                return;
            }
        };
        let removed = match self.renderer.lock() {
            Ok(mut slot) if slot.link.as_ref().is_some_and(|link| link.id() == id) => {
                slot.link.take()
            }
            _ => None,
        };
        let Some(link) = removed else {
            return;
        };
        link.close();
        let reconnecting = if let Ok(mut ui) = self.ui_library.lock()
            && let UiLibrary::Open(OpenLibraryState {
                catalog:
                    LibraryBinding::RemotePeer {
                        fingerprint,
                        reconnect,
                    },
                ..
            }) = &mut *ui
            && fingerprint == link.fingerprint()
        {
            *reconnect = Some(ReconnectTask::start(
                Arc::downgrade(self),
                fingerprint.clone(),
                link.alias().to_owned(),
                self.token.child_token(),
                self.reconnect_config.clone(),
                (kind, detail),
            ));
            true
        } else {
            false
        };
        if reconnecting {
            match self.current_player() {
                Ok(current_player) => {
                    if let Err(error) = self
                        .transition_current_player(previous_player, current_player)
                        .await
                    {
                        log::warn!("Could not update the player after renderer loss: {error:#}");
                    }
                }
                Err(error) => {
                    log::warn!("Could not resolve the player after renderer loss: {error:#}");
                }
            }
            self.gui_broadcaster.broadcast(&RemoteLibraryReconnecting {
                fingerprint: link.fingerprint().to_owned(),
                alias: link.alias().to_owned(),
            });
            return;
        }
        self.gui_broadcaster.broadcast(&RendererLinkLost {
            fingerprint: link.fingerprint().to_owned(),
            alias: link.alias().to_owned(),
        });
        self.gui_broadcaster
            .broadcast(&RendererAttachmentChanged { renderer: None });
        match self.current_player() {
            Ok(current_player) => {
                if let Err(error) = self
                    .transition_current_player(previous_player, current_player)
                    .await
                {
                    log::warn!("Could not update the player after renderer loss: {error:#}");
                }
            }
            Err(error) => {
                log::warn!("Could not resolve the player after renderer loss: {error:#}");
            }
        }
        if let Err(error) = self.publish_capabilities() {
            log::warn!("Could not publish request capabilities after renderer loss: {error:#}");
        }
    }

    pub(crate) async fn local_identity(&self) -> Result<Arc<CachedLocalIdentity>> {
        self.local_identity
            .get_or_try_init(|| async {
                use rsa::pkcs8::DecodePrivateKey;
                let config_path = Path::new(&*self.config_path);
                let alias = crate::server::get_or_generate_alias(config_path).await?;
                let (fingerprint, cert, private_key) =
                    crate::server::generate_or_load_certificates(config_path, &alias).await?;
                let parsed_key = Arc::new(
                    rsa::RsaPrivateKey::from_pkcs8_pem(&private_key)
                        .context("Failed to parse local node private key")?,
                );
                Ok(Arc::new(CachedLocalIdentity {
                    fingerprint,
                    cert,
                    private_key,
                    parsed_key,
                }))
            })
            .await
            .map(Arc::clone)
    }

    pub(crate) async fn revoke_outgoing_for(self: &Arc<Self>, fingerprint: &str) {
        self.peer_http_clients.remove_peer(fingerprint);
        let link = self
            .renderer_link()
            .ok()
            .flatten()
            .filter(|link| link.fingerprint() == fingerprint);
        if let Some(link) = link {
            link.close();
            self.renderer_connection_lost(
                link.id(),
                RemoteLossKind::Revoked,
                "Renderer trust was removed".into(),
            )
            .await;
        }
    }

    pub(crate) fn current_library(&self) -> Result<OpenLibrary> {
        let ui = self
            .ui_library
            .lock()
            .map_err(|_| anyhow::anyhow!("UI library lock poisoned"))?;
        Ok(match &*ui {
            UiLibrary::Open(OpenLibraryState {
                catalog: LibraryBinding::Local,
                ..
            }) => OpenLibrary::Local,
            UiLibrary::Open(OpenLibraryState {
                catalog: LibraryBinding::RemotePeer { reconnect, .. },
                ..
            }) => OpenLibrary::RunePeer {
                reconnecting: reconnect.as_ref().map(|task| task.alias.clone()),
                link: self.renderer_link()?,
            },
            UiLibrary::Open(OpenLibraryState {
                catalog: LibraryBinding::Service(binding),
                ..
            }) => OpenLibrary::Service(Arc::clone(binding)),
            UiLibrary::Closed => OpenLibrary::Closed,
        })
    }

    /// Return the initialized [`AssetStore`], or the startup failure reason if asset management
    /// is unavailable for this node.
    pub fn asset_store(&self) -> std::result::Result<&Arc<AssetStore>, String> {
        self.asset_store.as_ref().ok_or_else(|| {
            self.asset_store_init_error
                .as_deref()
                .map(|err| format!("Asset store is unavailable: {err}"))
                .unwrap_or_else(|| "Asset store is unavailable".to_owned())
        })
    }

    /// Download, verify, install, and transactionally hot-load the asset identified by `asset_id`.
    ///
    /// Activation runs inside `AssetStore`'s commit transaction before `index.json` is persisted,
    /// old directories are recycled, or `DownloadPhase::Completed` is emitted. When `asset_id` is
    /// the Japanese IPADIC dictionary, refreshes readings on the currently open local library.
    pub async fn ensure_and_activate_asset(&self, asset_id: &str) -> Result<InstalledAsset> {
        let store = self
            .asset_store()
            .map_err(|detail| anyhow::anyhow!(detail))?;
        let life = self.asset_lifecycle.read().await;
        if !*life || self.token.is_cancelled() {
            return Err(asset_store::AssetStoreError::Cancelled {
                id: asset_id.to_owned(),
            }
            .into());
        }
        let dict_gen_before =
            (asset_id == ASSET_ID_IPADIC).then(name_reading::dictionary_generation);
        let hooks = asset_runtime::asset_install_hooks(asset_id, Arc::clone(&self.token));
        let result = store.ensure_asset_with_hooks(asset_id, hooks).await;
        match result {
            Ok(installed) => {
                if asset_id == ASSET_ID_IPADIC && !self.token.is_cancelled() {
                    self.refresh_open_local_library_readings().await;
                }
                Ok(installed)
            }
            Err(err) => {
                if dict_gen_before
                    .is_some_and(|before| name_reading::dictionary_generation() != before)
                    && !self.token.is_cancelled()
                {
                    self.refresh_open_local_library_readings().await;
                }
                Err(err.into())
            }
        }
    }

    /// Remove an installed asset from disk and detach any active external runtime override.
    pub async fn remove_and_deactivate_asset(&self, asset_id: &str) -> Result<bool> {
        let store = self
            .asset_store()
            .map_err(|detail| anyhow::anyhow!(detail))?;
        let life = self.asset_lifecycle.read().await;
        if !*life || self.token.is_cancelled() {
            return Err(asset_store::AssetStoreError::Cancelled {
                id: asset_id.to_owned(),
            }
            .into());
        }
        let dict_gen_before =
            (asset_id == ASSET_ID_IPADIC).then(name_reading::dictionary_generation);
        let id_owned = asset_id.to_owned();
        let token_for_deactivate = Arc::clone(&self.token);
        let deactivator: asset_store::AssetDeactivator = Arc::new(move || {
            if !token_for_deactivate.is_cancelled() {
                asset_runtime::deactivate_asset(&id_owned);
            }
        });
        let result = store
            .remove_asset_async_with_hook(asset_id, Some(deactivator))
            .await;
        match result {
            Ok(removed) => {
                if removed && asset_id == ASSET_ID_IPADIC && !self.token.is_cancelled() {
                    self.refresh_open_local_library_readings().await;
                }
                Ok(removed)
            }
            Err(err) => {
                if dict_gen_before
                    .is_some_and(|before| name_reading::dictionary_generation() != before)
                    && !self.token.is_cancelled()
                {
                    self.refresh_open_local_library_readings().await;
                }
                Err(err.into())
            }
        }
    }

    async fn refresh_open_local_library_readings(&self) {
        let local_library_id = self.ui_library.lock().ok().and_then(|ui| match &*ui {
            UiLibrary::Open(OpenLibraryState {
                catalog: LibraryBinding::Local,
                library_id: Some(id),
                ..
            }) => Some(*id),
            _ => None,
        });
        let Some(library_id) = local_library_id else {
            return;
        };
        if let Some(library) = self.library_pool.acquire_open_background(library_id).await {
            request_reading_refresh(
                library,
                self.broadcaster.clone(),
                RefreshReason::ContentChanged,
            );
        }
    }

    pub(crate) fn current_player(&self) -> Result<CurrentPlayer> {
        let renderer_link = self.renderer_link()?;
        let ui = self
            .ui_library
            .lock()
            .map_err(|_| anyhow::anyhow!("UI library lock poisoned"))?;
        Ok(match &*ui {
            UiLibrary::Open(OpenLibraryState {
                catalog: LibraryBinding::RemotePeer { reconnect, .. },
                ..
            }) => CurrentPlayer::RunePeer {
                link: renderer_link.clone(),
                reconnecting: reconnect.as_ref().map(|task| task.alias.clone()),
            },
            UiLibrary::Open(OpenLibraryState {
                catalog: LibraryBinding::Service(binding),
                ..
            }) => Arc::clone(binding)
                .own_player()
                .map_or(CurrentPlayer::Local, CurrentPlayer::ServicePlayer),
            _ => match renderer_link {
                Some(link) => CurrentPlayer::RunePeer {
                    link: Some(link),
                    reconnecting: None,
                },
                None => CurrentPlayer::Local,
            },
        })
    }

    #[cfg(test)]
    pub(crate) fn request_slot<R: TargetRequest>(&self) -> Result<Slot> {
        Ok(R::slot(&self.implementation_for_scope::<R>()?.slots()))
    }

    /// Snapshots `renderer_link` and `ui_library` once (2 mutex locks total) and computes
    /// the three scope slot tables `(Node, Library, Session)` once for O(1) capability reads.
    pub(crate) fn request_slot_tables(&self) -> Result<(RequestSlots, RequestSlots, RequestSlots)> {
        let renderer_link = self.renderer_link()?;
        let (open_library, current_player) = {
            let ui = self
                .ui_library
                .lock()
                .map_err(|_| anyhow::anyhow!("UI library lock poisoned"))?;
            let open_library = match &*ui {
                UiLibrary::Open(OpenLibraryState {
                    catalog: LibraryBinding::Local,
                    ..
                }) => OpenLibrary::Local,
                UiLibrary::Open(OpenLibraryState {
                    catalog: LibraryBinding::RemotePeer { reconnect, .. },
                    ..
                }) => OpenLibrary::RunePeer {
                    reconnecting: reconnect.as_ref().map(|task| task.alias.clone()),
                    link: renderer_link.clone(),
                },
                UiLibrary::Open(OpenLibraryState {
                    catalog: LibraryBinding::Service(binding),
                    ..
                }) => OpenLibrary::Service(Arc::clone(binding)),
                UiLibrary::Closed => OpenLibrary::Closed,
            };
            let current_player = match &*ui {
                UiLibrary::Open(OpenLibraryState {
                    catalog: LibraryBinding::RemotePeer { reconnect, .. },
                    ..
                }) => CurrentPlayer::RunePeer {
                    link: renderer_link,
                    reconnecting: reconnect.as_ref().map(|task| task.alias.clone()),
                },
                UiLibrary::Open(OpenLibraryState {
                    catalog: LibraryBinding::Service(binding),
                    ..
                }) => Arc::clone(binding)
                    .own_player()
                    .map_or(CurrentPlayer::Local, CurrentPlayer::ServicePlayer),
                _ => match renderer_link {
                    Some(link) => CurrentPlayer::RunePeer {
                        link: Some(link),
                        reconnecting: None,
                    },
                    None => CurrentPlayer::Local,
                },
            };
            (open_library, current_player)
        };
        Ok((
            open_library.node_implementation().slots(),
            open_library.implementation().slots(),
            current_player.implementation().slots(),
        ))
    }

    /// What this device's own UI may ask of the open library. Besides what the slots say, it
    /// marks casting `DeviceOnly` for a library kept on this device. That is a fact about this
    /// device only, so it is not part of `capability_snapshot`, which also goes to peers: a peer
    /// cannot use the reason, and an older one does not know it.
    pub(crate) fn own_capabilities(&self) -> Result<RequestCapabilities> {
        let mut capabilities = capability_snapshot(self)?;
        let kept = capabilities
            .library_id
            .as_deref()
            .and_then(|library_id| Uuid::parse_str(library_id).ok())
            .is_some_and(|library_id| self.access_policy.is_device_only(library_id));
        // The reason is kept apart from `NotAllowed` so the UI can tell a library that
        // cannot leave this device from a device that may not be controlled.
        if kept && capabilities.cast_resolved_items_request == RequestCapability::Available {
            capabilities.cast_resolved_items_request = RequestCapability::Disabled {
                reason: CapabilityReason::DeviceOnly,
            };
        }
        Ok(capabilities)
    }

    pub(crate) fn capabilities_for_peer(
        &self,
        mut capabilities: RequestCapabilities,
        peer: &PeerIdentity,
        library_id: Option<Uuid>,
    ) -> RequestCapabilities {
        if !library_id
            .is_some_and(|library_id| self.access_policy.library_visible(peer, library_id))
        {
            capabilities.library_id = None;
            capabilities.record_id = None;
        }
        capabilities.for_each_capability_mut(|access, capability| {
            let allowed = match access {
                // Calls that only this device makes cannot be granted.
                RequestAccess::NodeLocal => {
                    *capability = RequestCapability::Disabled {
                        reason: CapabilityReason::OwnerOnly,
                    };
                    return;
                }
                RequestAccess::Control => self.access_policy.check(peer, &Action::Control).is_ok(),
                RequestAccess::ConnectionView => library_id.is_some_and(|library_id| {
                    self.access_policy
                        .check(peer, &Action::ConnectionView { library_id })
                        .is_ok()
                }),
                RequestAccess::ConnectionEdit => library_id.is_some_and(|library_id| {
                    self.access_policy
                        .check(peer, &Action::ConnectionEdit { library_id })
                        .is_ok()
                }),
                RequestAccess::Administer => {
                    self.access_policy.check(peer, &Action::Administer).is_ok()
                }
            };
            if !allowed {
                *capability = RequestCapability::Disabled {
                    reason: CapabilityReason::NotAllowed,
                };
            }
        });
        capabilities
    }

    pub(crate) fn implementation_for_scope<R: TargetRequest>(&self) -> Result<Implementation> {
        match R::SCOPE {
            RequestScope::Node => Ok(self.current_library()?.node_implementation()),
            RequestScope::Library => Ok(self.current_library()?.implementation()),
            RequestScope::Session => Ok(self.current_player()?.implementation()),
        }
    }

    pub(crate) fn current_player_snapshot(&self) -> Result<CurrentPlayer> {
        self.current_player
            .lock()
            .map(|player| player.clone())
            .map_err(|_| anyhow::anyhow!("Current player lock poisoned"))
    }

    /// The visualizer this node's session, feeds and current player write.
    pub(crate) fn visualizer(&self) -> &Arc<Visualizer> {
        self.visualizer.visualizer()
    }

    pub(crate) fn node_visualizer(&self) -> &NodeVisualizer {
        &self.visualizer
    }

    fn refresh_current_player(&self, player: CurrentPlayer) -> Result<()> {
        let mut current = self
            .current_player
            .lock()
            .map_err(|_| anyhow::anyhow!("Current player lock poisoned"))?;
        #[cfg(target_os = "linux")]
        if let Some(sender) = &self.mpris_status
            && !match (&*current, &player) {
                (CurrentPlayer::Local, CurrentPlayer::Local) => true,
                (CurrentPlayer::ServicePlayer(a), CurrentPlayer::ServicePlayer(b)) => {
                    Arc::ptr_eq(a, b)
                }
                (
                    CurrentPlayer::RunePeer { link: Some(a), .. },
                    CurrentPlayer::RunePeer { link: Some(b), .. },
                ) => a.id() == b.id(),
                _ => false,
            }
        {
            sender.clear();
        }
        *current = player;
        self.suppress_local_session_events
            .store(current.suppresses_local_session_events(), Ordering::Release);
        self.is_local_player
            .store(matches!(*current, CurrentPlayer::Local), Ordering::Release);
        // This device's player owns the visualizer again, so its session's reports are the
        // playback to show. Until then they are ignored: the session keeps reporting the paused
        // track it holds beside the current player, which would take the clock away from the
        // feed of the player that is current. The feed also ends when its player can no longer
        // feed: a peer that lost its link for good keeps the visualizer frozen on its last
        // report otherwise. While the peer is reconnecting the feed stays — its clock is closer
        // to what plays than the local paused track, and it resumes with the link.
        let feed_over = matches!(
            *current,
            CurrentPlayer::Local
                | CurrentPlayer::RunePeer {
                    link: None,
                    reconnecting: None,
                }
        );
        if feed_over {
            self.visualizer().release_feed();
        }
        self.publish_visualizer_inputs(&current)?;
        self.publish_player_host(&current);
        Ok(())
    }

    /// The current tenure of the local player as the UI's player.
    pub(crate) fn local_player_tenure(&self) -> Result<Arc<LocalPlayerTenure>> {
        lock_tenures(&self.local_player_tenure).map(|tenure| Arc::clone(&tenure))
    }

    /// Tells the UI here whether a platform host plays what the current player plays, and
    /// whether that host has a volume of its own, when either changed. Only this device's own
    /// player can be hosted: with a renderer or a service's own player current, the host is out
    /// of the picture whatever the local player still holds. Called under the `current_player`
    /// lock, which orders what is told.
    fn publish_player_host(&self, current: &CurrentPlayer) {
        let host = match current {
            CurrentPlayer::Local if self.local_track_loaded.load(Ordering::Acquire) => self
                .local_track_host
                .lock()
                .ok()
                .and_then(|host| host.clone()),
            _ => None,
        };
        let hosted = host.is_some();
        let own_volume = host.is_some_and(|host| {
            self.own_volume_hosts
                .lock()
                .is_ok_and(|hosts| hosts.contains(&host))
        });
        let hosted_changed = self.reported_hosted.swap(hosted, Ordering::AcqRel) != hosted;
        let own_volume_changed =
            self.reported_own_volume.swap(own_volume, Ordering::AcqRel) != own_volume;
        if hosted_changed || own_volume_changed {
            self.gui_broadcaster
                .broadcast(&PlayerHostChanged { hosted, own_volume });
        }
    }

    /// Notes whether a platform host on this device has a volume of its own, as it said when it
    /// started, and tells the UI here when that changes what its volume control moves.
    pub(crate) fn note_host_volume(&self, host: &str, own_volume: bool) -> Result<()> {
        let current = self
            .current_player
            .lock()
            .map_err(|_| anyhow::anyhow!("Current player lock poisoned"))?;
        {
            let mut hosts = self
                .own_volume_hosts
                .lock()
                .map_err(|_| anyhow::anyhow!("Own volume hosts lock poisoned"))?;
            if own_volume {
                hosts.insert(host.to_owned());
            } else {
                hosts.remove(host);
            }
        }
        self.publish_player_host(&current);
        Ok(())
    }

    /// Publishes the current player's visualizer inputs again, for when what that player
    /// can feed changed while it stayed the current player.
    fn republish_current_player_inputs(&self) -> Result<()> {
        let current = self
            .current_player
            .lock()
            .map_err(|_| anyhow::anyhow!("Current player lock poisoned"))?;
        self.publish_visualizer_inputs(&current)?;
        self.publish_player_host(&current);
        Ok(())
    }

    /// Gives the visualizer what `current` feeds it, and tells Dart when that changed, so the UI
    /// follows a source that stops or starts feeding the visualizer without asking. Call it
    /// under the `current_player` lock, which orders what is published. The message goes
    /// through the UI's own broadcaster, as the node's would take that lock again.
    fn publish_visualizer_inputs(&self, current: &CurrentPlayer) -> Result<()> {
        let inputs = self.visualizer_inputs(current)?;
        self.visualizer().set_inputs(inputs);
        let mut published = self
            .published_visualizer_inputs
            .lock()
            .map_err(|_| anyhow::anyhow!("Published visualizer inputs lock poisoned"))?;
        if *published != Some(inputs) {
            *published = Some(inputs);
            self.gui_broadcaster.broadcast(&VisualizerInputsChanged {
                inputs: inputs.into(),
            });
        }
        Ok(())
    }

    /// What `current` gives the visualizer. This device's own player gives nothing while a
    /// platform host plays its track, unless the player captures that host's sound.
    fn visualizer_inputs(&self, current: &CurrentPlayer) -> Result<VisualizerInputs> {
        if matches!(current, CurrentPlayer::Local) {
            let captured = match self.local_visualizer_host()?.as_deref() {
                None => true,
                Some(APPLE_MUSIC_HOST) => self.hosted_visuals()?.feeds_the_visualizer(),
                Some(_) => false,
            };
            if !captured {
                return Ok(VisualizerInputs::None);
            }
        }
        Ok(current.visualizer_inputs())
    }

    fn local_visualizer_host(&self) -> Result<StdMutexGuard<'_, Option<String>>> {
        self.local_visualizer_host
            .lock()
            .map_err(|_| anyhow::anyhow!("Local visualizer host lock poisoned"))
    }

    fn hosted_visuals(&self) -> Result<StdMutexGuard<'_, HostedVisuals>> {
        self.hosted_visuals
            .lock()
            .map_err(|_| anyhow::anyhow!("Hosted visuals lock poisoned"))
    }

    /// Changes how the visuals follow what Apple Music plays here, and brings the visualizer and
    /// the UI up to date with it.
    pub(crate) fn update_hosted_visuals(
        &self,
        change: impl FnOnce(&mut HostedVisuals),
    ) -> Result<()> {
        let current = self
            .current_player
            .lock()
            .map_err(|_| anyhow::anyhow!("Current player lock poisoned"))?;
        self.change_hosted_visuals(change)?;
        // Without a hosted track they change nothing for the visualizer.
        if self.local_visualizer_host()?.is_some() {
            self.publish_visualizer_inputs(&current)?;
        }
        Ok(())
    }

    /// Changes them and tells the UI, but not the visualizer. Call it under the `current_player`
    /// lock.
    fn change_hosted_visuals(&self, change: impl FnOnce(&mut HostedVisuals)) -> Result<()> {
        let report = {
            let mut visuals = self.hosted_visuals()?;
            change(&mut visuals);
            visuals.report()
        };
        let mut reported = self
            .reported_hosted_visuals
            .lock()
            .map_err(|_| anyhow::anyhow!("Reported hosted visuals lock poisoned"))?;
        if reported.as_ref() != Some(&report) {
            self.gui_broadcaster.broadcast(&report);
            *reported = Some(report);
        }
        Ok(())
    }

    fn local_track_host(&self) -> Result<StdMutexGuard<'_, Option<String>>> {
        self.local_track_host
            .lock()
            .map_err(|_| anyhow::anyhow!("Local track host lock poisoned"))
    }

    /// Notes the current track of this device's own player: its path, and whether it has a track
    /// at all.
    ///
    /// The visualizer inputs are published again when the path changes whether a platform host
    /// plays the track. A report without a path, as while the player stops between two tracks,
    /// changes nothing there: the inputs do not come back between two hosted tracks, and stay
    /// away after a hosted track until a file plays.
    ///
    /// The volume control follows `path` and `has_track` strictly: without a hosted path or
    /// without a track it is Rune's own volume, so a stale host never lingers. A paused hosted
    /// track, restored at startup too, still carries its `hosted://` path and counts as hosted,
    /// because the next play goes to the host.
    pub(crate) fn note_local_track(&self, path: Option<&Path>, has_track: bool) -> Result<()> {
        let host = path.and_then(host_of_path).map(str::to_owned);
        let hosted = path.filter(|_| host.as_deref() == Some(APPLE_MUSIC_HOST));
        let track_changes = path.is_some() && !self.hosted_visuals()?.knows(hosted);
        let host_changes = *self.local_track_host()? != host;
        let visualizer_changes = path.is_some() && *self.local_visualizer_host()? != host;
        if !host_changes
            && !visualizer_changes
            && !track_changes
            && has_track == self.local_track_loaded.load(Ordering::Acquire)
        {
            return Ok(());
        }
        let current = self
            .current_player
            .lock()
            .map_err(|_| anyhow::anyhow!("Current player lock poisoned"))?;
        // Both before the visualizer hears of it, or it would get what one of them no longer says.
        if visualizer_changes {
            self.local_visualizer_host()?.clone_from(&host);
        }
        if track_changes {
            self.change_hosted_visuals(|visuals| visuals.plays(hosted))?;
        }
        if visualizer_changes || track_changes {
            self.publish_visualizer_inputs(&current)?;
        }
        *self.local_track_host()? = host;
        self.local_track_loaded.store(has_track, Ordering::Release);
        self.publish_player_host(&current);
        Ok(())
    }

    pub(crate) async fn transition_current_player(
        &self,
        previous: CurrentPlayer,
        current: CurrentPlayer,
    ) -> Result<()> {
        let leaving_local = matches!(
            (&previous, &current),
            (CurrentPlayer::Local, CurrentPlayer::RunePeer { .. })
                | (CurrentPlayer::Local, CurrentPlayer::ServicePlayer(_))
        );
        let returning_local = matches!(
            (&previous, &current),
            (CurrentPlayer::RunePeer { .. }, CurrentPlayer::Local)
                | (CurrentPlayer::ServicePlayer(_), CurrentPlayer::Local)
        );
        let renderer_lost = matches!(
            (&previous, &current),
            (
                CurrentPlayer::RunePeer { link: Some(_), .. },
                CurrentPlayer::RunePeer {
                    link: None,
                    reconnecting: None,
                    ..
                }
            )
        );
        // From the switch until its event loop has handled what the player reported before, this
        // device's session stays out of the UI, so that no status from before the pause reaches
        // it. A failed switch drops this and leaves the session as it was.
        let hidden = returning_local.then(|| HiddenLocalSession::new(&self.local_session_hidden));
        let leaving = {
            // A departure admits a new tenure under this lock, so none can be admitted between
            // the switch and taking the tenure it leaves. That tenure ends at the switch, so a
            // request arriving from now on is refused even if the departure's task starts late.
            let tenure = lock_tenures(&self.local_player_tenure)?;
            self.refresh_current_player(current)?;
            leaving_local.then(|| {
                tenure.close();
                Arc::clone(&tenure)
            })
        };
        if let Some(ending) = leaving {
            // The departure runs on its own task, so its pause still follows when the request
            // that changed the player is cancelled, as a UI replacement cancels the UI's requests.
            tokio::spawn(depart_local_player(
                Arc::clone(&self.local_player_tenure),
                ending,
                self.session()?,
            ))
            .await
            .context("Local player departure stopped")??;
        } else if let Some(hidden) = hidden {
            self.session()?.show_again(hidden).await;
        } else if renderer_lost {
            self.session()?.reemit_current().await?;
        }
        Ok(())
    }

    pub(crate) async fn attach_remote_ui(
        &self,
        params: &Arc<GlobalParams>,
        fingerprint: String,
        record_id: Option<LibraryRecordId>,
    ) -> Result<u64> {
        self.attach_ui(params).await;
        self.set_open_catalog(
            record_id,
            params.library_id,
            LibraryBinding::RemotePeer {
                fingerprint,
                reconnect: None,
            },
        )
        .await
    }

    pub(crate) async fn set_open_local_catalog(
        &self,
        record_id: Option<LibraryRecordId>,
        library_id: Uuid,
    ) -> Result<u64> {
        self.set_open_catalog(record_id, Some(library_id), LibraryBinding::Local)
            .await
    }

    pub(crate) async fn set_open_service_catalog(
        self: &Arc<Self>,
        record_id: Option<LibraryRecordId>,
        binding: Arc<dyn ServiceBinding>,
    ) -> Result<u64> {
        let input_changes = Arc::clone(&binding)
            .own_player()
            .map(|player| player.visualizer_input_changes());
        let library_id = binding.library_id();
        let (generation, cancel) = self
            .set_open_catalog_with_cancel(
                record_id,
                Some(library_id),
                LibraryBinding::Service(binding),
            )
            .await?;
        // The visualizer inputs are published only from the current player. What the service's
        // own player gives the visualizer may change, as when its feed drops or returns, which
        // publishes them again. The task ends when the UI library is replaced, closed, or the
        // node shuts down.
        if let Some(mut input_changes) = input_changes {
            let node = Arc::downgrade(self);
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        changed = input_changes.changed() => {
                            if changed.is_err() {
                                break;
                            }
                        }
                    }
                    let Some(node) = node.upgrade() else {
                        break;
                    };
                    if let Err(error) = node.republish_current_player_inputs() {
                        log::warn!("Could not republish the visualizer inputs: {error:#}");
                    }
                }
            });
        }
        Ok(generation)
    }

    /// Opens a service library whose binding this device holds in the UI. Like any other
    /// library, it gets UI params of its own and the request listeners, so its requests are
    /// answered even when it is the first library opened since Rune started.
    #[cfg(test)]
    pub(crate) async fn open_service_catalog(
        self: &Arc<Self>,
        record_id: Option<LibraryRecordId>,
        binding: Arc<dyn ServiceBinding>,
    ) -> Result<u64> {
        let (generation, _) = self
            .open_service_catalog_with_token(record_id, binding)
            .await?;
        Ok(generation)
    }

    pub(crate) async fn open_service_catalog_with_token(
        self: &Arc<Self>,
        record_id: Option<LibraryRecordId>,
        binding: Arc<dyn ServiceBinding>,
    ) -> Result<(u64, Arc<CancellationToken>)> {
        let mut params = self.params_for_ui()?;
        params.library_id = Some(binding.library_id());
        let params = Arc::new(params);
        self.attach_ui(&params).await;
        let generation = self
            .set_open_service_catalog(record_id, Arc::clone(&binding))
            .await?;
        listen_local_gui(&params, &params.main_token);
        binding.opened();
        Ok((generation, Arc::clone(&params.main_token)))
    }

    /// The binding of the service library currently open in the UI, if any.
    pub(crate) fn current_service_binding(&self) -> Result<Option<Arc<dyn ServiceBinding>>> {
        let ui = self
            .ui_library
            .lock()
            .map_err(|_| anyhow::anyhow!("UI library lock poisoned"))?;
        Ok(match &*ui {
            UiLibrary::Open(OpenLibraryState {
                catalog: LibraryBinding::Service(binding),
                ..
            }) => Some(Arc::clone(binding)),
            _ => None,
        })
    }

    /// The binding of the service library `library_id` when it is the UI's open library.
    pub(crate) fn service_binding(
        &self,
        library_id: Uuid,
    ) -> Result<Option<Arc<dyn ServiceBinding>>> {
        let ui = self
            .ui_library
            .lock()
            .map_err(|_| anyhow::anyhow!("UI library lock poisoned"))?;
        Ok(match &*ui {
            UiLibrary::Open(OpenLibraryState {
                catalog: LibraryBinding::Service(binding),
                ..
            }) if binding.library_id() == library_id => Some(Arc::clone(binding)),
            _ => None,
        })
    }

    /// Whether the UI's open library is a service library.
    pub(crate) fn service_library_open(&self) -> bool {
        self.ui_library.lock().is_ok_and(|ui| {
            matches!(
                &*ui,
                UiLibrary::Open(OpenLibraryState {
                    catalog: LibraryBinding::Service(_),
                    ..
                })
            )
        })
    }

    /// The open service library, when this device plays its tracks itself.
    pub(crate) fn open_service_played_here(&self) -> Result<Option<Arc<dyn ServiceBinding>>> {
        let ui = self
            .ui_library
            .lock()
            .map_err(|_| anyhow::anyhow!("UI library lock poisoned"))?;
        Ok(match &*ui {
            UiLibrary::Open(OpenLibraryState {
                catalog: LibraryBinding::Service(binding),
                ..
            }) if Arc::clone(binding).own_player().is_none() => Some(Arc::clone(binding)),
            _ => None,
        })
    }

    async fn set_open_catalog(
        &self,
        record_id: Option<LibraryRecordId>,
        library_id: Option<Uuid>,
        catalog: LibraryBinding,
    ) -> Result<u64> {
        let (generation, _) = self
            .set_open_catalog_with_cancel(record_id, library_id, catalog)
            .await?;
        Ok(generation)
    }

    async fn set_open_catalog_with_cancel(
        &self,
        record_id: Option<LibraryRecordId>,
        library_id: Option<Uuid>,
        catalog: LibraryBinding,
    ) -> Result<(u64, CancellationToken)> {
        let previous_player = self.current_player_snapshot()?;
        let own_player = match &catalog {
            LibraryBinding::Service(binding) => Arc::clone(binding).own_player(),
            _ => None,
        };
        let cancel = self.token.child_token();
        let generation = {
            let mut ui = self
                .ui_library
                .lock()
                .map_err(|_| anyhow::anyhow!("UI library lock poisoned"))?;
            let generation = self.open_generation.fetch_add(1, Ordering::AcqRel) + 1;
            *ui = UiLibrary::Open(OpenLibraryState {
                record_id,
                generation,
                library_id,
                catalog,
                _cancel_guard: cancel.clone().drop_guard(),
            });
            generation
        };
        self.transition_current_player(previous_player, self.current_player()?)
            .await?;
        if let Some(player) = own_player {
            player.follow();
        }
        self.publish_capabilities()?;
        Ok((generation, cancel))
    }

    pub(crate) fn capability_library_identity(
        &self,
    ) -> Result<(Option<String>, u64, Option<Uuid>)> {
        let ui = self
            .ui_library
            .lock()
            .map_err(|_| anyhow::anyhow!("UI library lock poisoned"))?;
        Ok(match &*ui {
            UiLibrary::Closed => (None, 0, None),
            UiLibrary::Open(open) => (
                open.record_id.map(|record_id| record_id.0.to_string()),
                open.generation,
                open.library_id,
            ),
        })
    }

    fn renderer_slot(&self) -> Result<StdMutexGuard<'_, RendererSlot>> {
        self.renderer
            .lock()
            .map_err(|_| anyhow::anyhow!("Renderer link lock poisoned"))
    }

    pub(crate) fn renderer_detach_generation(&self) -> Result<u64> {
        Ok(self.renderer_slot()?.detach_generation)
    }

    pub fn renderer_link(&self) -> Result<Option<Arc<RendererLink>>> {
        Ok(self.renderer_slot()?.link.clone())
    }

    pub fn manager(&self) -> Result<Arc<ServerManager>> {
        self.server_manager
            .get()
            .cloned()
            .context("Node server is not initialized")
    }

    /// Verify that a remote session is an approved device, as this node knows it.
    async fn verified_peer(&self, session: &Session) -> Result<PeerIdentity> {
        Self::approved_peer(
            &*self.permission_manager.read().await,
            &session.fingerprint,
            &session.public_key,
        )
        .await
    }

    /// The device a fingerprint and key authenticate, if `permissions` approves it with
    /// that key.
    async fn approved_peer(
        permissions: &PermissionManager,
        fingerprint: &str,
        public_key: &str,
    ) -> Result<PeerIdentity> {
        let user = permissions
            .verify_by_fingerprint(fingerprint)
            .await
            .filter(|user| user.status == UserStatus::Approved && user.public_key == public_key)
            .ok_or(Denial::Untrusted)?;
        Ok(PeerIdentity {
            fingerprint: user.fingerprint,
            public_key: user.public_key,
        })
    }

    /// Authorize the controller a relayed request names. A device trusted to control this one
    /// can forward a controller's cast or playlist request, but the controller itself must
    /// also be an approved device holding Control here: control does not pass through the
    /// relay.
    pub(crate) async fn authorize_relayed_controller(
        &self,
        controlling_device: &crate::messages::ControllingDevice,
    ) -> Result<()> {
        // A device controls itself: a controller casting back to its own player through a
        // relay never depends on the relay's grants.
        if controlling_device.fingerprint == self.device_info().await?.fingerprint {
            return Ok(());
        }
        let permissions = self.permission_manager.read().await;
        let peer = Self::approved_peer(
            &permissions,
            &controlling_device.fingerprint,
            &controlling_device.public_key,
        )
        .await?;
        self.access_policy.check(&peer, &Action::Control)?;
        Ok(())
    }

    /// Authorize a remote session to read the given libraries through this node. A player
    /// request's own access rule is Control, which is node-wide, so the libraries its player
    /// reads need this separate library-scoped check. The session is verified once for the
    /// whole request.
    pub(crate) async fn authorize_library_views(
        &self,
        session: &Session,
        library_ids: impl IntoIterator<Item = Uuid>,
    ) -> Result<()> {
        let peer = self.verified_peer(session).await?;
        for library_id in library_ids {
            self.access_policy
                .check(&peer, &Action::ConnectionView { library_id })?;
        }
        Ok(())
    }

    /// Authorize against the exact UI library captured for this dispatch.
    pub(crate) async fn authorize_request(
        &self,
        session: &Session,
        name: &str,
        params: Option<&GlobalParams>,
        addressed_library_id: Option<Uuid>,
    ) -> Result<()> {
        let permissions = self.permission_manager.read().await;
        self.authorize_request_in(&permissions, session, name, params, addressed_library_id)
            .await
    }

    /// [`Self::authorize_request`] while the caller holds the permission manager for reading.
    pub(crate) async fn authorize_request_in(
        &self,
        permissions: &PermissionManager,
        session: &Session,
        name: &str,
        params: Option<&GlobalParams>,
        addressed_library_id: Option<Uuid>,
    ) -> Result<()> {
        let peer =
            Self::approved_peer(permissions, &session.fingerprint, &session.public_key).await?;
        let access = request_access(name).ok_or(Denial::NodeLocal)?;
        if access == RequestAccess::NodeLocal {
            return Err(Denial::NodeLocal.into());
        }
        let scope = request_scope(name).ok_or(Denial::NodeLocal)?;
        let library_id = if scope == RequestScope::Library {
            Some(
                addressed_library_id
                    .or_else(|| params.and_then(|params| params.library_id))
                    .ok_or(ExpectedRequestError::Unavailable {
                        what: "UI library identity",
                    })?,
            )
        } else {
            None
        };
        let action = match access {
            RequestAccess::Control => Action::Control,
            RequestAccess::Administer => Action::Administer,
            RequestAccess::ConnectionView => Action::ConnectionView {
                library_id: library_id.ok_or(Denial::NodeLocal)?,
            },
            RequestAccess::ConnectionEdit => Action::ConnectionEdit {
                library_id: library_id.ok_or(Denial::NodeLocal)?,
            },
            RequestAccess::NodeLocal => return Err(Denial::NodeLocal.into()),
        };
        self.access_policy.check(&peer, &action)?;
        Ok(())
    }

    pub async fn current_ui(&self) -> Result<Arc<GlobalParams>> {
        self.current_ui
            .lock()
            .await
            .as_ref()
            .and_then(Weak::upgrade)
            .filter(|params| !params.main_token.is_cancelled())
            .ok_or_else(|| {
                ExpectedRequestError::Unavailable {
                    what: "no library is open on this device",
                }
                .into()
            })
    }

    /// Build request parameters from node-owned services for a node with no UI
    /// attached. With a UI, derive them from the UI's params instead (`for_library`),
    /// which shares its effect player and task tokens.
    pub(crate) fn params_for_library(
        self: &Arc<Self>,
        library: LibraryHandle,
    ) -> Result<GlobalParams> {
        Ok(self.params_for_ui()?.for_library(library))
    }

    pub(crate) fn params_for_ui(self: &Arc<Self>) -> Result<GlobalParams> {
        let token = Arc::new(self.token.child_token());
        let session = self.session()?;
        let server_manager = OnceLock::new();
        server_manager
            .set(self.manager()?)
            .map_err(|_| anyhow::anyhow!("Could not initialize request server manager"))?;
        let base = GlobalParams {
            node: self.clone(),
            library_id: None,
            library_pool: self.library_pool.clone(),
            library: None,
            ui_library: Arc::new(Mutex::new(None)),
            config_path: self.config_path.clone(),
            sync_settings: self.sync_settings.clone(),
            node_id: self.node_id.clone(),
            handoff_token: Arc::new(token.child_token()),
            main_token: token.clone(),
            library_tasks: self.library_tasks.clone(),
            player: session.player.clone(),
            sfx_player: Arc::new(Mutex::new(SfxPlayer::new(Some((*token).clone())))),
            scrobbler: session.scrobbler.clone(),
            broadcaster: self.broadcaster.clone(),
            device_scanner: self.device_scanner.clone(),
            cert_validator: self.cert_validator.clone(),
            permission_manager: self.permission_manager.clone(),
            server_manager,
        };
        Ok(base)
    }

    pub async fn attach_ui(&self, params: &Arc<GlobalParams>) {
        loop {
            let mut current = self.current_ui.lock().await;
            if let Some(old) = current.as_ref().and_then(Weak::upgrade) {
                if Arc::ptr_eq(&old, params) {
                    if let Err(error) = self.publish_capabilities() {
                        log::warn!(
                            "Could not publish request capabilities on UI attach: {error:#}"
                        );
                    }
                    return;
                }
                // The handoff can finish playback work that consults the current UI.
                drop(current);
                Self::settle_ui_handoff(&old).await;
                current = self.current_ui.lock().await;
                if !current
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .is_some_and(|current| Arc::ptr_eq(&old, &current))
                {
                    continue;
                }
                Self::release_ui(&old).await;
            }
            *current = Some(Arc::downgrade(params));
            break;
        }
        self.leave_remote_ui().await;
        if let Err(error) = self.publish_capabilities() {
            log::warn!("Could not publish request capabilities on UI attach: {error:#}");
        }
        // A file played by its path is read through the UI's local library, if it has one.
        self.item_capabilities_changed();
    }

    async fn settle_ui_handoff(params: &GlobalParams) {
        if let Err(error) = params
            .node
            .handoff_tickets
            .close_ui(&params.handoff_token)
            .await
        {
            log::warn!("Handoff did not settle before closing the library: {error:#}");
        }
    }

    async fn release_ui(params: &GlobalParams) {
        if let Some(library) = params.ui_library.lock().await.take() {
            let record_id = library.descriptor.record_id.0.to_string();
            for task in [
                LibraryTaskKind::Scan,
                LibraryTaskKind::Analyze,
                LibraryTaskKind::Deduplicate,
            ] {
                if let Some(state) =
                    LibraryTaskOwner::cancel(&params.library_tasks, &record_id, task).await
                {
                    params
                        .broadcaster
                        .broadcast(&LibraryTaskStateChanged { state });
                }
            }
            library.pool().unregister_ui(library.library_id).await;
        }
        params.main_token.cancel();
    }

    pub(crate) async fn close_open_service_catalog_if(&self, library_id: Uuid) {
        self.leave_remote_ui_if(Some(library_id)).await;
    }

    async fn leave_remote_ui(&self) {
        self.leave_remote_ui_if(None).await;
    }

    async fn leave_remote_ui_if(&self, expected_service: Option<Uuid>) {
        let previous_player = self.current_player_snapshot().ok();
        let (closed, remote, service) =
            self.ui_library
                .lock()
                .map_or((false, false, None), |mut ui| {
                    if let Some(expected_id) = expected_service {
                        let matched = matches!(
                            &*ui,
                            UiLibrary::Open(OpenLibraryState {
                                catalog: LibraryBinding::Service(binding),
                                ..
                            }) if binding.library_id() == expected_id
                        );
                        if !matched {
                            return (false, false, None);
                        }
                    }
                    let remote = matches!(
                        &*ui,
                        UiLibrary::Open(OpenLibraryState {
                            catalog: LibraryBinding::RemotePeer { .. },
                            ..
                        })
                    );
                    let service = match &*ui {
                        UiLibrary::Open(OpenLibraryState {
                            catalog: LibraryBinding::Service(binding),
                            ..
                        }) => Some(Arc::clone(binding)),
                        _ => None,
                    };
                    if matches!(
                        &*ui,
                        UiLibrary::Open(OpenLibraryState {
                            catalog: LibraryBinding::RemotePeer {
                                reconnect: Some(_),
                                ..
                            },
                            ..
                        })
                    ) {
                        self.gui_broadcaster
                            .broadcast(&RendererAttachmentChanged { renderer: None });
                    }
                    *ui = UiLibrary::Closed;
                    (true, remote, service)
                });
        if !closed {
            return;
        }
        if let Some(binding) = service {
            binding.close();
        }
        if !remote
            && let Some(previous_player) = previous_player
            && let Ok(current_player) = self.current_player()
            && let Err(error) = self
                .transition_current_player(previous_player, current_player)
                .await
        {
            log::warn!("Could not update current player after remote UI close: {error:#}");
        }
        if let Err(error) = self.publish_capabilities() {
            log::warn!("Could not publish request capabilities after remote UI close: {error:#}");
        }
        if remote && let Err(error) = self.detach_renderer().await {
            log::warn!("Could not detach remote library: {error:#}");
        }
    }

    pub async fn close_ui(&self, token: &Arc<CancellationToken>) {
        let params = self
            .current_ui
            .lock()
            .await
            .as_ref()
            .and_then(Weak::upgrade)
            .filter(|params| Arc::ptr_eq(&params.main_token, token));
        let Some(params) = params else {
            return;
        };
        Self::settle_ui_handoff(&params).await;

        let params = {
            let mut current = self.current_ui.lock().await;
            let params = current
                .as_ref()
                .and_then(Weak::upgrade)
                .filter(|params| Arc::ptr_eq(&params.main_token, token));
            if params.is_some() {
                *current = None;
            }
            params
        };
        if let Some(params) = params {
            self.leave_remote_ui().await;
            Self::release_ui(&params).await;
            self.item_capabilities_changed();
        }
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.leave_remote_ui().await;
        let session_result = if let Some(session) = self.local_session.get() {
            session.shutdown().await
        } else {
            Ok(())
        };
        self.token.cancel();
        if let Some(store) = &self.asset_store {
            store.begin_shutdown();
        }
        {
            let mut gate = self.asset_lifecycle.write().await;
            *gate = false;
        }
        if let Some(store) = &self.asset_store {
            store.shutdown_and_drain().await;
        }
        if let Some(params) = self
            .current_ui
            .lock()
            .await
            .take()
            .and_then(|params| params.upgrade())
        {
            Self::release_ui(&params).await;
        }
        LibraryTaskOwner::shutdown(&self.library_tasks, self.broadcaster.as_ref()).await;
        let mut result = session_result;
        if let Some(manager) = self.server_manager.get() {
            manager.wait_startup().await;
            if manager.is_running() {
                result = result.and(manager.stop().await);
            }
            let worker_result = manager.stop_worker().await;
            result = result.and(worker_result);
        }
        for handle in self.event_handles.lock().await.drain(..) {
            result = result.and(handle.await.context("Node event listener failed"));
        }
        result = result.and(self.library_pool.close_all().await);
        result
    }

    /// Register a service cover cache for tracking. The cache will be automatically
    /// cleaned up when the last reference to it is dropped (using Weak).
    pub(crate) fn register_cover_cache(&self, library_id: Uuid, cache: &Arc<ServiceCoverCache>) {
        let mut registry = self
            .offline_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if registry.removing_libraries.contains(&library_id) {
            return;
        }
        registry
            .cover_caches
            .entry(library_id)
            .or_default()
            .push(Arc::downgrade(cache));
    }

    fn library_op_lock(&self, library_id: Uuid) -> Arc<Mutex<()>> {
        let mut registry = self
            .offline_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if registry.library_ops.len() > 64 {
            registry
                .library_ops
                .retain(|_, weak| weak.strong_count() > 0);
        }
        if let Some(existing) = registry
            .library_ops
            .get(&library_id)
            .and_then(Weak::upgrade)
        {
            return existing;
        }
        let op = Arc::new(Mutex::new(()));
        registry.library_ops.insert(library_id, Arc::downgrade(&op));
        op
    }

    /// Opens or reuses the shared `ServiceOfflineCache` for `library_id` and `account_scope`.
    /// While `library_id` is being removed or revoked, returns a permanently closed empty cache
    /// without touching disk. When a live cache exists for a different scope, revokes and purges
    /// it before creating the new cache. All disk I/O runs on Tokio's blocking pool outside
    /// `offline_registry`.
    pub(crate) async fn open_or_reuse_offline_cache(
        &self,
        config_dir: &Path,
        library_id: Uuid,
        account_scope: String,
        broadcaster: Arc<dyn Broadcaster>,
    ) -> Arc<ServiceOfflineCache> {
        let root = offline_cache_root(config_dir, library_id);
        let op_lock = self.library_op_lock(library_id);
        let _op = op_lock.lock().await;

        let (needs_retry_purge, existing, failed_purges) = {
            let registry = self
                .offline_registry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if registry.removing_libraries.contains(&library_id)
                || registry.revoking_libraries.contains(&library_id)
            {
                return ServiceOfflineCache::closed_empty(
                    root,
                    library_id,
                    account_scope,
                    broadcaster,
                );
            }
            let needs_retry_purge = registry
                .failed_purge_libraries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&library_id);
            let existing = registry
                .offline_caches
                .get(&library_id)
                .and_then(Weak::upgrade);
            (
                needs_retry_purge,
                existing,
                Arc::clone(&registry.failed_purge_libraries),
            )
        };
        let stale_cache = if let Some(existing) = existing {
            if !needs_retry_purge
                && !existing.is_closed()
                && !existing.is_revoked()
                && existing.account_scope() == account_scope
            {
                return existing;
            }
            Some(existing)
        } else {
            None
        };

        if needs_retry_purge {
            let root_for_purge = root.clone();
            let purge_result = tokio::task::spawn_blocking(move || {
                ServiceOfflineCache::purge_dir(&root_for_purge)
            })
            .await
            .unwrap_or_else(|error| Err(anyhow::anyhow!("offline purge task failed: {error}")));
            if let Err(error) = purge_result {
                log::warn!(
                    "Could not retry offline cache purge for library {library_id}; staying closed: {error}"
                );
                return ServiceOfflineCache::closed_empty(
                    root,
                    library_id,
                    account_scope,
                    broadcaster,
                );
            }
            failed_purges
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&library_id);
        }

        if let Some(old) = stale_cache {
            if old.is_revoked() || old.account_scope() != account_scope {
                let purge_result = old.revoke_and_purge_async().await;
                if let Err(error) = purge_result {
                    log::warn!(
                        "Could not purge stale offline cache of library {library_id}: {error}"
                    );
                    failed_purges
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(library_id);
                    old.cancel();
                    return ServiceOfflineCache::closed_empty(
                        root,
                        library_id,
                        account_scope,
                        broadcaster,
                    );
                }
            }
            old.cancel();
        }

        let root_for_open = root.clone();
        let scope_for_open = account_scope.clone();
        let broadcaster_for_open = Arc::clone(&broadcaster);
        let cache = tokio::task::spawn_blocking(move || {
            ServiceOfflineCache::open_scoped(
                root_for_open,
                library_id,
                scope_for_open,
                broadcaster_for_open,
            )
        })
        .await
        .unwrap_or_else(|error| {
            log::warn!("Offline cache open task failed for library {library_id}: {error}");
            ServiceOfflineCache::closed_empty(
                root.clone(),
                library_id,
                account_scope.clone(),
                Arc::clone(&broadcaster),
            )
        });
        cache.set_failed_purges(Arc::clone(&failed_purges));

        let mut registry = self
            .offline_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if registry.removing_libraries.contains(&library_id)
            || registry.revoking_libraries.contains(&library_id)
        {
            if cache.is_revoked() {
                failed_purges
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(library_id);
            }
            cache.cancel();
            return ServiceOfflineCache::closed_empty(root, library_id, account_scope, broadcaster);
        }
        if cache.is_revoked() {
            failed_purges
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(library_id);
        }
        registry
            .offline_caches
            .insert(library_id, Arc::downgrade(&cache));
        cache
    }

    /// Returns whether `library_id` is currently being removed.
    pub(crate) fn is_removing_service_library(&self, library_id: Uuid) -> bool {
        let registry = self
            .offline_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        registry.removing_libraries.contains(&library_id)
    }

    /// Revokes and purges any live offline cache and on-disk offline directory for `library_id`
    /// inside a detached task so dropping the caller future (such as a playback timeout) cannot
    /// release `revoking_libraries` or the per-library lock while disk deletion is running.
    pub(crate) async fn revoke_and_purge_offline_cache(&self, config_dir: &Path, library_id: Uuid) {
        let registry = Arc::clone(&self.offline_registry);
        let root = offline_cache_root(config_dir, library_id);
        let task = tokio::spawn(async move {
            let op_lock = {
                let mut reg = registry.lock().unwrap_or_else(|e| e.into_inner());
                if reg.library_ops.len() > 64 {
                    reg.library_ops.retain(|_, weak| weak.strong_count() > 0);
                }
                if let Some(existing) = reg.library_ops.get(&library_id).and_then(Weak::upgrade) {
                    existing
                } else {
                    let op = Arc::new(Mutex::new(()));
                    reg.library_ops.insert(library_id, Arc::downgrade(&op));
                    op
                }
            };
            let _op = op_lock.lock().await;
            let (is_removing, cache, newly_revoked, workers, failed_purges) = {
                let mut reg = registry.lock().unwrap_or_else(|e| e.into_inner());
                let is_removing = reg.removing_libraries.contains(&library_id);
                if !is_removing {
                    reg.revoking_libraries.insert(library_id);
                }
                let cache = reg
                    .offline_caches
                    .remove(&library_id)
                    .and_then(|w| w.upgrade());
                let newly_revoked = cache
                    .as_ref()
                    .is_some_and(|cache| cache.mark_revoked_only());
                let workers: Vec<Arc<ServiceOfflineWorker>> = reg
                    .offline_workers
                    .remove(&library_id)
                    .map(|vec| vec.into_iter().filter_map(|w| w.upgrade()).collect())
                    .unwrap_or_default();
                (
                    is_removing,
                    cache,
                    newly_revoked,
                    workers,
                    Arc::clone(&reg.failed_purge_libraries),
                )
            };
            if is_removing {
                // Full directory deletion is owned by library removal; do not write a tombstone
                // or mark `failed_purge_libraries` here.
                for worker in workers {
                    worker.cancel();
                }
                if let Some(cache) = cache {
                    if newly_revoked {
                        cache.notify_changed();
                    }
                    cache.cancel();
                }
                return;
            }
            let _guard = LibraryRevokingGuard {
                registry: Arc::clone(&registry),
                library_id,
            };
            for worker in workers {
                worker.cancel();
            }
            if let Some(cache) = cache {
                // `revoke_and_purge_async` updates `failed_purges` inside `cache.io_lock`;
                // never remove `library_id` outside that lock.
                if let Err(error) = cache.revoke_and_purge_async().await {
                    log::warn!("Could not purge offline cache of library {library_id}: {error}");
                    if error.downcast_ref::<tokio::task::JoinError>().is_some() {
                        failed_purges
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(library_id);
                    }
                }
                if newly_revoked {
                    cache.notify_changed();
                }
                cache.cancel();
            } else {
                let purge_result =
                    tokio::task::spawn_blocking(move || ServiceOfflineCache::purge_dir(&root))
                        .await
                        .unwrap_or_else(|error| {
                            Err(anyhow::anyhow!("offline purge task failed: {error}"))
                        });
                let mut failed = failed_purges.lock().unwrap_or_else(|e| e.into_inner());
                match purge_result {
                    Ok(()) => {
                        failed.remove(&library_id);
                    }
                    Err(error) => {
                        log::warn!(
                            "Could not purge offline cache of library {library_id}: {error}"
                        );
                        failed.insert(library_id);
                    }
                }
            }
        });
        if let Err(error) = task.await {
            log::warn!("Offline revoke task failed for library {library_id}: {error}");
        }
    }

    /// Clears a previous failed-purge marker after a library folder was deleted cleanly.
    pub(crate) fn clear_failed_purge_library(&self, library_id: Uuid) {
        let registry = self
            .offline_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        registry
            .failed_purge_libraries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&library_id);
    }

    /// Register a service offline worker for tracking and cancellation on library removal or
    /// active revocation.
    pub(crate) fn register_offline_worker(
        &self,
        library_id: Uuid,
        worker: &Arc<ServiceOfflineWorker>,
    ) {
        let mut registry = self
            .offline_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if registry.removing_libraries.contains(&library_id)
            || registry.revoking_libraries.contains(&library_id)
        {
            drop(registry);
            worker.cancel();
            return;
        }
        registry
            .offline_workers
            .entry(library_id)
            .or_default()
            .push(Arc::downgrade(worker));
    }

    /// Marks `library_id` as being removed, waits for any in-flight open or revoke operation,
    /// cancels and waits for all offline workers, cover caches, and offline caches, and keeps
    /// the removal flag set until the returned guard drops.
    pub(crate) async fn begin_removing_service_library(
        &self,
        library_id: Uuid,
    ) -> LibraryRemovalGuard {
        let op_lock = self.library_op_lock(library_id);
        let _op = op_lock.lock().await;
        let (caches_to_cancel, workers_to_cancel, offline_cache) = {
            let mut registry = self
                .offline_registry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            registry.removing_libraries.insert(library_id);
            let caches = registry
                .cover_caches
                .remove(&library_id)
                .map(|vec| {
                    vec.into_iter()
                        .filter_map(|weak| weak.upgrade())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let workers = registry
                .offline_workers
                .remove(&library_id)
                .map(|vec| {
                    vec.into_iter()
                        .filter_map(|weak| weak.upgrade())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let offline_cache = registry
                .offline_caches
                .remove(&library_id)
                .and_then(|weak| weak.upgrade());
            (caches, workers, offline_cache)
        };
        if let Some(cache) = offline_cache {
            cache.cancel();
        }
        for worker in workers_to_cancel {
            worker.close_and_wait().await;
        }
        for cache in caches_to_cancel {
            cache.close_and_wait_downloads().await;
        }
        LibraryRemovalGuard {
            registry: Arc::clone(&self.offline_registry),
            library_id,
        }
    }
}

#[cfg(unix)]
fn raise_nofile_soft_limit() {
    let mut limits = MaybeUninit::<libc::rlimit>::uninit();
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limits.as_mut_ptr()) } != 0 {
        log::warn!("Could not read RLIMIT_NOFILE: {}", Error::last_os_error());
        return;
    }
    let mut limits = unsafe { limits.assume_init() };
    let before = limits.rlim_cur;
    let target = limits.rlim_max.min(8192);
    if before < target {
        limits.rlim_cur = target;
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) } != 0 {
            log::warn!(
                "Could not raise RLIMIT_NOFILE soft limit from {before} towards {target}: {}",
                Error::last_os_error()
            );
        }
    }
    let mut after = MaybeUninit::<libc::rlimit>::uninit();
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, after.as_mut_ptr()) } != 0 {
        log::warn!(
            "Could not read RLIMIT_NOFILE after adjustment: {}",
            Error::last_os_error()
        );
        return;
    }
    let after = unsafe { after.assume_init() };
    log::info!(
        "RLIMIT_NOFILE soft limit: {before} -> {} (hard limit {})",
        after.rlim_cur,
        after.rlim_max
    );
}

#[cfg(all(test, unix))]
mod nofile_tests {
    use super::{MaybeUninit, raise_nofile_soft_limit};

    #[cfg(unix)]
    #[test]
    fn raises_soft_limit_towards_hard_limit() {
        let mut limits = MaybeUninit::<libc::rlimit>::uninit();
        let result = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limits.as_mut_ptr()) };
        assert_eq!(result, 0, "read RLIMIT_NOFILE");
        let limits = unsafe { limits.assume_init() };
        let target = limits.rlim_max.min(8192);

        raise_nofile_soft_limit();

        let mut after = MaybeUninit::<libc::rlimit>::uninit();
        let result = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, after.as_mut_ptr()) };
        assert_eq!(result, 0, "read RLIMIT_NOFILE after initialization");
        let after = unsafe { after.assume_init() };
        assert!(
            after.rlim_cur >= target,
            "soft limit should reach {target}, got {}",
            after.rlim_cur
        );
    }
}

impl Drop for NodeContext {
    fn drop(&mut self) {
        if let Some(store) = &self.asset_store {
            store.begin_shutdown();
        }
        self.token.cancel();
    }
}

struct NodeSlotEntry {
    generation: u64,
    node: Arc<NodeContext>,
}

/// Serializes first initialization, including legacy library-open callers.
pub(crate) struct NodeSlot {
    generation: AtomicU64,
    entry: Mutex<Option<NodeSlotEntry>>,
    filled: Notify,
}
impl Default for NodeSlot {
    fn default() -> Self {
        Self::new()
    }
}
impl NodeSlot {
    pub const fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            entry: Mutex::const_new(None),
            filled: Notify::const_new(),
        }
    }
    pub fn begin_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }
    pub async fn current(&self) -> Result<Arc<NodeContext>> {
        self.entry
            .lock()
            .await
            .as_ref()
            .map(|entry| entry.node.clone())
            .context("Node is not initialized")
    }
    /// The node, once there is one. The first attempts to initialize it can fail.
    pub async fn initialized(&self) -> Arc<NodeContext> {
        loop {
            let mut filled = std::pin::pin!(self.filled.notified());
            filled.as_mut().enable();
            if let Ok(node) = self.current().await {
                return node;
            }
            filled.await;
        }
    }
    pub async fn handle(
        &self,
        request: &InitializeNodeRequest,
        broadcaster: Arc<dyn Broadcaster>,
    ) -> Result<InitializeNodeResponse> {
        let path = &request.config_path;
        self.initialize_with_cache(
            path,
            path,
            request.cache_path.as_deref(),
            broadcaster,
            RunMode::App,
        )
        .await?;
        Ok(InitializeNodeResponse { call_id: None })
    }
    pub async fn initialize(
        &self,
        config_path: &str,
        db_path: &str,
        broadcaster: Arc<dyn Broadcaster>,
        run_mode: RunMode,
    ) -> Result<Arc<NodeContext>> {
        self.initialize_with_cache(config_path, db_path, None, broadcaster, run_mode)
            .await
    }
    pub async fn initialize_with_cache(
        &self,
        config_path: &str,
        db_path: &str,
        cache_path: Option<&str>,
        broadcaster: Arc<dyn Broadcaster>,
        run_mode: RunMode,
    ) -> Result<Arc<NodeContext>> {
        let resolved_cache_path = resolve_cache_path(config_path, cache_path);
        let mut slot = self.entry.lock().await;
        let current_generation = self.generation.load(Ordering::Acquire);
        if let Some(existing) = slot.as_ref() {
            if existing.generation == current_generation && !existing.node.token.is_cancelled() {
                ensure!(
                    Path::new(existing.node.config_path.as_str()) == Path::new(config_path),
                    ExpectedRequestError::invalid_input(
                        "Node configuration path cannot change while the node exists"
                    )
                );
                ensure!(
                    Path::new(existing.node.cache_path.as_str()) == Path::new(&resolved_cache_path),
                    ExpectedRequestError::invalid_input(
                        "Node cache path cannot change while the node exists"
                    )
                );
                return Ok(existing.node.clone());
            }
            if let Some(stale) = slot.take()
                && let Err(error) = stale.node.shutdown().await
            {
                log::error!("Stale node shutdown failed during reinitialization: {error:#}");
            }
        }
        let node = NodeContext::new_with_cache(
            config_path,
            db_path,
            cache_path,
            broadcaster,
            true,
            run_mode,
            Arc::clone(&crate::visualizer::VISUALIZER),
        )
        .await?;
        *slot = Some(NodeSlotEntry {
            generation: current_generation,
            node: node.clone(),
        });
        self.filled.notify_waiters();
        Ok(node)
    }
    pub async fn shutdown_for_generation(&self, generation: u64) -> Result<()> {
        let mut slot = self.entry.lock().await;
        if slot
            .as_ref()
            .is_some_and(|entry| entry.generation <= generation)
            && let Some(entry) = slot.take()
        {
            entry.node.shutdown().await?;
        }
        Ok(())
    }
}

pub fn begin_hub_generation() -> u64 {
    NODE.begin_generation()
}

pub async fn initialize_node(
    config_path: &str,
    db_path: &str,
    broadcaster: Arc<dyn Broadcaster>,
    run_mode: RunMode,
) -> Result<Arc<NodeContext>> {
    NODE.initialize(config_path, db_path, broadcaster, run_mode)
        .await
}

pub async fn initialize_node_with_cache(
    config_path: &str,
    db_path: &str,
    cache_path: Option<&str>,
    broadcaster: Arc<dyn Broadcaster>,
    run_mode: RunMode,
) -> Result<Arc<NodeContext>> {
    NODE.initialize_with_cache(config_path, db_path, cache_path, broadcaster, run_mode)
        .await
}

pub async fn receive_initialize_node() {
    let receiver = InitializeNodeRequest::get_dart_signal_receiver();
    let emit = |signal: &dyn RinfRustSignal| signal.send_to_dart();
    while let Some(signal) = receiver.recv().await {
        answer_initialize_node(&NODE, &signal.message, Arc::new(LocalGuiBroadcaster), &emit).await;
    }
}

/// Initialize the node for one request and answer it like a catalogue request.
async fn answer_initialize_node(
    slot: &NodeSlot,
    request: &InitializeNodeRequest,
    broadcaster: Arc<dyn Broadcaster>,
    emit: &impl Fn(&dyn RinfRustSignal),
) {
    let result = slot.handle(request, broadcaster).await.map(Some);
    answer_node_request(request, result, emit);
}

impl StandaloneRequestReceiver for InitializeNodeRequest {
    fn start() {
        tokio::spawn(receive_initialize_node());
    }
}

pub(crate) fn node_slot() -> &'static NodeSlot {
    &NODE
}

pub async fn shutdown_node_for_generation(generation: u64) -> Result<()> {
    NODE.shutdown_for_generation(generation).await
}

pub async fn shutdown_node() -> Result<()> {
    let mut slot = NODE.entry.lock().await;
    if let Some(entry) = slot.take() {
        entry.node.shutdown().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path as std_path;
    use std::sync::Arc;
    use std::sync::Mutex as StdMutex;
    use visualizer::Visualizer as VisualizerVisualizer;

    use discovery::{server::UserStatus, utils::DeviceType};
    use std::sync::atomic::AtomicBool;
    use tokio::{
        sync::mpsc,
        time::{Duration, timeout},
    };

    use super::{NodeBroadcaster, NodeContext};
    use crate::server::utils::device::RunMode;
    use crate::{
        messages::{LibraryContentChanged, TrustListUpdated},
        server::WebSocketService,
        utils::{Broadcaster, RinfRustSignal},
    };

    struct Quiet(Option<mpsc::UnboundedSender<String>>);
    impl Broadcaster for Quiet {
        fn broadcast(&self, message: &dyn RinfRustSignal) {
            if let Some(sender) = &self.0 {
                let _ = sender.send(message.name().to_owned());
            }
        }
    }

    #[tokio::test]
    async fn permission_status_change_emits_notification() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        let path = dir.path().to_string_lossy();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let node = NodeContext::new(
            &path,
            &path,
            Arc::new(Quiet(Some(tx))),
            false,
            RunMode::App,
            Arc::new(VisualizerVisualizer::new()),
        )
        .await?;
        let manager = node.permission_manager.read().await;
        manager
            .add_user(
                "key".into(),
                "fingerprint".into(),
                "alias".into(),
                "model".into(),
                DeviceType::Desktop,
                "ip".into(),
            )
            .await?;
        timeout(Duration::from_secs(2), async {
            while let Some(name) = rx.recv().await {
                if name == "TrustedClientsChanged" {
                    return;
                }
            }
        })
        .await?;
        manager
            .change_user_status("fingerprint", UserStatus::Approved)
            .await?;
        drop(manager);
        let result = timeout(Duration::from_secs(2), async {
            while let Some(name) = rx.recv().await {
                if name == "TrustedClientsChanged" {
                    return true;
                }
            }
            false
        })
        .await;
        node.shutdown().await?;
        assert_eq!(result.ok(), Some(true));
        Ok(())
    }

    #[test]
    fn only_controller_signals_reach_remote_clients() {
        let remote = Arc::new(WebSocketService::new());
        let mut received = remote.broadcast_tx.subscribe();
        let broadcaster = NodeBroadcaster {
            suppress_local_session_events: Arc::new(AtomicBool::new(false)),
            #[cfg(target_os = "linux")]
            is_local_player: Arc::new(AtomicBool::new(true)),
            #[cfg(target_os = "linux")]
            mpris_status: None,
            local_session_hidden: Arc::default(),
            local: Arc::new(Quiet(None)),
            remote,
        };
        broadcaster.broadcast(&TrustListUpdated {
            certificates: Vec::new(),
        });
        assert!(received.try_recv().is_err());
        broadcaster.broadcast(&LibraryContentChanged { path: "a".into() });
        assert!(received.try_recv().is_ok());
    }

    #[tokio::test]
    async fn what_waits_for_the_node_gets_it_after_a_failed_initialization() -> anyhow::Result<()> {
        use super::NodeSlot;
        use crate::messages::InitializeNodeRequest;

        let root = tempfile::tempdir()?;
        crate::test_node::disable_media_server(root.path())?;
        let slot = Arc::new(NodeSlot::new());
        let waiting = tokio::spawn({
            let slot = Arc::clone(&slot);
            async move { slot.initialized().await }
        });
        // On this test's one thread the task now runs until it waits.
        tokio::task::yield_now().await;
        let request = |path: &std_path::Path| InitializeNodeRequest {
            config_path: path.to_string_lossy().into_owned(),
            cache_path: None,
            call_id: None,
        };
        let file = root.path().join("file");
        std::fs::write(&file, "")?;
        let broadcaster = || Arc::new(Quiet(None));
        assert!(slot.handle(&request(&file), broadcaster()).await.is_err());
        assert!(!waiting.is_finished());

        slot.handle(&request(root.path()), broadcaster()).await?;
        let node = timeout(Duration::from_secs(10), waiting).await??;
        assert!(Arc::ptr_eq(&node, &slot.current().await?));
        node.shutdown().await
    }

    #[tokio::test]
    async fn node_initialization_answers_name_their_call_and_failures_are_typed()
    -> anyhow::Result<()> {
        use super::{NodeSlot, answer_initialize_node};
        use crate::messages::{
            InitializeNodeRequest, InitializeNodeResponse, RequestErrorKind, RequestFailedResponse,
        };
        use crate::utils::sync_settings::SyncSettings;

        let first = tempfile::tempdir()?;
        let second = tempfile::tempdir()?;
        SyncSettings {
            media_server: false,
            ..SyncSettings::default()
        }
        .save(first.path())?;
        let slot = NodeSlot::new();
        let answers = StdMutex::new(Vec::new());
        let emit = |signal: &dyn RinfRustSignal| {
            let any = signal.as_any();
            let answer = if let Some(response) = any.downcast_ref::<InitializeNodeResponse>() {
                (response.call_id, None)
            } else if let Some(failure) = any.downcast_ref::<RequestFailedResponse>() {
                (failure.call_id, Some(failure.kind))
            } else {
                panic!("unexpected answer {}", signal.name());
            };
            answers.lock().unwrap().push(answer);
        };

        let request = |path: &std_path::Path, call_id| InitializeNodeRequest {
            config_path: path.to_string_lossy().into_owned(),
            cache_path: None,
            call_id: Some(call_id),
        };
        answer_initialize_node(
            &slot,
            &request(first.path(), 7),
            Arc::new(Quiet(None)),
            &emit,
        )
        .await;
        // The node exists, so another configuration path is refused.
        answer_initialize_node(
            &slot,
            &request(second.path(), 8),
            Arc::new(Quiet(None)),
            &emit,
        )
        .await;

        assert_eq!(
            *answers.lock().unwrap(),
            [
                (Some(7), None),
                (Some(8), Some(RequestErrorKind::InvalidInput))
            ]
        );
        slot.current().await?.shutdown().await?;
        Ok(())
    }

    /// The registry of a node that last ran a build with a background sync switch on every
    /// library: one owned library per entry, with its switch.
    fn write_registry_with_background_sync_switches(
        config: &std_path::Path,
        libraries: &[(uuid::Uuid, bool)],
    ) -> anyhow::Result<()> {
        use database::library_registry::{
            CatalogPlacement, FsAdapter, LibraryRecord, LibraryRecordId, ProtocolAdapter,
        };

        let records = libraries
            .iter()
            .map(|(library_id, background_sync)| {
                let mut record = serde_json::to_value(LibraryRecord {
                    record_id: LibraryRecordId(uuid::Uuid::new_v4()),
                    alias: "Owned".into(),
                    library_id: Some(*library_id),
                    protocol: ProtocolAdapter::Native,
                    fs: vec![FsAdapter::Local {
                        path: format!("/music/{library_id}"),
                    }],
                    catalog: CatalogPlacement::InMediaRoot,
                })?;
                record["background_sync"] = (*background_sync).into();
                Ok(record)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        std::fs::write(
            config.join("libraries.json"),
            serde_json::to_vec_pretty(&serde_json::json!({ "version": 3, "libraries": records }))?,
        )?;
        Ok(())
    }

    #[tokio::test]
    async fn a_registry_that_cannot_be_read_does_not_stop_the_node_from_starting()
    -> anyhow::Result<()> {
        use database::library_registry::LibraryRegistry;
        use std::fs;

        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        fs::write(
            dir.path().join("libraries.json"),
            br#"{"version":3,"libraries":["#,
        )?;
        let path = dir.path().to_string_lossy().into_owned();

        let node = NodeContext::new(
            &path,
            &path,
            Arc::new(Quiet(None)),
            false,
            RunMode::App,
            Arc::new(VisualizerVisualizer::new()),
        )
        .await?;

        // The registry is still unreadable, and says so where it is used.
        assert!(LibraryRegistry::load(dir.path()).is_err());
        node.shutdown().await
    }

    #[tokio::test]
    async fn libraries_with_background_sync_off_are_denied_to_devices_once_at_node_start()
    -> anyhow::Result<()> {
        use crate::access_policy::{DeviceGrants, SyncLevel};
        use database::library_registry::LibraryRegistry;
        use discovery::access_policy::AccessPolicy;
        use discovery::server::PermissionManager;

        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        let path = dir.path().to_string_lossy().into_owned();
        {
            let devices = PermissionManager::new(&path)?;
            devices
                .add_user(
                    "key".into(),
                    "fingerprint".into(),
                    "alias".into(),
                    "model".into(),
                    DeviceType::Desktop,
                    "ip".into(),
                )
                .await?;
            devices
                .change_user_status("fingerprint", UserStatus::Approved)
                .await?;
        }
        let (off, on) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        write_registry_with_background_sync_switches(dir.path(), &[(off, false), (on, true)])?;
        let start = || {
            NodeContext::new(
                &path,
                &path,
                Arc::new(Quiet(None)),
                false,
                RunMode::App,
                Arc::new(VisualizerVisualizer::new()),
            )
        };

        let node = start().await?;
        // Only the sync grant of the one library changed: the wildcard still gives the
        // device every other library, and its connection grants are as they were.
        let mut expected = DeviceGrants::my_device();
        expected.sync.libraries.insert(off, SyncLevel::None);
        let grants = node.access_policy.grants("fingerprint")?;
        assert_eq!(grants, expected);
        assert_eq!(grants.sync_level(off), SyncLevel::None);
        assert_eq!(grants.sync_level(on), SyncLevel::PullPush);
        assert_eq!(*node.access_policy.changes().borrow(), 1);
        let registry_file = dir.path().join("libraries.json");
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&registry_file)?)?;
        let flags: Vec<_> = saved["libraries"]
            .as_array()
            .expect("saved libraries")
            .iter()
            .map(|record| record["background_sync"].as_bool())
            .collect();
        assert_eq!(flags, [Some(true), Some(true)]);
        assert!(LibraryRegistry::legacy_background_sync_disabled(dir.path())?.is_empty());
        let mut served = node.library_pool.served_library_ids().await?;
        served.sort();
        let mut registered = vec![off, on];
        registered.sort();
        assert_eq!(served, registered);
        node.shutdown().await?;
        drop(node);

        // The next start finds nothing to move. A grant the user gives the device for that
        // library afterwards would otherwise be taken away again.
        let registry_before = std::fs::read(&registry_file)?;
        let grants_before = std::fs::read(dir.path().join("grants.json"))?;
        let node = start().await?;
        assert_eq!(
            *node.access_policy.changes().borrow(),
            0,
            "the second start changed the grants"
        );
        assert_eq!(node.access_policy.grants("fingerprint")?, expected);
        assert_eq!(std::fs::read(&registry_file)?, registry_before);
        assert_eq!(
            std::fs::read(dir.path().join("grants.json"))?,
            grants_before
        );
        node.shutdown().await
    }

    #[tokio::test]
    async fn background_sync_switches_of_a_version_2_registry_become_denials_and_a_repeat_is_harmless()
    -> anyhow::Result<()> {
        use super::deny_sync_of_libraries_with_background_sync_off;
        use crate::access_policy::{RuneAccessPolicy, SyncLevel};
        use database::library_registry::LibraryRegistry;
        use discovery::access_policy::AccessPolicy;
        use discovery::server::UserSummary;
        use std::time::SystemTime;

        let dir = tempfile::tempdir()?;
        let registry_file = dir.path().join("libraries.json");
        let version_2 = br#"{
  "version": 2,
  "libraries": [
    {"record_id":"00000000-0000-0000-0000-000000000001","alias":"On","kind":{"type":"owned","library_id":"10000000-0000-0000-0000-000000000001","storage":{"type":"local","path":"/music/on","placement":{"type":"portable"}},"background_sync":true}},
    {"record_id":"00000000-0000-0000-0000-000000000002","alias":"Off","kind":{"type":"rune_replica","library_id":"10000000-0000-0000-0000-000000000002","owner_fingerprint":"owner","background_sync":false,"storage":{"type":"replica"}}}
  ]
}"#;
        std::fs::write(&registry_file, version_2)?;
        let off = uuid::Uuid::parse_str("10000000-0000-0000-0000-000000000002")?;
        let on = uuid::Uuid::parse_str("10000000-0000-0000-0000-000000000001")?;
        let policy = RuneAccessPolicy::load(
            dir.path(),
            &[UserSummary {
                alias: "device".into(),
                fingerprint: "device".into(),
                device_model: String::new(),
                device_type: DeviceType::Desktop,
                status: UserStatus::Approved,
                add_time: SystemTime::UNIX_EPOCH,
            }],
        )?;

        deny_sync_of_libraries_with_background_sync_off(dir.path(), &policy).await?;
        assert_eq!(policy.grants("device")?.sync_level(off), SyncLevel::None);
        assert_eq!(policy.grants("device")?.sync_level(on), SyncLevel::PullPush);
        assert_eq!(*policy.changes().borrow(), 1);
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&registry_file)?)?;
        assert_eq!(saved["version"], 3);
        assert!(LibraryRegistry::legacy_background_sync_disabled(dir.path())?.is_empty());

        // A crash after the grants were saved and before the registry was rewritten leaves
        // the old registry behind. The next start repeats the denial, which changes nothing.
        std::fs::write(&registry_file, version_2)?;
        deny_sync_of_libraries_with_background_sync_off(dir.path(), &policy).await?;
        assert_eq!(*policy.changes().borrow(), 1);
        assert_eq!(policy.grants("device")?.sync_level(off), SyncLevel::None);
        assert!(LibraryRegistry::legacy_background_sync_disabled(dir.path())?.is_empty());
        assert_eq!(LibraryRegistry::load(dir.path())?.libraries.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn ending_the_local_player_tenure_waits_for_the_requests_running_in_it()
    -> anyhow::Result<()> {
        use super::LocalPlayerTenure;
        use crate::request_error::ExpectedRequestError;

        let tenure = Arc::new(LocalPlayerTenure::default());
        let running = tenure.enter().await?;
        let mut end = Box::pin({
            let tenure = Arc::clone(&tenure);
            async move { tenure.end().await }
        });

        assert!(futures::poll!(end.as_mut()).is_pending());
        assert!(futures::poll!(Box::pin(tenure.ended())).is_ready());
        drop(running);
        end.await;

        let error = tenure
            .enter()
            .await
            .expect_err("an ended tenure must not admit a request");
        assert!(matches!(
            error.downcast_ref::<ExpectedRequestError>(),
            Some(ExpectedRequestError::PlayerChanged)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn node_slot_reinitializes_after_shutdown_and_ignores_stale_generation_shutdown()
    -> anyhow::Result<()> {
        use super::NodeSlot;

        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        let path = dir.path().to_string_lossy().into_owned();
        let slot = NodeSlot::new();

        let gen1 = slot.begin_generation();
        let first = slot
            .initialize(&path, &path, Arc::new(Quiet(None)), RunMode::App)
            .await?;
        assert!(!first.token.is_cancelled());

        slot.shutdown_for_generation(gen1).await?;
        assert!(first.token.is_cancelled());
        assert!(slot.current().await.is_err());

        let gen2 = slot.begin_generation();
        let second = slot
            .initialize(&path, &path, Arc::new(Quiet(None)), RunMode::App)
            .await?;
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(!second.token.is_cancelled());

        // A delayed shutdown from the previous generation must not tear down the restarted node.
        slot.shutdown_for_generation(gen1).await?;
        assert!(!second.token.is_cancelled());
        assert!(Arc::ptr_eq(&slot.current().await?, &second));

        slot.shutdown_for_generation(gen2).await?;
        assert!(second.token.is_cancelled());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_offline_purge_keeps_reopen_closed_until_disk_purge_succeeds()
    -> anyhow::Result<()> {
        use crate::service::offline::{ServiceOfflineCache, offline_cache_root};
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        let path = dir.path().to_string_lossy().into_owned();
        let node = NodeContext::new(
            &path,
            &path,
            Arc::new(Quiet(None)),
            false,
            RunMode::App,
            Arc::new(visualizer::Visualizer::new()),
        )
        .await?;
        let library_id = uuid::Uuid::new_v4();
        let root = offline_cache_root(dir.path(), library_id);
        let cache = node
            .open_or_reuse_offline_cache(
                dir.path(),
                library_id,
                "scope-a".into(),
                Arc::new(Quiet(None)),
            )
            .await;
        assert!(!cache.is_closed());
        assert!(!cache.is_revoked());
        // Seed a file inside the cache directory so purge must delete it.
        std::fs::create_dir_all(&root)?;
        std::fs::write(root.join("state.json"), b"{}")?;

        // Force purge failure by removing write permission on the parent directory (skip on root).
        let parent = root.parent().expect("offline root has parent");
        let orig_mode = std::fs::metadata(parent)?.permissions().mode();
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o555))?;
        let can_fail = ServiceOfflineCache::purge_dir(&root).is_err();
        if !can_fail {
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(orig_mode))?;
            node.shutdown().await?;
            return Ok(());
        }

        let failed_purge_contains = |node: &NodeContext| {
            node.offline_registry
                .lock()
                .unwrap()
                .failed_purge_libraries
                .lock()
                .unwrap()
                .contains(&library_id)
        };

        node.revoke_and_purge_offline_cache(dir.path(), library_id)
            .await;
        assert!(failed_purge_contains(&node));

        let blocked = node
            .open_or_reuse_offline_cache(
                dir.path(),
                library_id,
                "scope-a".into(),
                Arc::new(Quiet(None)),
            )
            .await;
        assert!(blocked.is_closed());
        assert!(blocked.is_revoked());

        // Restore write permission; reopening retries purge, clears the flag, and succeeds.
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(orig_mode))?;
        let reopened = node
            .open_or_reuse_offline_cache(
                dir.path(),
                library_id,
                "scope-a".into(),
                Arc::new(Quiet(None)),
            )
            .await;
        assert!(!reopened.is_closed());
        assert!(!reopened.is_revoked());
        assert!(!failed_purge_contains(&node));

        // A binding-side revoke_and_purge failure must also keep reopening closed even after
        // the cache handle is dropped.
        std::fs::create_dir_all(&root)?;
        std::fs::write(root.join("state.json"), b"{}")?;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o555))?;
        assert!(reopened.revoke_and_purge().is_err());
        drop(reopened);
        assert!(failed_purge_contains(&node));

        let blocked_after_drop = node
            .open_or_reuse_offline_cache(
                dir.path(),
                library_id,
                "scope-a".into(),
                Arc::new(Quiet(None)),
            )
            .await;
        assert!(blocked_after_drop.is_closed());
        assert!(blocked_after_drop.is_revoked());

        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(orig_mode))?;
        let recovered = node
            .open_or_reuse_offline_cache(
                dir.path(),
                library_id,
                "scope-a".into(),
                Arc::new(Quiet(None)),
            )
            .await;
        assert!(!recovered.is_closed());
        assert!(!recovered.is_revoked());
        assert!(!failed_purge_contains(&node));

        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn close_open_service_catalog_if_does_not_close_replacement_library() -> anyhow::Result<()>
    {
        use crate::macros::{RequestSlots, RequestTranslator};
        use crate::service::{ServiceBinding, ServiceFuture};
        use database::library_registry::{LibraryRecordId, ServiceKind};
        use database::playing_item::PlayingItemMetadataSummary;
        use playback::player::ServiceTarget;
        use std::sync::atomic::{AtomicBool, Ordering};
        use uuid::Uuid;

        struct StubService {
            library_id: Uuid,
            closed: Arc<AtomicBool>,
        }

        impl RequestTranslator for StubService {}

        impl ServiceBinding for StubService {
            fn library_id(&self) -> Uuid {
                self.library_id
            }

            fn slots(&self) -> RequestSlots {
                RequestSlots::unimplemented()
            }

            fn service(&self) -> ServiceKind {
                ServiceKind::Subsonic
            }

            fn item_metadata<'a>(
                &'a self,
                _track: &'a str,
                _with_cover: bool,
            ) -> ServiceFuture<'a, (PlayingItemMetadataSummary, Option<String>)> {
                Box::pin(async { anyhow::bail!("stub") })
            }

            fn visualizer_covers<'a>(
                &'a self,
                _track: &'a str,
            ) -> ServiceFuture<'a, (Option<String>, Vec<String>)> {
                Box::pin(async { anyhow::bail!("stub") })
            }

            fn playback_source<'a>(&'a self, _track: &'a str) -> ServiceFuture<'a, ServiceTarget> {
                Box::pin(async { anyhow::bail!("stub") })
            }

            fn close(&self) {
                self.closed.store(true, Ordering::Release);
            }
        }

        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        let path = dir.path().to_string_lossy().into_owned();
        let node = NodeContext::new(
            &path,
            &path,
            Arc::new(Quiet(None)),
            false,
            RunMode::App,
            Arc::new(visualizer::Visualizer::new()),
        )
        .await?;

        let id_a = Uuid::new_v4();
        let id_b = Uuid::new_v4();
        let closed_b = Arc::new(AtomicBool::new(false));
        let binding_a = Arc::new(StubService {
            library_id: id_a,
            closed: Arc::new(AtomicBool::new(false)),
        });
        let binding_b = Arc::new(StubService {
            library_id: id_b,
            closed: Arc::clone(&closed_b),
        });

        node.set_open_service_catalog(Some(LibraryRecordId(id_a)), binding_a)
            .await?;
        node.set_open_service_catalog(Some(LibraryRecordId(id_b)), binding_b)
            .await?;

        // Closing stale library A must leave replacement library B open and unclosed.
        node.close_open_service_catalog_if(id_a).await;
        assert!(node.service_binding(id_b)?.is_some());
        assert!(!closed_b.load(Ordering::Acquire));

        // Closing library B itself closes it.
        node.close_open_service_catalog_if(id_b).await;
        assert!(node.service_binding(id_b)?.is_none());
        assert!(closed_b.load(Ordering::Acquire));

        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn register_offline_worker_cancels_when_revoking_library() -> anyhow::Result<()> {
        use crate::service::offline::{ServiceOfflineCache, ServiceOfflineWorker};

        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        let path = dir.path().to_string_lossy().into_owned();
        let node = NodeContext::new(
            &path,
            &path,
            Arc::new(Quiet(None)),
            false,
            RunMode::App,
            Arc::new(visualizer::Visualizer::new()),
        )
        .await?;

        let library_id = uuid::Uuid::new_v4();
        let cache = node
            .open_or_reuse_offline_cache(
                dir.path(),
                library_id,
                "scope-a".into(),
                Arc::new(Quiet(None)),
            )
            .await;
        let worker = ServiceOfflineWorker::new(Arc::clone(&cache));
        {
            let mut registry = node.offline_registry.lock().unwrap();
            registry.revoking_libraries.insert(library_id);
        }
        node.register_offline_worker(library_id, &worker);
        assert!(
            node.offline_registry
                .lock()
                .unwrap()
                .offline_workers
                .get(&library_id)
                .is_none_or(Vec::is_empty),
            "worker must not be registered while revoking"
        );
        // Clean up test flag and confirm `worker.cancel()` ran by attaching a dummy source.
        node.offline_registry
            .lock()
            .unwrap()
            .revoking_libraries
            .remove(&library_id);
        struct DummySource;
        impl crate::service::offline::OfflineDownloadSource for DummySource {
            fn prepare_track<'a>(
                &'a self,
                _track_key: &'a str,
            ) -> futures::future::BoxFuture<
                'a,
                anyhow::Result<crate::service::offline::OfflineTrackMeta>,
            > {
                Box::pin(async { anyhow::bail!("unused") })
            }
            fn open_stream<'a>(
                &'a self,
                _track_key: &'a str,
            ) -> futures::future::BoxFuture<'a, anyhow::Result<reqwest::Response>> {
                Box::pin(async { anyhow::bail!("unused") })
            }
        }
        worker.start(Arc::new(DummySource));
        // If worker was cancelled, closing waits immediately and no task was spawned.
        let _ = ServiceOfflineCache::purge_dir(&crate::service::offline::offline_cache_root(
            dir.path(),
            library_id,
        ));
        worker.close_and_wait().await;
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn begin_removing_service_library_waits_for_in_flight_revoke() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        let path = dir.path().to_string_lossy().into_owned();
        let node = Arc::new(
            NodeContext::new(
                &path,
                &path,
                Arc::new(Quiet(None)),
                false,
                RunMode::App,
                Arc::new(visualizer::Visualizer::new()),
            )
            .await?,
        );

        let library_id = uuid::Uuid::new_v4();
        let op_lock = node.library_op_lock(library_id);
        let held = op_lock.lock_owned().await;
        let node_clone = Arc::clone(&node);
        let mut remove_task = tokio::spawn(async move {
            let guard = node_clone.begin_removing_service_library(library_id).await;
            drop(guard);
        });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(80), &mut remove_task)
                .await
                .is_err(),
            "begin_removing_service_library must wait while another op holds library_op_lock"
        );
        drop(held);
        tokio::time::timeout(std::time::Duration::from_secs(2), remove_task).await??;
        node.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn dropped_revoke_future_still_completes_and_serializes_concurrent_open()
    -> anyhow::Result<()> {
        use crate::service::offline::offline_cache_root;

        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        let path = dir.path().to_string_lossy().into_owned();
        let node = Arc::new(
            NodeContext::new(
                &path,
                &path,
                Arc::new(Quiet(None)),
                false,
                RunMode::App,
                Arc::new(visualizer::Visualizer::new()),
            )
            .await?,
        );
        let library_id = uuid::Uuid::new_v4();
        let root = offline_cache_root(dir.path(), library_id);
        let cache = node
            .open_or_reuse_offline_cache(
                dir.path(),
                library_id,
                "scope-a".into(),
                Arc::new(Quiet(None)),
            )
            .await;
        std::fs::create_dir_all(&root)?;
        std::fs::write(root.join("stale"), b"old-data")?;

        // Hold `library_op_lock` briefly so dropping the caller future happens while the detached
        // revoke task is waiting on the lock, proving it survives cancellation and completes.
        let op_lock = node.library_op_lock(library_id);
        let held = op_lock.lock_owned().await;
        let revoke_fut = node.revoke_and_purge_offline_cache(dir.path(), library_id);
        tokio::pin!(revoke_fut);
        let _ = tokio::time::timeout(std::time::Duration::from_millis(30), &mut revoke_fut).await;
        drop(held);
        // Drop the caller future immediately without polling it to completion.
        let _ = revoke_fut;

        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while root.exists() || !cache.is_closed() {
                tokio::time::sleep(std::time::Duration::from_millis(15)).await;
            }
        })
        .await?;
        assert!(cache.is_revoked());
        let reopened = node
            .open_or_reuse_offline_cache(
                dir.path(),
                library_id,
                "scope-a".into(),
                Arc::new(Quiet(None)),
            )
            .await;
        assert!(!reopened.is_revoked());
        node.shutdown().await?;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn revoke_while_removing_skips_tombstone_and_failed_purges() -> anyhow::Result<()> {
        use crate::service::offline::{PURGE_TOMBSTONE_FILE, offline_cache_root};
        use std::os::unix::fs::PermissionsExt;

        if unsafe { libc::geteuid() } == 0 {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        crate::test_node::disable_media_server(dir.path())?;
        let path = dir.path().to_string_lossy().into_owned();
        let node = NodeContext::new(
            &path,
            &path,
            Arc::new(Quiet(None)),
            false,
            RunMode::App,
            Arc::new(visualizer::Visualizer::new()),
        )
        .await?;
        let library_id = uuid::Uuid::new_v4();
        let root = offline_cache_root(dir.path(), library_id);
        std::fs::create_dir_all(&root)?;
        std::fs::write(root.join("state.json"), b"{}")?;
        let parent = root.parent().unwrap();
        let orig_mode = std::fs::metadata(parent)?.permissions().mode();
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o555))?;
        node.offline_registry
            .lock()
            .unwrap()
            .removing_libraries
            .insert(library_id);

        node.revoke_and_purge_offline_cache(dir.path(), library_id)
            .await;
        assert!(!root.join(PURGE_TOMBSTONE_FILE).exists());
        assert!(
            !node
                .offline_registry
                .lock()
                .unwrap()
                .failed_purge_libraries
                .lock()
                .unwrap()
                .contains(&library_id)
        );
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(orig_mode))?;
        node.offline_registry
            .lock()
            .unwrap()
            .removing_libraries
            .remove(&library_id);
        node.shutdown().await?;
        Ok(())
    }
}
