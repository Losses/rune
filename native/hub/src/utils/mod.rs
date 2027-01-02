use anyhow::Error;
use database::sync::LibrarySyncStore;
use fsio::ObjectStoreCapabilities;
use reqwest::Client;
use std::cmp;
use std::fmt;
use std::fs;
use std::result;
use std::sync as std_sync;
use tokio::task;
use tokio::time as tokio_time;
use tokio::{
    runtime::Handle,
    time::{Duration, timeout},
};
use uuid::Uuid;
pub mod broadcastable;
pub mod diagnostics;
pub mod file_dialog;
pub(crate) mod lyric_lines;
pub mod nid;
pub mod player;
pub(crate) mod readings;
pub mod sync_settings;

static SHARED_SUBSONIC_HTTP_CLIENT: OnceLock<Client> = OnceLock::new();
static SHARED_SUBSONIC_STREAM_HTTP_CLIENT: OnceLock<Client> = OnceLock::new();

pub(crate) fn shared_subsonic_http_client() -> Result<Client> {
    if let Some(client) = SHARED_SUBSONIC_HTTP_CLIENT.get() {
        return Ok(client.clone());
    }
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()?;
    Ok(SHARED_SUBSONIC_HTTP_CLIENT.get_or_init(|| client).clone())
}

/// HTTP client for Subsonic audio streams and offline downloads: uses connect/read timeouts
/// without a total request timeout so large lossless files never fail mid-download.
pub(crate) fn shared_subsonic_stream_http_client() -> Result<Client> {
    if let Some(client) = SHARED_SUBSONIC_STREAM_HTTP_CLIENT.get() {
        return Ok(client.clone());
    }
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .build()?;
    Ok(SHARED_SUBSONIC_STREAM_HTTP_CLIENT
        .get_or_init(|| client)
        .clone())
}

use database::actions::file::{
    AudioAvailability, AudioOrigin, get_files_by_ids, resolve_files_access,
};
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    fmt::Debug,
    future::Future,
    io::ErrorKind,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    result::Result as StdResult,
    sync::{Arc, OnceLock},
};

use crate::handlers::local_libraries::publish_library_records_changed;
use crate::node::{NodeContext, NodeSlot};
use anyhow::{Context, Result};
use fsio::{
    FileIoError, FsIo, OpenDalConfig, OpenDalObjectStore, is_document_provider_error,
    is_document_root_unavailable,
};
use log::info;
use scrobbling::manager::ScrobblingServiceManager;
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

use ::database::sync::{model::RuneModel, share::schema_folder};
use ::database::{
    actions::{
        cover_art::bake_cover_art_by_media_files, metadata::MetadataSummary,
        mixes::query_mix_media_files,
    },
    connection::{
        LibraryState, MainDbConnection, RecommendationDbConnection, check_library_state,
        check_storage_mode, connect_main_db, connect_main_db_local_catalog,
        connect_main_db_redirected, connect_recommendation_db,
        connect_recommendation_db_redirected, create_redirect,
    },
    credentials::{Credential, CredentialRef, CredentialStore, Secret},
    entities::media_files,
    error::{DatabaseMigrationFailed, NewerLibraryDatabase, OrphanedRedirectCatalog},
    library_registry::{
        CatalogPlacement, FsAdapter, InvalidRecord, LibraryRecord, LibraryRecordId,
        LibraryRegistry, ProtocolAdapter, RuneForwardMode, ServiceKind, SubsonicOpenMode,
        resolve_library_with_db_root_with_options,
    },
    playing_item::{MediaFileHandle, PlayingItemMetadataSummary},
};
use ::discovery::{client::CertValidator, protocol::DiscoveryService, server::PermissionManager};
use ::playback::{
    player::{Playable, PlaybackSource, PlayingItem, RemoteAudioError},
    sfx_player::SfxPlayer,
};
use ::scrobbling::manager::ScrobblingManager;
use ::sync::protocol::SyncModel;
use ::sync::share::{ObjectStore, ObjectValue, StoreError, decode_library, library_key};

use crate::Signal;
use crate::apple_music_sync::settings::set_sync_mixes;
use crate::backends::{
    local::local_player_loop,
    remote::{RemoteConnectError, open_remote_library_for_fingerprint},
};
use crate::library_pool::{LibraryHandle, LibraryPool, MediaFolderMissing};
use crate::macros::{NodeRequestHandlers, listen_local_gui};
use crate::messages::*;
use crate::request_error::ExpectedRequestError;
use crate::request_owner::Implementation;
use crate::server::ServerManager;
use crate::service::ServiceBinding;
use crate::service::folder::delete_service_library_folder;
use crate::service::lists::delete_kept_lists;
use crate::service::registry::VerifiedSignIn;
use crate::subsonic_binding::SubsonicBinding;
use subsonic::{SubsonicClient, SubsonicCredentials, SubsonicError, SubsonicServerError};
use url::Url;

#[cfg(target_os = "android")]
use tracing_logcat::{LogcatMakeWriter, LogcatTag};
use tracing_subscriber::EnvFilter;
#[cfg(target_os = "android")]
use tracing_subscriber::fmt::format::Format;

pub struct DatabaseConnections {
    pub main_db: Arc<MainDbConnection>,
    pub recommend_db: Arc<RecommendationDbConnection>,
}

pub async fn initialize_databases(
    fsio: &FsIo,
    path: &str,
    db_path: Option<&str>,
    node_id: &str,
    local_catalog: bool,
) -> Result<DatabaseConnections> {
    info!("Initializing databases");

    let main_db = if local_catalog {
        connect_main_db_local_catalog(fsio, path, db_path, node_id).await
    } else {
        connect_main_db(fsio, path, db_path, node_id).await
    }
    .with_context(|| "Failed to connect to main DB")?;

    let recommend_db = connect_recommendation_db(fsio, path, db_path, &main_db)
        .await
        .with_context(|| "Failed to connect to recommendation DB")?;

    Ok(DatabaseConnections {
        main_db: Arc::new(main_db),
        recommend_db: Arc::new(recommend_db),
    })
}

pub async fn initialize_opendal_databases(
    db_dir: &Path,
    storage_key: Uuid,
    node_id: &str,
) -> Result<DatabaseConnections> {
    let db_dir = db_dir.join(storage_key.to_string());
    let main_db = connect_main_db_redirected(&db_dir, storage_key, node_id)
        .await
        .context("Failed to connect to main DB")?;
    let recommend_db = connect_recommendation_db_redirected(&db_dir, &main_db)
        .await
        .context("Failed to connect to recommendation DB")?;
    Ok(DatabaseConnections {
        main_db: Arc::new(main_db),
        recommend_db: Arc::new(recommend_db),
    })
}

/// The current UI library for a request, or the expected `Unavailable` error
/// when this process has none open (for example in remote-control mode).
pub fn require_library(library: Option<LibraryHandle>) -> Result<LibraryHandle> {
    library.ok_or_else(|| {
        ExpectedRequestError::Unavailable {
            what: "no library is open on this device",
        }
        .into()
    })
}

/// The local library a request about this device's own data works on, as the UI has it open. A
/// streaming service library keeps no such data on this device, so while one is open there is
/// none, and such a request answers as if there were nothing to read or change.
#[derive(Clone)]
pub struct LocalLibrary {
    library: Option<LibraryHandle>,
    service_open: bool,
}

impl LocalLibrary {
    pub fn from_global(params: &GlobalParams) -> Self {
        Self {
            library: params.library.clone(),
            service_open: params.node.service_library_open(),
        }
    }

    /// The local library, or none while a service library is open. Without any open library it
    /// is the expected `Unavailable` error that `require_library` gives.
    pub fn or_service(self) -> Result<Option<LibraryHandle>> {
        match (self.library, self.service_open) {
            (Some(library), _) => Ok(Some(library)),
            (None, true) => Ok(None),
            (None, false) => require_library(None).map(Some),
        }
    }
}

#[derive(Clone)]
pub struct GlobalParams {
    pub node: Arc<NodeContext>,
    pub library_id: Option<Uuid>,
    pub library_pool: Arc<LibraryPool>,
    /// The library open in this UI, the one source of per-library state for
    /// request handlers. `None` in remote-control mode.
    pub library: Option<LibraryHandle>,
    pub ui_library: Arc<Mutex<Option<LibraryHandle>>>,
    pub config_path: Arc<String>,
    pub sync_settings: Arc<RwLock<sync_settings::SyncSettings>>,
    pub node_id: Arc<String>,
    /// Stops admission before the UI listener token is retired.
    pub handoff_token: Arc<CancellationToken>,
    pub main_token: Arc<CancellationToken>,
    pub library_tasks: Arc<std_sync::Mutex<LibraryTaskOwner>>,
    pub player: Arc<Mutex<dyn Playable>>,
    pub sfx_player: Arc<Mutex<SfxPlayer>>,
    pub scrobbler: Arc<Mutex<dyn ScrobblingServiceManager>>,
    pub broadcaster: Arc<dyn Broadcaster>,
    pub device_scanner: Arc<DiscoveryService>,
    pub cert_validator: Arc<RwLock<CertValidator>>,
    pub permission_manager: Arc<RwLock<PermissionManager>>,
    pub server_manager: OnceLock<Arc<ServerManager>>,
}

impl GlobalParams {
    /// Construct request parameters scoped to the addressed library.
    pub fn for_library(&self, library: LibraryHandle) -> Self {
        let library_id = library.library_id;
        let mut params = self.clone();
        params.library_id = Some(library_id);
        params.library = Some(library);
        params
    }
}

/// The application owns the replicated catalog scope. Pairing authorization
/// determines which devices may exchange it; this UUID is not an access token.
pub async fn initialize_library_replica(
    db: &MainDbConnection,
    device_id: &str,
    library_id: Uuid,
    config_dir: &Path,
) -> Result<LibrarySyncStore> {
    let device_id = Uuid::parse_str(device_id)?;
    let token_dir = config_dir.join("causal-writer-identities");
    fs::create_dir_all(&token_dir).context("Create causal writer identity directory")?;
    let token_path = token_dir.join(format!("{library_id}.token"));
    let file_token = match fs::read_to_string(&token_path) {
        Ok(value) => Uuid::parse_str(value.trim()).context("Read causal writer identity")?,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let token = Uuid::new_v4();
            let temporary = token_dir.join(format!("{library_id}.{}.tmp", Uuid::new_v4()));
            fs::write(&temporary, token.to_string()).context("Write causal writer identity")?;
            fs::rename(&temporary, &token_path).context("Install causal writer identity")?;
            Uuid::parse_str(
                fs::read_to_string(&token_path)
                    .context("Read installed causal writer identity")?
                    .trim(),
            )?
        }
        Err(error) => return Err(error).context("Read causal writer identity"),
    };
    let library = LibrarySyncStore::open_with_file_token(
        db.clone(),
        device_id,
        Some(library_id),
        Some(file_token),
    )
    .await?;
    library.import_existing(device_id).await?;
    Ok(library)
}

impl Debug for GlobalParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlobalParams")
            .field("library_id", &self.library_id)
            .finish()
    }
}

pub trait ParamsExtractor {
    type Params;
    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params;
}

pub trait RinfRustSignal: 'static {
    fn as_any(&self) -> &dyn Any;

    fn name(&self) -> &'static str;

    fn remote_event(&self) -> Option<RemoteEventScope> {
        let type_id = TypeId::of::<Self>();
        broadcastable::REMOTE_EVENT_DECLARATIONS
            .iter()
            .find(|declaration| declaration.type_id == type_id)
            .map(|declaration| declaration.scope)
    }

    /// Encodes the message into a byte vector.
    fn encode_to_vec(&self) -> Result<Vec<u8>>;

    /// Sends the message to Dart.
    fn send_to_dart(&self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteEventScope {
    Session,
    Library,
}

pub struct RemoteEventDeclaration {
    pub name: &'static str,
    pub type_id: TypeId,
    pub scope: RemoteEventScope,
    pub decode: fn(&[u8]) -> Result<Box<dyn RinfRustSignal>>,
}

pub trait Broadcaster: Send + Sync {
    fn broadcast(&self, message: &dyn RinfRustSignal);
}

pub struct LocalGuiBroadcaster;

impl Broadcaster for LocalGuiBroadcaster {
    fn broadcast(&self, message: &dyn RinfRustSignal) {
        message.send_to_dart();
    }
}

pub(crate) struct ProductionNodeRequestHandlers {
    scrobbler: Arc<Mutex<ScrobblingManager>>,
}

impl ProductionNodeRequestHandlers {
    pub(crate) fn new(scrobbler: Arc<Mutex<ScrobblingManager>>) -> Self {
        Self { scrobbler }
    }
}

// Explicit `Send` futures let the generated receiver loop run in a Tokio task.
#[allow(clippy::manual_async_fn)]
impl NodeRequestHandlers for ProductionNodeRequestHandlers {
    fn handle_get_open_library_request(
        &self,
        node: &NodeSlot,
        request: &GetOpenLibraryRequest,
    ) -> impl Future<Output = Result<Option<GetOpenLibraryResponse>>> + Send {
        async move {
            let node = node.current().await?;
            Ok(Some(GetOpenLibraryResponse {
                library_id: node
                    .current_ui()
                    .await
                    .ok()
                    .and_then(|params| params.library_id)
                    .map(|library_id| library_id.to_string()),
                call_id: request.call_id,
            }))
        }
    }

    fn handle_list_controllers_request(
        &self,
        node: &NodeSlot,
        request: &ListControllersRequest,
    ) -> impl Future<Output = Result<Option<ListControllersResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_list_local_libraries_request(
        &self,
        node: &NodeSlot,
        request: &ListLocalLibrariesRequest,
    ) -> impl Future<Output = Result<Option<ListLocalLibrariesResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(node.config_path.clone(), None, request)
                .await
        }
    }

    fn handle_get_device_grants_request(
        &self,
        node: &NodeSlot,
        request: &GetDeviceGrantsRequest,
    ) -> impl Future<Output = Result<Option<GetDeviceGrantsResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_set_device_grants_request(
        &self,
        node: &NodeSlot,
        request: &SetDeviceGrantsRequest,
    ) -> impl Future<Output = Result<Option<SetDeviceGrantsResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_sync_share_library_request(
        &self,
        node: &NodeSlot,
        request: &SyncShareLibraryRequest,
    ) -> impl Future<Output = Result<Option<SyncShareLibraryResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_get_online_lyrics_request(
        &self,
        node: &NodeSlot,
        request: &GetOnlineLyricsRequest,
    ) -> impl Future<Output = Result<Option<GetOnlineLyricsResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_set_online_lyrics_request(
        &self,
        node: &NodeSlot,
        request: &SetOnlineLyricsRequest,
    ) -> impl Future<Output = Result<Option<SetOnlineLyricsResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_clear_online_lyrics_cache_request(
        &self,
        node: &NodeSlot,
        request: &ClearOnlineLyricsCacheRequest,
    ) -> impl Future<Output = Result<Option<ClearOnlineLyricsCacheResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_list_peer_libraries_request(
        &self,
        node: &NodeSlot,
        request: &ListPeerLibrariesRequest,
    ) -> impl Future<Output = Result<Option<ListPeerLibrariesResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(node.server_manager.get().cloned(), None, request)
                .await
        }
    }

    fn handle_add_remote_library_request(
        &self,
        node: &NodeSlot,
        request: &AddRemoteLibraryRequest,
    ) -> impl Future<Output = Result<Option<AddRemoteLibraryResponse>>> + Send {
        async move {
            let node = node.current().await?;
            let response = request
                .handle(node.config_path.clone(), None, request)
                .await?;
            publish_library_records_changed(&node).await?;
            Ok(response)
        }
    }

    fn handle_register_license_request(
        &self,
        node: &NodeSlot,
        request: &RegisterLicenseRequest,
    ) -> impl Future<Output = Result<Option<RegisterLicenseResponse>>> + Send {
        async move {
            node.current().await?;
            request.handle((), None, request).await
        }
    }

    fn handle_validate_license_request(
        &self,
        node: &NodeSlot,
        request: &ValidateLicenseRequest,
    ) -> impl Future<Output = Result<Option<ValidateLicenseResponse>>> + Send {
        async move {
            node.current().await?;
            request.handle((), None, request).await
        }
    }

    fn handle_get_discovered_device_request(
        &self,
        node: &NodeSlot,
        request: &GetDiscoveredDeviceRequest,
    ) -> impl Future<Output = Result<Option<GetDiscoveredDeviceResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(Arc::clone(&node.device_scanner), None, request)
                .await
        }
    }

    fn handle_list_clients_request(
        &self,
        node: &NodeSlot,
        request: &ListClientsRequest,
    ) -> impl Future<Output = Result<Option<ListClientsResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(Arc::clone(&node.permission_manager), None, request)
                .await
        }
    }

    fn handle_list_paired_servers_request(
        &self,
        node: &NodeSlot,
        request: &ListPairedServersRequest,
    ) -> impl Future<Output = Result<Option<ListPairedServersResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_start_listening_request(
        &self,
        node: &NodeSlot,
        request: &StartListeningRequest,
    ) -> impl Future<Output = Result<Option<()>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(
                    (Arc::clone(&node.device_scanner), node.config_path.clone()),
                    None,
                    request,
                )
                .await
        }
    }

    fn handle_stop_listening_request(
        &self,
        node: &NodeSlot,
        request: &StopListeningRequest,
    ) -> impl Future<Output = Result<Option<()>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_set_visualizer_scenes_request(
        &self,
        node: &NodeSlot,
        request: &SetVisualizerScenesRequest,
    ) -> impl Future<Output = Result<Option<()>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_get_ssl_certificate_fingerprint_request(
        &self,
        node: &NodeSlot,
        request: &GetSslCertificateFingerprintRequest,
    ) -> impl Future<Output = Result<Option<GetSslCertificateFingerprintResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(node.config_path.clone(), None, request)
                .await
        }
    }

    fn handle_get_device_alias_request(
        &self,
        node: &NodeSlot,
        request: &GetDeviceAliasRequest,
    ) -> impl Future<Output = Result<Option<GetDeviceAliasResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(node.config_path.clone(), None, request)
                .await
        }
    }

    fn handle_set_device_alias_request(
        &self,
        node: &NodeSlot,
        request: &SetDeviceAliasRequest,
    ) -> impl Future<Output = Result<Option<SetDeviceAliasResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_visualizer_support_request(
        &self,
        node: &NodeSlot,
        request: &VisualizerSupportRequest,
    ) -> impl Future<Output = Result<Option<VisualizerSupportResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_list_visualizer_presets_request(
        &self,
        node: &NodeSlot,
        request: &ListVisualizerPresetsRequest,
    ) -> impl Future<Output = Result<Option<ListVisualizerPresetsResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    // The assistant runtime lives in this process and needs neither a node nor
    // an open library, so it answers even on a fresh install with no library.
    fn handle_character_command_request(
        &self,
        _node: &NodeSlot,
        request: &CharacterCommandRequest,
    ) -> impl Future<Output = Result<Option<CharacterCommandResponse>>> + Send {
        async move { request.handle((), None, request).await }
    }

    fn handle_character_status_request(
        &self,
        _node: &NodeSlot,
        request: &CharacterStatusRequest,
    ) -> impl Future<Output = Result<Option<CharacterStatusResponse>>> + Send {
        async move { request.handle((), None, request).await }
    }

    fn handle_test_library_initialized_request(
        &self,
        _node: &NodeSlot,
        request: &TestLibraryInitializedRequest,
    ) -> impl Future<Output = Result<Option<TestLibraryInitializedResponse>>> + Send {
        async move { request.handle((), None, request).await }
    }

    fn handle_set_mix_with_others_request(
        &self,
        node: &NodeSlot,
        request: &SetMixWithOthersRequest,
    ) -> impl Future<Output = Result<Option<()>>> + Send {
        async move {
            let node = node.current().await?;
            let session = node.session()?;
            request
                .handle((Arc::clone(&session.player),), None, request)
                .await
        }
    }

    fn handle_set_ui_visibility_request(
        &self,
        node: &NodeSlot,
        request: &SetUiVisibilityRequest,
    ) -> impl Future<Output = Result<Option<()>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_set_roaming_config_request(
        &self,
        node: &NodeSlot,
        request: &SetRoamingConfigRequest,
    ) -> impl Future<Output = Result<Option<()>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_set_mix_visibility_config_request(
        &self,
        node: &NodeSlot,
        request: &SetMixVisibilityConfigRequest,
    ) -> impl Future<Output = Result<Option<()>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_get_sync_settings_request(
        &self,
        node: &NodeSlot,
        request: &GetSyncSettingsRequest,
    ) -> impl Future<Output = Result<Option<GetSyncSettingsResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_set_sync_settings_request(
        &self,
        node: &NodeSlot,
        request: &SetSyncSettingsRequest,
    ) -> impl Future<Output = Result<Option<SetSyncSettingsResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_system_info_request(
        &self,
        node: &NodeSlot,
        request: &SystemInfoRequest,
    ) -> impl Future<Output = Result<Option<SystemInfoResponse>>> + Send {
        async move {
            node.current().await?;
            request.handle((), None, request).await
        }
    }

    fn handle_add_trusted_server_request(
        &self,
        node: &NodeSlot,
        request: &AddTrustedServerRequest,
    ) -> impl Future<Output = Result<Option<AddTrustedServerResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(Arc::clone(&node.cert_validator), None, request)
                .await
        }
    }

    fn handle_remove_trusted_client_request(
        &self,
        node: &NodeSlot,
        request: &RemoveTrustedClientRequest,
    ) -> impl Future<Output = Result<Option<RemoveTrustedClientResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_update_client_status_request(
        &self,
        node: &NodeSlot,
        request: &UpdateClientStatusRequest,
    ) -> impl Future<Output = Result<Option<UpdateClientStatusResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_remove_trusted_server_request(
        &self,
        node: &NodeSlot,
        request: &RemoveTrustedServerRequest,
    ) -> impl Future<Output = Result<Option<RemoveTrustedServerResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_server_availability_test_request(
        &self,
        node: &NodeSlot,
        request: &ServerAvailabilityTestRequest,
    ) -> impl Future<Output = Result<Option<ServerAvailabilityTestResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(Arc::clone(&node.cert_validator), None, request)
                .await
        }
    }

    fn handle_register_device_on_server_request(
        &self,
        node: &NodeSlot,
        request: &RegisterDeviceOnServerRequest,
    ) -> impl Future<Output = Result<Option<RegisterDeviceOnServerResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(
                    (
                        node.config_path.clone(),
                        Arc::clone(&node.cert_validator),
                        node.run_mode,
                    ),
                    None,
                    request,
                )
                .await
        }
    }

    fn handle_check_device_on_server_request(
        &self,
        node: &NodeSlot,
        request: &CheckDeviceOnServerRequest,
    ) -> impl Future<Output = Result<Option<CheckDeviceOnServerResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(
                    (Arc::clone(&node.cert_validator), node.config_path.clone()),
                    None,
                    request,
                )
                .await
        }
    }

    fn handle_connect_request(
        &self,
        node: &NodeSlot,
        request: &ConnectRequest,
    ) -> impl Future<Output = Result<Option<ConnectResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request
                .handle(Arc::clone(&node.cert_validator), None, request)
                .await
        }
    }

    fn handle_fetch_server_certificate_request(
        &self,
        node: &NodeSlot,
        request: &FetchServerCertificateRequest,
    ) -> impl Future<Output = Result<Option<FetchServerCertificateResponse>>> + Send {
        async move {
            node.current().await?;
            request.handle((), None, request).await
        }
    }

    fn handle_list_library_records_request(
        &self,
        node: &NodeSlot,
        request: &ListLibraryRecordsRequest,
    ) -> impl Future<Output = Result<Option<ListLibraryRecordsResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_remove_library_record_request(
        &self,
        node: &NodeSlot,
        request: &RemoveLibraryRecordRequest,
    ) -> impl Future<Output = Result<Option<RemoveLibraryRecordResponse>>> + Send {
        async move {
            let node = node.current().await?;
            request.handle(node, None, request).await
        }
    }

    fn handle_register_local_library_request(
        &self,
        node: &NodeSlot,
        request: &RegisterLocalLibraryRequest,
    ) -> impl Future<Output = Result<Option<RegisterLibraryResponse>>> + Send {
        async move { register_local_library(node, request).await.map(Some) }
    }

    fn handle_register_remote_control_request(
        &self,
        node: &NodeSlot,
        request: &RegisterRemoteControlRequest,
    ) -> impl Future<Output = Result<Option<RegisterLibraryResponse>>> + Send {
        async move { register_remote_control(node, request).await.map(Some) }
    }

    fn handle_register_subsonic_library_request(
        &self,
        node: &NodeSlot,
        request: &RegisterSubsonicLibraryRequest,
    ) -> impl Future<Output = Result<Option<RegisterLibraryResponse>>> + Send {
        async move { register_subsonic_library(node, request).await.map(Some) }
    }

    fn handle_replace_subsonic_credential_request(
        &self,
        node: &NodeSlot,
        request: &ReplaceSubsonicCredentialRequest,
    ) -> impl Future<Output = Result<Option<ReplaceSubsonicCredentialResponse>>> + Send {
        async move {
            let node = node.current().await.map_err(|error| {
                registration_failure(
                    RegisterLibraryFailureKind::NodeNotInitialized,
                    format!("{error:#}"),
                )
            })?;
            replace_subsonic_credential_on_node(request, &node).await?;
            Ok(Some(ReplaceSubsonicCredentialResponse {
                call_id: request.call_id,
            }))
        }
    }

    fn handle_register_service_library_request(
        &self,
        node: &NodeSlot,
        request: &RegisterServiceLibraryRequest,
    ) -> impl Future<Output = Result<Option<RegisterLibraryResponse>>> + Send {
        async move {
            let node = node.current().await.map_err(|error| {
                registration_failure(
                    RegisterLibraryFailureKind::NodeNotInitialized,
                    format!("{error:#}"),
                )
            })?;
            register_service_library_on_node(request, &node)
                .await
                .map(Some)
        }
    }

    fn handle_sign_in_service_library_request(
        &self,
        node: &NodeSlot,
        request: &SignInServiceLibraryRequest,
    ) -> impl Future<Output = Result<Option<SignInServiceLibraryResponse>>> + Send {
        async move {
            let node = node.current().await.map_err(|error| {
                registration_failure(
                    RegisterLibraryFailureKind::NodeNotInitialized,
                    format!("{error:#}"),
                )
            })?;
            sign_in_service_library_on_node(request, &node).await?;
            Ok(Some(SignInServiceLibraryResponse {
                call_id: request.call_id,
            }))
        }
    }

    fn handle_sign_out_service_library_request(
        &self,
        node: &NodeSlot,
        request: &SignOutServiceLibraryRequest,
    ) -> impl Future<Output = Result<Option<SignOutServiceLibraryResponse>>> + Send {
        async move {
            let node = node.current().await.map_err(|error| {
                registration_failure(
                    RegisterLibraryFailureKind::NodeNotInitialized,
                    format!("{error:#}"),
                )
            })?;
            sign_out_service_library_on_node(request, &node).await?;
            Ok(Some(SignOutServiceLibraryResponse {
                call_id: request.call_id,
            }))
        }
    }

    fn handle_set_apple_music_sync_mixes_request(
        &self,
        node: &NodeSlot,
        request: &SetAppleMusicSyncMixesRequest,
    ) -> impl Future<Output = Result<Option<SetAppleMusicSyncMixesResponse>>> + Send {
        async move {
            let node = node.current().await?;
            set_apple_music_sync_mixes_on_node(request, &node).await?;
            Ok(Some(SetAppleMusicSyncMixesResponse {
                call_id: request.call_id,
            }))
        }
    }

    fn handle_sync_apple_music_library_request(
        &self,
        node: &NodeSlot,
        request: &SyncAppleMusicLibraryRequest,
    ) -> impl Future<Output = Result<Option<SyncAppleMusicLibraryResponse>>> + Send {
        async move {
            let node = node.current().await?;
            let (failure, failure_detail, summary) =
                sync_apple_music_library_on_node(request, &node).await;
            Ok(Some(SyncAppleMusicLibraryResponse {
                failure,
                failure_detail,
                summary,
                call_id: request.call_id,
            }))
        }
    }

    fn handle_register_open_dal_library_request(
        &self,
        node: &NodeSlot,
        request: &RegisterOpenDalLibraryRequest,
    ) -> impl Future<Output = Result<Option<RegisterLibraryResponse>>> + Send {
        async move { register_opendal_library(node, request).await.map(Some) }
    }

    fn handle_detect_open_dal_share_data_request(
        &self,
        node: &NodeSlot,
        request: &DetectOpenDalShareDataRequest,
    ) -> impl Future<Output = Result<Option<DetectOpenDalShareDataResponse>>> + Send {
        async move {
            node.current().await.map_err(|error| {
                registration_failure(
                    RegisterLibraryFailureKind::NodeNotInitialized,
                    format!("{error:#}"),
                )
            })?;
            let result = detect_opendal_share_data(&request.service)
                .await
                .map_err(|kind| registration_failure(kind, "Could not inspect the share"))?;
            Ok(Some(DetectOpenDalShareDataResponse {
                result,
                call_id: request.call_id,
            }))
        }
    }

    fn handle_verify_open_dal_connection_request(
        &self,
        node: &NodeSlot,
        request: &VerifyOpenDalConnectionRequest,
    ) -> impl Future<Output = Result<Option<VerifyOpenDalConnectionResponse>>> + Send {
        async move {
            node.current().await.map_err(|error| {
                registration_failure(
                    RegisterLibraryFailureKind::NodeNotInitialized,
                    format!("{error:#}"),
                )
            })?;
            verify_opendal_connection(&request.service)
                .await
                .map_err(|kind| {
                    registration_failure(kind, "Could not verify the remote connection")
                })?;
            Ok(Some(VerifyOpenDalConnectionResponse {
                call_id: request.call_id,
            }))
        }
    }

    fn handle_open_library_request(
        &self,
        node: &NodeSlot,
        request: &OpenLibraryRequest,
    ) -> impl Future<Output = Result<Option<OpenLibraryResponse>>> + Send {
        let scrobbler = Arc::clone(&self.scrobbler);
        async move {
            open_library_by_record(node, request, scrobbler)
                .await
                .map(Some)
        }
    }
}

async fn register_opendal_library(
    node_slot: &NodeSlot,
    request: &RegisterOpenDalLibraryRequest,
) -> Result<RegisterLibraryResponse> {
    match node_slot.current().await {
        Ok(node) => register_opendal_library_on_node(request, &node).await,
        Err(error) => Err(registration_failure(
            RegisterLibraryFailureKind::NodeNotInitialized,
            format!("{error:#}"),
        )),
    }
}

pub(crate) fn opendal_config_from_service(service: &OpenDalLibraryService) -> OpenDalConfig {
    match service {
        OpenDalLibraryService::WebDav {
            endpoint,
            root,
            username,
            password,
        } => OpenDalConfig::WebDav {
            endpoint: endpoint.clone(),
            root: root.clone(),
            username: username.clone(),
            password: password.clone(),
        },
        OpenDalLibraryService::S3 {
            endpoint,
            bucket,
            region,
            root,
            access_key_id,
            secret_access_key,
        } => OpenDalConfig::S3 {
            endpoint: endpoint.clone(),
            bucket: bucket.clone(),
            region: region.clone(),
            root: root.clone(),
            access_key_id: access_key_id.clone(),
            secret_access_key: secret_access_key.clone(),
        },
    }
}

pub(crate) fn classify_verify_opendal_error(err: &fsio::FileIoError) -> RegisterLibraryFailureKind {
    match err {
        fsio::FileIoError::PermissionDenied(_) => {
            RegisterLibraryFailureKind::OpenDalAuthenticationRejected
        }
        fsio::FileIoError::PathNotFound(_) => RegisterLibraryFailureKind::OpenDalUnreachable,
        fsio::FileIoError::Remote(_) => RegisterLibraryFailureKind::OpenDalUnreachable,
        _ => RegisterLibraryFailureKind::OpenDalUnreachable,
    }
}

pub(crate) async fn verify_opendal_connection(
    service: &OpenDalLibraryService,
) -> StdResult<(), RegisterLibraryFailureKind> {
    let config = opendal_config_from_service(service);
    let fs = fsio::FsIo::new_opendal(config, tokio::runtime::Handle::current())
        .map_err(|_| RegisterLibraryFailureKind::OpenDalUnreachable)?;
    fs.read_dir(std::path::Path::new(""))
        .await
        .map(|_| ())
        .map_err(|err| classify_verify_opendal_error(&err))
}

pub(crate) async fn detect_opendal_share_data(
    service: &OpenDalLibraryService,
) -> StdResult<OpenDalShareDataDetection, RegisterLibraryFailureKind> {
    let config = opendal_config_from_service(service);
    let store = OpenDalObjectStore::new(config)
        .map_err(|_| RegisterLibraryFailureKind::OpenDalUnreachable)?;
    let library = read_share_library(&store).await;
    // Some providers answer the descriptor GET with 403 instead of 404 for a missing file, so a
    // forbidden read still needs the write probe to tell an empty writable share from a
    // read-only one.
    let probe = if matches!(
        library,
        Err(StoreError::NotFound | StoreError::PermissionDenied)
    ) {
        let prefix = format!("devices/{}.1", Uuid::new_v4());
        store.probe(&prefix).await
    } else {
        Ok(ObjectStoreCapabilities::default())
    };
    classify_opendal_share_data(library, probe)
}

/// Reads the `library.json` that this build joins. In a share created on an older schema that is
/// the one in the folder of the current schema, if it names the same library; without it the
/// older file comes back, which the callers refuse.
async fn read_share_library(store: &dyn ObjectStore) -> Result<ObjectValue, StoreError> {
    let root = store.get(&library_key()).await?;
    let Ok(library) = decode_library(&root.bytes) else {
        return Ok(root);
    };
    let Some(folder) = schema_folder::<RuneModel>(&library) else {
        return Ok(root);
    };
    match store.get(&format!("{folder}/{}", library_key())).await {
        Ok(current)
            if decode_library(&current.bytes)
                .is_ok_and(|current| current.library_id == library.library_id) =>
        {
            Ok(current)
        }
        // Some providers answer 403 for a missing file. The share still holds a library, so it
        // must not pass for an empty one.
        Ok(_) | Err(StoreError::NotFound | StoreError::PermissionDenied) => Ok(root),
        Err(error) => Err(error),
    }
}

fn classify_opendal_share_data(
    library: Result<ObjectValue, StoreError>,
    probe: Result<fsio::ObjectStoreCapabilities, StoreError>,
) -> StdResult<OpenDalShareDataDetection, RegisterLibraryFailureKind> {
    match library {
        Ok(value) => match decode_library(&value.bytes) {
            Ok(library)
                if library.library_id != Uuid::nil()
                    && library.model == RuneModel::model_id()
                    && library.schema == RuneModel::schema_id() =>
            {
                Ok(OpenDalShareDataDetection::ExistingLibrary {
                    library_id: library.library_id.to_string(),
                })
            }
            _ => Err(RegisterLibraryFailureKind::OpenDalShareInvalid),
        },
        Err(StoreError::PermissionDenied) => match probe {
            Ok(capabilities) if capabilities.write_probe => {
                Ok(OpenDalShareDataDetection::WritableEmpty)
            }
            _ => Ok(OpenDalShareDataDetection::ReadOnly),
        },
        Err(StoreError::Unauthorized) => {
            Err(RegisterLibraryFailureKind::OpenDalAuthenticationRejected)
        }
        Err(StoreError::NotFound) => match probe {
            Ok(capabilities) if capabilities.write_probe => {
                Ok(OpenDalShareDataDetection::WritableEmpty)
            }
            Ok(_) | Err(StoreError::PermissionDenied) => Ok(OpenDalShareDataDetection::ReadOnly),
            Err(StoreError::Unauthorized) => {
                Err(RegisterLibraryFailureKind::OpenDalAuthenticationRejected)
            }
            Err(_) => Err(RegisterLibraryFailureKind::OpenDalUnreachable),
        },
        Err(_) => Err(RegisterLibraryFailureKind::OpenDalUnreachable),
    }
}

async fn read_share_library_id(
    config: OpenDalConfig,
) -> Result<Option<Uuid>, RegisterLibraryFailureKind> {
    let store = OpenDalObjectStore::new(config)
        .map_err(|_| RegisterLibraryFailureKind::OpenDalUnreachable)?;
    match read_share_library(&store).await {
        Ok(value) => {
            let library = decode_library(&value.bytes)
                .map_err(|_| RegisterLibraryFailureKind::OpenDalShareInvalid)?;
            if library.library_id == Uuid::nil()
                || library.model != RuneModel::model_id()
                || library.schema != RuneModel::schema_id()
            {
                return Err(RegisterLibraryFailureKind::OpenDalShareInvalid);
            }
            Ok(Some(library.library_id))
        }
        Err(StoreError::NotFound | StoreError::PermissionDenied) => Ok(None),
        Err(StoreError::Unauthorized) => {
            Err(RegisterLibraryFailureKind::OpenDalAuthenticationRejected)
        }
        Err(_) => Err(RegisterLibraryFailureKind::OpenDalUnreachable),
    }
}

pub(crate) async fn register_opendal_library_on_node(
    request: &RegisterOpenDalLibraryRequest,
    node: &Arc<NodeContext>,
) -> Result<RegisterLibraryResponse> {
    let (config, username) = match &request.service {
        OpenDalLibraryService::WebDav {
            endpoint,
            root,
            username,
            password,
        } => (
            OpenDalConfig::WebDav {
                endpoint: endpoint.clone(),
                root: root.clone(),
                username: username.clone(),
                password: password.clone(),
            },
            username.clone(),
        ),
        OpenDalLibraryService::S3 {
            endpoint,
            bucket,
            region,
            root,
            access_key_id,
            secret_access_key,
        } => (
            OpenDalConfig::S3 {
                endpoint: endpoint.clone(),
                bucket: bucket.clone(),
                region: region.clone(),
                root: root.clone(),
                access_key_id: access_key_id.clone(),
                secret_access_key: secret_access_key.clone(),
            },
            access_key_id.clone(),
        ),
    };
    let is_webdav = matches!(&request.service, OpenDalLibraryService::WebDav { .. });
    let fs_config = config.clone();
    let handle = Handle::current();
    let probe = task::spawn_blocking(move || {
        catch_unwind(AssertUnwindSafe(|| -> Result<usize, FileIoError> {
            let fsio = FsIo::new_opendal(fs_config, handle)?;
            let nodes = fsio.walk_dir(Path::new(""), false, None)?.nodes;
            match fsio.canonicalize(Path::new("")) {
                Ok(root) if root.is_dir => {}
                Ok(_) => {
                    return Err(FileIoError::NotSupported(
                        "remote root is not a folder".into(),
                    ));
                }
                Err(FileIoError::PathNotFound(_)) if !is_webdav => {}
                Err(error) => return Err(error),
            }
            Ok(nodes.len())
        }))
        .unwrap_or_else(|_| {
            Err(FileIoError::NotSupported(
                "remote root is not a folder".into(),
            ))
        })
    })
    .await;
    let count = match probe {
        Err(_) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::OpenDalUnreachable,
                "Could not reach the remote library",
            ));
        }
        Ok(Err(FileIoError::PermissionDenied(_))) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::OpenDalAuthenticationRejected,
                "The remote credentials were rejected",
            ));
        }
        Ok(Err(FileIoError::Remote(_))) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::OpenDalUnreachable,
                "Could not reach the remote library",
            ));
        }
        Ok(Err(_)) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::OpenDalNotFolder,
                "The selected remote root is not a folder",
            ));
        }
        Ok(Ok(count)) => count,
    };
    if is_webdav && count == 0 {
        return Err(registration_failure(
            RegisterLibraryFailureKind::OpenDalNotFolder,
            "The selected remote root is not a folder",
        ));
    }
    let config_dir = Path::new(&*node.config_path);
    let existing_share_id = match read_share_library_id(config.clone()).await {
        Ok(library_id) => library_id,
        Err(kind) => {
            return Err(registration_failure(
                kind,
                "Could not inspect Rune share data",
            ));
        }
    };
    if existing_share_id.is_none() && request.share_data_choice == ShareDataChoice::KeepInShare {
        let store = match OpenDalObjectStore::new(config) {
            Ok(store) => store,
            Err(_) => {
                return Err(registration_failure(
                    RegisterLibraryFailureKind::OpenDalUnreachable,
                    "Could not reach the remote library",
                ));
            }
        };
        let prefix = format!("devices/{}.1", Uuid::new_v4());
        match store.probe(&prefix).await {
            Ok(capabilities) if capabilities.write_probe => {}
            Ok(_) | Err(StoreError::PermissionDenied) => {
                return Err(registration_failure(
                    RegisterLibraryFailureKind::OpenDalReadOnly,
                    "Choose a writable folder to keep the index in the share",
                ));
            }
            Err(StoreError::Unauthorized) => {
                return Err(registration_failure(
                    RegisterLibraryFailureKind::OpenDalAuthenticationRejected,
                    "The remote credentials were rejected",
                ));
            }
            Err(_) => {
                return Err(registration_failure(
                    RegisterLibraryFailureKind::OpenDalUnreachable,
                    "Could not reach the remote library",
                ));
            }
        }
    }
    let registry = match LibraryRegistry::load(config_dir) {
        Ok(registry) => registry,
        Err(_) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::Storage,
                "Could not read library storage",
            ));
        }
    };
    let existing = registry
        .libraries
        .iter()
        .find(|record| match (&request.service, record.fs.first()) {
            (
                OpenDalLibraryService::WebDav {
                    endpoint,
                    root,
                    username,
                    ..
                },
                Some(FsAdapter::WebDav {
                    endpoint: e,
                    root: r,
                    username: u,
                    ..
                }),
            ) => endpoint == e && root == r && username == u,
            (
                OpenDalLibraryService::S3 {
                    endpoint,
                    bucket,
                    root,
                    access_key_id,
                    ..
                },
                Some(FsAdapter::S3 {
                    endpoint: e,
                    bucket: b,
                    root: r,
                    access_key_id: k,
                    ..
                }),
            ) => endpoint == e && bucket == b && root == r && access_key_id == k,
            _ => false,
        })
        .cloned();
    if let Some(library_id) = existing_share_id {
        let conflicts_with_record = registry.libraries.iter().any(|record| {
            record.library_id == Some(library_id)
                && existing
                    .as_ref()
                    .is_none_or(|existing| existing.record_id != record.record_id)
        });
        let conflicts_with_invalid = registry
            .invalid_records()
            .any(|(record, _)| record.library_id == Some(library_id));
        let changed_existing_share = existing.as_ref().is_some_and(|record| {
            matches!(&record.catalog, CatalogPlacement::InShare(_))
                && record.library_id != Some(library_id)
        });
        if conflicts_with_record || conflicts_with_invalid || changed_existing_share {
            return Err(registration_failure(
                RegisterLibraryFailureKind::OpenDalShareChanged,
                "The share belongs to another library",
            ));
        }
    }
    if let Some(mut record) = existing {
        if let Some(library_id) = existing_share_id {
            let storage_key = match &record.catalog {
                CatalogPlacement::InShare(key) | CatalogPlacement::Redirected(key) => *key,
                _ => Uuid::new_v4(),
            };
            record.library_id = Some(library_id);
            record.catalog = CatalogPlacement::InShare(storage_key);
            record = match LibraryRegistry::update(config_dir, |registry| {
                let stored = registry
                    .libraries
                    .iter_mut()
                    .find(|stored| stored.record_id == record.record_id)
                    .context("OpenDAL library record disappeared")?;
                *stored = record.clone();
                Ok(record.clone())
            })
            .await
            {
                Ok(record) => record,
                Err(_) => {
                    return Err(registration_failure(
                        RegisterLibraryFailureKind::Storage,
                        "Could not update library storage",
                    ));
                }
            };
        }
        return Ok(RegisterLibraryResponse {
            call_id: None,
            record: Some((&record).into()),
            outcome: RegisterLibraryOutcome::Registered,
        });
    }
    let (library_id, catalog) = if let Some(library_id) = existing_share_id {
        (library_id, CatalogPlacement::InShare(Uuid::new_v4()))
    } else {
        let storage_key = Uuid::new_v4();
        let catalog = match request.share_data_choice {
            ShareDataChoice::KeepInShare => CatalogPlacement::InShare(storage_key),
            ShareDataChoice::ThisDeviceOnly => CatalogPlacement::Redirected(storage_key),
        };
        (Uuid::new_v4(), catalog)
    };
    let secret = match &request.service {
        OpenDalLibraryService::WebDav { password, .. } => password.as_bytes(),
        OpenDalLibraryService::S3 {
            secret_access_key, ..
        } => secret_access_key.as_bytes(),
    };
    let credential = match node
        .credentials
        .put(Credential {
            username,
            secret: Secret::new(secret.to_vec()),
        })
        .await
    {
        Ok(reference) => reference,
        Err(_) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::Storage,
                "Could not store credentials",
            ));
        }
    };
    let record = LibraryRecord {
        record_id: LibraryRecordId(Uuid::new_v4()),
        alias: request.alias.clone(),
        library_id: Some(library_id),
        protocol: ProtocolAdapter::Native,
        fs: vec![match &request.service {
            OpenDalLibraryService::WebDav {
                endpoint,
                root,
                username,
                ..
            } => FsAdapter::WebDav {
                endpoint: endpoint.clone(),
                root: root.clone(),
                username: username.clone(),
                credential,
            },
            OpenDalLibraryService::S3 {
                endpoint,
                bucket,
                region,
                root,
                access_key_id,
                ..
            } => FsAdapter::S3 {
                endpoint: endpoint.clone(),
                bucket: bucket.clone(),
                region: region.clone(),
                root: root.clone(),
                access_key_id: access_key_id.clone(),
                credential,
            },
        }],
        catalog,
    };
    let stored = if record.validate().is_err() {
        Err(anyhow::anyhow!("invalid record"))
    } else {
        LibraryRegistry::update(config_dir, |registry| {
            registry.libraries.push(record.clone());
            Ok(record.clone())
        })
        .await
    };
    let record = match stored {
        Ok(record) => record,
        Err(_) => {
            let _ = node.credentials.remove(credential).await;
            return Err(registration_failure(
                RegisterLibraryFailureKind::Storage,
                "Could not write library storage",
            ));
        }
    };
    if let Err(error) = publish_library_records_changed(node).await {
        log::warn!("Could not publish library record change: {error:#}");
    }
    Ok(RegisterLibraryResponse {
        call_id: None,
        record: Some((&record).into()),
        outcome: RegisterLibraryOutcome::Registered,
    })
}

/// A failed library registration of `kind`; the detail goes to the logs.
fn registration_failure(
    kind: RegisterLibraryFailureKind,
    detail: impl fmt::Display + Send + Sync + 'static,
) -> anyhow::Error {
    Error::new(ExpectedRequestError::LibraryRegistrationFailed { kind }).context(detail)
}

async fn register_local_library(
    node_slot: &NodeSlot,
    request: &RegisterLocalLibraryRequest,
) -> Result<RegisterLibraryResponse> {
    let node = node_slot.current().await.map_err(|error| {
        registration_failure(
            RegisterLibraryFailureKind::NodeNotInitialized,
            format!("{error:#}"),
        )
    })?;
    register_local_library_on_node(request, &node).await
}

pub(crate) async fn register_local_library_on_node(
    request: &RegisterLocalLibraryRequest,
    node: &Arc<NodeContext>,
) -> Result<RegisterLibraryResponse> {
    let fail = |kind, error: anyhow::Error| registration_failure(kind, format!("{error:#}"));
    let config = node.config_path.clone();
    let path = &request.path;
    #[cfg(not(target_os = "android"))]
    let fsio = FsIo::new();
    #[cfg(target_os = "android")]
    let fsio = match FsIo::new(Path::new(".rune/.android-fs.db"), path) {
        Ok(fsio) => fsio,
        Err(error) => {
            let error: anyhow::Error = error.into();
            return Err(fail(local_register_failure(&error), error));
        }
    };
    let state = match check_library_state(&fsio, path) {
        Ok(state) => state,
        Err(error) => {
            let kind = local_register_failure(&error);
            let kind = if kind == RegisterLibraryFailureKind::Storage {
                RegisterLibraryFailureKind::InvalidSource
            } else {
                kind
            };
            return Err(fail(kind, error));
        }
    };
    if matches!(state, LibraryState::Uninitialized) && request.mode.is_none() {
        return Ok(RegisterLibraryResponse {
            call_id: None,
            record: None,
            outcome: RegisterLibraryOutcome::NeedsInitializeMode,
        });
    }
    let result = async {
        if matches!(state, LibraryState::Uninitialized)
            && request.mode == Some(LibraryInitializeMode::Redirected)
        {
            create_redirect(&fsio, path).await?;
        }
        let mode = check_storage_mode(&fsio, path)?;
        let mut registry = LibraryRegistry::load(Path::new(&*config))?;
        resolve_library_with_db_root_with_options(
            &fsio,
            &mut registry,
            node.library_pool.db_root(),
            path,
            &request.alias,
            mode,
            request.adopt_legacy_redirect,
        )
        .await
    }
    .await;
    match result {
        Ok(record) => {
            if let Err(error) = publish_library_records_changed(node).await {
                log::warn!("Could not publish library record change: {error:#}");
            }
            Ok(RegisterLibraryResponse {
                call_id: None,
                record: Some((&record).into()),
                outcome: RegisterLibraryOutcome::Registered,
            })
        }
        Err(error) => Err(fail(local_register_failure(&error), error)),
    }
}

async fn register_remote_control(
    node_slot: &NodeSlot,
    request: &RegisterRemoteControlRequest,
) -> Result<RegisterLibraryResponse> {
    let node = node_slot.current().await.map_err(|error| {
        registration_failure(
            RegisterLibraryFailureKind::NodeNotInitialized,
            format!("{error:#}"),
        )
    })?;
    register_remote_control_on_node(request, &node).await
}

pub(crate) async fn register_remote_control_on_node(
    request: &RegisterRemoteControlRequest,
    node: &Arc<NodeContext>,
) -> Result<RegisterLibraryResponse> {
    let hosts = node
        .cert_validator
        .read()
        .await
        .get_hosts_for_fingerprint(&request.fingerprint)
        .await;
    if hosts.is_empty() {
        return Err(registration_failure(
            RegisterLibraryFailureKind::Untrusted,
            "Fingerprint is not trusted",
        ));
    }
    match LibraryRegistry::register_remote_control(
        Path::new(&*node.config_path),
        &request.fingerprint,
        &request.alias,
    )
    .await
    {
        Ok(record) => {
            if let Err(error) = publish_library_records_changed(node).await {
                log::warn!("Could not publish library record change: {error:#}");
            }
            Ok(RegisterLibraryResponse {
                call_id: None,
                record: Some((&record).into()),
                outcome: RegisterLibraryOutcome::Registered,
            })
        }
        Err(error) if error.downcast_ref::<InvalidRecord>().is_some() => Err(registration_failure(
            RegisterLibraryFailureKind::InvalidRecord,
            format!("{error:#}"),
        )),
        Err(error) => Err(registration_failure(
            RegisterLibraryFailureKind::Storage,
            format!("{error:#}"),
        )),
    }
}

async fn register_subsonic_library(
    node_slot: &NodeSlot,
    request: &RegisterSubsonicLibraryRequest,
) -> Result<RegisterLibraryResponse> {
    match node_slot.current().await {
        Ok(node) => register_subsonic_library_with_node(request, &node).await,
        Err(error) => Err(registration_failure(
            RegisterLibraryFailureKind::NodeNotInitialized,
            format!("{error:#}"),
        )),
    }
}

pub(crate) async fn register_subsonic_library_with_node(
    request: &RegisterSubsonicLibraryRequest,
    node: &Arc<NodeContext>,
) -> Result<RegisterLibraryResponse> {
    register_subsonic_library_on_node(request, node).await
}

pub(crate) async fn register_subsonic_library_on_node(
    request: &RegisterSubsonicLibraryRequest,
    node: &Arc<NodeContext>,
) -> Result<RegisterLibraryResponse> {
    let endpoint = match validate_subsonic_endpoint(&request.endpoint) {
        Ok(endpoint) => endpoint,
        Err(()) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::SubsonicNotSubsonic,
                "The endpoint must be a valid HTTP or HTTPS URL",
            ));
        }
    };
    let http = match shared_subsonic_http_client() {
        Ok(http) => http,
        Err(_) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::Storage,
                "Could not create the Subsonic client",
            ));
        }
    };
    let client = SubsonicClient::new(
        endpoint.clone(),
        SubsonicCredentials::Password {
            user: request.username.clone(),
            password: request.password.clone(),
        },
        http,
    );
    let probe = match tokio_time::timeout(Duration::from_secs(5), client.probe()).await {
        Err(_) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::SubsonicUnreachable,
                "The Subsonic server did not respond in time",
            ));
        }
        Ok(Err(error)) => return Err(subsonic_probe_failure(error)),
        Ok(Ok(probe)) => probe,
    };
    let allowed = if probe.roles_known {
        let mut allowed = Vec::with_capacity(2);
        if probe.roles.stream_role {
            allowed.push(SubsonicOpenMode::PlayOnThisDevice);
        }
        if probe.roles.jukebox_role {
            allowed.push(SubsonicOpenMode::RemoteControl);
        }
        allowed
    } else {
        vec![SubsonicOpenMode::PlayOnThisDevice]
    };
    if allowed.is_empty() {
        return Err(registration_failure(
            RegisterLibraryFailureKind::SubsonicRoleMissing,
            "The account has no supported Subsonic role",
        ));
    }
    let mode = match request.mode.map(SubsonicOpenMode::from) {
        Some(mode) if allowed.contains(&mode) => mode,
        Some(_) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::SubsonicRoleMissing,
                "The account does not have the role required by that mode",
            ));
        }
        None => {
            return Ok(RegisterLibraryResponse {
                call_id: None,
                record: None,
                outcome: RegisterLibraryOutcome::NeedsSubsonicMode {
                    allowed: allowed.into_iter().map(Into::into).collect(),
                },
            });
        }
    };

    let config = Path::new(&*node.config_path);
    match existing_subsonic_record(
        config,
        &node.credentials,
        endpoint.as_str(),
        &request.username,
        mode,
    )
    .await
    {
        Ok(Some(record)) => {
            return Ok(RegisterLibraryResponse {
                call_id: None,
                record: Some((&record).into()),
                outcome: RegisterLibraryOutcome::Registered,
            });
        }
        Ok(None) => {}
        Err(_) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::Storage,
                "Could not read library storage",
            ));
        }
    }

    let credential = match node
        .credentials
        .put(Credential {
            username: request.username.clone(),
            secret: Secret::new(request.password.as_bytes().to_vec()),
        })
        .await
    {
        Ok(credential) => credential,
        Err(_) => {
            return Err(registration_failure(
                RegisterLibraryFailureKind::Storage,
                "Could not store credentials",
            ));
        }
    };
    let record = LibraryRecord {
        record_id: LibraryRecordId(Uuid::new_v4()),
        alias: request.alias.clone(),
        library_id: None,
        protocol: ProtocolAdapter::SubsonicTranslate {
            endpoint: endpoint.to_string(),
            credential,
            mode,
        },
        fs: Vec::new(),
        catalog: CatalogPlacement::None,
    };
    if record.validate().is_err() {
        let _ = node.credentials.remove(credential).await;
        return Err(registration_failure(
            RegisterLibraryFailureKind::InvalidRecord,
            "The library record is invalid",
        ));
    }
    let stored = LibraryRegistry::update(config, |registry| {
        registry.libraries.push(record.clone());
        Ok(record.clone())
    })
    .await;
    let record = match stored {
        Ok(value) => value,
        Err(_) => {
            let _ = node.credentials.remove(credential).await;
            return Err(registration_failure(
                RegisterLibraryFailureKind::Storage,
                "Could not write library storage",
            ));
        }
    };
    if let Err(error) = publish_library_records_changed(node).await {
        log::warn!("Could not publish library record change: {error:#}");
    }
    Ok(RegisterLibraryResponse {
        call_id: None,
        record: Some((&record).into()),
        outcome: RegisterLibraryOutcome::Registered,
    })
}

pub(crate) async fn replace_subsonic_credential_on_node(
    request: &ReplaceSubsonicCredentialRequest,
    node: &Arc<NodeContext>,
) -> Result<()> {
    use RegisterLibraryFailureKind as Kind;
    let Ok(record_id) = Uuid::parse_str(&request.record_id).map(LibraryRecordId) else {
        return Err(credential_failure(Kind::InvalidRecord));
    };
    let record = match LibraryRegistry::load(Path::new(&*node.config_path))
        .and_then(|registry| registry.record(record_id).cloned())
    {
        Ok(record) => record,
        Err(_) => return Err(credential_failure(Kind::InvalidRecord)),
    };
    let ProtocolAdapter::SubsonicTranslate {
        endpoint,
        credential,
        ..
    } = &record.protocol
    else {
        return Err(credential_failure(Kind::InvalidRecord));
    };
    let endpoint = match validate_subsonic_endpoint(endpoint) {
        Ok(endpoint) => endpoint,
        Err(()) => return Err(credential_failure(Kind::InvalidRecord)),
    };
    let http = match shared_subsonic_http_client() {
        Ok(http) => http,
        Err(_) => return Err(credential_failure(Kind::Storage)),
    };
    let replacement = SubsonicCredentials::Password {
        user: request.username.clone(),
        password: request.password.clone(),
    };
    let client = SubsonicClient::new(endpoint, replacement, http);
    let probe = match timeout(Duration::from_secs(5), client.probe()).await {
        Err(_) => return Err(credential_failure(Kind::SubsonicUnreachable)),
        Ok(Err(SubsonicError::Transport(_) | SubsonicError::HttpStatus(_))) => {
            return Err(credential_failure(Kind::SubsonicUnreachable));
        }
        Ok(Err(SubsonicError::Server {
            kind:
                SubsonicServerError::WrongCredentials
                | SubsonicServerError::NotAuthorized
                | SubsonicServerError::InvalidApiKey,
            ..
        })) => return Err(credential_failure(Kind::SubsonicWrongCredentials)),
        Ok(Err(_)) => return Err(credential_failure(Kind::SubsonicWrongCredentials)),
        Ok(Ok(probe)) => probe,
    };
    {
        let _commit = node.subsonic_credential_commit.lock().await;
        let verified = Credential {
            username: request.username.clone(),
            secret: Secret::new(request.password.as_bytes().to_vec()),
        };
        let previous = node
            .credentials
            .get(*credential)
            .await
            .ok()
            .map(|previous| previous.username);
        node.credentials
            .replace(*credential, &verified)
            .await
            .map_err(|_| credential_failure(Kind::Storage))?;
        let config_dir = Path::new(&*node.config_path);
        let library_id = record.catalog_library_id().unwrap_or(record_id.0);
        match node.service_binding(record_id.0)? {
            Some(binding) => binding.renew_sign_in(&verified).await,
            // Another username is another account, whose lists the closed library's kept ones
            // are not. They are never given to it, so a deletion that fails leaves only files
            // nothing reads.
            None if previous.is_some_and(|previous| previous != verified.username) => {
                node.revoke_and_purge_offline_cache(config_dir, library_id)
                    .await;
                if let Err(error) = delete_kept_lists(config_dir, library_id).await {
                    log::warn!("Could not delete the lists of another account: {error}");
                }
            }
            None => {}
        }
        // The library opens next time with the roles the server gives the new sign-in.
        SubsonicBinding::keep_verified_probe(config_dir, library_id, &verified.username, probe);
    }
    if let Err(error) = publish_library_records_changed(node).await {
        log::warn!("Could not publish library record change: {error:#}");
    }
    Ok(())
}

/// A failed credential replacement, typed like a failed Subsonic registration.
fn credential_failure(kind: RegisterLibraryFailureKind) -> anyhow::Error {
    ExpectedRequestError::LibraryRegistrationFailed { kind }.into()
}

fn validate_subsonic_endpoint(raw: &str) -> Result<Url, ()> {
    let endpoint = Url::parse(raw).map_err(|_| ())?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(());
    }
    Ok(endpoint)
}

async fn existing_subsonic_record(
    config: &Path,
    credentials: &CredentialStore,
    endpoint: &str,
    username: &str,
    mode: SubsonicOpenMode,
) -> anyhow::Result<Option<LibraryRecord>> {
    let registry = LibraryRegistry::load(config)?;
    for record in &registry.libraries {
        if let ProtocolAdapter::SubsonicTranslate {
            endpoint: stored_endpoint,
            credential,
            mode: stored_mode,
        } = &record.protocol
            && stored_endpoint == endpoint
            && *stored_mode == mode
            && credentials
                .get(*credential)
                .await
                .is_ok_and(|stored| stored.username == username)
        {
            return Ok(Some(record.clone()));
        }
    }
    Ok(None)
}

fn subsonic_probe_failure(error: SubsonicError) -> anyhow::Error {
    let kind = match error {
        SubsonicError::Transport(_) | SubsonicError::HttpStatus(_) => {
            RegisterLibraryFailureKind::SubsonicUnreachable
        }
        SubsonicError::Server {
            kind: SubsonicServerError::WrongCredentials | SubsonicServerError::NotAuthorized,
            ..
        } => RegisterLibraryFailureKind::SubsonicWrongCredentials,
        SubsonicError::Server {
            kind: SubsonicServerError::ServerTooOld,
            ..
        } => RegisterLibraryFailureKind::SubsonicServerTooOld,
        SubsonicError::Server {
            kind: SubsonicServerError::ClientTooOld,
            ..
        } => RegisterLibraryFailureKind::SubsonicClientTooOld,
        SubsonicError::Malformed(_)
        | SubsonicError::Server { .. }
        | SubsonicError::JukeboxUnsupported
        | SubsonicError::RuneVisualizerFeedUnsupported
        | SubsonicError::InvalidJukeboxGain => RegisterLibraryFailureKind::SubsonicNotSubsonic,
    };
    let detail = match kind {
        RegisterLibraryFailureKind::SubsonicUnreachable => "Could not reach the Subsonic server",
        RegisterLibraryFailureKind::SubsonicWrongCredentials => {
            "The Subsonic credentials were rejected"
        }
        RegisterLibraryFailureKind::SubsonicServerTooOld => "The Subsonic server is too old",
        RegisterLibraryFailureKind::SubsonicClientTooOld => {
            "The Subsonic server requires a newer client"
        }
        _ => "The endpoint did not return a valid Subsonic response",
    };
    registration_failure(kind, detail)
}

/// Registers the library of a streaming service that signs in on this device, once the service
/// accepts the platform's sign-in. The sign-in stays in memory: neither the record nor the
/// credential store gets it. The service has one account on this device, so registering again
/// signs the library registered before in.
pub(crate) async fn register_service_library_on_node(
    request: &RegisterServiceLibraryRequest,
    node: &Arc<NodeContext>,
) -> Result<RegisterLibraryResponse> {
    let protocol = ProtocolAdapter::from(request.service);
    let Some(service) = protocol.service() else {
        return Err(registration_failure(
            RegisterLibraryFailureKind::InvalidSource,
            "The record is not a streaming service's",
        ));
    };
    // A sign-out of the library registered already that comes while its service checks the
    // sign-in stands (see `sign_in_service_record`).
    let registered = LibraryRegistry::load(Path::new(&*node.config_path))
        .ok()
        .and_then(|registry| {
            registry
                .libraries
                .iter()
                .find(|record| record.protocol.service() == Some(service))
                .map(|record| record.record_id)
        })
        .map(|record_id| (record_id, node.services.sign_outs(record_id)));
    let sign_in = verified_service_sign_in(node, service, &request.sign_in).await?;
    let new_record = LibraryRecord {
        record_id: LibraryRecordId(Uuid::new_v4()),
        alias: request.alias.clone(),
        library_id: None,
        protocol,
        fs: Vec::new(),
        catalog: CatalogPlacement::None,
    };
    // No other device may reach the library, from the moment its record exists.
    if service.signs_in_on_this_device() {
        node.access_policy
            .keep_on_this_device(new_record.record_id.0);
    }
    let (record, created) = LibraryRegistry::update(Path::new(&*node.config_path), |registry| {
        if let Some(existing) = registry
            .libraries
            .iter()
            .find(|record| record.protocol.service() == Some(service))
        {
            return Ok((existing.clone(), false));
        }
        registry.libraries.push(new_record.clone());
        Ok((new_record, true))
    })
    .await
    .map_err(|error| {
        registration_failure(
            RegisterLibraryFailureKind::Storage,
            format!("Could not write library storage: {error:#}"),
        )
    })?;
    let sign_outs = registered
        .filter(|(record_id, _)| !created && *record_id == record.record_id)
        .map(|(_, sign_outs)| sign_outs);
    let signed_in = sign_in_service_record(node, record.record_id, sign_in, sign_outs).await;
    // A record written here changes the list even when its sign-in then fails. A sign-in that
    // worked has told the list itself.
    if created
        && signed_in.is_err()
        && let Err(error) = publish_library_records_changed(node).await
    {
        log::warn!("Could not publish library record change: {error:#}");
    }
    signed_in?;
    Ok(RegisterLibraryResponse {
        call_id: None,
        record: Some((&record).into()),
        outcome: RegisterLibraryOutcome::Registered,
    })
}

/// The service of the registered library of `record_id`, when its sign-in lives on this device.
/// Failures are typed like a failed registration.
fn service_signing_in_here(
    node: &NodeContext,
    record_id: &str,
) -> Result<(LibraryRecordId, ServiceKind)> {
    use RegisterLibraryFailureKind as Kind;
    let Ok(record_id) = Uuid::parse_str(record_id).map(LibraryRecordId) else {
        return Err(registration_failure(
            Kind::InvalidRecord,
            "The record id is invalid",
        ));
    };
    let registry = LibraryRegistry::load(Path::new(&*node.config_path)).map_err(|error| {
        registration_failure(
            Kind::Storage,
            format!("Could not read library storage: {error:#}"),
        )
    })?;
    match registry
        .record(record_id)
        .ok()
        .and_then(|record| record.protocol.service())
    {
        Some(service) if service.signs_in_on_this_device() => Ok((record_id, service)),
        _ => Err(registration_failure(
            Kind::InvalidRecord,
            "The record is not a registered library that signs in on this device",
        )),
    }
}

/// Signs the registered service library of the request's record in. Failures are typed like
/// a failed registration.
pub(crate) async fn sign_in_service_library_on_node(
    request: &SignInServiceLibraryRequest,
    node: &Arc<NodeContext>,
) -> Result<()> {
    let (record_id, service) = service_signing_in_here(node, &request.record_id)?;
    // A sign-out that comes while the service checks the sign-in stands.
    let sign_outs = node.services.sign_outs(record_id);
    let sign_in = verified_service_sign_in(node, service, &request.sign_in).await?;
    sign_in_service_record(node, record_id, sign_in, Some(sign_outs)).await
}

/// Forgets the sign-in of the registered service library of the request's record. A library
/// without a binding has no sign-in to forget.
pub(crate) async fn sign_out_service_library_on_node(
    request: &SignOutServiceLibraryRequest,
    node: &Arc<NodeContext>,
) -> Result<()> {
    let (record_id, _) = service_signing_in_here(node, &request.record_id)?;
    node.services.sign_out(record_id);
    node.item_capabilities_changed();
    publish_records_changed(node).await;
    Ok(())
}

/// Keeps whether a sync of the Apple Music library of the request's record appends the catalog
/// songs of Rune's mixes to Apple Music, and tells the UI, whose list of records says it. A record
/// that is not an Apple Music library fails as a registration with an invalid record does.
pub(crate) async fn set_apple_music_sync_mixes_on_node(
    request: &SetAppleMusicSyncMixesRequest,
    node: &Arc<NodeContext>,
) -> Result<()> {
    let (record_id, service) = service_signing_in_here(node, &request.record_id)?;
    if service != ServiceKind::AppleMusic {
        return Err(registration_failure(
            RegisterLibraryFailureKind::InvalidRecord,
            "The record is not an Apple Music library",
        ));
    }
    let binding = node.services.hold_apple_music(record_id);
    set_sync_mixes(&binding, request.enabled).await?;
    publish_records_changed(node).await;
    Ok(())
}

/// Syncs the Apple Music library of the request's record with the user's Apple Music account
/// (see `apple_music_sync`), answering why it failed, if it did, and what it changed. A record
/// that is not a registered library fails as `NotFound`, and one of another kind as
/// `NotAppleMusic`. A library this device holds no binding for has not been signed in since the
/// app started, so it needs a sign-in first.
pub(crate) async fn sync_apple_music_library_on_node(
    request: &SyncAppleMusicLibraryRequest,
    node: &Arc<NodeContext>,
) -> (
    Option<AppleMusicSyncFailure>,
    Option<String>,
    AppleMusicSyncSummary,
) {
    let failed = |failure, detail: &str| {
        (
            Some(failure),
            Some(detail.to_owned()),
            AppleMusicSyncSummary::default(),
        )
    };
    let Ok(record_id) = Uuid::parse_str(&request.library_id).map(LibraryRecordId) else {
        return failed(
            AppleMusicSyncFailure::NotFound,
            "the library id is not a record id",
        );
    };
    let registry = match LibraryRegistry::load(Path::new(&*node.config_path)) {
        Ok(registry) => registry,
        Err(error) => {
            log::warn!(
                "Could not read the library registry to sync an Apple Music library: {error:#}"
            );
            return (
                Some(AppleMusicSyncFailure::LocalRecordsUnavailable),
                Some(crate::apple_music_sync::truncated(
                    format!("could not read the library registry: {error:#}"),
                    crate::apple_music_sync::MAX_FAILURE_DETAIL_LEN,
                )),
                AppleMusicSyncSummary::default(),
            );
        }
    };
    let Ok(record) = registry.record(record_id) else {
        return failed(
            AppleMusicSyncFailure::NotFound,
            "the library is not registered",
        );
    };
    if record.protocol.service() != Some(ServiceKind::AppleMusic) {
        return failed(
            AppleMusicSyncFailure::NotAppleMusic,
            "the library is not an Apple Music library",
        );
    }
    let Some(binding) = node.services.apple_music_binding(record_id) else {
        return failed(
            AppleMusicSyncFailure::SignInRequired,
            "the library is not signed in to Apple Music",
        );
    };
    let end = crate::apple_music_sync::sync_for(&binding, Some(request.library_id.clone())).await;
    (end.failure, end.detail, end.summary)
}

/// Tells the UI the list of records changed. The change itself is done, so a failure only
/// leaves the UI to catch up with the next refresh.
async fn publish_records_changed(node: &NodeContext) {
    if let Err(error) = publish_library_records_changed(node).await {
        log::warn!("Could not publish library record change: {error:#}");
    }
}

/// Signs the service library of `record_id` in with a sign-in its service accepted, unless it
/// was signed out since `sign_outs` were taken (see `ServiceRegistry::sign_in_since`). A removal
/// writes the registry before it retires the binding, so the record is looked up again
/// afterwards: a binding made for a record removed meanwhile must not stay signed in.
async fn sign_in_service_record(
    node: &NodeContext,
    record_id: LibraryRecordId,
    sign_in: VerifiedSignIn,
    sign_outs: Option<u64>,
) -> Result<()> {
    let binding = match sign_outs {
        Some(sign_outs) => node
            .services
            .sign_in_since(record_id, sign_in, sign_outs)
            .ok_or_else(|| {
                registration_failure(
                    RegisterLibraryFailureKind::InvalidRecord,
                    "The library was signed out during the sign-in",
                )
            })?,
        None => node.services.sign_in(record_id, sign_in),
    };
    node.item_capabilities_changed();
    // A registry that cannot be read proves nothing, so the binding stays as it is.
    let registry = LibraryRegistry::load(Path::new(&*node.config_path)).map_err(|error| {
        registration_failure(
            RegisterLibraryFailureKind::Storage,
            format!("Could not read library storage: {error:#}"),
        )
    })?;
    if registry.record(record_id).is_ok() {
        // The session may hold tracks of the library from before the sign-in, as after a
        // restart. Now they can be named. Those the binding does not hold are read together
        // first, off the session's event loop.
        if let Ok(session) = node.session() {
            tokio::spawn(async move {
                let tracks = session.queued_tracks(record_id.0).await;
                binding.read_tracks(tracks).await;
                session.rename_queue();
            });
        }
        publish_records_changed(node).await;
        return Ok(());
    }
    node.services.retire(record_id).await;
    node.item_capabilities_changed();
    Err(registration_failure(
        RegisterLibraryFailureKind::InvalidRecord,
        "The record was removed during the sign-in",
    ))
}

/// A platform sign-in to `service`, once the service accepted it.
async fn verified_service_sign_in(
    node: &NodeContext,
    service: ServiceKind,
    sign_in: &ServiceSignIn,
) -> Result<VerifiedSignIn> {
    node.services
        .verify_sign_in(service, sign_in)
        .await
        .map_err(|failure| {
            let (kind, detail) = failure.registration_failure();
            registration_failure(kind, detail)
        })
}

async fn open_library_by_record(
    node_slot: &NodeSlot,
    request: &OpenLibraryRequest,
    scrobbler: Arc<Mutex<ScrobblingManager>>,
) -> Result<OpenLibraryResponse> {
    let node = node_slot
        .current()
        .await
        .map_err(|error| open_failure(OpenLibraryFailureKind::NodeNotInitialized, error))?;
    open_library_by_record_on_node(request, node, scrobbler).await
}

/// A library that could not be opened, of `kind`; the error goes to the logs.
fn open_failure(kind: OpenLibraryFailureKind, error: anyhow::Error) -> anyhow::Error {
    Error::new(ExpectedRequestError::LibraryOpenFailed { kind }).context(format!("{error:#}"))
}

pub(crate) async fn open_library_by_record_on_node(
    request: &OpenLibraryRequest,
    node: Arc<NodeContext>,
    scrobbler: Arc<Mutex<ScrobblingManager>>,
) -> Result<OpenLibraryResponse> {
    let failed = |kind, error: anyhow::Error| Err(open_failure(kind, error));
    let record_id = match Uuid::parse_str(&request.record_id) {
        Ok(id) => LibraryRecordId(id),
        Err(error) => return failed(OpenLibraryFailureKind::RecordNotFound, error.into()),
    };
    let record = match LibraryRegistry::load(Path::new(&*node.config_path))
        .and_then(|registry| registry.record(record_id).cloned())
    {
        Ok(record) => record,
        Err(error) if error.downcast_ref::<InvalidRecord>().is_some() => {
            return failed(OpenLibraryFailureKind::InvalidRecord, error);
        }
        Err(error) => return failed(OpenLibraryFailureKind::RecordNotFound, error),
    };
    let result = match &record.protocol {
        ProtocolAdapter::Native => {
            open_catalog_record(
                &node,
                &record,
                record.library_id.unwrap_or_default(),
                record.local_folder_path(),
                Arc::clone(&scrobbler),
            )
            .await
        }
        ProtocolAdapter::RuneForward {
            mode: RuneForwardMode::Replica { .. },
            ..
        } => {
            let owned_path;
            let path = if let Some(path) = record.local_folder_path() {
                path
            } else {
                owned_path = match record.root(Path::new(&*node.config_path)) {
                    Some(path) => path,
                    None => {
                        return failed(
                            OpenLibraryFailureKind::Storage,
                            anyhow::anyhow!("Replica has no storage root"),
                        );
                    }
                };
                if !owned_path.join(".rune/library.json").is_file() {
                    return failed(
                        OpenLibraryFailureKind::MediaFolderMissing,
                        anyhow::anyhow!("Replica folder is missing: {}", owned_path.display()),
                    );
                }
                match owned_path.to_str() {
                    Some(path) => path,
                    None => {
                        return failed(
                            OpenLibraryFailureKind::Storage,
                            anyhow::anyhow!("Replica path is not UTF-8"),
                        );
                    }
                }
            };
            open_catalog_record(
                &node,
                &record,
                record.library_id.unwrap_or_default(),
                Some(path),
                Arc::clone(&scrobbler),
            )
            .await
        }
        ProtocolAdapter::RuneForward {
            owner_fingerprint: fingerprint,
            mode: RuneForwardMode::RemoteControl,
        } => {
            let hosts = node
                .cert_validator
                .read()
                .await
                .get_hosts_for_fingerprint(fingerprint)
                .await;
            if hosts.is_empty() {
                Err((
                    OpenLibraryFailureKind::RemoteUntrusted,
                    anyhow::anyhow!("Fingerprint is no longer trusted"),
                ))
            } else {
                match open_remote_library_for_fingerprint(
                    node.clone(),
                    fingerprint,
                    hosts,
                    Some(record.record_id),
                )
                .await
                {
                    Ok((params, generation)) => Ok((generation, Arc::clone(&params.main_token))),
                    Err(error) => Err((remote_open_failure(&error), error)),
                }
            }
        }
        ProtocolAdapter::RuneForward {
            owner_fingerprint,
            mode: RuneForwardMode::Service { library_id },
        } => {
            open_peer_service_record(&node, record.record_id, owner_fingerprint, *library_id).await
        }
        ProtocolAdapter::SubsonicTranslate {
            endpoint,
            credential,
            mode,
        } => {
            open_subsonic_record(
                &node,
                record.record_id,
                record.catalog_library_id().unwrap_or(record.record_id.0),
                endpoint,
                *credential,
                *mode == SubsonicOpenMode::PlayOnThisDevice,
            )
            .await
        }
        protocol @ ProtocolAdapter::AppleMusic => {
            open_held_service_record(&node, record.record_id, protocol).await
        }
    };
    match result {
        Ok((generation, installed_token)) => {
            if let Err(error) = LibraryRegistry::update(Path::new(&*node.config_path), |registry| {
                registry.last_open_record = Some(record_id);
                Ok(())
            })
            .await
            {
                // An open that its selection does not survive is not the open it reports, so
                // the binding this one installed closes with it, matching the reported failure.
                // `installed_token` is the exact token this open installed, so `close_ui`
                // closes only this open's binding, never one a later open installed meanwhile.
                node.close_ui(&installed_token).await;
                return failed(
                    OpenLibraryFailureKind::Storage,
                    error.context("Could not save the library as the last selection"),
                );
            }
            Ok(OpenLibraryResponse {
                call_id: request.call_id,
                record_id: request.record_id.clone(),
                generation,
            })
        }
        Err((kind, error)) => failed(kind, error),
    }
}

async fn open_subsonic_record(
    node: &Arc<NodeContext>,
    record_id: LibraryRecordId,
    library_id: Uuid,
    endpoint: &str,
    credential_ref: CredentialRef,
    play_on_this_device: bool,
) -> StdResult<(u64, Arc<CancellationToken>), (OpenLibraryFailureKind, anyhow::Error)> {
    let read_credential = || async {
        node.credentials
            .get(credential_ref)
            .await
            .map_err(|error| (OpenLibraryFailureKind::Storage, Error::new(error)))
    };
    let endpoint = Url::parse(endpoint)
        .map_err(|error| (OpenLibraryFailureKind::RemoteProtocol, error.into()))?;
    let http = shared_subsonic_http_client().map_err(|_| {
        (
            OpenLibraryFailureKind::Storage,
            anyhow::anyhow!("Could not create Subsonic client"),
        )
    })?;
    let stream_http = shared_subsonic_stream_http_client().map_err(|_| {
        (
            OpenLibraryFailureKind::Storage,
            anyhow::anyhow!("Could not create Subsonic stream client"),
        )
    })?;
    let config_dir = Path::new(&*node.config_path);
    let mut credential = read_credential().await?;
    let (client, kept_probe, result, commit) = loop {
        let password = std::str::from_utf8(credential.secret.as_bytes())
            .map_err(|error| (OpenLibraryFailureKind::Storage, error.into()))?;
        let client = SubsonicClient::new(
            endpoint.clone(),
            SubsonicCredentials::Password {
                user: credential.username.clone(),
                password: password.to_owned(),
            },
            http.clone(),
        )
        .with_stream_http(stream_http.clone());
        // What the last check of the server found for this account, when the library was opened
        // before with it. It opens from that and from its kept lists without waiting for the
        // server, which it checks in the background. Opened for the first time, it keeps nothing
        // to show, so it waits for the probe as before, and fails as before when the server
        // cannot be reached or rejects the sign-in.
        let kept_probe = SubsonicBinding::kept_probe(config_dir, library_id, &credential.username);
        let result = match &kept_probe {
            Some(probe) => Ok(Ok(probe.clone())),
            None => timeout(Duration::from_secs(10), client.probe()).await,
        };
        let commit = node.subsonic_credential_commit.lock().await;
        let current = read_credential().await?;
        if credential.username == current.username
            && credential.secret.as_bytes() == current.secret.as_bytes()
        {
            break (client, kept_probe, result, commit);
        }
        // Re-login won while the probe was in flight. Both the client and
        // the roles returned by getUser must come from the saved credential.
        credential = current;
    };
    let probe = match result {
        Err(_) => {
            return Err((
                OpenLibraryFailureKind::RemoteUnreachable,
                anyhow::anyhow!("Subsonic server timed out"),
            ));
        }
        Ok(Ok(probe)) => probe,
        Ok(Err(error)) => {
            if crate::subsonic_binding::is_subsonic_auth_rejection(&error) {
                node.revoke_and_purge_offline_cache(config_dir, library_id)
                    .await;
            }
            let kind = match error {
                SubsonicError::Transport(_) => OpenLibraryFailureKind::RemoteUnreachable,
                error if crate::subsonic_binding::is_subsonic_auth_rejection(&error) => {
                    OpenLibraryFailureKind::RemoteNotAuthorized
                }
                _ => OpenLibraryFailureKind::RemoteProtocol,
            };
            let detail = match kind {
                OpenLibraryFailureKind::RemoteUnreachable => "Could not reach the Subsonic server",
                OpenLibraryFailureKind::RemoteNotAuthorized => {
                    "The Subsonic credentials were rejected"
                }
                _ => "The Subsonic server returned an invalid response",
            };
            return Err((kind, anyhow::anyhow!(detail)));
        }
    };
    let scope = crate::subsonic_binding::subsonic_account_scope(client.user().as_deref());
    let offline = node
        .open_or_reuse_offline_cache(
            config_dir,
            library_id,
            scope,
            Arc::clone(&node.gui_broadcaster),
        )
        .await;
    let binding = Arc::<SubsonicBinding>::new_cyclic(|binding| {
        let broadcaster = node.service_player_broadcaster(binding.clone());
        SubsonicBinding::new_with_cache(
            client,
            probe,
            config_dir.to_path_buf(),
            library_id,
            play_on_this_device,
            broadcaster,
            Arc::clone(node.visualizer()),
            offline,
            true,
            true,
        )
    });
    if kept_probe.is_none() {
        binding.keep_probe();
    }
    // Register the cover cache and offline worker so both are cancelled when the library is removed.
    node.register_cover_cache(library_id, &binding.covers);
    node.register_offline_worker(library_id, &binding.offline_worker);
    // Like the local and remote paths, the opened library gets its own UI and GUI
    // listeners; attaching it releases the previous library's.
    let mut params = node
        .params_for_ui()
        .map_err(|error| (OpenLibraryFailureKind::Storage, error))?;
    params.library_id = Some(library_id);
    let params = Arc::new(params);
    node.attach_ui(&params).await;
    let generation = node
        .set_open_service_catalog(
            Some(record_id),
            Arc::clone(&binding) as Arc<dyn ServiceBinding>,
        )
        .await
        .map_err(|error| (OpenLibraryFailureKind::Storage, error))?;
    drop(commit);
    if !service_record_still_active(node, config_dir, library_id) {
        binding.close();
        node.revoke_and_purge_offline_cache(config_dir, library_id)
            .await;
        node.close_open_service_catalog_if(library_id).await;
        node.close_ui(&params.main_token).await;
        let _ = delete_service_library_folder(config_dir, library_id, true).await;
        return Err((
            OpenLibraryFailureKind::RecordNotFound,
            Error::new(RemoteAudioError::LibraryUnavailable)
                .context("Library record was removed while opening"),
        ));
    }
    listen_local_gui(&params, &params.main_token);
    if kept_probe.is_some() {
        check_subsonic_server(node, &binding);
    }
    Ok((generation, Arc::clone(&params.main_token)))
}

/// Checks the server of a Subsonic library opened from what it kept, in the background. The
/// probe the server gives replaces the kept one, and the UI hears the request slots it gives. A
/// server that rejects the sign-in asks the UI for a new one, as a request it rejects does. A
/// server that cannot be reached leaves the library as it is: the kept lists still show, and the
/// requests that need the server fail as they do while it is down.
fn check_subsonic_server(node: &Arc<NodeContext>, binding: &Arc<SubsonicBinding>) {
    let node = Arc::downgrade(node);
    let client = Arc::clone(&binding.client);
    let check_over = binding.check_over();
    let binding = Arc::downgrade(binding);
    tokio::spawn(async move {
        let probed = tokio::select! {
            // A sign-in renewed meanwhile is the one the library keeps now, and what the server
            // answers to the one before says nothing of it. A library closed meanwhile takes
            // nothing from it.
            _ = check_over.cancelled() => return,
            probed = timeout(Duration::from_secs(10), client.probe()) => probed,
        };
        let Some(binding) = binding.upgrade() else {
            return;
        };
        let Ok(probed) = probed else {
            log::info!("The Subsonic server did not answer its check in time");
            binding.reach.mark_offline();
            return;
        };
        if binding.take_check(probed)
            && let Some(node) = node.upgrade()
            && let Err(error) = node.publish_capabilities()
        {
            log::warn!("Could not publish the capabilities the server gives: {error:#}");
        }
    });
}

/// Opens the service library of `record_id`, whose sign-in lives in its binding, with the
/// binding this device holds for it: the one its sign-in made, or else one made now, which
/// answers from what it kept on disk until the platform signs it in, so the library opens
/// offline too. A removal writes the registry before it retires the binding, so the record is
/// looked up again once the binding is held: a binding made for a record removed meanwhile must
/// not stay.
async fn open_held_service_record(
    node: &Arc<NodeContext>,
    record_id: LibraryRecordId,
    protocol: &ProtocolAdapter,
) -> StdResult<(u64, Arc<CancellationToken>), (OpenLibraryFailureKind, anyhow::Error)> {
    let binding = protocol
        .service()
        .and_then(|service| node.services.hold(record_id, service));
    let Some(binding) = binding else {
        return Err((
            OpenLibraryFailureKind::NotSupportedYet,
            anyhow::anyhow!("The service's library is not opened by its binding"),
        ));
    };
    // A registry that cannot be read proves nothing, so the binding stays as it is.
    if let Ok(registry) = LibraryRegistry::load(Path::new(&*node.config_path))
        && registry.record(record_id).is_err()
    {
        node.services.retire(record_id).await;
        node.item_capabilities_changed();
        return Err((
            OpenLibraryFailureKind::RecordNotFound,
            anyhow::anyhow!("The record was removed while it opened"),
        ));
    }
    node.open_service_catalog_with_token(Some(record_id), binding)
        .await
        .map_err(|error| (OpenLibraryFailureKind::Storage, error))
}

/// The binding of the service library `library_id`: the open one, the one the node keeps, or one
/// made from its record for this use.
pub(crate) async fn service_binding_for_library(
    node: &NodeContext,
    library_id: Uuid,
) -> Result<Arc<dyn ServiceBinding>> {
    if let Some(binding) = held_service_binding(node, library_id)? {
        return Ok(binding);
    }
    let registry = LibraryRegistry::load(Path::new(&*node.config_path))?;
    let record = registry
        .record(LibraryRecordId(library_id))
        .map_err(|error| {
            Error::new(RemoteAudioError::LibraryUnavailable).context(format!("{error:#}"))
        })?;
    // A library whose sign-in lives in its binding, neither opened nor signed in since the app
    // started, has none: a request about one of its items waits for the sign-in the platform
    // makes, a typed failure the UI takes as such, never an internal one.
    if record
        .protocol
        .service()
        .is_some_and(ServiceKind::signs_in_on_this_device)
    {
        return Err(ExpectedRequestError::ServiceSignInRequired {
            record_id: record.record_id.0.to_string(),
        }
        .into());
    }
    match &record.protocol {
        ProtocolAdapter::SubsonicTranslate {
            endpoint,
            credential,
            mode,
        } => Ok(
            subsonic_binding_from_record(node, library_id, endpoint, *credential, *mode).await?,
        ),
        ProtocolAdapter::RuneForward {
            owner_fingerprint,
            mode:
                RuneForwardMode::Service {
                    library_id: remote_library_id,
                },
        } => Ok(peer_service_binding_from_record(
            node,
            library_id,
            owner_fingerprint,
            *remote_library_id,
        )
        .await?),
        ProtocolAdapter::Native
        | ProtocolAdapter::RuneForward { .. }
        | ProtocolAdapter::AppleMusic => Err(Error::new(RemoteAudioError::LibraryUnavailable)
            .context(format!(
                "Library {library_id} does not use a server-backed streaming service"
            ))),
    }
}

/// Builds the binding of a peer's streaming service: connects to the peer and fetches its
/// service info. Its callers box it: held inline, the future is large enough to grow every
/// future that resolves an item's binding until a deep one, such as a handoff, overflows its
/// stack.
async fn build_peer_service_binding(
    node: &NodeContext,
    library_id: Uuid,
    owner_fingerprint: &str,
    remote_library_id: Uuid,
    start_worker: bool,
) -> Result<Arc<crate::rune_peer_service_binding::RunePeerServiceBinding>> {
    // Strictly fail closed if the peer fingerprint is no longer trusted.
    let hosts = node
        .cert_validator
        .read()
        .await
        .get_hosts_for_fingerprint(owner_fingerprint)
        .await;
    if hosts.is_empty() {
        node.revoke_and_purge_offline_cache(Path::new(&*node.config_path), library_id)
            .await;
        return Err(Error::new(RemoteConnectError::UntrustedEndpoint));
    }
    let config_dir = Path::new(&*node.config_path);
    let alias = crate::server::get_or_generate_alias(config_dir).await?;
    let (own_fingerprint, _, private_key) =
        crate::server::generate_or_load_certificates(config_dir, &alias).await?;
    let transport = Arc::new(crate::rune_peer_service_binding::PeerServiceTransport::new(
        owner_fingerprint.to_owned(),
        remote_library_id,
        own_fingerprint,
        private_key,
        config_dir.to_path_buf(),
        Arc::clone(&node.cert_validator),
        node.sync_tokens.clone(),
    ));
    let (info, initial_online) = match transport.service_info().await {
        Ok(info) => (info, true),
        Err(error)
            if matches!(
                error.downcast_ref::<RemoteConnectError>(),
                Some(RemoteConnectError::Unreachable)
            ) =>
        {
            match crate::rune_peer_service_binding::kept_peer_service_info(
                config_dir,
                library_id,
                owner_fingerprint,
                remote_library_id,
            ) {
                Some(kept) => (kept, false),
                None => return Err(error),
            }
        }
        Err(error) => {
            if matches!(
                error.downcast_ref::<RemoteConnectError>(),
                Some(RemoteConnectError::NotAuthorized | RemoteConnectError::UntrustedEndpoint)
            ) {
                node.revoke_and_purge_offline_cache(config_dir, library_id)
                    .await;
            }
            return Err(error);
        }
    };
    if !service_record_still_active(node, config_dir, library_id) {
        return Err(Error::new(RemoteAudioError::LibraryUnavailable)
            .context("Library record was removed while connecting"));
    }
    if initial_online {
        crate::rune_peer_service_binding::keep_peer_service_info(
            config_dir,
            library_id,
            owner_fingerprint,
            remote_library_id,
            info.clone(),
        );
    }
    let scope =
        crate::rune_peer_service_binding::peer_account_scope(owner_fingerprint, remote_library_id);
    let offline = node
        .open_or_reuse_offline_cache(
            config_dir,
            library_id,
            scope,
            Arc::clone(&node.gui_broadcaster),
        )
        .await;
    let binding = crate::rune_peer_service_binding::RunePeerServiceBinding::new_with_cache(
        library_id,
        remote_library_id,
        transport,
        &info,
        config_dir,
        Arc::clone(&node.gui_broadcaster),
        offline,
        initial_online,
        start_worker,
    );
    // Register cover cache and offline worker so removal cancels both before deleting files.
    node.register_cover_cache(library_id, &binding.covers);
    if start_worker {
        node.register_offline_worker(library_id, &binding.offline_worker);
    }
    if !service_record_still_active(node, config_dir, library_id) {
        binding.close();
        node.revoke_and_purge_offline_cache(config_dir, library_id)
            .await;
        let _ = delete_service_library_folder(config_dir, library_id, true).await;
        return Err(Error::new(RemoteAudioError::LibraryUnavailable)
            .context("Library record was removed while opening"));
    }
    Ok(binding)
}

pub(crate) fn peer_service_audio_error(error: anyhow::Error) -> anyhow::Error {
    let detail = format!("{error:#}");
    match error.downcast_ref::<RemoteConnectError>() {
        Some(RemoteConnectError::UntrustedEndpoint | RemoteConnectError::NotAuthorized) => {
            Error::new(RemoteAudioError::AccessRevoked).context(detail)
        }
        Some(RemoteConnectError::Unreachable) => Error::new(RemoteAudioError::unreachable(
            format!("Remote service unreachable: {detail}"),
        )),
        Some(RemoteConnectError::PeerNeedsUpdate { .. } | RemoteConnectError::Protocol(_))
        | None => Error::new(RemoteAudioError::LibraryUnavailable).context(detail),
    }
}

async fn peer_service_binding_from_record(
    node: &NodeContext,
    library_id: Uuid,
    owner_fingerprint: &str,
    remote_library_id: Uuid,
) -> Result<Arc<crate::rune_peer_service_binding::RunePeerServiceBinding>> {
    Box::pin(build_peer_service_binding(
        node,
        library_id,
        owner_fingerprint,
        remote_library_id,
        false,
    ))
    .await
    .map_err(peer_service_audio_error)
}

async fn open_peer_service_record(
    node: &Arc<NodeContext>,
    record_id: LibraryRecordId,
    owner_fingerprint: &str,
    remote_library_id: Uuid,
) -> StdResult<(u64, Arc<CancellationToken>), (OpenLibraryFailureKind, anyhow::Error)> {
    let hosts = node
        .cert_validator
        .read()
        .await
        .get_hosts_for_fingerprint(owner_fingerprint)
        .await;
    if hosts.is_empty() {
        node.revoke_and_purge_offline_cache(Path::new(&*node.config_path), record_id.0)
            .await;
        return Err((
            OpenLibraryFailureKind::RemoteUntrusted,
            anyhow::anyhow!("Fingerprint is no longer trusted"),
        ));
    }
    let library_id = record_id.0;
    let binding = Box::pin(build_peer_service_binding(
        node,
        library_id,
        owner_fingerprint,
        remote_library_id,
        true,
    ))
    .await
    .map_err(|error| (remote_open_failure(&error), error))?;
    let mut params = node
        .params_for_ui()
        .map_err(|error| (OpenLibraryFailureKind::Storage, error))?;
    params.library_id = Some(library_id);
    let params = Arc::new(params);
    node.attach_ui(&params).await;
    let generation = match node
        .set_open_service_catalog(
            Some(record_id),
            Arc::clone(&binding) as Arc<dyn ServiceBinding>,
        )
        .await
    {
        Ok(generation) => generation,
        Err(error) => {
            node.close_ui(&params.main_token).await;
            return Err((OpenLibraryFailureKind::Storage, error));
        }
    };
    let config_dir = Path::new(&*node.config_path);
    if !service_record_still_active(node, config_dir, library_id) {
        binding.close();
        node.revoke_and_purge_offline_cache(config_dir, library_id)
            .await;
        node.close_open_service_catalog_if(library_id).await;
        node.close_ui(&params.main_token).await;
        let _ = delete_service_library_folder(config_dir, library_id, true).await;
        return Err((
            OpenLibraryFailureKind::RecordNotFound,
            Error::new(RemoteAudioError::LibraryUnavailable)
                .context("Library record was removed while opening"),
        ));
    }
    listen_local_gui(&params, &params.main_token);
    Ok((generation, Arc::clone(&params.main_token)))
}

/// The library records of this node, as they are on disk now.
pub(crate) fn load_registry(node: &NodeContext) -> Result<LibraryRegistry> {
    LibraryRegistry::load(Path::new(&*node.config_path))
}

/// The binding this device holds for the service library `library_id`: the open one, or the one
/// the node keeps, signed in or not yet. None when it holds none, as for a library neither
/// opened nor signed in since the app started.
pub(crate) fn held_service_binding(
    node: &NodeContext,
    library_id: Uuid,
) -> Result<Option<Arc<dyn ServiceBinding>>> {
    Ok(node
        .service_binding(library_id)?
        .or_else(|| node.services.held(LibraryRecordId(library_id))))
}

fn service_record_still_active(node: &NodeContext, config_dir: &Path, library_id: Uuid) -> bool {
    if node.is_removing_service_library(library_id) {
        return false;
    }
    match LibraryRegistry::load(config_dir) {
        Ok(registry) => registry.record(LibraryRecordId(library_id)).is_ok(),
        // An unreadable registry does not prove that the record was removed.
        Err(_) => true,
    }
}

/// A new binding for the Subsonic library `library_id`, made from its record's fields.
async fn subsonic_binding_from_record(
    node: &NodeContext,
    library_id: Uuid,
    endpoint: &str,
    credential_ref: CredentialRef,
    mode: SubsonicOpenMode,
) -> Result<Arc<SubsonicBinding>> {
    let endpoint = Url::parse(endpoint).map_err(|error| {
        Error::new(RemoteAudioError::LibraryUnavailable).context(format!("{error:#}"))
    })?;
    let http = shared_subsonic_http_client().map_err(|error| {
        Error::new(RemoteAudioError::LibraryUnavailable).context(format!("{error:#}"))
    })?;
    let stream_http = shared_subsonic_stream_http_client().map_err(|error| {
        Error::new(RemoteAudioError::LibraryUnavailable).context(format!("{error:#}"))
    })?;
    let config_dir = Path::new(&*node.config_path);
    let read_credential = || async {
        node.credentials.get(credential_ref).await.map_err(|error| {
            Error::new(RemoteAudioError::CredentialsRejected).context(format!("{error:#}"))
        })
    };
    let mut credential = read_credential().await?;
    let (client, kept_probe, result, _commit) = loop {
        let password =
            String::from_utf8(credential.secret.as_bytes().to_vec()).map_err(|error| {
                Error::new(RemoteAudioError::CredentialsRejected).context(format!("{error:#}"))
            })?;
        let client = SubsonicClient::new(
            endpoint.clone(),
            SubsonicCredentials::Password {
                user: credential.username.clone(),
                password,
            },
            http.clone(),
        )
        .with_stream_http(stream_http.clone());
        let kept_probe = SubsonicBinding::kept_probe(config_dir, library_id, &credential.username);
        let result = tokio_time::timeout(Duration::from_secs(10), client.probe()).await;
        let commit = node.subsonic_credential_commit.lock().await;
        let current = read_credential().await?;
        if credential.username == current.username
            && credential.secret.as_bytes() == current.secret.as_bytes()
        {
            break (client, kept_probe, result, commit);
        }
        // Re-login or account switch happened while probing; discard stale result and retry.
        credential = current;
    };
    let (probe, initial_online) = match result {
        Ok(Ok(probe)) => (probe, true),
        Ok(Err(error)) if crate::subsonic_binding::is_subsonic_auth_rejection(&error) => {
            node.revoke_and_purge_offline_cache(config_dir, library_id)
                .await;
            return Err(
                Error::new(RemoteAudioError::CredentialsRejected).context(format!("{error:#}"))
            );
        }
        Ok(Err(error @ SubsonicError::Transport(_))) => match kept_probe {
            Some(probe) => (probe, false),
            None => {
                return Err(Error::new(RemoteAudioError::unreachable(format!(
                    "Subsonic server unreachable: {error:#}"
                ))));
            }
        },
        Err(error) => match kept_probe {
            Some(probe) => (probe, false),
            None => {
                return Err(Error::new(RemoteAudioError::unreachable(format!(
                    "Subsonic server timeout: {error:#}"
                ))));
            }
        },
        Ok(Err(error @ SubsonicError::HttpStatus(_))) => {
            return Err(Error::new(RemoteAudioError::unreachable(format!(
                "Subsonic server unreachable: {error:#}"
            ))));
        }
        Ok(Err(error)) => {
            return Err(
                Error::new(RemoteAudioError::LibraryUnavailable).context(format!("{error:#}"))
            );
        }
    };
    if !service_record_still_active(node, config_dir, library_id) {
        return Err(Error::new(RemoteAudioError::LibraryUnavailable)
            .context("Library record was removed while connecting"));
    }
    let scope = crate::subsonic_binding::subsonic_account_scope(client.user().as_deref());
    let offline = node
        .open_or_reuse_offline_cache(
            config_dir,
            library_id,
            scope,
            Arc::clone(&node.gui_broadcaster),
        )
        .await;
    let binding = Arc::new(SubsonicBinding::new_with_cache(
        client,
        probe,
        config_dir.to_path_buf(),
        library_id,
        mode == SubsonicOpenMode::PlayOnThisDevice,
        Arc::clone(&node.gui_broadcaster),
        Arc::clone(node.visualizer()),
        offline,
        initial_online,
        false,
    ));
    if initial_online {
        binding.keep_probe();
    }
    // Register the cover cache so removal cancels it before deleting files.
    node.register_cover_cache(library_id, &binding.covers);
    if !service_record_still_active(node, config_dir, library_id) {
        binding.close();
        node.revoke_and_purge_offline_cache(config_dir, library_id)
            .await;
        let _ = delete_service_library_folder(config_dir, library_id, true).await;
        return Err(Error::new(RemoteAudioError::LibraryUnavailable)
            .context("Library record was removed while opening"));
    }
    Ok(binding)
}

pub(crate) async fn playback_implementation_for_library(
    node: &NodeContext,
    library: &LibraryHandle,
) -> Result<Implementation> {
    if library.descriptor.protocol.service().is_some() {
        Ok(Implementation::Service(
            service_binding_for_library(node, library.library_id).await?,
        ))
    } else {
        Ok(Implementation::Local)
    }
}

pub(crate) async fn playback_implementation_for_item(
    node: &NodeContext,
    library_id: Uuid,
) -> Result<Implementation> {
    if let Some(binding) = node.service_binding(library_id)? {
        return Ok(Implementation::Service(binding));
    }
    let registry = LibraryRegistry::load(Path::new(&*node.config_path))?;
    if let Ok(record) = registry.record(LibraryRecordId(library_id))
        && record.protocol.service().is_some()
    {
        return Ok(Implementation::Service(
            service_binding_for_library(node, library_id).await?,
        ));
    }
    let library = node.library_pool.acquire(library_id).await?;
    playback_implementation_for_library(node, &library).await
}

pub(crate) async fn library_item_metadata(
    node: &NodeContext,
    item: &PlayingItem,
    with_cover: bool,
) -> Result<(PlayingItemMetadataSummary, Option<String>)> {
    let PlayingItem::LibraryTrack { library_id, .. } = item else {
        anyhow::bail!("Item does not belong to a library");
    };
    let library = node.library_pool.acquire(*library_id).await?;
    let implementation = playback_implementation_for_library(node, &library).await?;
    implementation
        .item_metadata(item, with_cover, &library)
        .await
}

fn group_unique_library_items(items: &[PlayingItem]) -> HashMap<Uuid, Vec<PlayingItem>> {
    let mut grouped: HashMap<Uuid, Vec<PlayingItem>> = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let PlayingItem::LibraryTrack { library_id, .. } = item else {
            continue;
        };
        if seen.insert(item.clone()) {
            grouped.entry(*library_id).or_default().push(item.clone());
        }
    }
    grouped
}

pub(crate) async fn library_items_metadata(
    node: &NodeContext,
    items: &[PlayingItem],
    with_cover: bool,
) -> HashMap<PlayingItem, (PlayingItemMetadataSummary, Option<String>)> {
    let grouped = group_unique_library_items(items);
    let total_unique = grouped.values().map(Vec::len).sum();
    let mut result = HashMap::with_capacity(total_unique);
    for (library_id, lib_items) in grouped {
        let Ok(library) = node.library_pool.acquire(library_id).await else {
            continue;
        };
        let Ok(implementation) = playback_implementation_for_library(node, &library).await else {
            continue;
        };
        if let Ok(entries) = implementation
            .items_metadata(&lib_items, with_cover, &library)
            .await
        {
            result.extend(entries);
        }
    }
    result
}

#[cfg(test)]
pub(crate) async fn record_library_item_played(
    node: &NodeContext,
    item: &PlayingItem,
) -> Result<()> {
    let PlayingItem::LibraryTrack { library_id, .. } = item else {
        return Ok(());
    };
    // A service counts the plays of its own tracks, which have no local statistics, and its
    // library has no catalog on this device to look them up in.
    let registry = LibraryRegistry::load(Path::new(&*node.config_path))?;
    if registry
        .record(LibraryRecordId(*library_id))
        .is_ok_and(|record| record.protocol.service().is_some())
    {
        return Ok(());
    }
    let library = node.library_pool.acquire(*library_id).await?;
    let implementation = playback_implementation_for_library(node, &library).await?;
    implementation.record_played(item, &library).await
}

pub(crate) async fn report_item_played_through(
    node: &NodeContext,
    item: &PlayingItem,
) -> Result<()> {
    let PlayingItem::LibraryTrack { library_id, .. } = item else {
        return Ok(());
    };
    let library = node.library_pool.acquire(*library_id).await?;
    let implementation = playback_implementation_for_library(node, &library).await?;
    implementation.track_played_through(item).await;
    Ok(())
}

async fn open_catalog_record(
    node: &Arc<NodeContext>,
    record: &LibraryRecord,
    library_id: Uuid,
    path: Option<&str>,
    scrobbler: Arc<Mutex<ScrobblingManager>>,
) -> result::Result<(u64, Arc<CancellationToken>), (OpenLibraryFailureKind, anyhow::Error)> {
    if let Some(path) = path {
        #[cfg(not(target_os = "android"))]
        let fsio = FsIo::new();
        #[cfg(target_os = "android")]
        let fsio = FsIo::new(Path::new(".rune/.android-fs.db"), path)
            .map_err(Error::new)
            .map_err(|error| (local_open_failure(&error), error))?;
        match MediaFolderMissing::of_async(record).await {
            Ok(Some(missing)) => {
                return Err((OpenLibraryFailureKind::MediaFolderMissing, missing.into()));
            }
            Ok(None) => {}
            Err(error) => {
                return Err((local_open_failure(&error), error));
            }
        }
        check_library_state(&fsio, path).map_err(|error| (local_open_failure(&error), error))?;
    }
    let opened = node
        .library_pool
        .acquire_ui(library_id)
        .await
        .map_err(|error| (local_open_failure(&error), error))?;
    run_local_open(Ok(opened), Some(record.record_id), node, &scrobbler)
        .await
        .map_err(|error| (OpenLibraryFailureKind::Storage, error))
}

fn error_chain_has<E: std::error::Error + Send + Sync + 'static>(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<E>())
}

fn is_permission_denied(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        if let Some(file_err) = cause.downcast_ref::<FileIoError>() {
            return match file_err {
                FileIoError::PermissionDenied(_) => true,
                FileIoError::Io(io_err) => io_err.kind() == ErrorKind::PermissionDenied,
                FileIoError::Saf(detail) => detail.contains("SecurityException"),
                _ => false,
            };
        }
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io_err| io_err.kind() == ErrorKind::PermissionDenied)
    })
}

/// Why registering a local library folder failed on this device.
pub(crate) fn local_register_failure(error: &anyhow::Error) -> RegisterLibraryFailureKind {
    if error_chain_has::<InvalidRecord>(error) {
        RegisterLibraryFailureKind::InvalidRecord
    } else if error_chain_has::<OrphanedRedirectCatalog>(error) {
        RegisterLibraryFailureKind::OrphanedRedirect
    } else if error_chain_has::<DatabaseMigrationFailed>(error) {
        RegisterLibraryFailureKind::DatabaseMigrationFailed
    } else if is_document_root_unavailable(error) {
        RegisterLibraryFailureKind::DocumentFolderUnavailable
    } else if is_permission_denied(error) {
        RegisterLibraryFailureKind::PermissionDenied
    } else if is_document_provider_error(error) {
        RegisterLibraryFailureKind::DocumentFolderUnavailable
    } else {
        RegisterLibraryFailureKind::Storage
    }
}

/// Why the pool did not open a library on this device.
pub(crate) fn local_open_failure(error: &anyhow::Error) -> OpenLibraryFailureKind {
    if error_chain_has::<MediaFolderMissing>(error) {
        OpenLibraryFailureKind::MediaFolderMissing
    } else if is_document_root_unavailable(error) {
        OpenLibraryFailureKind::DocumentFolderUnavailable
    } else if error_chain_has::<NewerLibraryDatabase>(error) {
        OpenLibraryFailureKind::NewerVersion
    } else if error_chain_has::<DatabaseMigrationFailed>(error) {
        OpenLibraryFailureKind::DatabaseMigrationFailed
    } else if is_permission_denied(error) {
        OpenLibraryFailureKind::PermissionDenied
    } else if is_document_provider_error(error) {
        OpenLibraryFailureKind::DocumentFolderUnavailable
    } else {
        OpenLibraryFailureKind::Storage
    }
}

fn remote_open_failure(error: &anyhow::Error) -> OpenLibraryFailureKind {
    match error.downcast_ref::<RemoteConnectError>() {
        Some(RemoteConnectError::UntrustedEndpoint) => OpenLibraryFailureKind::RemoteUntrusted,
        Some(RemoteConnectError::NotAuthorized) => OpenLibraryFailureKind::RemoteNotAuthorized,
        Some(RemoteConnectError::Unreachable) => OpenLibraryFailureKind::RemoteUnreachable,
        Some(RemoteConnectError::PeerNeedsUpdate { .. }) => {
            OpenLibraryFailureKind::ProtocolIncompatible
        }
        Some(RemoteConnectError::Protocol(_)) => OpenLibraryFailureKind::RemoteProtocol,
        None => OpenLibraryFailureKind::RemoteProtocol,
    }
}

async fn run_local_open(
    opened: Result<LibraryHandle>,
    record_id: Option<LibraryRecordId>,
    node: &Arc<NodeContext>,
    scrobbler: &Arc<Mutex<ScrobblingManager>>,
) -> Result<(u64, Arc<CancellationToken>)> {
    let library = opened?;
    let library_id = library.library_id;
    info!("Resolved library id: {library_id}");
    let installed_token = local_player_loop(library, node.clone(), Arc::clone(scrobbler)).await?;
    let generation = node.set_open_local_catalog(record_id, library_id).await?;
    Ok((generation, installed_token))
}

use crate::service::station_covers::{
    DEFAULT_STATION_COVER_SIZE, StationCoverCache, StationCoverRequest,
};

pub const COVER_QUERY_CONCURRENCY: usize = 4;

pub struct CollectionCoverOptions<'a> {
    pub bake: bool,
    pub library_id: uuid::Uuid,
    pub session: Option<&'a crate::Session>,
    pub playback_queue: &'a [i32],
    pub station_covers: Option<&'a Arc<StationCoverCache>>,
}

async fn resolve_station_cover(
    collection: &Collection,
    options: &CollectionCoverOptions<'_>,
) -> Result<Option<HashMap<i32, String>>> {
    if collection.collection_type == CollectionType::Mix
        && let Some(cache) = options.station_covers
        && let Some(station_slug) = collection
            .queries
            .iter()
            .find(|q| q.operator == "pipe::station")
            .map(|q| q.parameter.as_str())
    {
        let request = StationCoverRequest::for_station(station_slug, DEFAULT_STATION_COVER_SIZE);
        if let Some(path) = cache.get_or_render(request).await? {
            let processed = process_cover_art_path(
                &path.to_string_lossy(),
                options.library_id,
                options.session,
            );
            let mut cover_art_map = HashMap::new();
            cover_art_map.insert(0, processed);
            return Ok(Some(cover_art_map));
        }
    }
    Ok(None)
}

fn cover_queries_for_collection(collection: &Collection) -> Vec<MixQuery> {
    if collection.collection_type == CollectionType::Track {
        if collection.queries.is_empty() {
            vec![]
        } else {
            vec![collection.queries[0].clone()]
        }
    } else {
        collection.queries.clone()
    }
}

pub async fn inject_cover_art_map(
    fsio: &FsIo,
    main_db: &MainDbConnection,
    recommend_db: Arc<RecommendationDbConnection>,
    collection: Collection,
    n: Option<i32>,
    options: CollectionCoverOptions<'_>,
) -> Result<Collection> {
    if let Some(cover_art_map) = resolve_station_cover(&collection, &options).await? {
        return Ok(Collection {
            id: collection.id,
            name: collection.name,
            queries: collection.queries,
            collection_type: collection.collection_type,
            cover_art_map,
            readonly: collection.readonly,
        });
    }

    let files = query_cover_arts(
        main_db,
        recommend_db,
        cover_queries_for_collection(&collection),
        n,
        options.playback_queue,
    )
    .await?;

    // Get the base cover art paths
    let raw_cover_art_map = bake_cover_art_by_media_files(fsio, main_db, &files).await?;

    // Process cover art paths for this request's caller.
    let cover_art_map =
        process_cover_art_map(raw_cover_art_map, options.library_id, options.session);

    Ok(Collection {
        id: collection.id,
        name: collection.name,
        queries: collection.queries,
        collection_type: collection.collection_type,
        cover_art_map,
        readonly: collection.readonly,
    })
}

/// Populate `cover_art_map` for a batch of collections using bounded query
/// concurrency (`COVER_QUERY_CONCURRENCY`) and a single batched
/// `bake_cover_art_by_media_files` call, preserving exact input ordering.
pub async fn inject_cover_art_maps_batch(
    fsio: &FsIo,
    main_db: &MainDbConnection,
    recommend_db: Arc<RecommendationDbConnection>,
    collections: Vec<Collection>,
    n: Option<i32>,
    options: CollectionCoverOptions<'_>,
) -> Result<Vec<Collection>> {
    use futures::stream::{self, StreamExt};
    use std::collections::HashSet;

    if collections.is_empty() {
        return Ok(collections);
    }

    enum PreparedCollection {
        Ready(Collection),
        Pending(Collection, Vec<media_files::Model>),
    }

    let prepared: Vec<PreparedCollection> =
        stream::iter(collections.into_iter().map(|mut collection| {
            let recommend_db = Arc::clone(&recommend_db);
            let options = &options;
            async move {
                if !collection.cover_art_map.is_empty() {
                    return Ok(PreparedCollection::Ready(collection));
                }
                if let Some(cover_art_map) = resolve_station_cover(&collection, options).await? {
                    collection.cover_art_map = cover_art_map;
                    return Ok(PreparedCollection::Ready(collection));
                }
                let files = query_cover_arts(
                    main_db,
                    recommend_db,
                    cover_queries_for_collection(&collection),
                    n,
                    options.playback_queue,
                )
                .await?;
                Ok::<PreparedCollection, Error>(PreparedCollection::Pending(collection, files))
            }
        }))
        .buffered(COVER_QUERY_CONCURRENCY)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>>>()?;

    let mut seen_file_ids: HashSet<i32> = HashSet::new();
    let mut unique_files: Vec<media_files::Model> = Vec::new();
    for item in &prepared {
        if let PreparedCollection::Pending(_, files) = item {
            for file in files {
                if seen_file_ids.insert(file.id) {
                    unique_files.push(file.clone());
                }
            }
        }
    }

    let baked_all = if unique_files.is_empty() {
        HashMap::new()
    } else {
        bake_cover_art_by_media_files(fsio, main_db, &unique_files).await?
    };

    let result = prepared
        .into_iter()
        .map(|item| match item {
            PreparedCollection::Ready(collection) => collection,
            PreparedCollection::Pending(mut collection, files) => {
                let raw_cover_art_map: HashMap<i32, String> = files
                    .into_iter()
                    .map(|file| {
                        let path = baked_all.get(&file.id).cloned().unwrap_or_default();
                        (file.id, path)
                    })
                    .collect();
                collection.cover_art_map =
                    process_cover_art_map(raw_cover_art_map, options.library_id, options.session);
                collection
            }
        })
        .collect();

    Ok(result)
}

pub fn process_cover_art_map(
    cover_art_map: HashMap<i32, String>,
    library_id: uuid::Uuid,
    session: Option<&crate::Session>,
) -> HashMap<i32, String> {
    cover_art_map
        .into_iter()
        .map(|(id, path)| (id, process_cover_art_path(&path, library_id, session)))
        .collect()
}

pub async fn query_cover_arts(
    main_db: &MainDbConnection,
    recommend_db: Arc<RecommendationDbConnection>,
    queries: Vec<MixQuery>,
    n: Option<i32>,
    queue: &[i32],
) -> Result<Vec<media_files::Model>> {
    query_mix_media_files(
        main_db,
        &recommend_db,
        queries
            .into_iter()
            .map(|q| (q.operator, q.parameter))
            .chain([("filter::with_cover_art".to_string(), "true".to_string())])
            .collect(),
        0,
        match n {
            Some(n) => {
                if n == 0 {
                    18
                } else {
                    n as usize
                }
            }
            None => 18,
        },
        queue,
    )
    .await
}

pub fn determine_batch_size(workload_factor: f32) -> usize {
    let num_cores = num_cpus::get();
    let batch_size = ((num_cores as f32) * workload_factor).round() as usize;
    let min_batch_size = 1;
    let max_batch_size = 1000;

    cmp::min(cmp::max(batch_size, min_batch_size), max_batch_size)
}

pub fn process_cover_art_path(
    path: &str,
    library_id: uuid::Uuid,
    session: Option<&crate::Session>,
) -> String {
    let Some(session) = session else {
        return path.to_string();
    };
    if path.is_empty() {
        return path.to_string();
    }

    let file_name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    format!(
        "{}/files/cache/{file_name}?library_id={library_id}",
        session.base_url.as_str().trim_end_matches('/')
    )
}

pub async fn parse_media_files(
    fsio: &FsIo,
    db: &MainDbConnection,
    node_id: &str,
    library_id: &str,
    media_summaries: Vec<MetadataSummary>,
    lib_path: Arc<String>,
) -> Result<Vec<MediaFile>> {
    let ids: Vec<_> = media_summaries.iter().map(|file| file.id).collect();
    let files = get_files_by_ids(db, &ids).await?;
    parse_media_files_with_models(
        fsio,
        db,
        node_id,
        library_id,
        &files,
        media_summaries,
        lib_path,
    )
    .await
}

pub async fn parse_media_files_with_models(
    fsio: &FsIo,
    db: &MainDbConnection,
    _node_id: &str,
    library_id: &str,
    files: &[media_files::Model],
    media_summaries: Vec<MetadataSummary>,
    lib_path: Arc<String>,
) -> Result<Vec<MediaFile>> {
    use crate::messages::AudioAvailability as ApiState;
    use database::actions::file::AudioAvailability as LocalState;

    let access_map = resolve_files_access(db, fsio, Path::new(&*lib_path), files).await?;
    let mut media_files = Vec::with_capacity(media_summaries.len());

    for file in media_summaries {
        let access = access_map.get(&file.id);
        let state = access
            .map(|entry| entry.availability)
            .unwrap_or(LocalState::Unavailable);
        let has_remote_content = access.is_some_and(|entry| entry.has_remote_content);

        // On Android the path stays relative to the SAF tree root and is
        // opened through FsIo at playback time; canonicalizing it would
        // produce a /mnt/user/... path that is not directly readable.
        #[cfg(target_os = "android")]
        let (media_path, state) = {
            if state == LocalState::Local {
                (
                    Path::new(&file.directory).join(&file.file_name),
                    ApiState::Local,
                )
            } else {
                let state = ApiState::from_local(state, has_remote_content);
                (PathBuf::new(), state)
            }
        };

        #[cfg(not(target_os = "android"))]
        let (media_path, state) = if state == LocalState::Local {
            match access.and_then(|entry| entry.local_path.clone()) {
                Some(path) => (path, ApiState::Local),
                None => (PathBuf::new(), ApiState::Unavailable),
            }
        } else {
            let state = ApiState::from_local(state, has_remote_content);
            (PathBuf::new(), state)
        };
        let origin = if state == ApiState::Local {
            access
                .map(|entry| entry.origin)
                .unwrap_or(AudioOrigin::Remote)
        } else {
            AudioOrigin::Remote
        };
        let media_file = MediaFile {
            id: file.id,
            library_id: library_id.to_owned(),
            track: file.file_uuid.to_string(),
            path: media_path
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Media path is None"))?
                .to_string(),
            artist: if file.artist.is_empty() {
                "Unknown Artist".to_owned()
            } else {
                file.artist
            },
            album: if file.album.is_empty() {
                "Unknown Album".to_owned()
            } else {
                file.album
            },
            title: if file.title.is_empty() {
                file.file_name
            } else {
                file.title
            },
            duration: file.duration,
            cover_art_id: file.cover_art_id,
            track_number: file.track_number,
            audio_availability: state,
            audio_origin: origin.into(),
        };

        media_files.push(media_file);
    }

    Ok(media_files)
}

pub async fn files_to_playback_request<P: AsRef<Path>>(
    fsio: &FsIo,
    db: &MainDbConnection,
    library_id: &str,
    lib_path: &P,
    files: &[MediaFileHandle],
) -> Result<Vec<(PlayingItem, PlaybackSource)>> {
    let ids: Vec<i32> = files.iter().filter_map(|file| file.file_id).collect();
    let library_uuid = library_id.parse::<uuid::Uuid>()?;
    let model_rows = get_files_by_ids(db, &ids).await?;
    let access_map = resolve_files_access(db, fsio, lib_path.as_ref(), &model_rows).await?;

    let independent_indices: Vec<(usize, String)> = files
        .iter()
        .enumerate()
        .filter_map(|(idx, file)| match (file.file_id, &file.item) {
            (None, PlayingItem::IndependentFile(path)) => Some((idx, path.clone())),
            _ => None,
        })
        .collect();
    let mut independent_paths = HashMap::with_capacity(independent_indices.len());
    if !independent_indices.is_empty() {
        let fsio_for_paths = fsio.clone();
        let resolved = task::spawn_blocking(move || {
            independent_indices
                .into_iter()
                .filter_map(|(idx, path)| {
                    fsio_for_paths
                        .canonicalize_path_str(&path)
                        .ok()
                        .map(|canonical| (idx, canonical))
                })
                .collect::<Vec<_>>()
        })
        .await
        .context("playback source path task failed")?;
        independent_paths.extend(resolved);
    }

    Ok(files
        .iter()
        .enumerate()
        .filter_map(|(idx, file)| {
            let source = match file.file_id {
                Some(id) => {
                    let access = access_map.get(&id)?;
                    match access.availability {
                        AudioAvailability::RemoteOnly | AudioAvailability::ImportPending
                            if access.has_remote_content =>
                        {
                            PlaybackSource::LibraryStream
                        }
                        AudioAvailability::Local => {
                            PlaybackSource::Local(access.local_path.clone()?)
                        }
                        _ => return None,
                    }
                }
                None if matches!(&file.item, PlayingItem::IndependentFile(_)) => {
                    PlaybackSource::Local(independent_paths.remove(&idx)?)
                }
                None => return None,
            };
            let item = match &file.item {
                PlayingItem::LibraryTrack { library_id, track } => PlayingItem::LibraryTrack {
                    library_id: *library_id,
                    track: track.clone(),
                },
                PlayingItem::IndependentFile(path) => PlayingItem::IndependentFile(path.clone()),
                _ => PlayingItem::LibraryTrack {
                    library_id: library_uuid,
                    track: file.file_uuid?.to_string(),
                },
            };
            Some((item, source))
        })
        .collect())
}

pub fn find_nearest_index<T, F>(vec: &[T], hint_position: usize, predicate: F) -> Option<usize>
where
    F: Fn(&T) -> bool,
{
    if vec.is_empty() {
        return None;
    }

    let len = vec.len();
    let mut left = hint_position;
    let mut right = hint_position;

    loop {
        if left < len && predicate(&vec[left]) {
            return Some(left);
        }

        if right < len && predicate(&vec[right]) {
            return Some(right);
        }

        if left == 0 && right >= len - 1 {
            break;
        }

        left = left.saturating_sub(1);

        if right < len - 1 {
            right += 1;
        }
    }

    None
}

/// The most tracks a mix resolves to for playback.
pub const RESOLVED_TRACK_LIMIT: usize = 4096;

/// The items a resolved mix plays and the index playback starts at. A negative
/// `hint_position` starts at the first item. Otherwise playback starts at the
/// occurrence of `initial` nearest to `hint_position`; when `items` does not hold it,
/// the `fallback` items play from `hint_position` instead.
pub fn resolved_start<T: PartialEq>(
    hint_position: i32,
    items: Vec<T>,
    initial: Option<&T>,
    fallback: Vec<T>,
) -> (Vec<T>, usize) {
    let Ok(hint_position) = usize::try_from(hint_position) else {
        return (items, 0);
    };
    match find_nearest_index(&items, hint_position, |item| initial == Some(item)) {
        Some(start) => (items, start),
        None => (fallback, hint_position),
    }
}

#[cfg(not(target_os = "android"))]
pub fn init_logging() {
    let stdout_filter = EnvFilter::new(
        "symphonia_format_ogg=off,symphonia_core=off,symphonia_bundle_mp3::demuxer=off,sea_orm_migration::migrator=off,info",
    );

    tracing_subscriber::fmt()
        .with_env_filter(stdout_filter)
        .init();
}

#[cfg(test)]
mod moved_node_request_tests {
    use super::GlobalParams;
    use crate::library_pool::LibraryHandle;

    impl GlobalParams {
        /// The library a test fixture opened. Fixtures that build `GlobalParams`
        /// for a local library always set it, so a missing one is a broken fixture.
        pub fn test_library(&self) -> &LibraryHandle {
            self.library
                .as_ref()
                .expect("test fixture opened no library")
        }
    }

    use std::{sync::Arc, time::Duration};

    use crate::server::utils::device::RunMode;
    use anyhow::Result;
    use database::library_registry::{
        CatalogPlacement, FsAdapter, LibraryRecord, LibraryRecordId, LibraryRegistry,
        ProtocolAdapter,
    };
    use scrobbling::manager::ScrobblingManager;
    use tokio::sync::Mutex;
    use uuid::Uuid;

    use super::{Broadcaster, ProductionNodeRequestHandlers, RinfRustSignal};
    use crate::{
        macros::NodeRequestHandlers,
        messages::{GetSyncSettingsRequest, MissingHostFilePolicy},
        node::NodeSlot,
    };

    struct Quiet;

    impl Broadcaster for Quiet {
        fn broadcast(&self, _: &dyn RinfRustSignal) {}
    }

    #[tokio::test]
    async fn get_sync_settings_succeeds_with_and_without_an_open_library() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().to_string_lossy().into_owned();
        let node_slot = NodeSlot::new();
        let node = node_slot
            .initialize(&path, &path, Arc::new(Quiet), RunMode::App)
            .await?;
        let handlers = ProductionNodeRequestHandlers::new(Arc::new(Mutex::new(
            ScrobblingManager::new(10, Duration::from_secs(5)),
        )));
        let request = GetSyncSettingsRequest {
            request_id: "sync-settings-test".into(),
            call_id: None,
        };

        let closed_response = handlers
            .handle_get_sync_settings_request(&node_slot, &request)
            .await?
            .expect("sync settings response with no UI library");

        let library_id = Uuid::new_v4();
        LibraryRegistry::update(directory.path(), |registry| {
            registry.libraries.push(LibraryRecord {
                record_id: LibraryRecordId(Uuid::new_v4()),
                alias: "Test library".into(),
                library_id: Some(library_id),
                protocol: ProtocolAdapter::Native,
                fs: vec![FsAdapter::Local { path: path.clone() }],
                catalog: CatalogPlacement::InMediaRoot,
            });
            Ok(())
        })
        .await?;
        let library = node.library_pool.acquire_ui(library_id).await?;
        let params = Arc::new(node.params_for_ui()?.for_library(library.clone()));
        *params.ui_library.lock().await = Some(library);
        node.attach_ui(&params).await;
        node.set_open_local_catalog(None, library_id).await?;

        let open_response = handlers
            .handle_get_sync_settings_request(&node_slot, &request)
            .await?
            .expect("sync settings response with a UI library");
        assert_eq!(open_response.request_id, closed_response.request_id);
        assert_eq!(open_response.media_server, closed_response.media_server);
        assert!(matches!(
            (
                open_response.missing_host_file,
                closed_response.missing_host_file
            ),
            (
                MissingHostFilePolicy::RemoveEverywhere,
                MissingHostFilePolicy::RemoveEverywhere
            ) | (
                MissingHostFilePolicy::KeepAsRemote,
                MissingHostFilePolicy::KeepAsRemote
            )
        ));

        node.close_ui(&params.main_token).await;
        node.shutdown().await?;
        Ok(())
    }
}

#[cfg(test)]
mod local_open_failure_tests {
    use super::local_open_failure;
    use crate::{library_pool::MediaFolderMissing, messages::OpenLibraryFailureKind};
    use anyhow::Context;
    use anyhow::Error;

    #[test]
    fn a_missing_folder_is_told_apart_from_other_storage_failures() {
        let missing = Error::new(MediaFolderMissing("/music".into()));
        assert_eq!(
            local_open_failure(&missing),
            OpenLibraryFailureKind::MediaFolderMissing
        );
        let wrapped = Err::<(), _>(MediaFolderMissing("/music".into()))
            .context("Library acquisition failed")
            .unwrap_err();
        assert_eq!(
            local_open_failure(&wrapped),
            OpenLibraryFailureKind::MediaFolderMissing
        );
        assert_eq!(
            local_open_failure(&anyhow::anyhow!("database is locked")),
            OpenLibraryFailureKind::Storage
        );
    }

    #[test]
    fn document_provider_errors_prompt_to_reselect_the_folder() {
        use fsio::FileIoError;
        for error in [
            FileIoError::DocumentRootUnavailable("grant revoked".into()),
            FileIoError::Saf("file unavailable".into()),
            FileIoError::DocumentListingIncomplete("listing unavailable".into()),
            FileIoError::DocumentRuntime("JNI unavailable".into()),
        ] {
            let error = Error::new(error).context("Could not open library");
            assert_eq!(
                local_open_failure(&error),
                OpenLibraryFailureKind::DocumentFolderUnavailable
            );
        }
    }
}

#[cfg(test)]
mod cover_art_url_tests {
    use super::process_cover_art_path;
    use crate::Session;
    use url::Url;
    use uuid::Uuid;

    #[test]
    fn remote_cover_url_names_its_library() {
        let library_id = Uuid::new_v4();
        let path = "/tmp/rune/cover_arts/cover-digest";
        let remote_session = Session {
            public_key: "key".to_string(),
            fingerprint: "fingerprint".to_string(),
            base_url: Url::parse("https://peer.example").unwrap(),
        };

        assert_eq!(process_cover_art_path(path, library_id, None), path);
        assert_eq!(
            process_cover_art_path(path, library_id, Some(&remote_session)),
            format!("https://peer.example/files/cache/cover-digest?library_id={library_id}")
        );
    }
}

#[cfg(test)]
mod resolved_start_tests {
    use super::resolved_start;

    #[test]
    fn playback_starts_at_the_clicked_item_nearest_the_hint() {
        assert_eq!(
            resolved_start(3, vec!["a", "b", "a", "c"], Some(&"a"), vec!["fallback"]),
            (vec!["a", "b", "a", "c"], 2)
        );
        assert_eq!(
            resolved_start(0, vec!["a", "b", "a", "c"], Some(&"a"), vec!["fallback"]),
            (vec!["a", "b", "a", "c"], 0)
        );
    }

    #[test]
    fn a_missing_clicked_item_plays_the_fallback_from_the_hint() {
        assert_eq!(
            resolved_start(1, vec!["a", "b"], Some(&"c"), vec!["x", "c"]),
            (vec!["x", "c"], 1)
        );
        assert_eq!(
            resolved_start(1, vec!["a", "b"], None, vec!["x", "y"]),
            (vec!["x", "y"], 1)
        );
    }

    #[test]
    fn a_negative_hint_starts_the_resolved_items_at_the_first() {
        assert_eq!(
            resolved_start(-1, vec!["a", "b"], Some(&"c"), vec!["x"]),
            (vec!["a", "b"], 0)
        );
    }
}

#[cfg(target_os = "android")]
pub fn init_logging() {
    let tag = LogcatTag::Fixed(env!("CARGO_PKG_NAME").to_owned());
    let writer = match LogcatMakeWriter::new(tag) {
        Ok(writer) => writer,
        Err(e) => {
            eprintln!("Failed to initialize logcat writer: {e:?}");
            return;
        }
    };

    let filter = EnvFilter::new(
        "symphonia_format_ogg=off,symphonia_core=off,symphonia_bundle_mp3::demuxer=off,sea_orm_migration::migrator=off,info",
    );

    // JNI_OnLoad (playback::android_utils) may have already installed a global
    // subscriber; a second .init() would panic and kill the Rust main thread.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .event_format(Format::default().with_level(false).without_time())
        .with_writer(writer)
        .with_ansi(false)
        .try_init();
}

#[cfg(test)]
mod opendal_share_data_detection_tests {
    use super::{OpenDalShareDataDetection, classify_opendal_share_data, read_share_library};
    use crate::messages::RegisterLibraryFailureKind;
    use database::sync::model::RuneModel;
    use fsio::ObjectStoreCapabilities;
    use sync::{
        protocol::SyncModel,
        share::{
            FORMAT_VERSION, LibraryFile, MemoryObjectStore, ObjectStore, ObjectTag, ObjectValue,
            StoreError, encode_library,
        },
    };
    use uuid::Uuid;

    fn library_bytes(id: Uuid, schema: &str) -> Vec<u8> {
        encode_library(&LibraryFile {
            format: FORMAT_VERSION,
            library_id: id,
            model: RuneModel::model_id().to_owned(),
            schema: schema.to_owned(),
        })
        .unwrap()
    }

    fn library_value(id: Uuid) -> ObjectValue {
        ObjectValue {
            bytes: library_bytes(id, RuneModel::schema_id()),
            tag: ObjectTag::new("tag"),
        }
    }

    #[test]
    fn detects_existing_share_library_id() {
        let id = Uuid::new_v4();
        assert_eq!(
            classify_opendal_share_data(
                Ok(library_value(id)),
                Ok(ObjectStoreCapabilities::default())
            ),
            Ok(OpenDalShareDataDetection::ExistingLibrary {
                library_id: id.to_string()
            }),
        );
    }

    #[tokio::test]
    async fn an_older_share_is_joined_only_through_the_current_folder_of_the_same_library() {
        let id = Uuid::new_v4();
        let store = MemoryObjectStore::default();
        let detect = || async {
            classify_opendal_share_data(
                read_share_library(&store).await,
                Ok(ObjectStoreCapabilities::default()),
            )
        };
        let refused = Err(RegisterLibraryFailureKind::OpenDalShareInvalid);
        store
            .put("library.json", &library_bytes(id, "2"))
            .await
            .unwrap();
        assert_eq!(detect().await, refused);

        let schema = RuneModel::schema_id();
        let current = format!("schema-{schema}/library.json");
        store
            .put(&current, &library_bytes(Uuid::new_v4(), schema))
            .await
            .unwrap();
        assert_eq!(detect().await, refused);

        store
            .put(&current, &library_bytes(id, schema))
            .await
            .unwrap();
        assert_eq!(
            detect().await,
            Ok(OpenDalShareDataDetection::ExistingLibrary {
                library_id: id.to_string()
            }),
        );
    }

    #[test]
    fn detects_writable_empty_share() {
        let capabilities = ObjectStoreCapabilities {
            write_probe: true,
            ..ObjectStoreCapabilities::default()
        };
        assert_eq!(
            classify_opendal_share_data(Err(StoreError::NotFound), Ok(capabilities)),
            Ok(OpenDalShareDataDetection::WritableEmpty),
        );
    }

    #[test]
    fn detects_read_only_empty_share() {
        assert_eq!(
            classify_opendal_share_data(
                Err(StoreError::NotFound),
                Err(StoreError::PermissionDenied)
            ),
            Ok(OpenDalShareDataDetection::ReadOnly),
        );
    }

    #[test]
    fn a_forbidden_descriptor_read_with_a_successful_write_probe_is_writable_empty() {
        let capabilities = ObjectStoreCapabilities {
            write_probe: true,
            ..ObjectStoreCapabilities::default()
        };
        assert_eq!(
            classify_opendal_share_data(Err(StoreError::PermissionDenied), Ok(capabilities)),
            Ok(OpenDalShareDataDetection::WritableEmpty),
        );
    }

    #[test]
    fn a_forbidden_descriptor_read_without_a_successful_write_probe_stays_read_only() {
        for probe in [
            Ok(ObjectStoreCapabilities::default()),
            Err(StoreError::PermissionDenied),
        ] {
            assert_eq!(
                classify_opendal_share_data(Err(StoreError::PermissionDenied), probe),
                Ok(OpenDalShareDataDetection::ReadOnly),
            );
        }
    }

    #[test]
    fn detects_typed_share_probe_failure() {
        assert_eq!(
            classify_opendal_share_data(
                Err(StoreError::NotFound),
                Err(StoreError::Transient("offline".into()))
            ),
            Err(RegisterLibraryFailureKind::OpenDalUnreachable),
        );
    }
}

#[cfg(test)]
mod library_items_metadata_tests {
    use super::{PlayingItem, group_unique_library_items};
    use uuid::Uuid;

    #[test]
    fn groups_unique_library_tracks_by_library_and_skips_independent_files() {
        let lib_a = Uuid::new_v4();
        let lib_b = Uuid::new_v4();
        let track_a1 = PlayingItem::LibraryTrack {
            library_id: lib_a,
            track: "track-1".into(),
        };
        let track_a2 = PlayingItem::LibraryTrack {
            library_id: lib_a,
            track: "track-2".into(),
        };
        let track_b1 = PlayingItem::LibraryTrack {
            library_id: lib_b,
            track: "track-9".into(),
        };
        let items = vec![
            track_a1.clone(),
            PlayingItem::IndependentFile("/tmp/example.flac".into()),
            track_b1.clone(),
            track_a1.clone(),
            track_a2.clone(),
        ];

        let grouped = group_unique_library_items(&items);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped.get(&lib_a), Some(&vec![track_a1, track_a2]));
        assert_eq!(grouped.get(&lib_b), Some(&vec![track_b1]));
    }
}

#[cfg(test)]
mod library_failure_classification_tests {
    use std::io;
    use std::path::PathBuf;

    use anyhow::Error;
    use database::error::{DatabaseMigrationFailed, NewerLibraryDatabase, OrphanedRedirectCatalog};
    use fsio::FileIoError;

    use super::{
        OpenLibraryFailureKind, RegisterLibraryFailureKind, local_open_failure,
        local_register_failure,
    };

    #[test]
    fn local_register_failure_distinguishes_causes() {
        let orphaned = Error::new(OrphanedRedirectCatalog {
            path: PathBuf::from("/tmp/example/.0.db"),
        })
        .context("while resolving library");
        assert_eq!(
            local_register_failure(&orphaned),
            RegisterLibraryFailureKind::OrphanedRedirect
        );

        let migration = Error::new(DatabaseMigrationFailed {
            detail: "table already exists".into(),
        })
        .context("Failed to connect to main DB");
        assert_eq!(
            local_register_failure(&migration),
            RegisterLibraryFailureKind::DatabaseMigrationFailed
        );

        let perm = Error::new(FileIoError::PermissionDenied("/restricted".into()));
        assert_eq!(
            local_register_failure(&perm),
            RegisterLibraryFailureKind::PermissionDenied
        );

        let io_perm = Error::new(io::Error::new(io::ErrorKind::PermissionDenied, "EACCES"))
            .context("opening folder");
        assert_eq!(
            local_register_failure(&io_perm),
            RegisterLibraryFailureKind::PermissionDenied
        );

        let saf_sec = Error::new(FileIoError::Saf(
            "create directory: SecurityException".into(),
        ));
        assert_eq!(
            local_register_failure(&saf_sec),
            RegisterLibraryFailureKind::PermissionDenied
        );

        let root_missing = Error::new(FileIoError::DocumentRootUnavailable(
            "query root document: FileNotFoundException".into(),
        ));
        assert_eq!(
            local_register_failure(&root_missing),
            RegisterLibraryFailureKind::DocumentFolderUnavailable
        );

        let generic = anyhow::anyhow!("disk full");
        assert_eq!(
            local_register_failure(&generic),
            RegisterLibraryFailureKind::Storage
        );
    }

    #[test]
    fn local_open_failure_distinguishes_causes() {
        let migration = Error::new(DatabaseMigrationFailed {
            detail: "corrupt schema".into(),
        })
        .context("Failed to connect to main DB");
        assert_eq!(
            local_open_failure(&migration),
            OpenLibraryFailureKind::DatabaseMigrationFailed
        );

        let newer = Error::new(NewerLibraryDatabase {
            migrations: vec!["m9999".into()],
        })
        .context("Failed to connect to main DB");
        assert_eq!(
            local_open_failure(&newer),
            OpenLibraryFailureKind::NewerVersion
        );

        let perm = Error::new(FileIoError::PermissionDenied("/restricted".into()));
        assert_eq!(
            local_open_failure(&perm),
            OpenLibraryFailureKind::PermissionDenied
        );

        let saf_err = Error::new(FileIoError::Saf(
            "create document: IllegalStateException".into(),
        ));
        assert_eq!(
            local_open_failure(&saf_err),
            OpenLibraryFailureKind::DocumentFolderUnavailable
        );

        let generic = anyhow::anyhow!("unexpected failure");
        assert_eq!(
            local_open_failure(&generic),
            OpenLibraryFailureKind::Storage
        );
    }
}

#[cfg(test)]
mod files_to_playback_request_tests {
    use super::*;

    struct CountingFsIo {
        inner: FsIo,
        storage: fsio::StorageLocation,
        canonicalize_calls: Arc<std::sync::atomic::AtomicUsize>,
        canonicalize_path_calls: Arc<std::sync::atomic::AtomicUsize>,
        is_file_sync_calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl fsio::FileIo for CountingFsIo {
        fn name(&self) -> &'static str {
            "CountingFsIo"
        }

        fn storage(&self) -> fsio::StorageLocation {
            self.storage
        }

        fn open(
            &self,
            path: &Path,
            open_mode: fsio::OpenMode,
        ) -> StdResult<Box<dyn fsio::FileStream>, fsio::FileIoError> {
            self.inner.open(path, open_mode)
        }

        async fn open_async(
            &self,
            path: &Path,
            open_mode: fsio::OpenMode,
        ) -> StdResult<Box<dyn fsio::FileStream>, fsio::FileIoError> {
            self.inner.open_async(path, open_mode).await
        }

        fn read(&self, path: &Path) -> StdResult<Vec<u8>, fsio::FileIoError> {
            self.inner.read(path)
        }

        fn read_to_string(&self, path: &Path) -> StdResult<String, fsio::FileIoError> {
            self.inner.read_to_string(path)
        }

        async fn write(&self, path: &Path, contents: &[u8]) -> StdResult<(), fsio::FileIoError> {
            self.inner.write(path, contents).await
        }

        async fn write_string(
            &self,
            path: &Path,
            contents: &str,
        ) -> StdResult<(), fsio::FileIoError> {
            self.inner.write_string(path, contents).await
        }

        async fn create_dir(
            &self,
            parent: &Path,
            name: &str,
        ) -> StdResult<PathBuf, fsio::FileIoError> {
            self.inner.create_dir(parent, name).await
        }

        fn create_dir_all(&self, path: &Path) -> StdResult<(), fsio::FileIoError> {
            self.inner.create_dir_all(path)
        }

        async fn read_dir(&self, path: &Path) -> StdResult<Vec<fsio::FsNode>, fsio::FileIoError> {
            self.inner.read_dir(path).await
        }

        async fn remove_file(&self, path: &Path) -> StdResult<(), fsio::FileIoError> {
            self.inner.remove_file(path).await
        }

        async fn remove_dir_all(&self, path: &Path) -> StdResult<(), fsio::FileIoError> {
            self.inner.remove_dir_all(path).await
        }

        fn walk_dir(
            &self,
            path: &Path,
            follow_links: bool,
            cancel: Option<&tokio_util::sync::CancellationToken>,
        ) -> StdResult<fsio::DirWalk, fsio::FileIoError> {
            self.inner.walk_dir(path, follow_links, cancel)
        }

        fn exists(&self, path: &Path) -> StdResult<bool, fsio::FileIoError> {
            self.inner.exists(path)
        }

        async fn is_file(&self, path: &Path) -> StdResult<bool, fsio::FileIoError> {
            self.inner.is_file(path).await
        }

        fn is_file_sync(&self, path: &Path) -> StdResult<bool, fsio::FileIoError> {
            self.is_file_sync_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.is_file_sync(path)
        }

        async fn is_dir(&self, path: &Path) -> StdResult<bool, fsio::FileIoError> {
            self.inner.is_dir(path).await
        }

        fn canonicalize_path(&self, path: &Path) -> StdResult<PathBuf, fsio::FileIoError> {
            self.canonicalize_path_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.canonicalize_path(path)
        }

        fn canonicalize_path_str(&self, path: &str) -> StdResult<PathBuf, fsio::FileIoError> {
            self.canonicalize_path_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.canonicalize_path_str(path)
        }

        fn canonicalize(&self, path: &Path) -> StdResult<fsio::FsNode, fsio::FileIoError> {
            self.canonicalize_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.canonicalize(path)
        }

        fn canonicalize_str(&self, path: &str) -> StdResult<fsio::FsNode, fsio::FileIoError> {
            self.canonicalize_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.canonicalize_str(path)
        }

        fn modified_time(&self, path: &Path) -> StdResult<u64, fsio::FileIoError> {
            self.inner.modified_time(path)
        }

        async fn ensure_file(&self, path: &Path) -> StdResult<fsio::FsNode, fsio::FileIoError> {
            self.inner.ensure_file(path).await
        }

        async fn ensure_directory(
            &self,
            path: &Path,
        ) -> StdResult<fsio::FsNode, fsio::FileIoError> {
            self.inner.ensure_directory(path).await
        }
    }

    #[tokio::test]
    async fn files_to_playback_request_remote_fs_makes_zero_stat_calls() -> Result<()> {
        use migration::{Migrator, MigratorTrait};
        use sea_orm::{Database, EntityTrait, Set};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use uuid::Uuid;

        let _ = migration::initialize_node_id("dddddddd-dddd-4ddd-8ddd-dddddddddddd".into());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        let digest = "c".repeat(64);
        let lib_id = Uuid::new_v4().to_string();
        let root = PathBuf::from("/remote/library");

        let local_uuid = Uuid::new_v4().to_string();
        let remote_uuid = Uuid::new_v4().to_string();
        media_files::Entity::insert(media_files::ActiveModel {
            id: Set(1),
            file_name: Set("track_1.flac".to_owned()),
            directory: Set("album".to_owned()),
            extension: Set("flac".to_owned()),
            file_hash: Set("h1".to_owned()),
            last_modified: Set("1704067200".to_owned()),
            sample_rate: Set(44100),
            duration: Set(120.into()),
            source_uuid: Set(local_uuid.clone()),
            local_available: Set(true),
            content_hash: Set(None),
            content_size: Set(None),
            ..Default::default()
        })
        .exec(&db)
        .await?;
        media_files::Entity::insert(media_files::ActiveModel {
            id: Set(2),
            file_name: Set(String::new()),
            directory: Set(String::new()),
            extension: Set("flac".to_owned()),
            file_hash: Set("h2".to_owned()),
            last_modified: Set("1704067200".to_owned()),
            sample_rate: Set(44100),
            duration: Set(120.into()),
            source_uuid: Set(remote_uuid.clone()),
            local_available: Set(false),
            content_hash: Set(Some(digest)),
            content_size: Set(Some(99)),
            ..Default::default()
        })
        .exec(&db)
        .await?;

        let canonicalize_calls = Arc::new(AtomicUsize::new(0));
        let canonicalize_path_calls = Arc::new(AtomicUsize::new(0));
        let is_file_sync_calls = Arc::new(AtomicUsize::new(0));
        let fsio = FsIo::from_inner(Arc::new(CountingFsIo {
            inner: FsIo::new_noop(),
            storage: fsio::StorageLocation::Remote,
            canonicalize_calls: Arc::clone(&canonicalize_calls),
            canonicalize_path_calls: Arc::clone(&canonicalize_path_calls),
            is_file_sync_calls: Arc::clone(&is_file_sync_calls),
        }));

        let handles = vec![
            MediaFileHandle {
                file_id: Some(1),
                file_uuid: Some(Uuid::parse_str(&local_uuid)?),
                directory: "album".to_owned(),
                file_name: "track_1.flac".to_owned(),
                extension: "flac".to_owned(),
                last_modified: "1704067200".to_owned(),
                local_available: true,
                item: PlayingItem::Unknown,
            },
            MediaFileHandle {
                file_id: Some(2),
                file_uuid: Some(Uuid::parse_str(&remote_uuid)?),
                directory: String::new(),
                file_name: String::new(),
                extension: "flac".to_owned(),
                last_modified: "1704067200".to_owned(),
                local_available: false,
                item: PlayingItem::Unknown,
            },
        ];

        let prepared = files_to_playback_request(&fsio, &db, &lib_id, &root, &handles).await?;
        assert_eq!(canonicalize_calls.load(Ordering::SeqCst), 0);
        assert_eq!(canonicalize_path_calls.load(Ordering::SeqCst), 0);
        assert_eq!(is_file_sync_calls.load(Ordering::SeqCst), 0);

        assert_eq!(prepared.len(), 2);
        assert!(matches!(
            &prepared[0].1,
            PlaybackSource::Local(path) if path == &root.join("album").join("track_1.flac")
        ));
        assert!(matches!(&prepared[1].1, PlaybackSource::LibraryStream));
        Ok(())
    }

    #[tokio::test]
    async fn files_to_playback_request_local_fs_canonicalizes_each_file_once() -> Result<()> {
        use migration::{Migrator, MigratorTrait};
        use sea_orm::{Database, EntityTrait, Set};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use uuid::Uuid;

        let _ = migration::initialize_node_id("dddddddd-dddd-4ddd-8ddd-dddddddddddd".into());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        let temp_dir = tempfile::tempdir()?;
        std::fs::create_dir_all(temp_dir.path().join("album"))?;
        let track_path = temp_dir.path().join("album").join("track_1.flac");
        std::fs::write(&track_path, b"audio")?;

        let lib_id = Uuid::new_v4().to_string();
        let local_uuid = Uuid::new_v4().to_string();
        let remote_uuid = Uuid::new_v4().to_string();
        let digest = "d".repeat(64);
        media_files::Entity::insert(media_files::ActiveModel {
            id: Set(1),
            file_name: Set("track_1.flac".to_owned()),
            directory: Set("album".to_owned()),
            extension: Set("flac".to_owned()),
            file_hash: Set("h1".to_owned()),
            last_modified: Set("1704067200".to_owned()),
            sample_rate: Set(44100),
            duration: Set(120.into()),
            source_uuid: Set(local_uuid.clone()),
            local_available: Set(true),
            content_hash: Set(None),
            content_size: Set(None),
            ..Default::default()
        })
        .exec(&db)
        .await?;
        media_files::Entity::insert(media_files::ActiveModel {
            id: Set(2),
            file_name: Set(String::new()),
            directory: Set(String::new()),
            extension: Set("flac".to_owned()),
            file_hash: Set("h2".to_owned()),
            last_modified: Set("1704067200".to_owned()),
            sample_rate: Set(44100),
            duration: Set(120.into()),
            source_uuid: Set(remote_uuid.clone()),
            local_available: Set(false),
            content_hash: Set(Some(digest)),
            content_size: Set(Some(99)),
            ..Default::default()
        })
        .exec(&db)
        .await?;

        let canonicalize_calls = Arc::new(AtomicUsize::new(0));
        let canonicalize_path_calls = Arc::new(AtomicUsize::new(0));
        let is_file_sync_calls = Arc::new(AtomicUsize::new(0));
        let fsio = FsIo::from_inner(Arc::new(CountingFsIo {
            inner: FsIo::new(),
            storage: fsio::StorageLocation::Local,
            canonicalize_calls: Arc::clone(&canonicalize_calls),
            canonicalize_path_calls: Arc::clone(&canonicalize_path_calls),
            is_file_sync_calls: Arc::clone(&is_file_sync_calls),
        }));

        let handles = vec![
            MediaFileHandle {
                file_id: Some(1),
                file_uuid: Some(Uuid::parse_str(&local_uuid)?),
                directory: "album".to_owned(),
                file_name: "track_1.flac".to_owned(),
                extension: "flac".to_owned(),
                last_modified: "1704067200".to_owned(),
                local_available: true,
                item: PlayingItem::Unknown,
            },
            MediaFileHandle {
                file_id: Some(2),
                file_uuid: Some(Uuid::parse_str(&remote_uuid)?),
                directory: String::new(),
                file_name: String::new(),
                extension: "flac".to_owned(),
                last_modified: "1704067200".to_owned(),
                local_available: false,
                item: PlayingItem::Unknown,
            },
        ];

        let prepared =
            files_to_playback_request(&fsio, &db, &lib_id, &temp_dir.path(), &handles).await?;
        assert_eq!(canonicalize_calls.load(Ordering::SeqCst), 1);
        assert_eq!(canonicalize_path_calls.load(Ordering::SeqCst), 0);
        assert_eq!(is_file_sync_calls.load(Ordering::SeqCst), 0);

        assert_eq!(prepared.len(), 2);
        assert!(matches!(
            &prepared[0].1,
            PlaybackSource::Local(path) if path == &track_path
        ));
        assert!(matches!(&prepared[1].1, PlaybackSource::LibraryStream));
        Ok(())
    }

    #[test]
    fn classify_verify_opendal_error_maps_all_variants_without_false_ok() {
        assert_eq!(
            classify_verify_opendal_error(&fsio::FileIoError::PermissionDenied("list".into())),
            RegisterLibraryFailureKind::OpenDalAuthenticationRejected
        );
        assert_eq!(
            classify_verify_opendal_error(&fsio::FileIoError::PathNotFound("list".into())),
            RegisterLibraryFailureKind::OpenDalUnreachable
        );
        assert_eq!(
            classify_verify_opendal_error(&fsio::FileIoError::Remote("list failed".into())),
            RegisterLibraryFailureKind::OpenDalUnreachable
        );
        assert_eq!(
            classify_verify_opendal_error(&fsio::FileIoError::InvalidPath),
            RegisterLibraryFailureKind::OpenDalUnreachable
        );
    }
}

mod library_tasks;
pub use library_tasks::LibraryTaskOwner;
