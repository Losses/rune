//! Non-blocking Rinf handlers for lazy model and dictionary asset management.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use asset_store::{AssetStore, AssetStoreError, validate_url};
use rinf::{DartSignal, RustSignal};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;
use url::Url;

use crate::RequestCallId;
use crate::asset_runtime::{
    AssetProgressTracker, build_asset_status_entry_for_mode, build_asset_status_snapshot_for_mode,
    default_manifest_url, map_download_phase, save_manifest_settings, total_external_bytes,
};
use crate::messages::{
    AssetDownloadProgressEvent, AssetManifestSourceMode, CancelAssetDownloadRequest,
    CancelAssetDownloadResponse, DownloadAssetRequest, DownloadAssetResponse, ListAssetsRequest,
    ListAssetsResponse, RefreshAssetManifestRequest, RefreshAssetManifestResponse,
    RemoveAssetRequest, RemoveAssetResponse, RequestErrorKind, RequestFailedResponse,
    SetAssetManifestUrlRequest, SetAssetManifestUrlResponse,
};
use crate::node::{NodeContext, NodeSlot};

type HandlerResult<T> = Result<T, Box<RequestFailedResponse>>;

/// Attaches a single progress-forwarding task per live `AssetStore` instance using `Weak` pointer
/// identity (preventing ABA reuse) and aborts the previous task on node replacement.
#[derive(Default)]
struct ProgressForwarder {
    state: Mutex<Option<(Weak<AssetStore>, JoinHandle<()>)>>,
}

impl ProgressForwarder {
    fn ensure_attached(&self, store: &Arc<AssetStore>, tracker: &Arc<AssetProgressTracker>) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((weak, _)) = guard.as_ref()
            && Weak::ptr_eq(weak, &Arc::downgrade(store))
        {
            return;
        }
        if let Some((_, prev_handle)) = guard.take() {
            prev_handle.abort();
        }
        let mut rx = store.subscribe_progress();
        let tracker = Arc::clone(tracker);
        let handle = tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(progress) => {
                        if tracker.record_progress(&progress) {
                            AssetDownloadProgressEvent {
                                asset_id: progress.asset_id,
                                state: map_download_phase(progress.phase),
                                bytes_downloaded: progress.bytes_downloaded,
                                total_bytes: progress.total_bytes,
                            }
                            .send_signal_to_dart();
                        }
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        });
        *guard = Some((Arc::downgrade(store), handle));
    }

    fn detach(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, prev_handle)) = guard.take() {
            prev_handle.abort();
        }
    }
}

fn attach_progress_forwarder(forwarder: &ProgressForwarder, node: &NodeContext) {
    if let Some(store) = &node.asset_store {
        forwarder.ensure_attached(store, &node.asset_progress);
    } else {
        forwarder.detach();
    }
}

fn require_asset_store<'a, T: RequestCallId>(
    node: &'a NodeContext,
    request: &T,
    request_name: &str,
) -> HandlerResult<&'a Arc<AssetStore>> {
    node.asset_store().map_err(|detail| {
        Box::new(RequestFailedResponse::for_request(
            request,
            request_name,
            RequestErrorKind::Unavailable,
            detail,
            None,
        ))
    })
}

fn unavailable_failure<T: RequestCallId>(request: &T, request_name: &str) -> RequestFailedResponse {
    RequestFailedResponse::for_request(
        request,
        request_name,
        RequestErrorKind::Unavailable,
        "Node is not initialized".to_owned(),
        None,
    )
}

fn store_error_kind(err: &AssetStoreError) -> RequestErrorKind {
    match err {
        AssetStoreError::InvalidAssetId { .. }
        | AssetStoreError::InvalidUrl { .. }
        | AssetStoreError::ManifestNotConfigured
        | AssetStoreError::ValidationFailed { .. } => RequestErrorKind::InvalidInput,
        AssetStoreError::AssetNotFound { .. } => RequestErrorKind::NotFound,
        AssetStoreError::Cancelled { .. } => RequestErrorKind::Conflict,
        _ => RequestErrorKind::Internal,
    }
}

fn current_source_mode(node: &NodeContext) -> AssetManifestSourceMode {
    *node
        .asset_source_mode
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

async fn handle_list(
    node: Arc<NodeContext>,
    request: &ListAssetsRequest,
) -> HandlerResult<ListAssetsResponse> {
    let store = Arc::clone(require_asset_store(&node, request, "ListAssetsRequest")?);
    let call_id = request.call_id;
    let source_mode = current_source_mode(&node);
    let progress = Arc::clone(&node.asset_progress);
    let snapshot = tokio::task::spawn_blocking(move || {
        build_asset_status_snapshot_for_mode(&store, &progress, source_mode)
    })
    .await
    .map_err(|err| {
        Box::new(RequestFailedResponse::for_request(
            request,
            "ListAssetsRequest",
            RequestErrorKind::Internal,
            format!("Snapshot task panicked: {err}"),
            None,
        ))
    })?;
    Ok(ListAssetsResponse {
        source_mode: snapshot.source_mode,
        manifest_url: snapshot.manifest_url,
        has_manifest: snapshot.has_manifest,
        total_external_bytes: snapshot.total_external_bytes,
        assets: snapshot.assets,
        call_id,
    })
}

/// Validates the requested mode/URL, atomically persists `settings.json` FIRST, and only updates
/// the in-memory store URL and mode once persistence succeeds.
async fn handle_set_manifest_url(
    node: &NodeContext,
    request: &SetAssetManifestUrlRequest,
) -> HandlerResult<SetAssetManifestUrlResponse> {
    let store = require_asset_store(node, request, "SetAssetManifestUrlRequest")?;
    let mode = request.source_mode;
    let parsed = match mode {
        AssetManifestSourceMode::DefaultSource => Some(default_manifest_url()),
        AssetManifestSourceMode::Disabled => None,
        AssetManifestSourceMode::Custom => {
            let raw = request
                .manifest_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    Box::new(RequestFailedResponse::for_request(
                        request,
                        "SetAssetManifestUrlRequest",
                        RequestErrorKind::InvalidInput,
                        "Custom manifest mode requires a non-empty HTTPS URL".to_owned(),
                        None,
                    ))
                })?;
            let url = Url::parse(raw).map_err(|err| {
                Box::new(RequestFailedResponse::for_request(
                    request,
                    "SetAssetManifestUrlRequest",
                    RequestErrorKind::InvalidInput,
                    format!("Invalid manifest URL: {err}"),
                    None,
                ))
            })?;
            validate_url(&url, false).map_err(|err| {
                Box::new(RequestFailedResponse::for_request(
                    request,
                    "SetAssetManifestUrlRequest",
                    RequestErrorKind::InvalidInput,
                    err.to_string(),
                    None,
                ))
            })?;
            Some(url)
        }
    };

    let _life = node.asset_lifecycle.read().await;
    if !*_life || node.token.is_cancelled() {
        return Err(Box::new(RequestFailedResponse::for_request(
            request,
            "SetAssetManifestUrlRequest",
            RequestErrorKind::Unavailable,
            "Node is shutting down".to_owned(),
            None,
        )));
    }

    let config_path = Path::new(node.config_path.as_str()).to_path_buf();
    let url_for_disk = parsed.clone();
    tokio::task::spawn_blocking(move || {
        save_manifest_settings(&config_path, mode, url_for_disk.as_ref())
    })
    .await
    .map_err(|err| {
        Box::new(RequestFailedResponse::for_request(
            request,
            "SetAssetManifestUrlRequest",
            RequestErrorKind::Internal,
            format!("Manifest settings task panicked: {err}"),
            None,
        ))
    })?
    .map_err(|err| {
        Box::new(RequestFailedResponse::for_request(
            request,
            "SetAssetManifestUrlRequest",
            RequestErrorKind::Internal,
            err.to_string(),
            None,
        ))
    })?;

    store.set_manifest_url(parsed.clone()).map_err(|err| {
        Box::new(RequestFailedResponse::for_request(
            request,
            "SetAssetManifestUrlRequest",
            store_error_kind(&err),
            err.to_string(),
            None,
        ))
    })?;
    *node
        .asset_source_mode
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = mode;

    Ok(SetAssetManifestUrlResponse {
        source_mode: mode,
        manifest_url: parsed.map(|u| u.to_string()),
        call_id: request.call_id,
    })
}

async fn handle_refresh(
    node: Arc<NodeContext>,
    request: &RefreshAssetManifestRequest,
) -> HandlerResult<RefreshAssetManifestResponse> {
    let store = Arc::clone(require_asset_store(
        &node,
        request,
        "RefreshAssetManifestRequest",
    )?);
    let _life = node.asset_lifecycle.read().await;
    if !*_life || node.token.is_cancelled() {
        return Err(Box::new(RequestFailedResponse::for_request(
            request,
            "RefreshAssetManifestRequest",
            RequestErrorKind::Unavailable,
            "Node is shutting down".to_owned(),
            None,
        )));
    }
    store.refresh_manifest().await.map_err(|err| {
        Box::new(RequestFailedResponse::for_request(
            request,
            "RefreshAssetManifestRequest",
            store_error_kind(&err),
            err.to_string(),
            None,
        ))
    })?;
    let source_mode = current_source_mode(&node);
    let progress = Arc::clone(&node.asset_progress);
    let snapshot = tokio::task::spawn_blocking(move || {
        build_asset_status_snapshot_for_mode(&store, &progress, source_mode)
    })
    .await
    .map_err(|err| {
        Box::new(RequestFailedResponse::for_request(
            request,
            "RefreshAssetManifestRequest",
            RequestErrorKind::Internal,
            format!("Snapshot task panicked: {err}"),
            None,
        ))
    })?;
    Ok(RefreshAssetManifestResponse {
        source_mode: snapshot.source_mode,
        manifest_url: snapshot.manifest_url,
        has_manifest: snapshot.has_manifest,
        total_external_bytes: snapshot.total_external_bytes,
        assets: snapshot.assets,
        call_id: request.call_id,
    })
}

async fn handle_download(
    node: Arc<NodeContext>,
    request: &DownloadAssetRequest,
) -> HandlerResult<DownloadAssetResponse> {
    let store = Arc::clone(require_asset_store(&node, request, "DownloadAssetRequest")?);
    let asset_id = request.asset_id.trim().to_owned();
    if let Err(err) = node.ensure_and_activate_asset(&asset_id).await {
        let msg = err.to_string();
        let kind = if let Some(store_err) = err.downcast_ref::<AssetStoreError>() {
            // Task-scoped terminal states and errors arrive ordered by `task_id` via progress
            // events. Only record errors that fail before a task or refresh event is emitted so a
            // stale failure never overwrites a newer completed download.
            if matches!(
                store_err,
                AssetStoreError::InvalidAssetId { .. }
                    | AssetStoreError::ManifestNotConfigured
                    | AssetStoreError::InvalidUrl { .. }
            ) {
                node.asset_progress
                    .record_pre_task_failure(&asset_id, msg.clone());
            }
            store_error_kind(store_err)
        } else {
            if !node.token.is_cancelled() {
                node.asset_progress
                    .record_pre_task_failure(&asset_id, msg.clone());
            }
            RequestErrorKind::Internal
        };
        return Err(Box::new(RequestFailedResponse::for_request(
            request,
            "DownloadAssetRequest",
            kind,
            msg,
            None,
        )));
    }
    let source_mode = current_source_mode(&node);
    let progress = Arc::clone(&node.asset_progress);
    let (asset, total_bytes) = tokio::task::spawn_blocking(move || {
        let cached = store.cached_manifest();
        let entry = build_asset_status_entry_for_mode(
            &asset_id,
            &store,
            cached.as_ref(),
            &progress,
            source_mode,
        );
        (entry, total_external_bytes(&store))
    })
    .await
    .map_err(|err| {
        Box::new(RequestFailedResponse::for_request(
            request,
            "DownloadAssetRequest",
            RequestErrorKind::Internal,
            format!("Snapshot task panicked: {err}"),
            None,
        ))
    })?;
    Ok(DownloadAssetResponse {
        asset,
        total_external_bytes: total_bytes,
        call_id: request.call_id,
    })
}

fn handle_cancel(
    node: &NodeContext,
    request: &CancelAssetDownloadRequest,
) -> HandlerResult<CancelAssetDownloadResponse> {
    let store = require_asset_store(node, request, "CancelAssetDownloadRequest")?;
    let asset_id = request.asset_id.trim();
    let cancelled = store.cancel_download(asset_id);
    if cancelled {
        node.asset_progress.record_cancelled(asset_id);
    }
    Ok(CancelAssetDownloadResponse {
        cancelled,
        call_id: request.call_id,
    })
}

async fn handle_remove(
    node: Arc<NodeContext>,
    request: &RemoveAssetRequest,
) -> HandlerResult<RemoveAssetResponse> {
    let store = Arc::clone(require_asset_store(&node, request, "RemoveAssetRequest")?);
    let asset_id = request.asset_id.trim().to_owned();
    let removed = node
        .remove_and_deactivate_asset(&asset_id)
        .await
        .map_err(|err| {
            let kind = err
                .downcast_ref::<AssetStoreError>()
                .map(store_error_kind)
                .unwrap_or(RequestErrorKind::Internal);
            Box::new(RequestFailedResponse::for_request(
                request,
                "RemoveAssetRequest",
                kind,
                err.to_string(),
                None,
            ))
        })?;
    node.asset_progress.clear(&asset_id);
    let source_mode = current_source_mode(&node);
    let progress = Arc::clone(&node.asset_progress);
    let (asset, total_bytes) = tokio::task::spawn_blocking(move || {
        let cached = store.cached_manifest();
        let entry = build_asset_status_entry_for_mode(
            &asset_id,
            &store,
            cached.as_ref(),
            &progress,
            source_mode,
        );
        (entry, total_external_bytes(&store))
    })
    .await
    .map_err(|err| {
        Box::new(RequestFailedResponse::for_request(
            request,
            "RemoveAssetRequest",
            RequestErrorKind::Internal,
            format!("Snapshot task panicked: {err}"),
            None,
        ))
    })?;
    Ok(RemoveAssetResponse {
        removed,
        asset,
        total_external_bytes: total_bytes,
        call_id: request.call_id,
    })
}

/// Receives asset management signals from Dart without ever blocking the select loop.
pub(crate) async fn receive_asset_requests(node_slot: &'static NodeSlot) {
    let list_rx = ListAssetsRequest::get_dart_signal_receiver();
    let set_url_rx = SetAssetManifestUrlRequest::get_dart_signal_receiver();
    let refresh_rx = RefreshAssetManifestRequest::get_dart_signal_receiver();
    let download_rx = DownloadAssetRequest::get_dart_signal_receiver();
    let cancel_rx = CancelAssetDownloadRequest::get_dart_signal_receiver();
    let remove_rx = RemoveAssetRequest::get_dart_signal_receiver();

    let forwarder = Arc::new(ProgressForwarder::default());
    let set_url_lock = Arc::new(tokio::sync::Mutex::new(()));

    loop {
        tokio::select! {
            Some(pack) = list_rx.recv() => {
                match node_slot.current().await {
                    Ok(node) => {
                        attach_progress_forwarder(&forwarder, &node);
                        let req = pack.message;
                        tokio::spawn(async move {
                            match handle_list(node, &req).await {
                                Ok(resp) => resp.send_signal_to_dart(),
                                Err(err) => err.send_signal_to_dart(),
                            }
                        });
                    }
                    Err(_) => unavailable_failure(&pack.message, "ListAssetsRequest").send_signal_to_dart(),
                }
            }
            Some(pack) = set_url_rx.recv() => {
                match node_slot.current().await {
                    Ok(node) => {
                        attach_progress_forwarder(&forwarder, &node);
                        let lock = Arc::clone(&set_url_lock);
                        let req = pack.message;
                        tokio::spawn(async move {
                            let _guard = lock.lock().await;
                            match handle_set_manifest_url(&node, &req).await {
                                Ok(resp) => resp.send_signal_to_dart(),
                                Err(err) => err.send_signal_to_dart(),
                            }
                        });
                    }
                    Err(_) => unavailable_failure(&pack.message, "SetAssetManifestUrlRequest").send_signal_to_dart(),
                }
            }
            Some(pack) = refresh_rx.recv() => {
                match node_slot.current().await {
                    Ok(node) => {
                        attach_progress_forwarder(&forwarder, &node);
                        let req = pack.message;
                        tokio::spawn(async move {
                            match handle_refresh(node, &req).await {
                                Ok(resp) => resp.send_signal_to_dart(),
                                Err(err) => err.send_signal_to_dart(),
                            }
                        });
                    }
                    Err(_) => unavailable_failure(&pack.message, "RefreshAssetManifestRequest").send_signal_to_dart(),
                }
            }
            Some(pack) = download_rx.recv() => {
                match node_slot.current().await {
                    Ok(node) => {
                        attach_progress_forwarder(&forwarder, &node);
                        let req = pack.message;
                        tokio::spawn(async move {
                            match handle_download(node, &req).await {
                                Ok(resp) => resp.send_signal_to_dart(),
                                Err(err) => err.send_signal_to_dart(),
                            }
                        });
                    }
                    Err(_) => unavailable_failure(&pack.message, "DownloadAssetRequest").send_signal_to_dart(),
                }
            }
            Some(pack) = cancel_rx.recv() => {
                match node_slot.current().await {
                    Ok(node) => {
                        attach_progress_forwarder(&forwarder, &node);
                        match handle_cancel(&node, &pack.message) {
                            Ok(resp) => resp.send_signal_to_dart(),
                            Err(err) => err.send_signal_to_dart(),
                        }
                    }
                    Err(_) => unavailable_failure(&pack.message, "CancelAssetDownloadRequest").send_signal_to_dart(),
                }
            }
            Some(pack) = remove_rx.recv() => {
                match node_slot.current().await {
                    Ok(node) => {
                        attach_progress_forwarder(&forwarder, &node);
                        let req = pack.message;
                        tokio::spawn(async move {
                            match handle_remove(node, &req).await {
                                Ok(resp) => resp.send_signal_to_dart(),
                                Err(err) => err.send_signal_to_dart(),
                            }
                        });
                    }
                    Err(_) => unavailable_failure(&pack.message, "RemoveAssetRequest").send_signal_to_dart(),
                }
            }
            else => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use asset_store::{
        ASSET_ID_IPADIC, ASSET_ID_SEMANTIC_TONE_285D, AssetFormat, AssetManifest,
        AssetManifestEntry, DownloadPhase, DownloadPolicy, MANIFEST_SCHEMA_VERSION,
    };
    use axum::Router;
    use axum::body::Body;
    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
    use axum::routing::get;
    use semantic_tone::sha256_hex;
    use tempfile::TempDir;
    use tokio::net::TcpListener;
    use visualizer::Visualizer;

    use super::*;
    use crate::asset_runtime::AssetRuntimeConfig;
    use crate::asset_runtime::tests::{GLOBAL_ASSET_TEST_LOCK, build_synthetic_rnst0001};
    use crate::messages::AssetDownloadState;
    use crate::server::utils::device::RunMode;
    use crate::utils::{Broadcaster, RinfRustSignal};

    struct QuietBroadcaster;

    impl Broadcaster for QuietBroadcaster {
        fn broadcast(&self, _message: &dyn RinfRustSignal) {}
    }

    async fn test_node(dir: &TempDir) -> Arc<NodeContext> {
        let config_path = dir.path().join("config");
        let db_path = dir.path().join("db");
        std::fs::create_dir_all(&config_path).expect("config dir");
        std::fs::create_dir_all(&db_path).expect("db dir");
        crate::test_node::disable_media_server(&config_path).expect("disable media server");
        NodeContext::new(
            config_path.to_str().expect("utf8"),
            db_path.to_str().expect("utf8"),
            Arc::new(QuietBroadcaster),
            false,
            RunMode::App,
            Arc::new(Visualizer::default()),
        )
        .await
        .expect("test node")
    }

    #[tokio::test]
    async fn asset_handler_lifecycle_list_set_refresh_download_cancel_remove() {
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;

        #[derive(Clone)]
        struct ServerState {
            manifest_json: String,
            model_bytes: Vec<u8>,
        }

        let model_bytes = build_synthetic_rnst0001(285);
        let model_sha = sha256_hex(&model_bytes);
        let manifest = AssetManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            generated_at: Some("2027-01-01T00:00:00Z".to_owned()),
            assets: vec![AssetManifestEntry {
                id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                version: "2027.01-handler".to_owned(),
                format_version: 1,
                format: AssetFormat::File,
                url: "assets/semantic_tone_285d_fp16.bin".to_owned(),
                sha256: model_sha.clone(),
                size_bytes: model_bytes.len() as u64,
                entry_filename: Some("semantic_tone_285d_fp16.bin".to_owned()),
                required_files: vec!["semantic_tone_285d_fp16.bin".to_owned()],
                policy: DownloadPolicy::OnDemand,
            }],
        };
        let manifest_json = serde_json::to_string(&manifest).expect("manifest json");
        let state = ServerState {
            manifest_json,
            model_bytes,
        };

        let router = Router::new()
            .route(
                "/manifest.json",
                get(|State(s): State<ServerState>| async move {
                    (
                        [(header::CONTENT_TYPE, "application/json")],
                        s.manifest_json,
                    )
                }),
            )
            .route(
                "/assets/semantic_tone_285d_fp16.bin",
                get(|State(s): State<ServerState>| async move {
                    let chunks: Vec<Result<Vec<u8>, std::io::Error>> =
                        s.model_bytes.chunks(1024).map(|c| Ok(c.to_vec())).collect();
                    let len = s.model_bytes.len();
                    let stream =
                        futures_util::stream::unfold(chunks.into_iter(), |mut iter| async {
                            let next = iter.next()?;
                            tokio::time::sleep(Duration::from_millis(15)).await;
                            Some((next, iter))
                        });
                    let mut headers = HeaderMap::new();
                    headers.insert(
                        header::CONTENT_LENGTH,
                        HeaderValue::from_str(&len.to_string()).expect("cl"),
                    );
                    (StatusCode::OK, headers, Body::from_stream(stream))
                }),
            )
            .with_state(state);

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let dir = TempDir::new().expect("tempdir");
        let node = test_node(&dir).await;
        let mut rx = node
            .asset_store()
            .expect("asset store")
            .subscribe_progress();
        let tracker_bg = Arc::clone(&node.asset_progress);
        let progress_task = tokio::spawn(async move {
            let mut saw_progress = false;
            while let Ok(ev) = rx.recv().await {
                tracker_bg.record_progress(&ev);
                if matches!(
                    ev.phase,
                    DownloadPhase::Downloading | DownloadPhase::Completed
                ) {
                    saw_progress = true;
                }
            }
            saw_progress
        });

        // 1. Default list includes all 4 well-known assets and uses Default source mode.
        let initial = handle_list(Arc::clone(&node), &ListAssetsRequest { call_id: Some(1) })
            .await
            .unwrap_or_else(|e| panic!("list failed: {}", e.detail));
        assert_eq!(initial.call_id, Some(1));
        assert_eq!(initial.source_mode, AssetManifestSourceMode::DefaultSource);
        assert_eq!(initial.assets.len(), 4);
        assert!(initial.assets.iter().any(|a| a.id == ASSET_ID_IPADIC));

        // 2. Reject invalid non-loopback plain http URL.
        let bad = match handle_set_manifest_url(
            &node,
            &SetAssetManifestUrlRequest {
                source_mode: AssetManifestSourceMode::Custom,
                manifest_url: Some("http://example.com/manifest.json".to_owned()),
                call_id: Some(2),
            },
        )
        .await
        {
            Ok(_) => panic!("insecure URL rejected"),
            Err(err) => err,
        };
        assert_eq!(bad.kind, RequestErrorKind::InvalidInput);

        // 3. Persist valid loopback manifest URL.
        let manifest_url = format!("http://{addr}/manifest.json");
        let set_ok = handle_set_manifest_url(
            &node,
            &SetAssetManifestUrlRequest {
                source_mode: AssetManifestSourceMode::Custom,
                manifest_url: Some(manifest_url.clone()),
                call_id: Some(3),
            },
        )
        .await
        .unwrap_or_else(|e| panic!("set valid url failed: {}", e.detail));
        assert_eq!(set_ok.source_mode, AssetManifestSourceMode::Custom);
        assert_eq!(set_ok.manifest_url.as_deref(), Some(manifest_url.as_str()));
        assert_eq!(
            AssetRuntimeConfig::from_config_dir(Path::new(node.config_path.as_str()))
                .manifest_url
                .map(|u| u.to_string()),
            Some(manifest_url)
        );

        // 4. Refresh manifest populates manifest metadata.
        let refreshed = handle_refresh(
            Arc::clone(&node),
            &RefreshAssetManifestRequest { call_id: Some(4) },
        )
        .await
        .unwrap_or_else(|e| panic!("refresh failed: {}", e.detail));
        assert!(refreshed.has_manifest);
        let st = refreshed
            .assets
            .iter()
            .find(|a| a.id == ASSET_ID_SEMANTIC_TONE_285D)
            .expect("semantic-tone entry");
        assert!(st.available_in_manifest);
        assert_eq!(st.manifest_version.as_deref(), Some("2027.01-handler"));

        // 5. Download and cancel mid-flight.
        let node_c = Arc::clone(&node);
        let dl_task = tokio::spawn(async move {
            handle_download(
                node_c,
                &DownloadAssetRequest {
                    asset_id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                    call_id: Some(5),
                },
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        let cancel_resp = handle_cancel(
            &node,
            &CancelAssetDownloadRequest {
                asset_id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                call_id: Some(6),
            },
        )
        .unwrap_or_else(|e| panic!("cancel failed: {}", e.detail));
        assert!(cancel_resp.cancelled);
        let dl_err = match dl_task.await.expect("join") {
            Ok(_) => panic!("expected cancel"),
            Err(err) => err,
        };
        assert_eq!(dl_err.kind, RequestErrorKind::Conflict);

        // 6. Full download succeeds and activates.
        let downloaded = handle_download(
            Arc::clone(&node),
            &DownloadAssetRequest {
                asset_id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                call_id: Some(7),
            },
        )
        .await
        .unwrap_or_else(|e| panic!("download failed: {}", e.detail));
        assert!(downloaded.asset.installed_externally);
        assert_eq!(
            downloaded.asset.installed_sha256.as_deref(),
            Some(model_sha.as_str())
        );
        assert!(!downloaded.asset.update_available);
        assert_eq!(
            downloaded.asset.download_state,
            AssetDownloadState::Completed
        );
        assert!(downloaded.total_external_bytes > 0);

        // 7. Remove cleans up external copy and clears status.
        let removed = handle_remove(
            Arc::clone(&node),
            &RemoveAssetRequest {
                asset_id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                call_id: Some(8),
            },
        )
        .await
        .unwrap_or_else(|e| panic!("remove failed: {}", e.detail));
        assert!(removed.removed);
        assert!(!removed.asset.installed_externally);
        assert_eq!(removed.total_external_bytes, 0);

        drop(node);
        let saw_progress = progress_task.await.expect("progress task");
        assert!(saw_progress);
        server.abort();
    }

    #[tokio::test]
    async fn set_manifest_url_keeps_memory_unchanged_when_settings_write_fails() {
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;
        let dir = TempDir::new().expect("tempdir");
        let node = test_node(&dir).await;
        let initial_url = Url::parse("https://old.example.com/manifest.json").expect("url");
        node.asset_store()
            .expect("asset store")
            .set_manifest_url(Some(initial_url.clone()))
            .expect("set initial");

        // Block atomic write by placing a directory at settings.json.
        let settings_path = Path::new(node.config_path.as_str())
            .join("models")
            .join("settings.json");
        std::fs::create_dir_all(&settings_path).expect("blocker dir");

        let err = match handle_set_manifest_url(
            &node,
            &SetAssetManifestUrlRequest {
                source_mode: AssetManifestSourceMode::Custom,
                manifest_url: Some("https://new.example.com/manifest.json".to_owned()),
                call_id: Some(9),
            },
        )
        .await
        {
            Ok(_) => panic!("expected write failure"),
            Err(err) => err,
        };
        assert_eq!(err.kind, RequestErrorKind::Internal);
        assert_eq!(
            node.asset_store().expect("asset store").manifest_url(),
            Some(initial_url)
        );
    }

    #[tokio::test]
    async fn node_shutdown_cancels_and_drains_inflight_asset_download() {
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;
        crate::asset_runtime::deactivate_asset(ASSET_ID_SEMANTIC_TONE_285D);
        let model_bytes = build_synthetic_rnst0001(285);
        let model_sha = sha256_hex(&model_bytes);
        let manifest = AssetManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            generated_at: None,
            assets: vec![AssetManifestEntry {
                id: ASSET_ID_SEMANTIC_TONE_285D.to_owned(),
                version: "2027.01-shutdown".to_owned(),
                format_version: 1,
                format: AssetFormat::File,
                url: "assets/model.bin".to_owned(),
                sha256: model_sha,
                size_bytes: model_bytes.len() as u64,
                entry_filename: Some("semantic_tone_285d_fp16.bin".to_owned()),
                required_files: vec!["semantic_tone_285d_fp16.bin".to_owned()],
                policy: DownloadPolicy::OnDemand,
            }],
        };
        let manifest_json = serde_json::to_string(&manifest).expect("json");
        let m_bytes = model_bytes.clone();
        let router = Router::new()
            .route(
                "/manifest.json",
                get(move || async move {
                    ([(header::CONTENT_TYPE, "application/json")], manifest_json)
                }),
            )
            .route(
                "/assets/model.bin",
                get(move || async move {
                    let chunks: Vec<Result<Vec<u8>, std::io::Error>> =
                        m_bytes.chunks(512).map(|c| Ok(c.to_vec())).collect();
                    let len = m_bytes.len();
                    let stream =
                        futures_util::stream::unfold(chunks.into_iter(), |mut iter| async {
                            let next = iter.next()?;
                            tokio::time::sleep(Duration::from_millis(25)).await;
                            Some((next, iter))
                        });
                    let mut headers = HeaderMap::new();
                    headers.insert(
                        header::CONTENT_LENGTH,
                        HeaderValue::from_str(&len.to_string()).expect("cl"),
                    );
                    (StatusCode::OK, headers, Body::from_stream(stream))
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let dir = TempDir::new().expect("tempdir");
        let node = test_node(&dir).await;
        node.asset_store()
            .expect("asset store")
            .set_manifest_url(Some(
                Url::parse(&format!("http://{addr}/manifest.json")).expect("u"),
            ))
            .expect("set url");
        node.asset_store()
            .expect("asset store")
            .refresh_manifest()
            .await
            .expect("refresh");

        let node_dl = Arc::clone(&node);
        let dl = tokio::spawn(async move {
            node_dl
                .ensure_and_activate_asset(ASSET_ID_SEMANTIC_TONE_285D)
                .await
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        node.shutdown().await.expect("shutdown drains cleanly");

        assert!(dl.await.expect("join").is_err());
        assert!(!matches!(
            semantic_tone::loaded_model_source(),
            Some(semantic_tone::ModelSource::External(_))
        ));
        server.abort();
    }

    #[tokio::test]
    async fn node_shutdown_interrupts_hanging_manual_refresh_quickly() {
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;
        let router = Router::new().route(
            "/manifest.json",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                StatusCode::OK
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let dir = TempDir::new().expect("tempdir");
        let node = test_node(&dir).await;
        node.asset_store()
            .expect("asset store")
            .set_manifest_url(Some(
                Url::parse(&format!("http://{addr}/manifest.json")).expect("u"),
            ))
            .expect("set url");

        let node_refresh = Arc::clone(&node);
        let refresh = tokio::spawn(async move {
            handle_refresh(
                node_refresh,
                &RefreshAssetManifestRequest { call_id: Some(11) },
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(30)).await;

        tokio::time::timeout(Duration::from_secs(1), node.shutdown())
            .await
            .expect("node shutdown interrupts hanging manual refresh immediately")
            .expect("shutdown ok");
        let res = tokio::time::timeout(Duration::from_secs(1), refresh)
            .await
            .expect("refresh task exits immediately")
            .expect("join");
        assert!(res.is_err());
        server.abort();
    }

    #[tokio::test]
    async fn node_starts_with_assets_unavailable_when_store_open_fails() {
        let _lock = GLOBAL_ASSET_TEST_LOCK.lock().await;

        // Pre-activate a stale external model override so we verify startup failure deactivates it.
        let ext_dir = TempDir::new().expect("ext dir");
        std::fs::write(
            ext_dir.path().join("semantic_tone_285d_fp16.bin"),
            build_synthetic_rnst0001(285),
        )
        .expect("write external model");
        semantic_tone::set_external_model_dir(Some(ext_dir.path().to_path_buf()));
        semantic_tone::reload_default_model().expect("load external model");
        assert!(matches!(
            semantic_tone::active_model_source(),
            Some(semantic_tone::ModelSource::External(_))
        ));

        // Placing a directory at `<config_dir>/models/index.json` causes `load_index` to fail
        // with a non-NotFound I/O error across all platforms and permission models.
        let dir = TempDir::new().expect("tempdir");
        let config_path = dir.path().join("config");
        let db_path = dir.path().join("db");
        let index_blocker = config_path.join("models").join("index.json");
        std::fs::create_dir_all(&index_blocker).expect("index blocker dir");
        let sentinel = index_blocker.join("keep");
        std::fs::write(&sentinel, b"preserve").expect("write sentinel");
        std::fs::create_dir_all(&db_path).expect("db dir");
        crate::test_node::disable_media_server(&config_path).expect("disable media server");

        let node = NodeContext::new(
            config_path.to_str().expect("utf8"),
            db_path.to_str().expect("utf8"),
            Arc::new(QuietBroadcaster),
            false,
            RunMode::App,
            Arc::new(Visualizer::default()),
        )
        .await
        .expect("optional asset store failure must not block node initialization");

        assert!(node.asset_store.is_none());
        assert_eq!(
            current_source_mode(&node),
            AssetManifestSourceMode::Disabled
        );
        assert!(
            !matches!(
                semantic_tone::active_model_source(),
                Some(semantic_tone::ModelSource::External(_))
            ),
            "external overrides must be deactivated when asset store fails to open"
        );

        let list_err = handle_list(Arc::clone(&node), &ListAssetsRequest { call_id: Some(20) })
            .await
            .expect_err("list unavailable");
        assert_eq!(list_err.kind, RequestErrorKind::Unavailable);

        let set_err = handle_set_manifest_url(
            &node,
            &SetAssetManifestUrlRequest {
                source_mode: AssetManifestSourceMode::DefaultSource,
                manifest_url: None,
                call_id: Some(21),
            },
        )
        .await
        .expect_err("set url unavailable");
        assert_eq!(set_err.kind, RequestErrorKind::Unavailable);

        let refresh_err = handle_refresh(
            Arc::clone(&node),
            &RefreshAssetManifestRequest { call_id: Some(22) },
        )
        .await
        .expect_err("refresh unavailable");
        assert_eq!(refresh_err.kind, RequestErrorKind::Unavailable);

        let download_err = handle_download(
            Arc::clone(&node),
            &DownloadAssetRequest {
                asset_id: ASSET_ID_IPADIC.to_owned(),
                call_id: Some(23),
            },
        )
        .await
        .expect_err("download unavailable");
        assert_eq!(download_err.kind, RequestErrorKind::Unavailable);

        let cancel_err = handle_cancel(
            &node,
            &CancelAssetDownloadRequest {
                asset_id: ASSET_ID_IPADIC.to_owned(),
                call_id: Some(24),
            },
        )
        .expect_err("cancel unavailable");
        assert_eq!(cancel_err.kind, RequestErrorKind::Unavailable);

        let remove_err = handle_remove(
            Arc::clone(&node),
            &RemoveAssetRequest {
                asset_id: ASSET_ID_IPADIC.to_owned(),
                call_id: Some(25),
            },
        )
        .await
        .expect_err("remove unavailable");
        assert_eq!(remove_err.kind, RequestErrorKind::Unavailable);

        assert!(
            sentinel.is_file(),
            "failed open must never overwrite or disturb the unreadable index path"
        );
        assert!(
            !config_path.join("models").join("settings.json").exists(),
            "unavailable set_manifest_url must not write settings into the broken store root"
        );

        node.shutdown().await.expect("shutdown succeeds cleanly");
    }
}
