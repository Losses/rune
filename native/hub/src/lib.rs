#![recursion_limit = "256"]

use chrono::Local;
use fmt::time::ChronoLocal;
use std::env;
use tracing_appender::rolling;
pub mod access_policy;
mod apple_bridge;
mod apple_music_account;
mod apple_music_artists;
mod apple_music_binding;
mod apple_music_classes;
mod apple_music_held;
mod apple_music_import;
mod apple_music_sync;
mod apple_music_translate;
pub mod asset_runtime;
mod character;
#[macro_use]
mod macros;
mod handlers;
#[macro_use]
pub mod backends;
pub mod library_pool;
pub mod messages;
pub mod node;
pub mod request_error;
mod request_owner;
pub mod rpc;
mod rune_peer_service_binding;
mod service;
pub mod session;
mod subsonic_binding;
mod subsonic_translate;
#[cfg(test)]
mod test_node;
#[cfg(test)]
mod test_wait;
#[macro_use]
pub mod server;
pub mod utils;
pub mod visualizer;
mod visualizer_log;

use std::{ffi::c_void, future::Future, sync::Arc, time::Duration};

use anyhow::Result;
use log::{debug, error, info};
use rustls::crypto::ring::default_provider;
use tokio::sync::Mutex;
use tracing_subscriber::{EnvFilter, fmt};

pub use hand_puppet::ffi::{
    RuneHand, RuneHandState, rune_hand_advance, rune_hand_create, rune_hand_destroy,
    rune_hand_draw, rune_hand_hear, rune_hand_play, rune_hand_wear,
};
pub use tokio;
pub use utils::{RemoteEventDeclaration, RemoteEventScope, RinfRustSignal};
pub use visualizer_gl::ffi::{
    GetProcAddrFn, RUNE_GL_SURFACE_FLAG_FLIP_Y, RuneGlRenderer, RuneGlWarmupProgress,
    rune_gl_create, rune_gl_destroy, rune_gl_render, rune_gl_render_to_fbo,
    rune_gl_render_to_surface, rune_gl_set_scene, rune_gl_warmup_begin,
    rune_gl_warmup_get_progress, rune_gl_warmup_step,
};

#[repr(transparent)]
struct KeepAlivePtr(*const c_void);

// SAFETY: Static function pointers are immutable and safe to share across threads.
unsafe impl Sync for KeepAlivePtr {}

// Keep the C ABI entry points reachable so `cdylib` + thin LTO exports them
// from `libhub.so` / `hub.dll` / `libhub.dylib` and macOS staticlib builds.
#[used]
static RUNE_GL_FFI_KEEPALIVE: [KeepAlivePtr; 9] = [
    KeepAlivePtr(rune_gl_create as *const c_void),
    KeepAlivePtr(rune_gl_destroy as *const c_void),
    KeepAlivePtr(rune_gl_set_scene as *const c_void),
    KeepAlivePtr(rune_gl_render as *const c_void),
    KeepAlivePtr(rune_gl_render_to_surface as *const c_void),
    KeepAlivePtr(rune_gl_render_to_fbo as *const c_void),
    KeepAlivePtr(rune_gl_warmup_begin as *const c_void),
    KeepAlivePtr(rune_gl_warmup_step as *const c_void),
    KeepAlivePtr(rune_gl_warmup_get_progress as *const c_void),
];

#[used]
static RUNE_HAND_FFI_KEEPALIVE: [KeepAlivePtr; 7] = [
    KeepAlivePtr(rune_hand_create as *const c_void),
    KeepAlivePtr(rune_hand_destroy as *const c_void),
    KeepAlivePtr(rune_hand_hear as *const c_void),
    KeepAlivePtr(rune_hand_wear as *const c_void),
    KeepAlivePtr(rune_hand_play as *const c_void),
    KeepAlivePtr(rune_hand_advance as *const c_void),
    KeepAlivePtr(rune_hand_draw as *const c_void),
];

use ::scrobbling::manager::ScrobblingManager;

use macros::{receive_node_requests, start_standalone_request_receivers};

use crate::utils::init_logging;

#[derive(Clone)]
pub struct Session {
    pub public_key: String,
    pub fingerprint: String,
    /// Base URL of the device the controller connected to, as that controller
    /// addressed it. Cover and file URLs handed to the controller are built on it.
    pub base_url: url::Url,
}

pub trait Signal: Sized {
    type Params;
    type Response;
    fn handle(
        &self,
        params: Self::Params,
        session: Option<Session>,
        dart_signal: &Self,
    ) -> impl Future<Output = Result<Option<Self::Response>>> + Send;
}

pub trait RequestCallId {
    fn call_id(&self) -> Option<u64>;
}

pub trait ResponseCallId {
    fn set_call_id(&mut self, call_id: Option<u64>);
}

impl ResponseCallId for () {
    fn set_call_id(&mut self, _call_id: Option<u64>) {}
}

/// A request whose wire name and response type are declared in the request catalogue.
pub trait TypedRequest {
    type Response;

    fn wire_name() -> &'static str;
    fn response_name() -> &'static str;
}

rinf::write_interface!();

// Scan/maintenance handlers drive async work through `Handle::block_on` from
// `spawn_blocking` threads. On a current_thread runtime the single worker must
// also poll the I/O reactor, so any stall on it freezes both UI RPCs and
// background scans; a bounded multi-thread runtime keeps the reactor moving.
#[cfg_attr(
    any(target_os = "android", target_os = "ios"),
    tokio::main(flavor = "multi_thread", worker_threads = 2)
)]
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios")),
    tokio::main(flavor = "multi_thread", worker_threads = 4)
)]
async fn main() {
    if let Err(e) = default_provider().install_default() {
        debug!("Default rustls crypto provider already installed: {e:?}");
    }

    let args: Vec<String> = env::args().collect();
    let enable_log = args.contains(&"--enable-log".to_string());

    let scrobbler = ScrobblingManager::new(10, Duration::new(5, 0));
    let scrobbler = Arc::new(Mutex::new(scrobbler));

    let _guard = if enable_log {
        // Every SQL statement is traced twice, once by sea_orm and once by
        // sqlx, so a blanket debug level fills the diagnostic log faster than
        // the app can be used. Driver chatter stays at warn.
        let file_filter = EnvFilter::new("sqlx=warn,sea_orm=warn,debug");
        let now = Local::now();
        let file_name = format!("{}.rune.log", now.format("%Y-%m-%d_%H-%M-%S"));
        let file_appender = rolling::never(".", file_name);
        let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

        let _ = tracing_subscriber::fmt()
            .with_env_filter(file_filter)
            .with_writer(non_blocking)
            .with_timer(ChronoLocal::rfc_3339())
            .try_init();

        info!("Logging is enabled");
        Some(guard)
    } else {
        init_logging();
        None
    };

    let hub_generation = node::begin_hub_generation();

    start_standalone_request_receivers();
    tokio::spawn(handlers::gpu::receive_gpu_benchmark_requests());
    tokio::spawn(handlers::assets::receive_asset_requests(node::node_slot()));
    tokio::spawn(session::hosted::receive_hosted_player_events(
        node::node_slot(),
    ));
    tokio::spawn(session::hosted::receive_apple_music_visuals(
        node::node_slot(),
    ));
    tokio::spawn(receive_node_requests(
        node::node_slot(),
        utils::ProductionNodeRequestHandlers::new(Arc::clone(&scrobbler)),
    ));

    // Every receiver runs as a spawned task on this runtime, so main must stay alive until
    // Dart shuts down; returning earlier drops the runtime and every receiver with it.
    rinf::dart_shutdown().await;

    if let Err(error) = node::shutdown_node_for_generation(hub_generation).await {
        error!("Node shutdown failed: {error:#}");
    }

    if let Some(guard) = _guard {
        drop(guard);
    }
}
