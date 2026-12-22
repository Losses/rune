//! C ABI entry points for host platform GL texture plugins (such as Linux
//! `FlTextureGL` in `packages/rune_gl_texture`).

use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::ptr;

use log::error;
use visualizer::DeviceTier;

use crate::renderer::{ActiveScene, GlVisualizerRenderer, RenderFrameOutcome};
use crate::warmup::WarmupProgress;

/// Function pointer type matching `eglGetProcAddress` / `glXGetProcAddress`.
pub type GetProcAddrFn = unsafe extern "C" fn(*const c_char) -> *const c_void;

/// Opaque FFI handle owning a [`GlVisualizerRenderer`] instance.
pub struct RuneGlRenderer {
    inner: GlVisualizerRenderer,
    gl: Option<(usize, glow::Context)>,
}

impl RuneGlRenderer {
    unsafe fn get_or_init_gl(
        &mut self,
        loader: GetProcAddrFn,
    ) -> (&mut GlVisualizerRenderer, &glow::Context) {
        let loader_key = loader as usize;
        let needs_init = !matches!(self.gl, Some((k, _)) if k == loader_key);
        if needs_init {
            let ctx = unsafe { create_glow_context(loader) };
            self.gl = Some((loader_key, ctx));
        }
        let (_, ref gl) = *self.gl.as_ref().expect("gl context initialized");
        (&mut self.inner, gl)
    }
}

unsafe fn cstr_to_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let s = unsafe { CStr::from_ptr(ptr) }.to_str().ok()?;
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

unsafe fn create_glow_context(get_proc_addr: GetProcAddrFn) -> glow::Context {
    unsafe {
        glow::Context::from_loader_function(|name| {
            let Ok(c_name) = CString::new(name) else {
                return ptr::null();
            };
            get_proc_addr(c_name.as_ptr())
        })
    }
}

/// Allocate a new native GL visualizer renderer handle.
///
/// `shader_dir` points to the directory containing `*.frag` / `*.glsl` files.
/// `asset_dir` points to the `assets/visualizer` directory.
/// `cache_dir` is optional (may be null or empty) and stores compiled program binaries.
///
/// # Safety
/// All non-null string pointers must be valid NUL-terminated UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_create(
    shader_dir: *const c_char,
    asset_dir: *const c_char,
    cache_dir: *const c_char,
) -> *mut RuneGlRenderer {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let shader_path = unsafe { cstr_to_string(shader_dir) }
            .map(PathBuf::from)
            .unwrap_or_default();
        let asset_path = unsafe { cstr_to_string(asset_dir) }
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("assets/visualizer"));
        let cache_path = unsafe { cstr_to_string(cache_dir) }.map(PathBuf::from);

        let renderer = GlVisualizerRenderer::new(shader_path, asset_path, cache_path);
        crate::state::increment_active_renderers();
        Box::into_raw(Box::new(RuneGlRenderer {
            inner: renderer,
            gl: None,
        }))
    }));

    match result {
        Ok(handle) => handle,
        Err(_) => {
            error!("rune_gl_create panicked");
            ptr::null_mut()
        }
    }
}

/// Release GPU resources (if a proc loader is provided and a GL context is current)
/// and free the renderer handle.
///
/// # Safety
/// `ctx` must be null or a pointer previously returned by [`rune_gl_create`], and
/// must not be used again after this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_destroy(
    ctx: *mut RuneGlRenderer,
    get_proc_addr: Option<GetProcAddrFn>,
) {
    if ctx.is_null() {
        return;
    }
    crate::state::decrement_active_renderers();
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let mut boxed = unsafe { Box::from_raw(ctx) };
        if let Some(loader) = get_proc_addr {
            let loader_key = loader as usize;
            if let Some((cached_key, cached_gl)) = boxed.gl.take()
                && cached_key == loader_key
            {
                unsafe { boxed.inner.destroy(&cached_gl) };
            } else {
                let gl = unsafe { create_glow_context(loader) };
                unsafe { boxed.inner.destroy(&gl) };
            }
        }
    }));
}

/// Select the active visualizer scene by identifier (for example `"growth"` or `"validation"`).
/// Returns `0` on success, non-zero on invalid arguments or unsupported scene IDs.
///
/// # Safety
/// `ctx` must be a valid renderer handle and `scene_id` a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_set_scene(
    ctx: *mut RuneGlRenderer,
    scene_id: *const c_char,
) -> i32 {
    if ctx.is_null() || scene_id.is_null() {
        return -1;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let Some(name) = (unsafe { cstr_to_string(scene_id) }) else {
            return -2;
        };
        let renderer = unsafe { &mut (*ctx).inner };
        match renderer.set_scene(&name) {
            Ok(()) => 0,
            Err(err) => {
                error!("rune_gl_set_scene failed: {err:#}");
                -3
            }
        }
    }));
    result.unwrap_or(-99)
}

/// Bitflag for [`rune_gl_render_to_surface`]: flip `FlutterFragCoord().y` on
/// the final pass so OpenGL ES FBO `0` renders top-left aligned into a D3D11
/// shared texture (ANGLE D3D11 `EGL_D3D_TEXTURE_2D_SHARE_HANDLE_ANGLE`).
pub const RUNE_GL_SURFACE_FLAG_FLIP_Y: u32 = 1 << 0;

/// Return code for `rune_gl_render*`: T0 AB-frame Phase A completed offscreen
/// scene rendering and flushed; host must NOT present or swap on this VSync.
pub const RUNE_GL_RENDER_DEFERRED: i32 = 0;

/// Return code for `rune_gl_render*`: frame completed and written to the target
/// texture/surface/FBO; host should present / swap (`markTextureFrameAvailable`).
pub const RUNE_GL_RENDER_PRESENTED: i32 = 1;

fn encode_render_outcome(
    outcome: anyhow::Result<RenderFrameOutcome>,
    out_texture_id: Option<&mut u32>,
    caller: &str,
) -> i32 {
    match outcome {
        Ok(RenderFrameOutcome::Presented { texture_id }) => {
            if let Some(slot) = out_texture_id {
                *slot = texture_id;
            }
            RUNE_GL_RENDER_PRESENTED
        }
        Ok(RenderFrameOutcome::DeferredPhaseA) => {
            if let Some(slot) = out_texture_id {
                *slot = 0;
            }
            RUNE_GL_RENDER_DEFERRED
        }
        Err(err) => {
            error!("{caller} failed: {err:#}");
            -3
        }
    }
}

/// Render one frame at `width x height` on the current GL context and write the
/// resulting `GL_TEXTURE_2D` name into `*out_texture_id`.
///
/// Returns `1` ([`RUNE_GL_RENDER_PRESENTED`]) when a new frame is ready to
/// present, `0` ([`RUNE_GL_RENDER_DEFERRED`]) when T0 AB-frame Phase A deferred
/// presentation to the next VSync (`*out_texture_id = 0`), or `< 0` on error.
///
/// # Safety
/// Must be called with a valid, current GL context. `ctx`, `get_proc_addr`, and
/// `out_texture_id` must all be non-null and valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_render(
    ctx: *mut RuneGlRenderer,
    width: u32,
    height: u32,
    get_proc_addr: Option<GetProcAddrFn>,
    out_texture_id: *mut u32,
) -> i32 {
    if ctx.is_null() || out_texture_id.is_null() {
        return -1;
    }
    let Some(loader) = get_proc_addr else {
        return -2;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let (renderer, gl) = unsafe { (*ctx).get_or_init_gl(loader) };
        let outcome = unsafe { renderer.render_outcome(gl, width, height) };
        let out_slot = unsafe { &mut *out_texture_id };
        encode_render_outcome(outcome, Some(out_slot), "rune_gl_render")
    }));
    result.unwrap_or(-99)
}

/// Render one frame at `width x height` directly into the currently bound
/// default framebuffer (`FBO 0`, such as an ANGLE D3D11 shared-handle Pbuffer
/// `EGLSurface`).
///
/// Pass `flags = RUNE_GL_SURFACE_FLAG_FLIP_Y` when the bound surface expects
/// top-left row 0 (e.g., Windows ANGLE D3D11 + Flutter DXGI shared handle).
/// Returns `1` ([`RUNE_GL_RENDER_PRESENTED`]) when a new frame is ready to
/// present, `0` ([`RUNE_GL_RENDER_DEFERRED`]) when T0 AB-frame Phase A deferred
/// presentation to the next VSync, or `< 0` on error.
///
/// # Safety
/// Must be called with a valid, current GL context and a bound target surface.
/// `ctx` and `get_proc_addr` must be non-null and valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_render_to_surface(
    ctx: *mut RuneGlRenderer,
    width: u32,
    height: u32,
    flags: u32,
    get_proc_addr: Option<GetProcAddrFn>,
) -> i32 {
    if ctx.is_null() {
        return -1;
    }
    let Some(loader) = get_proc_addr else {
        return -2;
    };
    let flip_y = (flags & RUNE_GL_SURFACE_FLAG_FLIP_Y) != 0;
    let result = catch_unwind(AssertUnwindSafe(|| {
        let (renderer, gl) = unsafe { (*ctx).get_or_init_gl(loader) };
        let outcome = unsafe { renderer.render_to_surface_outcome(gl, width, height, flip_y) };
        encode_render_outcome(outcome, None, "rune_gl_render_to_surface")
    }));
    result.unwrap_or(-99)
}

/// Render one frame at `width x height` directly into a caller-owned
/// framebuffer object (`fbo_id`, where `0` targets the default framebuffer).
///
/// Used by macOS CGL `IOSurface`-backed `GL_TEXTURE_RECTANGLE` FBOs where the
/// host owns the output FBO and flushes it for zero-copy `CVPixelBuffer`
/// presentation. Pass `flags = 0` when OpenGL row 0 (`gl_FragCoord.y = 0.5`)
/// maps directly to top-of-screen in the consumer (true for `CGLTexImageIOSurface2D`
/// sampled by CoreVideo/Metal), or `RUNE_GL_SURFACE_FLAG_FLIP_Y` to flip Y.
/// Returns `1` ([`RUNE_GL_RENDER_PRESENTED`]) when a new frame is ready to
/// present, `0` ([`RUNE_GL_RENDER_DEFERRED`]) when T0 AB-frame Phase A deferred
/// presentation to the next VSync, or `< 0` on error.
///
/// # Safety
/// Must be called with a valid, current GL context and a complete framebuffer
/// object `fbo_id` (or `0` for the default framebuffer). `ctx` and
/// `get_proc_addr` must be non-null and valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_render_to_fbo(
    ctx: *mut RuneGlRenderer,
    fbo_id: u32,
    width: u32,
    height: u32,
    flags: u32,
    get_proc_addr: Option<GetProcAddrFn>,
) -> i32 {
    if ctx.is_null() {
        return -1;
    }
    let Some(loader) = get_proc_addr else {
        return -2;
    };
    let flip_y = (flags & RUNE_GL_SURFACE_FLAG_FLIP_Y) != 0;
    let result = catch_unwind(AssertUnwindSafe(|| {
        let (renderer, gl) = unsafe { (*ctx).get_or_init_gl(loader) };
        let outcome = unsafe { renderer.render_to_fbo_outcome(gl, fbo_id, width, height, flip_y) };
        encode_render_outcome(outcome, None, "rune_gl_render_to_fbo")
    }));
    result.unwrap_or(-99)
}

/// C-compatible foreground shader warmup progress snapshot.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RuneGlWarmupProgress {
    pub completed_steps: u32,
    pub total_steps: u32,
    /// Weighted progress in `0.0..=1.0`.
    pub progress: f32,
    /// Calibrated remaining seconds, or `-1.0` when not yet calibrated.
    pub eta_seconds: f32,
    /// Stable scene index (`0..=9`), or `-1` when warmup is complete.
    pub current_scene_id: i32,
    /// `1` when all warmup steps are complete, `0` otherwise.
    pub is_complete: u8,
}

fn scene_to_ffi_id(scene: ActiveScene) -> i32 {
    match scene {
        ActiveScene::Validation => 0,
        ActiveScene::Growth => 1,
        ActiveScene::Armillary => 2,
        ActiveScene::Bellamy => 3,
        ActiveScene::CrtWall => 4,
        ActiveScene::EmojiTunnel => 5,
        ActiveScene::Meadow => 6,
        ActiveScene::NeonStreet => 7,
        ActiveScene::Paperclip => 8,
        ActiveScene::ToriiSea => 9,
        ActiveScene::Lyrics => 10,
    }
}

fn tier_from_ffi(tier: u32) -> Option<DeviceTier> {
    match tier {
        0 => Some(DeviceTier::T0),
        1 => Some(DeviceTier::T1),
        2 => Some(DeviceTier::T2),
        3 => Some(DeviceTier::T3),
        _ => None,
    }
}

fn to_ffi_warmup_progress(progress: WarmupProgress) -> RuneGlWarmupProgress {
    RuneGlWarmupProgress {
        completed_steps: progress.completed_steps as u32,
        total_steps: progress.total_steps as u32,
        progress: progress.progress,
        eta_seconds: progress.eta_seconds.unwrap_or(-1.0),
        current_scene_id: progress.current_scene.map(scene_to_ffi_id).unwrap_or(-1),
        is_complete: u8::from(progress.is_complete),
    }
}

/// Begin a stepped foreground shader warmup session for `tier` (`0 = T0`,
/// `1 = T1`, `2 = T2`, `3 = T3`).
///
/// Writes initial progress into `*out_progress` if non-null.
/// Returns `0` on success, `-1` if `ctx` is null, `-2` if `tier` is out of range.
///
/// # Safety
/// `ctx` must be a valid renderer handle returned by [`rune_gl_create`], and
/// `out_progress` must be null or point to writable storage for
/// [`RuneGlWarmupProgress`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_warmup_begin(
    ctx: *mut RuneGlRenderer,
    tier: u32,
    out_progress: *mut RuneGlWarmupProgress,
) -> i32 {
    if ctx.is_null() {
        return -1;
    }
    let Some(device_tier) = tier_from_ffi(tier) else {
        return -2;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let renderer = unsafe { &mut (*ctx).inner };
        let progress = renderer.begin_warmup(device_tier);
        if !out_progress.is_null() {
            unsafe { *out_progress = to_ffi_warmup_progress(progress) };
        }
        0
    }));
    result.unwrap_or(-99)
}

/// Execute one stepped foreground warmup render (`32x32` offscreen FBO) on the
/// current GL context and write updated progress into `*out_progress` if non-null.
///
/// Returns `0` on success, `-1` if `ctx` is null, `-2` if `get_proc_addr` is
/// missing, `-3` on warmup/render error.
///
/// # Safety
/// Must be called with a valid, current GL context. `ctx` and `get_proc_addr`
/// must be valid, and `out_progress` must be null or point to writable storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_warmup_step(
    ctx: *mut RuneGlRenderer,
    get_proc_addr: Option<GetProcAddrFn>,
    out_progress: *mut RuneGlWarmupProgress,
) -> i32 {
    if ctx.is_null() {
        return -1;
    }
    let Some(loader) = get_proc_addr else {
        return -2;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let (renderer, gl) = unsafe { (*ctx).get_or_init_gl(loader) };
        match unsafe { renderer.step_warmup(gl) } {
            Ok(progress) => {
                if !out_progress.is_null() {
                    unsafe { *out_progress = to_ffi_warmup_progress(progress) };
                }
                0
            }
            Err(err) => {
                error!("rune_gl_warmup_step failed: {err:#}");
                -3
            }
        }
    }));
    result.unwrap_or(-99)
}

/// Read the current foreground warmup progress without running a warmup step.
///
/// Returns `0` if a warmup session exists and `*out_progress` was populated,
/// `1` if no warmup session has been started, or `-1` if either pointer is null.
///
/// # Safety
/// `ctx` must be a valid renderer handle and `out_progress` must point to
/// writable storage for [`RuneGlWarmupProgress`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_warmup_get_progress(
    ctx: *const RuneGlRenderer,
    out_progress: *mut RuneGlWarmupProgress,
) -> i32 {
    if ctx.is_null() || out_progress.is_null() {
        return -1;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let renderer = unsafe { &(*ctx).inner };
        match renderer.warmup_progress() {
            Some(progress) => {
                unsafe { *out_progress = to_ffi_warmup_progress(progress) };
                0
            }
            None => 1,
        }
    }));
    result.unwrap_or(-99)
}

/// Queue a premultiplied RGBA8 lyric line bitmap for upload to the GPU texture
/// cache on the next render tick.
///
/// Returns `0` on success, `-1` on null/invalid pointers, `-2` on dimension or
/// buffer length mismatch, `-99` if a panic was caught.
///
/// # Safety
/// `ctx` must be a valid renderer handle returned by [`rune_gl_create`], and
/// `rgba_ptr` must be readable for `rgba_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_lyrics_upload_line(
    ctx: *mut RuneGlRenderer,
    line_id: u32,
    width: u32,
    height: u32,
    rgba_ptr: *const u8,
    rgba_len: usize,
) -> i32 {
    if ctx.is_null() || rgba_ptr.is_null() {
        return -1;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let bytes = unsafe { std::slice::from_raw_parts(rgba_ptr, rgba_len) };
        let renderer = unsafe { &mut (*ctx).inner };
        match renderer
            .lyrics_mut()
            .queue_upload_line(line_id, width, height, bytes)
        {
            Ok(()) => 0,
            Err(err) => {
                error!("rune_gl_lyrics_upload_line failed: {err:#}");
                -2
            }
        }
    }));
    result.unwrap_or(-99)
}

/// Queue removal of a cached lyric line texture from the GPU LRU cache.
///
/// Returns `0` on success, `-1` if `ctx` is null.
///
/// # Safety
/// `ctx` must be a valid renderer handle returned by [`rune_gl_create`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_lyrics_remove_line(
    ctx: *mut RuneGlRenderer,
    line_id: u32,
) -> i32 {
    if ctx.is_null() {
        return -1;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let renderer = unsafe { &mut (*ctx).inner };
        renderer.lyrics_mut().queue_remove_line(line_id);
        0
    }));
    result.unwrap_or(-99)
}

/// Clear all cached lyric line textures and reset the active lyric frame.
///
/// Returns `0` on success, `-1` if `ctx` is null.
///
/// # Safety
/// `ctx` must be a valid renderer handle returned by [`rune_gl_create`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_lyrics_clear(ctx: *mut RuneGlRenderer) -> i32 {
    if ctx.is_null() {
        return -1;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let renderer = unsafe { &mut (*ctx).inner };
        renderer.lyrics_mut().queue_clear();
        0
    }));
    result.unwrap_or(-99)
}

/// Decode and install the latest compact little-endian binary lyric frame.
///
/// Returns `0` on success, `-1` on null pointers, `-2` on malformed/truncated
/// frame packets, `-99` if a panic was caught.
///
/// # Safety
/// `ctx` must be a valid renderer handle returned by [`rune_gl_create`], and
/// `frame_ptr` must be readable for `frame_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rune_gl_lyrics_set_frame(
    ctx: *mut RuneGlRenderer,
    frame_ptr: *const u8,
    frame_len: usize,
) -> i32 {
    if ctx.is_null() || frame_ptr.is_null() {
        return -1;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let bytes = unsafe { std::slice::from_raw_parts(frame_ptr, frame_len) };
        let renderer = unsafe { &mut (*ctx).inner };
        match renderer.lyrics_mut().set_frame_bytes(bytes) {
            Ok(()) => 0,
            Err(err) => {
                error!("rune_gl_lyrics_set_frame failed: {err}");
                -2
            }
        }
    }));
    result.unwrap_or(-99)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn render_to_surface_validates_null_ctx_and_loader() {
        unsafe {
            assert_eq!(
                rune_gl_render_to_surface(ptr::null_mut(), 640, 360, 0, None),
                -1
            );

            let shader_dir = CString::new("").unwrap();
            let asset_dir = CString::new("").unwrap();
            let handle = rune_gl_create(shader_dir.as_ptr(), asset_dir.as_ptr(), ptr::null());
            assert!(!handle.is_null());

            let scene = CString::new("validation").unwrap();
            assert_eq!(rune_gl_set_scene(handle, scene.as_ptr()), 0);
            assert_eq!(
                rune_gl_render_to_surface(handle, 640, 360, RUNE_GL_SURFACE_FLAG_FLIP_Y, None),
                -2
            );

            rune_gl_destroy(handle, None);
        }
    }

    #[test]
    fn render_to_fbo_validates_null_ctx_and_loader() {
        unsafe {
            assert_eq!(
                rune_gl_render_to_fbo(ptr::null_mut(), 1, 640, 360, 0, None),
                -1
            );

            let shader_dir = CString::new("").unwrap();
            let asset_dir = CString::new("").unwrap();
            let handle = rune_gl_create(shader_dir.as_ptr(), asset_dir.as_ptr(), ptr::null());
            assert!(!handle.is_null());

            let scene = CString::new("validation").unwrap();
            assert_eq!(rune_gl_set_scene(handle, scene.as_ptr()), 0);
            assert_eq!(rune_gl_render_to_fbo(handle, 1, 640, 360, 0, None), -2);

            rune_gl_destroy(handle, None);
        }
    }

    #[test]
    fn surface_flip_flag_bit_is_nonzero_and_stable() {
        assert_eq!(RUNE_GL_SURFACE_FLAG_FLIP_Y, 1);
        assert_eq!(RUNE_GL_RENDER_DEFERRED, 0);
        assert_eq!(RUNE_GL_RENDER_PRESENTED, 1);
    }

    #[test]
    fn ffi_render_outcome_maps_deferred_phase_a_then_presented_sequence() {
        let mut tex_id = 999u32;
        let rc_phase_a = encode_render_outcome(
            Ok(RenderFrameOutcome::DeferredPhaseA),
            Some(&mut tex_id),
            "test_phase_a",
        );
        assert_eq!(rc_phase_a, RUNE_GL_RENDER_DEFERRED);
        assert_eq!(rc_phase_a, 0);
        assert_eq!(tex_id, 0);

        let rc_phase_b = encode_render_outcome(
            Ok(RenderFrameOutcome::Presented { texture_id: 42 }),
            Some(&mut tex_id),
            "test_phase_b",
        );
        assert_eq!(rc_phase_b, RUNE_GL_RENDER_PRESENTED);
        assert_eq!(rc_phase_b, 1);
        assert_eq!(tex_id, 42);

        // Surface / FBO callers (no out_texture_id) follow the same 0 -> 1 contract.
        assert_eq!(
            encode_render_outcome(Ok(RenderFrameOutcome::DeferredPhaseA), None, "test_surface"),
            0
        );
        assert_eq!(
            encode_render_outcome(
                Ok(RenderFrameOutcome::Presented { texture_id: 0 }),
                None,
                "test_surface"
            ),
            1
        );

        // Errors map to -3 without clobbering out_texture_id.
        let mut prev_tex = 7u32;
        assert_eq!(
            encode_render_outcome(
                Err(anyhow::anyhow!("boom")),
                Some(&mut prev_tex),
                "test_err"
            ),
            -3
        );
        assert_eq!(prev_tex, 7);
    }

    #[test]
    fn warmup_ffi_validates_arguments_and_reports_initial_progress() {
        unsafe {
            let mut progress = RuneGlWarmupProgress::default();
            assert_eq!(rune_gl_warmup_begin(ptr::null_mut(), 1, &mut progress), -1);
            assert_eq!(
                rune_gl_warmup_step(ptr::null_mut(), None, &mut progress),
                -1
            );
            assert_eq!(rune_gl_warmup_get_progress(ptr::null(), &mut progress), -1);

            let shader_dir = CString::new("").unwrap();
            let asset_dir = CString::new("").unwrap();
            let handle = rune_gl_create(shader_dir.as_ptr(), asset_dir.as_ptr(), ptr::null());
            assert!(!handle.is_null());

            // No session started yet => returns 1.
            assert_eq!(rune_gl_warmup_get_progress(handle, &mut progress), 1);

            // Invalid tier => returns -2.
            assert_eq!(rune_gl_warmup_begin(handle, 99, &mut progress), -2);

            // Valid begin for T2 => returns 0 and populates initial progress.
            assert_eq!(rune_gl_warmup_begin(handle, 2, &mut progress), 0);
            assert_eq!(progress.completed_steps, 0);
            assert!(progress.total_steps >= 9);
            assert_eq!(progress.progress, 0.0);
            assert_eq!(progress.eta_seconds, -1.0);
            assert_eq!(progress.is_complete, 0);
            assert_eq!(
                progress.current_scene_id,
                scene_to_ffi_id(ActiveScene::Paperclip)
            );

            // Progress getter matches begin output.
            let mut queried = RuneGlWarmupProgress::default();
            assert_eq!(rune_gl_warmup_get_progress(handle, &mut queried), 0);
            assert_eq!(queried, progress);

            // Step without loader => returns -2.
            assert_eq!(rune_gl_warmup_step(handle, None, &mut progress), -2);

            rune_gl_destroy(handle, None);
        }
    }
}
