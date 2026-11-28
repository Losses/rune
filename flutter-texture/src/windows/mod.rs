//! Windows: textures of the engine's texture registrar, through the C API of
//! `flutter_windows.dll` (see [`api`]).
//!
//! The registrar takes register, unregister and mark calls from any thread (the engine posts the
//! work to its own threads), so nothing hops to the platform thread. The engine reads frames on
//! its raster thread, through the objects in [`raster`]. A texture shows one [`Kind`] of frames:
//! the engine has two registration types, one for shared DXGI handles and one for pixel buffers.
//!
//! The engine can go away under us (the runner destroys it with the window). In
//! `FlutterWindowsEngine::Stop`, plugin destruction callbacks run before
//! `embedder_api_.Shutdown`, while the raster thread can still enter or finish a texture
//! callback. Our destruction handler marks the registry as gone so no external calls reach it
//! afterwards, and unregisters every texture that is still registered while the registrar is
//! still live. That queues `on_unregistered` on the raster thread, which remains the sole place
//! that releases callback data once the engine can no longer call the texture.

use std::mem;
use std::ptr;
use std::sync as std_sync;
use std::sync::OnceLock;
mod api;
mod raster;

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, Weak};

use ::windows::Win32::Graphics::Dxgi::IDXGIAdapter;
use ::windows::core::Interface;
use futures_channel::oneshot;
use log::{error, info};

use crate::{
    DeviceUuids, FrameNotifier, FrameSource, Kind, PlatformHandle, Result, TextureError, lock,
};
use api::{
    Api, GpuSurfaceConfig, PixelBufferConfig, PluginRegistrar, TextureInfo, TextureRegistrar,
};

/// The engine's functions, looked up once they are found.
fn api() -> Result<&'static Api> {
    static API: std_sync::OnceLock<Api> = OnceLock::new();
    if let Some(api) = API.get() {
        return Ok(api);
    }
    // A failed lookup is tried again later: the engine may not be loaded yet.
    let loaded = Api::load()?;
    Ok(API.get_or_init(|| loaded))
}

/// Registrars whose destruction handler is still to run, by address.
static LIVE: Mutex<Vec<(usize, Weak<State>)>> = Mutex::new(Vec::new());

/// Coordinates the single release of a texture's callback data between [`Registered`] and
/// [`on_destroyed`].
struct Cleanup {
    phase: Mutex<CleanupPhase>,
}

enum CleanupPhase {
    /// Registered with the engine; neither [`Registered`] nor [`on_destroyed`] has called
    /// `api.unregister` yet.
    Registered(Box<dyn FnOnce() + Send>),
    /// `api.unregister` has been called; waiting for `on_unregistered` on the raster thread.
    Unregistering(Option<oneshot::Sender<()>>),
    /// `on_unregistered` has run `release`, so the engine can no longer call the texture.
    Done,
}

impl Cleanup {
    fn new(release: Box<dyn FnOnce() + Send>) -> Self {
        Self {
            phase: Mutex::new(CleanupPhase::Registered(release)),
        }
    }

    /// Moves from `Registered` to `Unregistering` and returns the `release` closure to pass to
    /// `api.unregister`. Returns `None` if unregistration was already started or finished.
    fn begin_unregister(
        &self,
        done: Option<oneshot::Sender<()>>,
    ) -> Option<Box<dyn FnOnce() + Send>> {
        let mut phase = lock(&self.phase);
        match mem::replace(&mut *phase, CleanupPhase::Unregistering(done)) {
            CleanupPhase::Registered(release) => Some(release),
            other => {
                *phase = other;
                None
            }
        }
    }

    /// Attaches a waiter when `on_destroyed` already started unregistration. If
    /// `on_unregistered` already ran, wakes `done` immediately.
    fn wait_for_unregistered(&self, done: Option<oneshot::Sender<()>>) {
        let Some(done) = done else {
            return;
        };
        let mut phase = lock(&self.phase);
        match &mut *phase {
            CleanupPhase::Done => {
                drop(phase);
                let _ = done.send(());
            }
            CleanupPhase::Unregistering(slot) => {
                *slot = Some(done);
            }
            CleanupPhase::Registered(_) => {
                // `on_destroyed` moves every tracked texture out of `Registered` before dropping
                // `State::registry` with `alive = false`.
                debug_assert!(false, "texture left Registered after on_destroyed");
            }
        }
    }

    /// Marks unregistration finished after `release` ran and wakes any attached waiter.
    fn finish(&self) {
        let done = {
            let mut phase = lock(&self.phase);
            match mem::replace(&mut *phase, CleanupPhase::Done) {
                CleanupPhase::Unregistering(done) => done,
                other => {
                    *phase = other;
                    None
                }
            }
        };
        if let Some(done) = done {
            let _ = done.send(());
        }
    }
}

struct RegistryState {
    /// The engine accepts calls from outside `on_destroyed`.
    alive: bool,
    /// Textures registered with the engine whose `api.unregister` has not been called yet.
    registered: Vec<(i64, Arc<Cleanup>)>,
}

/// What textures and notifiers share with the registry.
struct State {
    api: &'static Api,
    registrar: PluginRegistrar,
    textures: TextureRegistrar,
    /// Guards calls into the engine and tracks registered textures until `on_destroyed` takes
    /// them over. The engine does not call back into us under it except for a synchronous
    /// `on_unregistered`, which only touches [`Cleanup::phase`] (never this lock).
    registry: Mutex<RegistryState>,
    /// The adapter Flutter renders on, once known.
    adapter_luid: Mutex<Option<(u32, i32)>>,
}

// SAFETY: the registrar pointers are only handed back to the engine, whose functions take them
// from any thread (as documented in `flutter_texture_registrar.h`); `registry` guards their use
// against the engine's destruction.
unsafe impl Send for State {}
// SAFETY: as above.
unsafe impl Sync for State {}

impl State {
    /// The adapter the engine renders on, from the engine (a new reference to it is released
    /// again here). Called with the engine alive, on the thread that attached for the first time.
    fn query_adapter(&self) -> Option<(u32, i32)> {
        let mut adapter: *mut c_void = ptr::null_mut();
        // SAFETY: the registrar is alive (the caller holds `registry`); `adapter` is writable.
        let found = unsafe { (self.api.get_graphics_adapter)(self.registrar, &mut adapter) };
        if !found || adapter.is_null() {
            return None;
        }
        // SAFETY: the engine returned a new reference, which we own and release on drop.
        let adapter = unsafe { IDXGIAdapter::from_raw(adapter) };
        // SAFETY: a plain call on a live adapter.
        let desc = unsafe { adapter.GetDesc() }.ok()?;
        Some((desc.AdapterLuid.LowPart, desc.AdapterLuid.HighPart))
    }

    fn mark_frame_available(&self, id: i64) {
        let registry = lock(&self.registry);
        if registry.alive {
            // SAFETY: the engine is alive while `registry` is held.
            unsafe { (self.api.mark_frame_available)(self.textures, id) };
        }
    }

    /// Marks the registry gone and unregisters every texture that is still registered while the
    /// registrar is still live inside `FlutterWindowsEngine::Stop`.
    fn unregister_on_destroy(&self) {
        let pending: Vec<(i64, Unregistered)> = {
            let mut registry = lock(&self.registry);
            if !registry.alive {
                return;
            }
            registry.alive = false;
            info!("The Flutter engine is gone; its textures are detached");
            mem::take(&mut registry.registered)
                .into_iter()
                .filter_map(|(id, cleanup)| {
                    let release = cleanup.begin_unregister(None)?;
                    Some((id, Unregistered { release, cleanup }))
                })
                .collect()
        };
        // `self.registry` is now not alive so no other thread enters the registrar, while the
        // engine's texture registrar stays valid until this destruction handler returns.
        for (id, unregistered) in pending {
            let context = Box::into_raw(Box::new(unregistered));
            // SAFETY: called on the platform thread inside `FlutterWindowsEngine::Stop` before
            // `embedder_api_.Shutdown`; `on_unregistered` takes the box back once and does not
            // lock `self.registry`.
            unsafe {
                (self.api.unregister)(self.textures, id, Some(on_unregistered), context.cast());
            }
        }
    }
}

/// The destruction handler: marks the registry gone so later calls skip the engine, and
/// unregisters every texture still registered while the registrar is still live.
unsafe extern "C" fn on_destroyed(registrar: PluginRegistrar) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let mut detached = Vec::new();
        {
            let mut live = lock(&LIVE);
            live.retain(|(address, state)| {
                if *address != registrar as usize {
                    return true;
                }
                if let Some(state) = state.upgrade() {
                    detached.push(state);
                }
                false
            });
        }
        for state in detached {
            state.unregister_on_destroy();
        }
    }));
}

/// The engine's texture registrar.
pub(crate) struct Registry(Arc<State>);

impl Registry {
    /// # Safety
    ///
    /// The handle must be a live `FlutterDesktopPluginRegistrarRef`.
    pub(crate) unsafe fn new(handle: PlatformHandle) -> Result<Self> {
        let PlatformHandle::PluginRegistrar(registrar) = handle;
        let api = api()?;
        // SAFETY: the caller guarantees a live registrar.
        unsafe { Self::with_api(registrar, api) }
    }

    /// # Safety
    ///
    /// `registrar` must be a live `FlutterDesktopPluginRegistrarRef` for `api`.
    unsafe fn with_api(registrar: NonNull<c_void>, api: &'static Api) -> Result<Self> {
        // SAFETY: the caller guarantees a live registrar.
        let textures = unsafe { (api.get_texture_registrar)(registrar.as_ptr()) };
        if textures.is_null() {
            return Err(TextureError::InvalidHandle);
        }
        let state = Arc::new(State {
            api,
            registrar: registrar.as_ptr(),
            textures,
            registry: Mutex::new(RegistryState {
                alive: true,
                registered: Vec::new(),
            }),
            adapter_luid: Mutex::new(None),
        });
        *lock(&state.adapter_luid) = state.query_adapter();
        lock(&LIVE).push((registrar.as_ptr() as usize, Arc::downgrade(&state)));
        // SAFETY: the registrar is alive; the handler is a plain function.
        unsafe { (api.set_destruction_handler)(registrar.as_ptr(), Some(on_destroyed)) };
        Ok(Self(state))
    }

    /// The adapter the engine renders on. Asked again until the engine knows it (the first
    /// frame may come after the runner attached).
    pub(crate) fn adapter_luid(&self) -> Option<(u32, i32)> {
        let state = &self.0;
        let registry = lock(&state.registry);
        if !registry.alive {
            return None;
        }
        let mut known = lock(&state.adapter_luid);
        if known.is_none() {
            *known = state.query_adapter();
        }
        *known
    }

    /// Only Linux tells which GPU the engine renders on by its UUIDs.
    pub(crate) async fn device_uuids(&self) -> Option<DeviceUuids> {
        None
    }
}

/// A texture as the registrar knows it.
pub(crate) struct Registered {
    state: Arc<State>,
    id: i64,
    /// Tracks release of what the engine's callbacks used, once the engine can no longer call
    /// them.
    cleanup: Arc<Cleanup>,
}

/// What the engine's unregistration callback gets.
struct Unregistered {
    release: Box<dyn FnOnce() + Send>,
    cleanup: Arc<Cleanup>,
}

impl Unregistered {
    fn finish(self) {
        let panicked = catch_unwind(AssertUnwindSafe(self.release)).is_err();
        self.cleanup.finish();
        if panicked {
            error!("Unregistering a Flutter texture panicked");
        }
    }
}

/// The engine removed the texture: its callbacks will not run again.
unsafe extern "C" fn on_unregistered(context: *mut c_void) {
    // SAFETY: `context` is the box leaked for `api.unregister`, called once.
    let unregistered = unsafe { Box::from_raw(context.cast::<Unregistered>()) };
    unregistered.finish();
}

impl Registered {
    pub(crate) fn id(&self) -> i64 {
        self.id
    }

    pub(crate) fn notifier(&self) -> FrameNotifier {
        let state = Arc::clone(&self.state);
        let id = self.id;
        // Calls from any thread are fine here, so a notice is sent from the caller's.
        FrameNotifier::new(|task| task(), move || state.mark_frame_available(id))
    }

    /// Unregister and wait until the engine let go of the texture (its raster thread ran the
    /// unregistration callback).
    pub(crate) async fn unregister(self) {
        let (sender, receiver) = oneshot::channel();
        self.unregister_with(Some(sender));
        // An error is the sender dropped: the engine never ran the callback.
        let _ = receiver.await;
    }

    pub(crate) fn unregister_later(self) {
        self.unregister_with(None);
    }

    fn unregister_with(self, done: Option<oneshot::Sender<()>>) {
        let Self { state, id, cleanup } = self;
        let mut registry = lock(&state.registry);
        if registry.alive {
            if let Some(pos) = registry
                .registered
                .iter()
                .position(|(_, entry)| Arc::ptr_eq(entry, &cleanup))
            {
                registry.registered.remove(pos);
            }
            let Some(release) = cleanup.begin_unregister(done) else {
                return;
            };
            let context = Box::into_raw(Box::new(Unregistered { release, cleanup }));
            // SAFETY: the engine is alive while `registry` is held; `on_unregistered` takes the
            // box back once, and may run right here without touching `state.registry`.
            unsafe {
                (state.api.unregister)(state.textures, id, Some(on_unregistered), context.cast());
            }
            return;
        }
        drop(registry);
        // `on_destroyed` already submitted `api.unregister` while the registrar was still live.
        cleanup.wait_for_unregistered(done);
    }
}

impl State {
    /// Register a texture whose callbacks get `raster` as their user data. `info` makes the
    /// registration of the pointer to it; `release` runs once the engine can no longer call it.
    fn register_raster<T: Send + Sync + 'static>(
        self: &Arc<Self>,
        raster: Arc<T>,
        info: impl FnOnce(*mut c_void) -> TextureInfo,
        release: fn(&T),
    ) -> Result<Registered> {
        let mut registry = lock(&self.registry);
        if !registry.alive {
            return Err(TextureError::NotAttached);
        }
        // The engine's reference to the texture, taken back once it is unregistered.
        let user_data = Arc::into_raw(Arc::clone(&raster));
        let info = info(user_data.cast_mut().cast());
        // SAFETY: the engine is alive while `registry` is held; `info` is valid for the call.
        let id = unsafe { (self.api.register)(self.textures, &info) };
        let user_data = user_data as usize;
        let release = move || {
            release(&raster);
            // SAFETY: the reference `Arc::into_raw` made above, given up once.
            drop(unsafe { Arc::from_raw(user_data as *const T) });
        };
        if id < 0 {
            drop(registry);
            // Never registered: nothing calls the callbacks.
            release();
            return Err(TextureError::Frame(
                "the engine did not register the texture (it has no ANGLE, or the texture was refused)"
                    .into(),
            ));
        }
        let cleanup = Arc::new(Cleanup::new(Box::new(release)));
        registry.registered.push((id, Arc::clone(&cleanup)));
        drop(registry);
        Ok(Registered {
            state: Arc::clone(self),
            id,
            cleanup,
        })
    }
}

pub(crate) async fn register(
    registry: Arc<Registry>,
    source: Arc<dyn FrameSource>,
    kind: Kind,
) -> Result<Registered> {
    let state = &registry.0;
    match kind {
        Kind::Pixels => state.register_raster(
            Arc::new(raster::Pixels::new(source)),
            |user_data| TextureInfo {
                texture_type: api::PIXEL_BUFFER_TEXTURE,
                config: api::TextureConfig {
                    pixel_buffer: PixelBufferConfig {
                        callback: Some(raster::pixel_buffer),
                        user_data,
                    },
                },
            },
            |_| {},
        ),
        Kind::Dxgi => state.register_raster(
            Arc::new(raster::Gpu::new(source)),
            |user_data| TextureInfo {
                texture_type: api::GPU_SURFACE_TEXTURE,
                config: api::TextureConfig {
                    gpu_surface: GpuSurfaceConfig {
                        struct_size: size_of::<GpuSurfaceConfig>(),
                        surface_type: api::GPU_SURFACE_DXGI_SHARED_HANDLE,
                        callback: Some(raster::gpu_surface),
                        user_data,
                    },
                },
            },
            raster::Gpu::release,
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::array;
    use std::collections::HashMap;
    use std::future::Future;
    use std::pin::{Pin, pin};
    use std::slice;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::task::{Context, Poll, Waker};
    use std::thread::{self, JoinHandle};

    use super::*;
    use crate::{Acquired, Frame, PixelFormat, Pixels as Rows};

    #[derive(Clone, Copy)]
    enum Callback {
        Pixels {
            callback: unsafe extern "C" fn(usize, usize, *mut c_void) -> *const api::PixelBuffer,
            user_data: usize,
        },
        Gpu {
            callback:
                unsafe extern "C" fn(usize, usize, *mut c_void) -> *const api::GpuSurfaceDescriptor,
            user_data: usize,
        },
    }

    enum RasterTask {
        Populate {
            id: i64,
            paused: mpsc::Sender<()>,
            resume: mpsc::Receiver<bool>,
            done: mpsc::Sender<bool>,
        },
        Unregister {
            id: i64,
            callback: Option<unsafe extern "C" fn(*mut c_void)>,
            context: usize,
        },
    }

    /// Mirrors `FlutterWindowsEngine` + `FlutterWindowsTextureRegistrar`:
    /// - `PopulateTexture` looks up the texture under `textures`, releases the map lock, and calls
    ///   the callback on the single-threaded FIFO raster thread.
    /// - `UnregisterTexture` posts a raster-thread task that erases the texture and invokes
    ///   `on_unregistered`, or invokes `on_unregistered` inline if posting fails.
    /// - `Stop()` invokes plugin destruction callbacks BEFORE shutting down and draining the
    ///   raster thread.
    struct FakeEngine {
        next_id: AtomicU64,
        textures: Arc<Mutex<HashMap<i64, Callback>>>,
        destruction_handler: Mutex<Option<unsafe extern "C" fn(PluginRegistrar)>>,
        registrar_destroyed: AtomicBool,
        calls_after_destroy: AtomicUsize,
        unregister_calls: AtomicUsize,
        raster_tx: Mutex<Option<mpsc::Sender<RasterTask>>>,
        raster_thread: Mutex<Option<JoinHandle<()>>>,
    }

    struct PausedPopulate {
        resume: mpsc::Sender<bool>,
        done: mpsc::Receiver<bool>,
    }

    impl PausedPopulate {
        fn resume_and_wait(self) -> bool {
            let _ = self.resume.send(true);
            self.done.recv().unwrap_or(false)
        }
    }

    static FAKE_API: Api = Api {
        get_texture_registrar: fake_get_texture_registrar,
        register: fake_register,
        unregister: fake_unregister,
        mark_frame_available: fake_mark_frame_available,
        get_graphics_adapter: fake_get_graphics_adapter,
        set_destruction_handler: fake_set_destruction_handler,
    };

    impl FakeEngine {
        fn new() -> Box<Self> {
            let textures: Arc<Mutex<HashMap<i64, Callback>>> = Arc::default();
            let (tx, rx) = mpsc::channel::<RasterTask>();
            let raster_textures = Arc::clone(&textures);
            let raster_thread = thread::spawn(move || {
                while let Ok(task) = rx.recv() {
                    match task {
                        RasterTask::Populate {
                            id,
                            paused,
                            resume,
                            done,
                        } => {
                            let entry = lock(&raster_textures).get(&id).copied();
                            let _ = paused.send(());
                            let proceed = resume.recv().unwrap_or(false);
                            if !proceed {
                                let _ = done.send(false);
                                continue;
                            }
                            let ok = match entry {
                                Some(Callback::Pixels {
                                    callback,
                                    user_data,
                                }) => {
                                    // SAFETY: `user_data` was supplied by `register`.
                                    let buffer =
                                        unsafe { callback(2, 2, user_data as *mut c_void) };
                                    if buffer.is_null() {
                                        false
                                    } else {
                                        // SAFETY: returned by `pixel_buffer`, released once below.
                                        unsafe {
                                            let bytes = slice::from_raw_parts((*buffer).buffer, 16);
                                            let valid = bytes.len() == 16 && (*buffer).width == 2;
                                            if let Some(release) = (*buffer).release_callback {
                                                release((*buffer).release_context);
                                            }
                                            valid
                                        }
                                    }
                                }
                                Some(Callback::Gpu {
                                    callback,
                                    user_data,
                                }) => {
                                    // SAFETY: `user_data` was supplied by `register`.
                                    let descriptor =
                                        unsafe { callback(2, 2, user_data as *mut c_void) };
                                    if descriptor.is_null() {
                                        false
                                    } else {
                                        // SAFETY: returned by `gpu_surface` and valid during populate.
                                        unsafe { !(*descriptor).handle.is_null() }
                                    }
                                }
                                None => false,
                            };
                            let _ = done.send(ok);
                        }
                        RasterTask::Unregister {
                            id,
                            callback,
                            context,
                        } => {
                            lock(&raster_textures).remove(&id);
                            if let Some(callback) = callback {
                                // SAFETY: `context` was supplied by `unregister`, invoked once.
                                unsafe { callback(context as *mut c_void) };
                            }
                        }
                    }
                }
            });
            Box::new(Self {
                next_id: AtomicU64::new(1),
                textures,
                destruction_handler: Mutex::new(None),
                registrar_destroyed: AtomicBool::new(false),
                calls_after_destroy: AtomicUsize::new(0),
                unregister_calls: AtomicUsize::new(0),
                raster_tx: Mutex::new(Some(tx)),
                raster_thread: Mutex::new(Some(raster_thread)),
            })
        }

        fn registrar_ptr(&self) -> NonNull<c_void> {
            NonNull::from(self).cast()
        }

        fn attach(&self) -> Arc<Registry> {
            // SAFETY: `self` stays alive and pinned behind `Box` for the test's lifetime.
            Arc::new(unsafe { Registry::with_api(self.registrar_ptr(), &FAKE_API) }.unwrap())
        }

        fn check_live(&self) {
            if self.registrar_destroyed.load(Ordering::Acquire) {
                self.calls_after_destroy.fetch_add(1, Ordering::AcqRel);
            }
        }

        /// Enqueues a raster populate and blocks until the raster thread has obtained `user_data`
        /// and paused right before invoking the texture callback.
        fn start_paused_populate(&self, id: i64) -> PausedPopulate {
            let (paused_tx, paused_rx) = mpsc::channel();
            let (resume_tx, resume_rx) = mpsc::channel();
            let (done_tx, done_rx) = mpsc::channel();
            let tx = lock(&self.raster_tx)
                .as_ref()
                .expect("raster thread already shut down")
                .clone();
            tx.send(RasterTask::Populate {
                id,
                paused: paused_tx,
                resume: resume_rx,
                done: done_tx,
            })
            .expect("raster thread exited unexpectedly");
            paused_rx
                .recv()
                .expect("raster thread did not pause before callback");
            PausedPopulate {
                resume: resume_tx,
                done: done_rx,
            }
        }

        /// Mirrors the first half of `FlutterWindowsEngine::Stop()`: calls the plugin destruction
        /// handler BEFORE `embedder_api_.Shutdown(engine_)` tears down the raster thread.
        fn deliver_destruction_notification(&self) {
            let handler = lock(&self.destruction_handler).take();
            if let Some(handler) = handler {
                // SAFETY: `self` is the registrar passed to `with_api`.
                unsafe { handler(self.registrar_ptr().as_ptr()) };
            }
            self.registrar_destroyed.store(true, Ordering::Release);
        }

        /// Mirrors the second half of `FlutterWindowsEngine::Stop()`: drains queued raster tasks
        /// and joins the raster thread.
        fn finish_shutdown(&self) {
            drop(lock(&self.raster_tx).take());
            if let Some(thread) = lock(&self.raster_thread).take() {
                thread.join().expect("raster thread panicked");
            }
        }

        fn calls_after_destroy(&self) -> usize {
            self.calls_after_destroy.load(Ordering::Acquire)
        }

        fn unregister_calls(&self) -> usize {
            self.unregister_calls.load(Ordering::Acquire)
        }
    }

    impl Drop for FakeEngine {
        fn drop(&mut self) {
            self.finish_shutdown();
        }
    }

    unsafe extern "C" fn fake_get_texture_registrar(
        registrar: PluginRegistrar,
    ) -> TextureRegistrar {
        // SAFETY: `registrar` is a live `&FakeEngine`.
        let engine = unsafe { &*registrar.cast::<FakeEngine>() };
        engine.check_live();
        registrar
    }

    unsafe extern "C" fn fake_register(
        textures: TextureRegistrar,
        info: *const TextureInfo,
    ) -> i64 {
        // SAFETY: `textures` is a live `&FakeEngine`, `info` is valid for the call.
        let engine = unsafe { &*textures.cast::<FakeEngine>() };
        engine.check_live();
        let info = unsafe { &*info };
        let entry = match info.texture_type {
            api::PIXEL_BUFFER_TEXTURE => {
                // SAFETY: `texture_type` selects `pixel_buffer`.
                let cfg = unsafe { info.config.pixel_buffer };
                Callback::Pixels {
                    callback: cfg.callback.unwrap(),
                    user_data: cfg.user_data as usize,
                }
            }
            api::GPU_SURFACE_TEXTURE => {
                // SAFETY: `texture_type` selects `gpu_surface`.
                let cfg = unsafe { info.config.gpu_surface };
                Callback::Gpu {
                    callback: cfg.callback.unwrap(),
                    user_data: cfg.user_data as usize,
                }
            }
            _ => return -1,
        };
        let id = engine.next_id.fetch_add(1, Ordering::Relaxed) as i64;
        lock(&engine.textures).insert(id, entry);
        id
    }

    unsafe extern "C" fn fake_unregister(
        textures: TextureRegistrar,
        id: i64,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        context: *mut c_void,
    ) {
        // SAFETY: `textures` is a live `&FakeEngine`.
        let engine = unsafe { &*textures.cast::<FakeEngine>() };
        engine.check_live();
        engine.unregister_calls.fetch_add(1, Ordering::AcqRel);
        let posted = lock(&engine.raster_tx)
            .as_ref()
            .and_then(|tx| {
                tx.send(RasterTask::Unregister {
                    id,
                    callback,
                    context: context as usize,
                })
                .ok()
            })
            .is_some();
        if !posted && let Some(callback) = callback {
            // SAFETY: mirrors `if (!posted && callback) callback();` in Flutter's registrar.
            unsafe { callback(context) };
        }
    }

    unsafe extern "C" fn fake_mark_frame_available(textures: TextureRegistrar, _id: i64) -> bool {
        // SAFETY: `textures` is a live `&FakeEngine`.
        let engine = unsafe { &*textures.cast::<FakeEngine>() };
        engine.check_live();
        true
    }

    unsafe extern "C" fn fake_get_graphics_adapter(
        registrar: PluginRegistrar,
        _adapter: *mut *mut c_void,
    ) -> bool {
        // SAFETY: `registrar` is a live `&FakeEngine`.
        let engine = unsafe { &*registrar.cast::<FakeEngine>() };
        engine.check_live();
        false
    }

    unsafe extern "C" fn fake_set_destruction_handler(
        registrar: PluginRegistrar,
        handler: Option<unsafe extern "C" fn(PluginRegistrar)>,
    ) {
        // SAFETY: `registrar` is a live `&FakeEngine`.
        let engine = unsafe { &*registrar.cast::<FakeEngine>() };
        engine.check_live();
        *lock(&engine.destruction_handler) = handler;
    }

    struct TrackingSource {
        dxgi: bool,
        next_frame: AtomicU64,
        rows: [u8; 16],
        frames_held: Arc<AtomicUsize>,
        source_drops: Arc<AtomicUsize>,
    }

    struct FrameKeep(Arc<AtomicUsize>);

    impl FrameKeep {
        fn new(held: &Arc<AtomicUsize>) -> Box<Self> {
            held.fetch_add(1, Ordering::AcqRel);
            Box::new(Self(Arc::clone(held)))
        }
    }

    impl Drop for FrameKeep {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }

    impl Drop for TrackingSource {
        fn drop(&mut self) {
            self.source_drops.fetch_add(1, Ordering::AcqRel);
        }
    }

    impl FrameSource for TrackingSource {
        fn acquire(&self) -> Option<Acquired> {
            let id = self.next_frame.fetch_add(1, Ordering::AcqRel);
            let frame = if self.dxgi {
                Frame::Dxgi {
                    handle: (id as usize * 16) as *mut c_void,
                    width: 2,
                    height: 2,
                }
            } else {
                // SAFETY: `rows` lives inside `self`, which stays alive while the texture does.
                Frame::Pixels(unsafe { Rows::new(self.rows.as_ptr(), 2, 2, 8, PixelFormat::Rgba8) })
            };
            Some(Acquired {
                id,
                frame,
                keep: FrameKeep::new(&self.frames_held),
            })
        }
    }

    fn tracking_source(dxgi: bool) -> (Arc<TrackingSource>, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let frames_held = Arc::new(AtomicUsize::new(0));
        let source_drops = Arc::new(AtomicUsize::new(0));
        let source = Arc::new(TrackingSource {
            dxgi,
            next_frame: AtomicU64::new(1),
            rows: array::from_fn(|i| i as u8),
            frames_held: Arc::clone(&frames_held),
            source_drops: Arc::clone(&source_drops),
        });
        (source, frames_held, source_drops)
    }

    fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
        let mut cx = Context::from_waker(Waker::noop());
        future.poll(&mut cx)
    }

    #[test]
    fn pixel_callback_data_stays_alive_until_raster_finishes_during_shutdown() {
        let engine = FakeEngine::new();
        let registry = engine.attach();
        let (source, frames_held, source_drops) = tracking_source(false);
        let registered =
            pollster::block_on(register(Arc::clone(&registry), source, Kind::Pixels)).unwrap();
        let id = registered.id();

        // Pause the raster thread after obtaining `user_data` and before borrowing it.
        let paused = engine.start_paused_populate(id);

        // Engine shutdown delivers plugin destruction notification before raster teardown.
        engine.deliver_destruction_notification();

        // Cleanup runs while the raster callback is still paused before borrowing `user_data`.
        registered.unregister_later();

        assert_eq!(
            source_drops.load(Ordering::Acquire),
            0,
            "pixel callback data was released while a raster callback still held user_data"
        );

        // The paused raster callback now borrows `user_data` and finishes.
        assert!(paused.resume_and_wait());
        engine.finish_shutdown();

        assert_eq!(source_drops.load(Ordering::Acquire), 1);
        assert_eq!(frames_held.load(Ordering::Acquire), 0);
        assert_eq!(engine.calls_after_destroy(), 0);
    }

    #[test]
    fn gpu_callback_data_stays_alive_until_raster_finishes_during_shutdown() {
        let engine = FakeEngine::new();
        let registry = engine.attach();
        let (source, frames_held, source_drops) = tracking_source(true);
        let registered =
            pollster::block_on(register(Arc::clone(&registry), source, Kind::Dxgi)).unwrap();
        let id = registered.id();

        // Populate one frame first so `Gpu` is holding a live shared-handle frame.
        assert!(engine.start_paused_populate(id).resume_and_wait());
        assert_eq!(frames_held.load(Ordering::Acquire), 1);

        // Pause a second raster callback after obtaining `user_data` and before borrowing it.
        let paused = engine.start_paused_populate(id);

        engine.deliver_destruction_notification();
        registered.unregister_later();

        assert_eq!(
            source_drops.load(Ordering::Acquire),
            0,
            "GPU callback data was released while a raster callback still held user_data"
        );
        assert_eq!(
            frames_held.load(Ordering::Acquire),
            1,
            "held GPU frame was released while a raster callback still held user_data"
        );

        assert!(paused.resume_and_wait());
        engine.finish_shutdown();

        assert_eq!(source_drops.load(Ordering::Acquire), 1);
        assert_eq!(frames_held.load(Ordering::Acquire), 0);
        assert_eq!(engine.calls_after_destroy(), 0);
    }

    #[test]
    fn async_unregister_during_shutdown_waits_for_raster_and_releases_once() {
        for (kind, dxgi) in [(Kind::Pixels, false), (Kind::Dxgi, true)] {
            let engine = FakeEngine::new();
            let registry = engine.attach();
            let (source, frames_held, source_drops) = tracking_source(dxgi);
            let registered =
                pollster::block_on(register(Arc::clone(&registry), source, kind)).unwrap();
            let id = registered.id();

            if dxgi {
                assert!(engine.start_paused_populate(id).resume_and_wait());
                assert_eq!(frames_held.load(Ordering::Acquire), 1);
            }

            let paused = engine.start_paused_populate(id);
            engine.deliver_destruction_notification();

            let mut unregister = pin!(registered.unregister());
            assert_eq!(
                poll_once(unregister.as_mut()),
                Poll::Pending,
                "async unregister completed before raster use ended ({kind:?})"
            );
            assert_eq!(
                source_drops.load(Ordering::Acquire),
                0,
                "callback data released before raster callback finished ({kind:?})"
            );

            assert!(paused.resume_and_wait());
            engine.finish_shutdown();

            pollster::block_on(unregister);
            assert_eq!(source_drops.load(Ordering::Acquire), 1);
            assert_eq!(frames_held.load(Ordering::Acquire), 0);
            assert_eq!(engine.calls_after_destroy(), 0);
        }
    }

    #[test]
    fn unregister_after_shutdown_completed_resolves_once_without_touching_registrar() {
        for (kind, dxgi) in [(Kind::Pixels, false), (Kind::Dxgi, true)] {
            let engine = FakeEngine::new();
            let registry = engine.attach();
            let (source, frames_held, source_drops) = tracking_source(dxgi);
            let registered =
                pollster::block_on(register(Arc::clone(&registry), source, kind)).unwrap();
            let id = registered.id();

            assert!(engine.start_paused_populate(id).resume_and_wait());
            engine.deliver_destruction_notification();
            engine.finish_shutdown();

            assert_eq!(source_drops.load(Ordering::Acquire), 1);
            assert_eq!(frames_held.load(Ordering::Acquire), 0);

            pollster::block_on(registered.unregister());
            assert_eq!(source_drops.load(Ordering::Acquire), 1);
            assert_eq!(engine.calls_after_destroy(), 0);
        }
    }

    #[test]
    fn ordinary_unregistration_before_shutdown_releases_once() {
        for (kind, dxgi) in [(Kind::Pixels, false), (Kind::Dxgi, true)] {
            let engine = FakeEngine::new();
            let registry = engine.attach();
            let (source, frames_held, source_drops) = tracking_source(dxgi);
            let registered =
                pollster::block_on(register(Arc::clone(&registry), source, kind)).unwrap();
            let id = registered.id();

            if dxgi {
                assert!(engine.start_paused_populate(id).resume_and_wait());
                assert_eq!(frames_held.load(Ordering::Acquire), 1);
            }

            let paused = engine.start_paused_populate(id);
            let mut unregister = pin!(registered.unregister());
            assert_eq!(poll_once(unregister.as_mut()), Poll::Pending);
            assert_eq!(source_drops.load(Ordering::Acquire), 0);
            assert_eq!(engine.unregister_calls(), 1);

            assert!(paused.resume_and_wait());
            pollster::block_on(unregister);
            assert_eq!(source_drops.load(Ordering::Acquire), 1);
            assert_eq!(frames_held.load(Ordering::Acquire), 0);

            // Shutting down afterwards must not unregister or release a second time.
            engine.deliver_destruction_notification();
            engine.finish_shutdown();
            assert_eq!(engine.unregister_calls(), 1);
            assert_eq!(source_drops.load(Ordering::Acquire), 1);
            assert_eq!(engine.calls_after_destroy(), 0);
        }
    }

    #[test]
    fn in_flight_ordinary_unregistration_survives_overlapping_shutdown() {
        let engine = FakeEngine::new();
        let registry = engine.attach();
        let (source, frames_held, source_drops) = tracking_source(true);
        let registered =
            pollster::block_on(register(Arc::clone(&registry), source, Kind::Dxgi)).unwrap();
        let id = registered.id();

        assert!(engine.start_paused_populate(id).resume_and_wait());
        let paused = engine.start_paused_populate(id);

        // Start ordinary unregistration while engine is alive and raster callback is paused.
        let mut unregister = pin!(registered.unregister());
        assert_eq!(poll_once(unregister.as_mut()), Poll::Pending);
        assert_eq!(engine.unregister_calls(), 1);

        // Destruction arrives before the paused callback and queued unregistration run.
        engine.deliver_destruction_notification();
        assert_eq!(engine.unregister_calls(), 1);
        assert_eq!(source_drops.load(Ordering::Acquire), 0);
        assert_eq!(frames_held.load(Ordering::Acquire), 1);

        assert!(paused.resume_and_wait());
        engine.finish_shutdown();
        pollster::block_on(unregister);

        assert_eq!(source_drops.load(Ordering::Acquire), 1);
        assert_eq!(frames_held.load(Ordering::Acquire), 0);
        assert_eq!(engine.calls_after_destroy(), 0);
    }

    #[test]
    fn calls_after_destruction_do_not_touch_registrar() {
        let engine = FakeEngine::new();
        let registry = engine.attach();
        let (source, _, _) = tracking_source(false);
        let registered =
            pollster::block_on(register(Arc::clone(&registry), source, Kind::Pixels)).unwrap();
        let notifier = registered.notifier();

        engine.deliver_destruction_notification();
        engine.finish_shutdown();

        notifier.mark_frame_available();
        assert!(registry.adapter_luid().is_none());
        let (source2, _, _) = tracking_source(false);
        assert_eq!(
            pollster::block_on(register(Arc::clone(&registry), source2, Kind::Pixels)).err(),
            Some(TextureError::NotAttached)
        );
        registered.unregister_later();

        assert_eq!(engine.calls_after_destroy(), 0);
    }

    #[test]
    fn inline_unregistered_callback_does_not_deadlock_on_live_or_destroy_path() {
        // Live path: engine cannot post to raster thread and invokes `on_unregistered` inline.
        let engine = FakeEngine::new();
        let registry = engine.attach();
        let (source, frames_held, source_drops) = tracking_source(true);
        let registered =
            pollster::block_on(register(Arc::clone(&registry), source, Kind::Dxgi)).unwrap();
        assert!(
            engine
                .start_paused_populate(registered.id())
                .resume_and_wait()
        );
        // Stop the raster thread before unregistering so `fake_unregister` takes the `!posted`
        // inline-callback branch.
        engine.finish_shutdown();
        pollster::block_on(registered.unregister());
        assert_eq!(source_drops.load(Ordering::Acquire), 1);
        assert_eq!(frames_held.load(Ordering::Acquire), 0);

        // Destroy path: same inline-callback branch inside `on_destroyed`.
        let engine = FakeEngine::new();
        let registry = engine.attach();
        let (source, frames_held, source_drops) = tracking_source(false);
        let registered =
            pollster::block_on(register(Arc::clone(&registry), source, Kind::Pixels)).unwrap();
        engine.finish_shutdown();
        engine.deliver_destruction_notification();
        assert_eq!(source_drops.load(Ordering::Acquire), 1);
        assert_eq!(frames_held.load(Ordering::Acquire), 0);
        pollster::block_on(registered.unregister());
        assert_eq!(source_drops.load(Ordering::Acquire), 1);
        assert_eq!(engine.calls_after_destroy(), 0);
    }
}
