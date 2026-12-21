//! Lightweight headless CLI for pre-warming Rune's OpenGL ES 3.0 visualizer
//! shader and program binary caches without starting Flutter or Dart.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use visualizer::DeviceTier;
use visualizer_gl::renderer::GlVisualizerRenderer;
use visualizer_gl::warmup::WarmupProgress;

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliOptions {
    tier: DeviceTier,
    cache_dir: PathBuf,
    shader_dir: PathBuf,
    asset_dir: PathBuf,
    dump_weights: Option<String>,
    json_progress: bool,
    show_help: bool,
}

fn default_tier() -> DeviceTier {
    #[cfg(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))]
    {
        DeviceTier::T0
    }
    #[cfg(not(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64"))))]
    {
        DeviceTier::T2
    }
}

fn parse_tier(raw: &str) -> Result<DeviceTier> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "t0" | "0" => Ok(DeviceTier::T0),
        "t1" | "1" => Ok(DeviceTier::T1),
        "t2" | "2" => Ok(DeviceTier::T2),
        "t3" | "3" => Ok(DeviceTier::T3),
        other => bail!("Invalid --tier value '{other}' (expected t0, t1, t2, or t3)"),
    }
}

/// Resolve the default persistent shader cache directory, matching
/// `RuneGlTextureView._resolveCacheDir()` in `packages/rune_gl_texture`.
fn default_cache_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local_app_data) = env::var_os("LOCALAPPDATA")
            && !local_app_data.is_empty()
        {
            return PathBuf::from(local_app_data)
                .join("Rune")
                .join("shader_cache");
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(xdg_cache) = env::var_os("XDG_CACHE_HOME")
            && !xdg_cache.is_empty()
        {
            return PathBuf::from(xdg_cache)
                .join("rune")
                .join("gl_program_cache");
        }
        if let Some(home) = env::var_os("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home)
                .join(".cache")
                .join("rune")
                .join("gl_program_cache");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env::var_os("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home)
                .join("Library")
                .join("Caches")
                .join("Rune")
                .join("gl_program_cache");
        }
    }
    env::temp_dir().join("rune_gl_program_cache")
}

fn parse_args<I, S>(args: I) -> Result<CliOptions>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut opts = CliOptions {
        tier: default_tier(),
        cache_dir: default_cache_dir(),
        shader_dir: PathBuf::new(),
        asset_dir: PathBuf::new(),
        dump_weights: None,
        json_progress: false,
        show_help: false,
    };

    let mut iter = args.into_iter().map(Into::into);
    // Skip argv[0].
    let _ = iter.next();

    while let Some(arg) = iter.next() {
        if arg == "-h" || arg == "--help" {
            opts.show_help = true;
            return Ok(opts);
        } else if arg == "--json-progress" {
            opts.json_progress = true;
        } else if arg == "--tier" {
            let val = iter
                .next()
                .context("--tier requires a value (t0, t1, t2, or t3)")?;
            opts.tier = parse_tier(&val)?;
        } else if let Some(val) = arg.strip_prefix("--tier=") {
            opts.tier = parse_tier(val)?;
        } else if arg == "--cache-dir" {
            let val = iter.next().context("--cache-dir requires a path")?;
            opts.cache_dir = PathBuf::from(val);
        } else if let Some(val) = arg.strip_prefix("--cache-dir=") {
            opts.cache_dir = PathBuf::from(val);
        } else if arg == "--shader-dir" {
            let val = iter.next().context("--shader-dir requires a path")?;
            opts.shader_dir = PathBuf::from(val);
        } else if let Some(val) = arg.strip_prefix("--shader-dir=") {
            opts.shader_dir = PathBuf::from(val);
        } else if arg == "--asset-dir" {
            let val = iter.next().context("--asset-dir requires a path")?;
            opts.asset_dir = PathBuf::from(val);
        } else if let Some(val) = arg.strip_prefix("--asset-dir=") {
            opts.asset_dir = PathBuf::from(val);
        } else if arg == "--dump-weights" {
            let val = iter
                .next()
                .context("--dump-weights requires a path or '-'")?;
            opts.dump_weights = Some(val);
        } else if let Some(val) = arg.strip_prefix("--dump-weights=") {
            opts.dump_weights = Some(val.to_string());
        } else {
            bail!("Unknown argument '{arg}'. Use --help for usage.");
        }
    }

    Ok(opts)
}

fn print_usage() {
    println!(
        "Usage: rune-shader-warmup [OPTIONS]\n\
         \n\
         Pre-compile Rune's OpenGL ES 3.0 visualizer shaders into the persistent\n\
         program and driver shader cache.\n\
         \n\
         Options:\n\
         \x20 --tier <t0|t1|t2|t3>        Target device tier (default: t0 on Linux ARM, t2 otherwise)\n\
         \x20 --cache-dir <path>          Persistent cache directory (matches Rune's default)\n\
         \x20 --shader-dir <path>         Optional override directory for loose shader files\n\
         \x20 --asset-dir <path>          Optional override directory for visualizer assets\n\
         \x20 --dump-weights <path-or-->  Write measured compile weights JSON to path or stdout ('-')\n\
         \x20 --json-progress             Emit per-step JSON progress lines to stdout\n\
         \x20 -h, --help                  Show this help message"
    );
}

#[derive(Serialize)]
struct JsonProgressLine<'a> {
    completed: usize,
    total: usize,
    progress: f32,
    eta_seconds: Option<f32>,
    scene: Option<&'a str>,
}

fn emit_json_progress(progress: WarmupProgress, scene_name: Option<&str>) -> Result<()> {
    let line = JsonProgressLine {
        completed: progress.completed_steps,
        total: progress.total_steps,
        progress: progress.progress,
        eta_seconds: progress.eta_seconds,
        scene: scene_name,
    };
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, &line)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
    Ok(())
}

fn write_weights_output(target: &str, json: &str) -> Result<()> {
    if target == "-" {
        let mut stdout = io::stdout().lock();
        stdout.write_all(json.as_bytes())?;
        if !json.ends_with('\n') {
            stdout.write_all(b"\n")?;
        }
        stdout.flush()?;
        return Ok(());
    }
    let path = Path::new(target);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory {}", parent.display()))?;
    }
    fs::write(path, json.as_bytes())
        .with_context(|| format!("Failed to write weights JSON to {}", path.display()))?;
    Ok(())
}

fn run_warmup(opts: &CliOptions) -> Result<()> {
    fs::create_dir_all(&opts.cache_dir)
        .with_context(|| format!("Failed to create cache dir {}", opts.cache_dir.display()))?;

    let headless = platform::HeadlessGl::create(&opts.cache_dir)?;
    let gl = headless.create_glow_context();

    let mut renderer = GlVisualizerRenderer::new(
        opts.shader_dir.clone(),
        opts.asset_dir.clone(),
        Some(opts.cache_dir.clone()),
    );

    let mut progress = renderer.begin_warmup(opts.tier);
    let step_result = (|| -> Result<()> {
        while !progress.is_complete {
            let step_scene = progress.current_scene.map(|s| s.display_name());
            progress = unsafe { renderer.step_warmup(&gl) }?;
            if opts.json_progress {
                emit_json_progress(progress, step_scene)?;
            }
        }
        Ok(())
    })();

    let weights_json = renderer.warmup_weights_json();
    unsafe { renderer.destroy(&gl) };
    drop(headless);

    step_result?;

    if let (Some(target), Some(json)) = (opts.dump_weights.as_deref(), weights_json.as_deref()) {
        write_weights_output(target, json)?;
    }

    Ok(())
}

fn main() -> ExitCode {
    let opts = match parse_args(env::args()) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err:#}");
            return ExitCode::from(2);
        }
    };

    if opts.show_help {
        print_usage();
        return ExitCode::SUCCESS;
    }

    if let Err(err) = run_warmup(&opts) {
        eprintln!("error: {err:#}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::mem::transmute;
    use std::path::Path;
    use std::ptr;

    use anyhow::{Result, bail};

    type EglBoolean = c_uint;
    type EglEnum = c_uint;
    type EglInt = i32;
    type EglDisplay = *mut c_void;
    type EglConfig = *mut c_void;
    type EglSurface = *mut c_void;
    type EglContext = *mut c_void;
    type EglNativeDisplayType = *mut c_void;

    const RTLD_LAZY: c_int = 0x0001;
    const RTLD_LOCAL: c_int = 0x0000;
    const RTLD_DEFAULT: *mut c_void = ptr::null_mut();

    const EGL_TRUE: EglBoolean = 1;
    const EGL_NO_DISPLAY: EglDisplay = ptr::null_mut();
    const EGL_NO_SURFACE: EglSurface = ptr::null_mut();
    const EGL_NO_CONTEXT: EglContext = ptr::null_mut();
    const EGL_DEFAULT_DISPLAY: EglNativeDisplayType = ptr::null_mut();

    const EGL_NONE: EglInt = 0x3038;
    const EGL_RED_SIZE: EglInt = 0x3024;
    const EGL_GREEN_SIZE: EglInt = 0x3023;
    const EGL_BLUE_SIZE: EglInt = 0x3022;
    const EGL_ALPHA_SIZE: EglInt = 0x3021;
    const EGL_SURFACE_TYPE: EglInt = 0x3033;
    const EGL_PBUFFER_BIT: EglInt = 0x0001;
    const EGL_RENDERABLE_TYPE: EglInt = 0x3040;
    const EGL_OPENGL_ES3_BIT: EglInt = 0x0040;
    const EGL_WIDTH: EglInt = 0x3057;
    const EGL_HEIGHT: EglInt = 0x3056;
    const EGL_EXTENSIONS: EglInt = 0x3055;
    const EGL_CONTEXT_MAJOR_VERSION: EglInt = 0x3098;
    const EGL_CONTEXT_MINOR_VERSION: EglInt = 0x30FB;
    const EGL_OPENGL_ES_API: EglEnum = 0x30A0;
    const EGL_PLATFORM_SURFACELESS_MESA: EglEnum = 0x31DD;

    type FnEglGetDisplay = unsafe extern "C" fn(EglNativeDisplayType) -> EglDisplay;
    type FnEglGetPlatformDisplay =
        unsafe extern "C" fn(EglEnum, *mut c_void, *const isize) -> EglDisplay;
    type FnEglInitialize = unsafe extern "C" fn(EglDisplay, *mut EglInt, *mut EglInt) -> EglBoolean;
    type FnEglTerminate = unsafe extern "C" fn(EglDisplay) -> EglBoolean;
    type FnEglBindApi = unsafe extern "C" fn(EglEnum) -> EglBoolean;
    type FnEglChooseConfig = unsafe extern "C" fn(
        EglDisplay,
        *const EglInt,
        *mut EglConfig,
        EglInt,
        *mut EglInt,
    ) -> EglBoolean;
    type FnEglCreateContext =
        unsafe extern "C" fn(EglDisplay, EglConfig, EglContext, *const EglInt) -> EglContext;
    type FnEglDestroyContext = unsafe extern "C" fn(EglDisplay, EglContext) -> EglBoolean;
    type FnEglCreatePbufferSurface =
        unsafe extern "C" fn(EglDisplay, EglConfig, *const EglInt) -> EglSurface;
    type FnEglDestroySurface = unsafe extern "C" fn(EglDisplay, EglSurface) -> EglBoolean;
    type FnEglMakeCurrent =
        unsafe extern "C" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean;
    type FnEglGetError = unsafe extern "C" fn() -> EglInt;
    type FnEglGetProcAddress = unsafe extern "C" fn(*const c_char) -> *const c_void;
    type FnEglQueryString = unsafe extern "C" fn(EglDisplay, EglInt) -> *const c_char;
    type FnEglReleaseThread = unsafe extern "C" fn() -> EglBoolean;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    unsafe fn load_sym(handle: *mut c_void, name: &str) -> Result<*mut c_void> {
        let c_name = CString::new(name)?;
        let ptr = unsafe { dlsym(handle, c_name.as_ptr()) };
        if ptr.is_null() {
            bail!("Missing required EGL symbol '{name}'");
        }
        Ok(ptr)
    }

    struct EglProcs {
        get_display: FnEglGetDisplay,
        get_platform_display: Option<FnEglGetPlatformDisplay>,
        initialize: FnEglInitialize,
        terminate: FnEglTerminate,
        bind_api: FnEglBindApi,
        choose_config: FnEglChooseConfig,
        create_context: FnEglCreateContext,
        destroy_context: FnEglDestroyContext,
        create_pbuffer_surface: FnEglCreatePbufferSurface,
        destroy_surface: FnEglDestroySurface,
        make_current: FnEglMakeCurrent,
        get_error: FnEglGetError,
        get_proc_address: FnEglGetProcAddress,
        query_string: FnEglQueryString,
        release_thread: Option<FnEglReleaseThread>,
    }

    pub struct HeadlessGl {
        egl_lib: *mut c_void,
        gles_lib: *mut c_void,
        procs: EglProcs,
        display: EglDisplay,
        surface: EglSurface,
        context: EglContext,
    }

    impl HeadlessGl {
        pub fn create(_cache_dir: &Path) -> Result<Self> {
            let egl_lib = unsafe {
                let primary = CString::new("libEGL.so.1")?;
                let mut h = dlopen(primary.as_ptr(), RTLD_LAZY | RTLD_LOCAL);
                if h.is_null() {
                    let fallback = CString::new("libEGL.so")?;
                    h = dlopen(fallback.as_ptr(), RTLD_LAZY | RTLD_LOCAL);
                }
                h
            };
            if egl_lib.is_null() {
                bail!("Could not dynamically open libEGL.so.1 or libEGL.so");
            }

            let gles_lib = unsafe {
                let primary = CString::new("libGLESv2.so.2")?;
                let mut h = dlopen(primary.as_ptr(), RTLD_LAZY | RTLD_LOCAL);
                if h.is_null() {
                    let fallback = CString::new("libGLESv2.so")?;
                    h = dlopen(fallback.as_ptr(), RTLD_LAZY | RTLD_LOCAL);
                }
                h
            };

            let procs = unsafe {
                let get_platform_sym =
                    dlsym(egl_lib, CString::new("eglGetPlatformDisplay")?.as_ptr());
                let release_sym = dlsym(egl_lib, CString::new("eglReleaseThread")?.as_ptr());
                EglProcs {
                    get_display: transmute::<*mut c_void, FnEglGetDisplay>(load_sym(
                        egl_lib,
                        "eglGetDisplay",
                    )?),
                    get_platform_display: (!get_platform_sym.is_null()).then(|| {
                        transmute::<*mut c_void, FnEglGetPlatformDisplay>(get_platform_sym)
                    }),
                    initialize: transmute::<*mut c_void, FnEglInitialize>(load_sym(
                        egl_lib,
                        "eglInitialize",
                    )?),
                    terminate: transmute::<*mut c_void, FnEglTerminate>(load_sym(
                        egl_lib,
                        "eglTerminate",
                    )?),
                    bind_api: transmute::<*mut c_void, FnEglBindApi>(load_sym(
                        egl_lib,
                        "eglBindAPI",
                    )?),
                    choose_config: transmute::<*mut c_void, FnEglChooseConfig>(load_sym(
                        egl_lib,
                        "eglChooseConfig",
                    )?),
                    create_context: transmute::<*mut c_void, FnEglCreateContext>(load_sym(
                        egl_lib,
                        "eglCreateContext",
                    )?),
                    destroy_context: transmute::<*mut c_void, FnEglDestroyContext>(load_sym(
                        egl_lib,
                        "eglDestroyContext",
                    )?),
                    create_pbuffer_surface: transmute::<*mut c_void, FnEglCreatePbufferSurface>(
                        load_sym(egl_lib, "eglCreatePbufferSurface")?,
                    ),
                    destroy_surface: transmute::<*mut c_void, FnEglDestroySurface>(load_sym(
                        egl_lib,
                        "eglDestroySurface",
                    )?),
                    make_current: transmute::<*mut c_void, FnEglMakeCurrent>(load_sym(
                        egl_lib,
                        "eglMakeCurrent",
                    )?),
                    get_error: transmute::<*mut c_void, FnEglGetError>(load_sym(
                        egl_lib,
                        "eglGetError",
                    )?),
                    get_proc_address: transmute::<*mut c_void, FnEglGetProcAddress>(load_sym(
                        egl_lib,
                        "eglGetProcAddress",
                    )?),
                    query_string: transmute::<*mut c_void, FnEglQueryString>(load_sym(
                        egl_lib,
                        "eglQueryString",
                    )?),
                    release_thread: (!release_sym.is_null())
                        .then(|| transmute::<*mut c_void, FnEglReleaseThread>(release_sym)),
                }
            };

            let mut display = unsafe { (procs.get_display)(EGL_DEFAULT_DISPLAY) };
            let mut initialized = false;
            if display != EGL_NO_DISPLAY {
                let mut major = 0;
                let mut minor = 0;
                if unsafe { (procs.initialize)(display, &mut major, &mut minor) } == EGL_TRUE {
                    initialized = true;
                } else {
                    display = EGL_NO_DISPLAY;
                }
            }

            if !initialized && let Some(get_platform) = procs.get_platform_display {
                let surfaceless = unsafe {
                    get_platform(
                        EGL_PLATFORM_SURFACELESS_MESA,
                        EGL_DEFAULT_DISPLAY,
                        ptr::null(),
                    )
                };
                if surfaceless != EGL_NO_DISPLAY {
                    let mut major = 0;
                    let mut minor = 0;
                    if unsafe { (procs.initialize)(surfaceless, &mut major, &mut minor) }
                        == EGL_TRUE
                    {
                        display = surfaceless;
                        initialized = true;
                    }
                }
            }

            if !initialized || display == EGL_NO_DISPLAY {
                let err = unsafe { (procs.get_error)() };
                unsafe {
                    if !gles_lib.is_null() {
                        dlclose(gles_lib);
                    }
                    dlclose(egl_lib);
                }
                bail!("Failed to initialize EGL display (EGL error 0x{err:04X})");
            }

            let mut state = Self {
                egl_lib,
                gles_lib,
                procs,
                display,
                surface: EGL_NO_SURFACE,
                context: EGL_NO_CONTEXT,
            };

            if unsafe { (state.procs.bind_api)(EGL_OPENGL_ES_API) } != EGL_TRUE {
                let err = unsafe { (state.procs.get_error)() };
                bail!("eglBindAPI(EGL_OPENGL_ES_API) failed (EGL error 0x{err:04X})");
            }

            let exts_ptr = unsafe { (state.procs.query_string)(state.display, EGL_EXTENSIONS) };
            let has_surfaceless = if exts_ptr.is_null() {
                false
            } else {
                unsafe { CStr::from_ptr(exts_ptr) }
                    .to_string_lossy()
                    .contains("EGL_KHR_surfaceless_context")
            };

            let pbuffer_cfg_attribs = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES3_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];
            let mut config: EglConfig = ptr::null_mut();
            let mut num_configs: EglInt = 0;
            let mut use_pbuffer = unsafe {
                (state.procs.choose_config)(
                    state.display,
                    pbuffer_cfg_attribs.as_ptr(),
                    &mut config,
                    1,
                    &mut num_configs,
                ) == EGL_TRUE
                    && num_configs >= 1
                    && !config.is_null()
            };

            if !use_pbuffer && has_surfaceless {
                let surfaceless_cfg_attribs = [
                    EGL_RENDERABLE_TYPE,
                    EGL_OPENGL_ES3_BIT,
                    EGL_RED_SIZE,
                    8,
                    EGL_GREEN_SIZE,
                    8,
                    EGL_BLUE_SIZE,
                    8,
                    EGL_ALPHA_SIZE,
                    8,
                    EGL_NONE,
                ];
                let ok = unsafe {
                    (state.procs.choose_config)(
                        state.display,
                        surfaceless_cfg_attribs.as_ptr(),
                        &mut config,
                        1,
                        &mut num_configs,
                    ) == EGL_TRUE
                        && num_configs >= 1
                        && !config.is_null()
                };
                if !ok {
                    let err = unsafe { (state.procs.get_error)() };
                    bail!("eglChooseConfig (ES 3.0) failed (EGL error 0x{err:04X})");
                }
            } else if !use_pbuffer {
                let err = unsafe { (state.procs.get_error)() };
                bail!("eglChooseConfig (ES 3.0 Pbuffer) failed (EGL error 0x{err:04X})");
            }

            let ctx_attribs = [
                EGL_CONTEXT_MAJOR_VERSION,
                3,
                EGL_CONTEXT_MINOR_VERSION,
                0,
                EGL_NONE,
            ];
            state.context = unsafe {
                (state.procs.create_context)(
                    state.display,
                    config,
                    EGL_NO_CONTEXT,
                    ctx_attribs.as_ptr(),
                )
            };
            if state.context == EGL_NO_CONTEXT {
                let err = unsafe { (state.procs.get_error)() };
                bail!("eglCreateContext (ES 3.0) failed (EGL error 0x{err:04X})");
            }

            if use_pbuffer {
                let pbuffer_attribs = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
                state.surface = unsafe {
                    (state.procs.create_pbuffer_surface)(
                        state.display,
                        config,
                        pbuffer_attribs.as_ptr(),
                    )
                };
                if state.surface == EGL_NO_SURFACE {
                    if has_surfaceless {
                        use_pbuffer = false;
                    } else {
                        let err = unsafe { (state.procs.get_error)() };
                        bail!("eglCreatePbufferSurface (1x1) failed (EGL error 0x{err:04X})");
                    }
                }
            }

            let target_surface = if use_pbuffer {
                state.surface
            } else {
                EGL_NO_SURFACE
            };
            if unsafe {
                (state.procs.make_current)(
                    state.display,
                    target_surface,
                    target_surface,
                    state.context,
                )
            } != EGL_TRUE
            {
                let err = unsafe { (state.procs.get_error)() };
                bail!("eglMakeCurrent failed (EGL error 0x{err:04X})");
            }

            Ok(state)
        }

        pub fn create_glow_context(&self) -> glow::Context {
            let get_proc = self.procs.get_proc_address;
            let gles_lib = self.gles_lib;
            unsafe {
                glow::Context::from_loader_function(|name| {
                    let Ok(c_name) = CString::new(name) else {
                        return ptr::null();
                    };
                    let proc = get_proc(c_name.as_ptr());
                    if !proc.is_null() {
                        return proc;
                    }
                    if !gles_lib.is_null() {
                        let sym = dlsym(gles_lib, c_name.as_ptr());
                        if !sym.is_null() {
                            return sym.cast_const();
                        }
                    }
                    dlsym(RTLD_DEFAULT, c_name.as_ptr()).cast_const()
                })
            }
        }
    }

    impl Drop for HeadlessGl {
        fn drop(&mut self) {
            unsafe {
                if self.display != EGL_NO_DISPLAY {
                    (self.procs.make_current)(
                        self.display,
                        EGL_NO_SURFACE,
                        EGL_NO_SURFACE,
                        EGL_NO_CONTEXT,
                    );
                    if self.surface != EGL_NO_SURFACE {
                        (self.procs.destroy_surface)(self.display, self.surface);
                    }
                    if self.context != EGL_NO_CONTEXT {
                        (self.procs.destroy_context)(self.display, self.context);
                    }
                    (self.procs.terminate)(self.display);
                }
                if let Some(release_thread) = self.procs.release_thread {
                    release_thread();
                }
                if !self.gles_lib.is_null() {
                    dlclose(self.gles_lib);
                }
                if !self.egl_lib.is_null() {
                    dlclose(self.egl_lib);
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::{CStr, CString, c_char, c_uint, c_void};
    use std::fs::{self, File};
    use std::io::{self, Read, Write};
    use std::mem::transmute;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::process;
    use std::ptr;
    use std::slice;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};

    use anyhow::{Result, bail};

    type Hmodule = *mut c_void;
    type Handle = *mut c_void;
    type Dword = u32;
    type Bool = i32;
    type Hresult = i32;

    type EglBoolean = c_uint;
    type EglEnum = c_uint;
    type EglInt = i32;
    type EglAttrib = isize;
    type EglDisplay = *mut c_void;
    type EglConfig = *mut c_void;
    type EglSurface = *mut c_void;
    type EglContext = *mut c_void;
    type EglClientBuffer = *mut c_void;
    type EglDeviceExt = *mut c_void;
    type EglNativeDisplayType = *mut c_void;
    type EglSizeiAndroid = isize;

    const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: Dword = 0x0000_0100;
    const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: Dword = 0x0000_1000;

    const D3D_DRIVER_TYPE_HARDWARE: u32 = 1;
    const D3D11_CREATE_DEVICE_BGRA_SUPPORT: u32 = 0x0000_0020;
    const D3D11_SDK_VERSION: u32 = 7;
    const D3D_FEATURE_LEVEL_11_1: u32 = 0xb100;
    const D3D_FEATURE_LEVEL_11_0: u32 = 0xb000;
    const D3D_FEATURE_LEVEL_10_1: u32 = 0xa100;
    const D3D_FEATURE_LEVEL_10_0: u32 = 0xa000;

    const DXGI_FORMAT_B8G8R8A8_UNORM: u32 = 87;
    const D3D11_USAGE_DEFAULT: u32 = 0;
    const D3D11_BIND_SHADER_RESOURCE: u32 = 0x8;
    const D3D11_BIND_RENDER_TARGET: u32 = 0x20;
    const D3D11_RESOURCE_MISC_SHARED: u32 = 0x2;

    const EGL_TRUE: EglBoolean = 1;
    const EGL_NO_DISPLAY: EglDisplay = ptr::null_mut();
    const EGL_NO_SURFACE: EglSurface = ptr::null_mut();
    const EGL_NO_CONTEXT: EglContext = ptr::null_mut();
    const EGL_NO_DEVICE_EXT: EglDeviceExt = ptr::null_mut();
    const EGL_DEFAULT_DISPLAY: EglNativeDisplayType = ptr::null_mut();

    const EGL_NONE: EglInt = 0x3038;
    const EGL_RED_SIZE: EglInt = 0x3024;
    const EGL_GREEN_SIZE: EglInt = 0x3023;
    const EGL_BLUE_SIZE: EglInt = 0x3022;
    const EGL_ALPHA_SIZE: EglInt = 0x3021;
    const EGL_SURFACE_TYPE: EglInt = 0x3033;
    const EGL_PBUFFER_BIT: EglInt = 0x0001;
    const EGL_BIND_TO_TEXTURE_RGBA: EglInt = 0x303A;
    const EGL_RENDERABLE_TYPE: EglInt = 0x3040;
    const EGL_OPENGL_ES3_BIT: EglInt = 0x0040;
    const EGL_WIDTH: EglInt = 0x3057;
    const EGL_HEIGHT: EglInt = 0x3056;
    const EGL_TEXTURE_FORMAT: EglInt = 0x3080;
    const EGL_TEXTURE_TARGET: EglInt = 0x3081;
    const EGL_TEXTURE_RGBA: EglInt = 0x305E;
    const EGL_TEXTURE_2D: EglInt = 0x305F;
    const EGL_EXTENSIONS: EglInt = 0x3055;
    const EGL_CONTEXT_MAJOR_VERSION: EglInt = 0x3098;
    const EGL_CONTEXT_MINOR_VERSION: EglInt = 0x30FB;

    const EGL_PLATFORM_DEVICE_EXT: EglEnum = 0x313F;
    const EGL_D3D11_DEVICE_ANGLE: EglInt = 0x33A1;
    const EGL_PLATFORM_ANGLE_ANGLE: EglEnum = 0x3202;
    const EGL_PLATFORM_ANGLE_TYPE_ANGLE: EglInt = 0x3203;
    const EGL_PLATFORM_ANGLE_TYPE_D3D11_ANGLE: EglInt = 0x3208;
    const EGL_PLATFORM_ANGLE_TYPE_VULKAN_ANGLE: EglInt = 0x3450;
    const EGL_D3D_TEXTURE_2D_SHARE_HANDLE_ANGLE: EglEnum = 0x3200;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const IID_IDXGI_RESOURCE: Guid = Guid {
        data1: 0x035f_3ab4,
        data2: 0x482e,
        data3: 0x4e50,
        data4: [0xb4, 0x1f, 0x8a, 0x7f, 0x8b, 0xd8, 0x96, 0x0b],
    };

    #[repr(C)]
    struct D3d11Texture2dDesc {
        width: u32,
        height: u32,
        mip_levels: u32,
        array_size: u32,
        format: u32,
        sample_count: u32,
        sample_quality: u32,
        usage: u32,
        bind_flags: u32,
        cpu_access_flags: u32,
        misc_flags: u32,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum AngleBackendPreference {
        Auto,
        Vulkan,
        D3d11,
    }

    fn read_angle_backend_preference() -> (AngleBackendPreference, &'static str) {
        let raw = std::env::var("RUNE_ANGLE_BACKEND").unwrap_or_default();
        let trimmed = raw.trim().to_ascii_lowercase();
        match trimmed.as_str() {
            "" | "auto" => (AngleBackendPreference::Auto, "auto"),
            "vulkan" => (AngleBackendPreference::Vulkan, "vulkan"),
            "d3d11" => (AngleBackendPreference::D3d11, "d3d11"),
            other => {
                eprintln!(
                    "[rune-shader-warmup] Unknown RUNE_ANGLE_BACKEND='{other}', defaulting to auto"
                );
                (AngleBackendPreference::Auto, "auto")
            }
        }
    }

    const BLOB_FILE_MAGIC: u32 = 0x424C_4252; // 'RBLB' matching angle_loader.cc
    const MAX_BLOB_KEY_BYTES: usize = 64 * 1024;
    const MAX_BLOB_VALUE_BYTES: usize = 16 * 1024 * 1024;

    type FnD3d11CreateDevice = unsafe extern "system" fn(
        *mut c_void,
        u32,
        Hmodule,
        u32,
        *const u32,
        u32,
        u32,
        *mut *mut c_void,
        *mut u32,
        *mut *mut c_void,
    ) -> Hresult;

    type FnEglGetDisplay = unsafe extern "system" fn(EglNativeDisplayType) -> EglDisplay;
    type FnEglGetPlatformDisplayExt =
        unsafe extern "system" fn(EglEnum, *mut c_void, *const EglInt) -> EglDisplay;
    type FnEglCreateDeviceAngle =
        unsafe extern "system" fn(EglInt, *mut c_void, *const EglAttrib) -> EglDeviceExt;
    type FnEglReleaseDeviceAngle = unsafe extern "system" fn(EglDeviceExt) -> EglBoolean;
    type FnEglInitialize =
        unsafe extern "system" fn(EglDisplay, *mut EglInt, *mut EglInt) -> EglBoolean;
    type FnEglTerminate = unsafe extern "system" fn(EglDisplay) -> EglBoolean;
    type FnEglChooseConfig = unsafe extern "system" fn(
        EglDisplay,
        *const EglInt,
        *mut EglConfig,
        EglInt,
        *mut EglInt,
    ) -> EglBoolean;
    type FnEglCreateContext =
        unsafe extern "system" fn(EglDisplay, EglConfig, EglContext, *const EglInt) -> EglContext;
    type FnEglDestroyContext = unsafe extern "system" fn(EglDisplay, EglContext) -> EglBoolean;
    type FnEglCreatePbufferSurface =
        unsafe extern "system" fn(EglDisplay, EglConfig, *const EglInt) -> EglSurface;
    type FnEglCreatePbufferFromClientBuffer = unsafe extern "system" fn(
        EglDisplay,
        EglEnum,
        EglClientBuffer,
        EglConfig,
        *const EglInt,
    ) -> EglSurface;
    type FnEglDestroySurface = unsafe extern "system" fn(EglDisplay, EglSurface) -> EglBoolean;
    type FnEglMakeCurrent =
        unsafe extern "system" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean;
    type FnEglGetError = unsafe extern "system" fn() -> EglInt;
    type FnEglGetProcAddress = unsafe extern "system" fn(*const c_char) -> *const c_void;
    type FnEglQueryString = unsafe extern "system" fn(EglDisplay, EglInt) -> *const c_char;
    type FnEglReleaseThread = unsafe extern "system" fn() -> EglBoolean;
    type FnEglSetBlobFunc =
        unsafe extern "system" fn(*const c_void, EglSizeiAndroid, *const c_void, EglSizeiAndroid);
    type FnEglGetBlobFunc = unsafe extern "system" fn(
        *const c_void,
        EglSizeiAndroid,
        *mut c_void,
        EglSizeiAndroid,
    ) -> EglSizeiAndroid;
    type FnEglSetBlobCacheFuncsAndroid =
        unsafe extern "system" fn(EglDisplay, FnEglSetBlobFunc, FnEglGetBlobFunc);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleFileNameW(hmodule: Hmodule, filename: *mut u16, size: Dword) -> Dword;
        fn LoadLibraryExW(filename: *const u16, file: Handle, flags: Dword) -> Hmodule;
        fn LoadLibraryW(filename: *const u16) -> Hmodule;
        fn GetProcAddress(module: Hmodule, proc_name: *const c_char) -> *const c_void;
        fn FreeLibrary(module: Hmodule) -> Bool;
    }

    struct BlobCacheState {
        root_dir: Mutex<Option<PathBuf>>,
        tmp_counter: AtomicU64,
    }

    fn global_blob_cache() -> &'static BlobCacheState {
        static STATE: OnceLock<BlobCacheState> = OnceLock::new();
        STATE.get_or_init(|| BlobCacheState {
            root_dir: Mutex::new(None),
            tmp_counter: AtomicU64::new(0),
        })
    }

    /// 128-bit FNV-1a hex digest matching `HashBlobKeyHex` in `angle_loader.cc`.
    fn hash_blob_key_hex(data: &[u8]) -> String {
        let mut h1: u64 = 14_695_981_039_346_656_037;
        let mut h2: u64 = 0x9E37_79B9_7F4A_7C15;
        for (i, &b) in data.iter().enumerate() {
            h1 ^= u64::from(b);
            h1 = h1.wrapping_mul(1_099_511_628_211);
            h2 ^= u64::from(b).wrapping_add((i as u64) & 0xFF);
            h2 = h2.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            h2 ^= h2 >> 31;
        }
        format!("{h1:016x}{h2:016x}")
    }

    unsafe extern "system" fn set_blob_cache_callback(
        key: *const c_void,
        key_size: EglSizeiAndroid,
        value: *const c_void,
        value_size: EglSizeiAndroid,
    ) {
        if key.is_null() || value.is_null() || key_size <= 0 || value_size <= 0 {
            return;
        }
        let key_len = key_size as usize;
        let val_len = value_size as usize;
        if key_len > MAX_BLOB_KEY_BYTES || val_len > MAX_BLOB_VALUE_BYTES {
            return;
        }
        let cache = global_blob_cache();
        let root = match cache.root_dir.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => return,
        };
        let Some(root) = root else {
            return;
        };

        let key_bytes = unsafe { slice::from_raw_parts(key.cast::<u8>(), key_len) };
        let val_bytes = unsafe { slice::from_raw_parts(value.cast::<u8>(), val_len) };
        let key_hex = hash_blob_key_hex(key_bytes);
        let final_path = root.join(format!("{key_hex}.blob"));
        let seq = cache.tmp_counter.fetch_add(1, Ordering::Relaxed);
        let tmp_path = root.join(format!("{key_hex}.{}.{seq}.tmp", process::id()));

        let write_ok = (|| -> io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&BLOB_FILE_MAGIC.to_le_bytes())?;
            file.write_all(&(key_len as u32).to_le_bytes())?;
            file.write_all(&(val_len as u32).to_le_bytes())?;
            file.write_all(key_bytes)?;
            file.write_all(val_bytes)?;
            Ok(())
        })()
        .is_ok();

        if !write_ok {
            let _ = fs::remove_file(&tmp_path);
            return;
        }

        if let Ok(_guard) = cache.root_dir.lock()
            && fs::rename(&tmp_path, &final_path).is_err()
        {
            let _ = fs::remove_file(&final_path);
            if fs::rename(&tmp_path, &final_path).is_err() {
                let _ = fs::remove_file(&tmp_path);
            }
        }
    }

    unsafe extern "system" fn get_blob_cache_callback(
        key: *const c_void,
        key_size: EglSizeiAndroid,
        value: *mut c_void,
        value_size: EglSizeiAndroid,
    ) -> EglSizeiAndroid {
        if key.is_null() || key_size <= 0 || value_size < 0 {
            return 0;
        }
        let key_len = key_size as usize;
        if key_len > MAX_BLOB_KEY_BYTES {
            return 0;
        }
        let cache = global_blob_cache();
        let root = match cache.root_dir.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => return 0,
        };
        let Some(root) = root else {
            return 0;
        };

        let key_bytes = unsafe { slice::from_raw_parts(key.cast::<u8>(), key_len) };
        let key_hex = hash_blob_key_hex(key_bytes);
        let path = root.join(format!("{key_hex}.blob"));

        let Ok(mut file) = File::open(&path) else {
            return 0;
        };
        let mut header = [0_u8; 12];
        if file.read_exact(&mut header).is_err() {
            return 0;
        }
        let magic = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let stored_key_len =
            u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let stored_val_len =
            u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;

        if magic != BLOB_FILE_MAGIC
            || stored_key_len != key_len
            || stored_val_len == 0
            || stored_val_len > MAX_BLOB_VALUE_BYTES
        {
            return 0;
        }

        let mut stored_key = vec![0_u8; stored_key_len];
        if file.read_exact(&mut stored_key).is_err() || stored_key.as_slice() != key_bytes {
            return 0;
        }

        let val_len = stored_val_len as EglSizeiAndroid;
        if !value.is_null() && value_size >= val_len {
            let out = unsafe { slice::from_raw_parts_mut(value.cast::<u8>(), stored_val_len) };
            if file.read_exact(out).is_err() {
                return 0;
            }
        }
        val_len
    }

    fn to_wide_nul(s: &Path) -> Vec<u16> {
        let mut wide: Vec<u16> = s.as_os_str().encode_wide().collect();
        wide.push(0);
        wide
    }

    fn load_dll_near_exe(dll_name: &str) -> Hmodule {
        let mut buf = vec![0_u16; 32768];
        let len =
            unsafe { GetModuleFileNameW(ptr::null_mut(), buf.as_mut_ptr(), buf.len() as Dword) };
        if len > 0 && (len as usize) < buf.len() {
            let exe_str = String::from_utf16_lossy(&buf[..len as usize]);
            if let Some(dir) = Path::new(&exe_str).parent() {
                let candidate = dir.join(dll_name);
                let wide = to_wide_nul(&candidate);
                let module = unsafe {
                    LoadLibraryExW(
                        wide.as_ptr(),
                        ptr::null_mut(),
                        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                    )
                };
                if !module.is_null() {
                    return module;
                }
            }
        }
        let fallback = to_wide_nul(Path::new(dll_name));
        unsafe { LoadLibraryW(fallback.as_ptr()) }
    }

    unsafe fn load_proc(module: Hmodule, name: &str) -> Result<*const c_void> {
        let c_name = CString::new(name)?;
        let ptr = unsafe { GetProcAddress(module, c_name.as_ptr()) };
        if ptr.is_null() {
            bail!("Missing required DLL symbol '{name}'");
        }
        Ok(ptr)
    }

    unsafe fn com_release(obj: *mut c_void) {
        if obj.is_null() {
            return;
        }
        // IUnknown vtable: [0] QueryInterface, [1] AddRef, [2] Release.
        let vtable = unsafe { *(obj as *const *const *const c_void) };
        let release_fn: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { transmute(*vtable.add(2)) };
        unsafe {
            release_fn(obj);
        }
    }

    unsafe fn d3d11_create_shared_1x1_texture(
        d3d_device: *mut c_void,
    ) -> std::result::Result<(*mut c_void, Handle), String> {
        let desc = D3d11Texture2dDesc {
            width: 1,
            height: 1,
            mip_levels: 1,
            array_size: 1,
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            sample_count: 1,
            sample_quality: 0,
            usage: D3D11_USAGE_DEFAULT,
            bind_flags: D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
            cpu_access_flags: 0,
            misc_flags: D3D11_RESOURCE_MISC_SHARED,
        };

        let mut tex: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            let vtable = *(d3d_device as *const *const *const c_void);
            let create_tex_fn: unsafe extern "system" fn(
                *mut c_void,
                *const D3d11Texture2dDesc,
                *const c_void,
                *mut *mut c_void,
            ) -> Hresult = transmute(*vtable.add(5));
            create_tex_fn(d3d_device, &desc, ptr::null(), &mut tex)
        };
        if hr < 0 || tex.is_null() {
            return Err(format!(
                "1x1 probe CreateTexture2D failed (HRESULT 0x{:08X})",
                hr as u32
            ));
        }

        let mut dxgi_resource: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            let vtable = *(tex as *const *const *const c_void);
            let qi_fn: unsafe extern "system" fn(
                *mut c_void,
                *const Guid,
                *mut *mut c_void,
            ) -> Hresult = transmute(*vtable);
            qi_fn(tex, &IID_IDXGI_RESOURCE, &mut dxgi_resource)
        };
        if hr < 0 || dxgi_resource.is_null() {
            unsafe { com_release(tex) };
            return Err(format!(
                "1x1 probe QueryInterface(IDXGIResource) failed (HRESULT 0x{:08X})",
                hr as u32
            ));
        }

        let mut shared_handle: Handle = ptr::null_mut();
        let hr = unsafe {
            let vtable = *(dxgi_resource as *const *const *const c_void);
            let get_handle_fn: unsafe extern "system" fn(*mut c_void, *mut Handle) -> Hresult =
                transmute(*vtable.add(8));
            get_handle_fn(dxgi_resource, &mut shared_handle)
        };
        unsafe { com_release(dxgi_resource) };
        if hr < 0 || shared_handle.is_null() {
            unsafe { com_release(tex) };
            return Err(format!(
                "1x1 probe IDXGIResource::GetSharedHandle failed (HRESULT 0x{:08X})",
                hr as u32
            ));
        }

        Ok((tex, shared_handle))
    }

    struct AngleProcs {
        get_display: FnEglGetDisplay,
        get_platform_display_ext: Option<FnEglGetPlatformDisplayExt>,
        create_device_angle: Option<FnEglCreateDeviceAngle>,
        release_device_angle: Option<FnEglReleaseDeviceAngle>,
        initialize: FnEglInitialize,
        terminate: FnEglTerminate,
        choose_config: FnEglChooseConfig,
        create_context: FnEglCreateContext,
        destroy_context: FnEglDestroyContext,
        create_pbuffer_surface: FnEglCreatePbufferSurface,
        create_pbuffer_from_client_buffer: FnEglCreatePbufferFromClientBuffer,
        destroy_surface: FnEglDestroySurface,
        make_current: FnEglMakeCurrent,
        get_error: FnEglGetError,
        get_proc_address: FnEglGetProcAddress,
        query_string: FnEglQueryString,
        release_thread: Option<FnEglReleaseThread>,
        set_blob_cache: Option<FnEglSetBlobCacheFuncsAndroid>,
    }

    impl AngleProcs {
        fn choose_es3_config_and_context(
            &self,
            display: EglDisplay,
        ) -> std::result::Result<(EglConfig, EglContext, i32), String> {
            let cfg_attribs = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_BIND_TO_TEXTURE_RGBA,
                EGL_TRUE as EglInt,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES3_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];
            let mut config: EglConfig = ptr::null_mut();
            let mut num_configs: EglInt = 0;
            let ok = unsafe {
                (self.choose_config)(
                    display,
                    cfg_attribs.as_ptr(),
                    &mut config,
                    1,
                    &mut num_configs,
                ) == EGL_TRUE
                    && num_configs >= 1
                    && !config.is_null()
            };
            if !ok {
                let err = unsafe { (self.get_error)() };
                return Err(format!(
                    "eglChooseConfig (ES3) failed (EGL error 0x{err:04X})"
                ));
            }

            let mut gles_minor = 1;
            let ctx_attribs_31 = [
                EGL_CONTEXT_MAJOR_VERSION,
                3,
                EGL_CONTEXT_MINOR_VERSION,
                1,
                EGL_NONE,
            ];
            let mut context = unsafe {
                (self.create_context)(display, config, EGL_NO_CONTEXT, ctx_attribs_31.as_ptr())
            };
            if context == EGL_NO_CONTEXT {
                gles_minor = 0;
                let ctx_attribs_30 = [
                    EGL_CONTEXT_MAJOR_VERSION,
                    3,
                    EGL_CONTEXT_MINOR_VERSION,
                    0,
                    EGL_NONE,
                ];
                context = unsafe {
                    (self.create_context)(display, config, EGL_NO_CONTEXT, ctx_attribs_30.as_ptr())
                };
            }
            if context == EGL_NO_CONTEXT {
                let err = unsafe { (self.get_error)() };
                return Err(format!(
                    "eglCreateContext (ES3.1/3.0) failed (EGL error 0x{err:04X})"
                ));
            }
            Ok((config, context, gles_minor))
        }

        fn probe_d3d11_shared_handle_interop(
            &self,
            d3d_device: *mut c_void,
            display: EglDisplay,
            config: EglConfig,
            context: EglContext,
        ) -> std::result::Result<(), String> {
            let (tex, shared_handle) = unsafe { d3d11_create_shared_1x1_texture(d3d_device)? };
            let pbuffer_attribs = [
                EGL_WIDTH,
                1,
                EGL_HEIGHT,
                1,
                EGL_TEXTURE_FORMAT,
                EGL_TEXTURE_RGBA,
                EGL_TEXTURE_TARGET,
                EGL_TEXTURE_2D,
                EGL_NONE,
            ];
            let probe_surface = unsafe {
                (self.create_pbuffer_from_client_buffer)(
                    display,
                    EGL_D3D_TEXTURE_2D_SHARE_HANDLE_ANGLE,
                    shared_handle,
                    config,
                    pbuffer_attribs.as_ptr(),
                )
            };
            if probe_surface == EGL_NO_SURFACE {
                let err = unsafe { (self.get_error)() };
                unsafe { com_release(tex) };
                return Err(format!(
                    "1x1 probe eglCreatePbufferFromClientBuffer failed (EGL error 0x{err:04X})"
                ));
            }

            let made_current = unsafe {
                (self.make_current)(display, probe_surface, probe_surface, context) == EGL_TRUE
            };
            if !made_current {
                let err = unsafe { (self.get_error)() };
                unsafe {
                    (self.destroy_surface)(display, probe_surface);
                    com_release(tex);
                }
                return Err(format!(
                    "1x1 probe eglMakeCurrent failed (EGL error 0x{err:04X})"
                ));
            }

            unsafe {
                (self.make_current)(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
                (self.destroy_surface)(display, probe_surface);
                com_release(tex);
            }
            Ok(())
        }
    }

    pub struct HeadlessGl {
        d3d11_mod: Hmodule,
        egl_mod: Hmodule,
        gles_mod: Hmodule,
        procs: AngleProcs,
        d3d_device: *mut c_void,
        d3d_context: *mut c_void,
        egl_device: EglDeviceExt,
        display: EglDisplay,
        owns_display: bool,
        surface: EglSurface,
        context: EglContext,
    }

    impl HeadlessGl {
        pub fn create(cache_dir: &Path) -> Result<Self> {
            let egl_mod = load_dll_near_exe("libEGL.dll");
            if egl_mod.is_null() {
                bail!("Could not load libEGL.dll next to executable or on PATH");
            }
            let gles_mod = load_dll_near_exe("libGLESv2.dll");
            if gles_mod.is_null() {
                unsafe { FreeLibrary(egl_mod) };
                bail!("Could not load libGLESv2.dll next to executable or on PATH");
            }
            let d3d11_name = to_wide_nul(Path::new("d3d11.dll"));
            let d3d11_mod = unsafe { LoadLibraryW(d3d11_name.as_ptr()) };
            if d3d11_mod.is_null() {
                unsafe {
                    FreeLibrary(gles_mod);
                    FreeLibrary(egl_mod);
                }
                bail!("Could not load d3d11.dll");
            }

            let d3d11_create_device: FnD3d11CreateDevice =
                unsafe { transmute(load_proc(d3d11_mod, "D3D11CreateDevice")?) };

            let procs = unsafe {
                let get_proc_address: FnEglGetProcAddress =
                    transmute(load_proc(egl_mod, "eglGetProcAddress")?);
                let ext_proc = |name: &str| -> *const c_void {
                    CString::new(name)
                        .map(|c| get_proc_address(c.as_ptr()))
                        .unwrap_or(ptr::null())
                };
                let p_platform = ext_proc("eglGetPlatformDisplayEXT");
                let p_create_dev = ext_proc("eglCreateDeviceANGLE");
                let p_release_dev = ext_proc("eglReleaseDeviceANGLE");
                let p_blob = ext_proc("eglSetBlobCacheFuncsANDROID");
                let p_release_thread =
                    GetProcAddress(egl_mod, CString::new("eglReleaseThread")?.as_ptr());

                AngleProcs {
                    get_display: transmute(load_proc(egl_mod, "eglGetDisplay")?),
                    get_platform_display_ext: (!p_platform.is_null())
                        .then(|| transmute(p_platform)),
                    create_device_angle: (!p_create_dev.is_null()).then(|| transmute(p_create_dev)),
                    release_device_angle: (!p_release_dev.is_null())
                        .then(|| transmute(p_release_dev)),
                    initialize: transmute(load_proc(egl_mod, "eglInitialize")?),
                    terminate: transmute(load_proc(egl_mod, "eglTerminate")?),
                    choose_config: transmute(load_proc(egl_mod, "eglChooseConfig")?),
                    create_context: transmute(load_proc(egl_mod, "eglCreateContext")?),
                    destroy_context: transmute(load_proc(egl_mod, "eglDestroyContext")?),
                    create_pbuffer_surface: transmute(load_proc(
                        egl_mod,
                        "eglCreatePbufferSurface",
                    )?),
                    create_pbuffer_from_client_buffer: transmute(load_proc(
                        egl_mod,
                        "eglCreatePbufferFromClientBuffer",
                    )?),
                    destroy_surface: transmute(load_proc(egl_mod, "eglDestroySurface")?),
                    make_current: transmute(load_proc(egl_mod, "eglMakeCurrent")?),
                    get_error: transmute(load_proc(egl_mod, "eglGetError")?),
                    get_proc_address,
                    query_string: transmute(load_proc(egl_mod, "eglQueryString")?),
                    release_thread: (!p_release_thread.is_null())
                        .then(|| transmute(p_release_thread)),
                    set_blob_cache: (!p_blob.is_null()).then(|| transmute(p_blob)),
                }
            };

            let mut state = Self {
                d3d11_mod,
                egl_mod,
                gles_mod,
                procs,
                d3d_device: ptr::null_mut(),
                d3d_context: ptr::null_mut(),
                egl_device: EGL_NO_DEVICE_EXT,
                display: EGL_NO_DISPLAY,
                owns_display: false,
                surface: EGL_NO_SURFACE,
                context: EGL_NO_CONTEXT,
            };

            let levels = [
                D3D_FEATURE_LEVEL_11_1,
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_10_0,
            ];
            let mut actual_level: u32 = D3D_FEATURE_LEVEL_11_0;
            let mut hr = unsafe {
                d3d11_create_device(
                    ptr::null_mut(),
                    D3D_DRIVER_TYPE_HARDWARE,
                    ptr::null_mut(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    levels.as_ptr(),
                    levels.len() as u32,
                    D3D11_SDK_VERSION,
                    &mut state.d3d_device,
                    &mut actual_level,
                    &mut state.d3d_context,
                )
            };
            if hr < 0 {
                hr = unsafe {
                    d3d11_create_device(
                        ptr::null_mut(),
                        D3D_DRIVER_TYPE_HARDWARE,
                        ptr::null_mut(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        levels[1..].as_ptr(),
                        (levels.len() - 1) as u32,
                        D3D11_SDK_VERSION,
                        &mut state.d3d_device,
                        &mut actual_level,
                        &mut state.d3d_context,
                    )
                };
            }
            if hr < 0 || state.d3d_device.is_null() {
                bail!("D3D11CreateDevice failed (HRESULT 0x{:08X})", hr as u32);
            }

            let try_init_vulkan = |procs: &AngleProcs,
                                   d3d_device: *mut c_void|
             -> std::result::Result<
                (EglDisplay, EglConfig, EglContext, i32),
                String,
            > {
                let Some(get_platform) = procs.get_platform_display_ext else {
                    return Err("eglGetPlatformDisplayEXT is unavailable".to_string());
                };
                let attribs = [
                    EGL_PLATFORM_ANGLE_TYPE_ANGLE,
                    EGL_PLATFORM_ANGLE_TYPE_VULKAN_ANGLE,
                    EGL_NONE,
                ];
                let display = unsafe {
                    get_platform(
                        EGL_PLATFORM_ANGLE_ANGLE,
                        EGL_DEFAULT_DISPLAY,
                        attribs.as_ptr(),
                    )
                };
                if display == EGL_NO_DISPLAY {
                    let err = unsafe { (procs.get_error)() };
                    return Err(format!(
                        "eglGetPlatformDisplayEXT(Vulkan) failed (EGL error 0x{err:04X})"
                    ));
                }

                let mut major = 0;
                let mut minor = 0;
                if unsafe { (procs.initialize)(display, &mut major, &mut minor) } != EGL_TRUE {
                    let err = unsafe { (procs.get_error)() };
                    return Err(format!(
                        "eglInitialize(Vulkan) failed (EGL error 0x{err:04X})"
                    ));
                }

                let (config, context, gles_minor) =
                    match procs.choose_es3_config_and_context(display) {
                        Ok(v) => v,
                        Err(e) => {
                            unsafe { (procs.terminate)(display) };
                            return Err(format!("Vulkan {e}"));
                        }
                    };

                if let Err(probe_err) =
                    procs.probe_d3d11_shared_handle_interop(d3d_device, display, config, context)
                {
                    unsafe {
                        (procs.make_current)(
                            display,
                            EGL_NO_SURFACE,
                            EGL_NO_SURFACE,
                            EGL_NO_CONTEXT,
                        );
                        (procs.destroy_context)(display, context);
                        (procs.terminate)(display);
                    }
                    return Err(probe_err);
                }

                Ok((display, config, context, gles_minor))
            };

            let init_d3d11 = |state: &mut Self| -> Result<(EglConfig, i32)> {
                state.owns_display = false;
                if let (Some(create_dev), Some(get_platform)) = (
                    state.procs.create_device_angle,
                    state.procs.get_platform_display_ext,
                ) {
                    state.egl_device = unsafe {
                        create_dev(EGL_D3D11_DEVICE_ANGLE, state.d3d_device, ptr::null())
                    };
                    if state.egl_device != EGL_NO_DEVICE_EXT {
                        state.display = unsafe {
                            get_platform(EGL_PLATFORM_DEVICE_EXT, state.egl_device, ptr::null())
                        };
                        if state.display != EGL_NO_DISPLAY {
                            state.owns_display = true;
                        } else {
                            if let Some(release_dev) = state.procs.release_device_angle {
                                unsafe { release_dev(state.egl_device) };
                            }
                            state.egl_device = EGL_NO_DEVICE_EXT;
                        }
                    }
                }
                if state.display == EGL_NO_DISPLAY
                    && let Some(get_platform) = state.procs.get_platform_display_ext
                {
                    let attribs = [
                        EGL_PLATFORM_ANGLE_TYPE_ANGLE,
                        EGL_PLATFORM_ANGLE_TYPE_D3D11_ANGLE,
                        EGL_NONE,
                    ];
                    state.display = unsafe {
                        get_platform(
                            EGL_PLATFORM_ANGLE_ANGLE,
                            EGL_DEFAULT_DISPLAY,
                            attribs.as_ptr(),
                        )
                    };
                }
                if state.display == EGL_NO_DISPLAY {
                    state.display = unsafe { (state.procs.get_display)(EGL_DEFAULT_DISPLAY) };
                }
                if state.display == EGL_NO_DISPLAY {
                    let err = unsafe { (state.procs.get_error)() };
                    bail!("ANGLE eglGetPlatformDisplayEXT(D3D11) failed (EGL error 0x{err:04X})");
                }

                let mut major = 0;
                let mut minor = 0;
                if unsafe { (state.procs.initialize)(state.display, &mut major, &mut minor) }
                    != EGL_TRUE
                {
                    let err = unsafe { (state.procs.get_error)() };
                    state.display = EGL_NO_DISPLAY;
                    state.owns_display = false;
                    bail!("ANGLE eglInitialize(D3D11) failed (EGL error 0x{err:04X})");
                }

                let (config, context, gles_minor) = state
                    .procs
                    .choose_es3_config_and_context(state.display)
                    .map_err(|e| anyhow::anyhow!("D3D11 {e}"))?;
                state.context = context;
                Ok((config, gles_minor))
            };

            let (pref, mode_name) = read_angle_backend_preference();
            let config = match pref {
                AngleBackendPreference::Auto => {
                    match try_init_vulkan(&state.procs, state.d3d_device) {
                        Ok((display, cfg, ctx, gles_minor)) => {
                            state.display = display;
                            state.owns_display = true;
                            state.context = ctx;
                            eprintln!(
                                "[rune-shader-warmup] ANGLE backend=Vulkan (RUNE_ANGLE_BACKEND={mode_name}), GLES 3.{gles_minor}, 1x1 D3D11 shared handle probe=PASS"
                            );
                            cfg
                        }
                        Err(reason) => {
                            eprintln!(
                                "[rune-shader-warmup] ANGLE Vulkan unavailable ({reason}); falling back to D3D11"
                            );
                            let (cfg, gles_minor) = init_d3d11(&mut state)?;
                            eprintln!(
                                "[rune-shader-warmup] ANGLE backend=D3D11 (RUNE_ANGLE_BACKEND={mode_name}), GLES 3.{gles_minor}"
                            );
                            cfg
                        }
                    }
                }
                AngleBackendPreference::Vulkan => {
                    let (display, cfg, ctx, gles_minor) =
                        try_init_vulkan(&state.procs, state.d3d_device)
                            .map_err(|e| anyhow::anyhow!("Forced ANGLE Vulkan failed: {e}"))?;
                    state.display = display;
                    state.owns_display = true;
                    state.context = ctx;
                    eprintln!(
                        "[rune-shader-warmup] ANGLE backend=Vulkan (RUNE_ANGLE_BACKEND={mode_name}), GLES 3.{gles_minor}, 1x1 D3D11 shared handle probe=PASS"
                    );
                    cfg
                }
                AngleBackendPreference::D3d11 => {
                    let (cfg, gles_minor) = init_d3d11(&mut state)?;
                    eprintln!(
                        "[rune-shader-warmup] ANGLE backend=D3D11 (RUNE_ANGLE_BACKEND={mode_name}), GLES 3.{gles_minor}"
                    );
                    cfg
                }
            };

            // Configure EGL_ANDROID_blob_cache under `<cache_dir>\angle_blob_cache`.
            if let Some(set_blob_cache) = state.procs.set_blob_cache {
                let exts_ptr = unsafe { (state.procs.query_string)(state.display, EGL_EXTENSIONS) };
                let has_blob_cache = !exts_ptr.is_null()
                    && unsafe { CStr::from_ptr(exts_ptr) }
                        .to_string_lossy()
                        .contains("EGL_ANDROID_blob_cache");
                if has_blob_cache {
                    let blob_root = cache_dir.join("angle_blob_cache");
                    if fs::create_dir_all(&blob_root).is_ok()
                        && let Ok(mut guard) = global_blob_cache().root_dir.lock()
                    {
                        *guard = Some(blob_root);
                        drop(guard);
                        unsafe {
                            set_blob_cache(
                                state.display,
                                set_blob_cache_callback,
                                get_blob_cache_callback,
                            );
                        }
                    }
                }
            }

            let pbuffer_attribs = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
            state.surface = unsafe {
                (state.procs.create_pbuffer_surface)(
                    state.display,
                    config,
                    pbuffer_attribs.as_ptr(),
                )
            };
            if state.surface == EGL_NO_SURFACE {
                let err = unsafe { (state.procs.get_error)() };
                bail!("ANGLE eglCreatePbufferSurface (1x1) failed (EGL error 0x{err:04X})");
            }

            if unsafe {
                (state.procs.make_current)(
                    state.display,
                    state.surface,
                    state.surface,
                    state.context,
                )
            } != EGL_TRUE
            {
                let err = unsafe { (state.procs.get_error)() };
                bail!("ANGLE eglMakeCurrent failed (EGL error 0x{err:04X})");
            }

            Ok(state)
        }

        pub fn create_glow_context(&self) -> glow::Context {
            let get_proc = self.procs.get_proc_address;
            let gles_mod = self.gles_mod;
            unsafe {
                glow::Context::from_loader_function(|name| {
                    let Ok(c_name) = CString::new(name) else {
                        return ptr::null();
                    };
                    let proc = get_proc(c_name.as_ptr());
                    if !proc.is_null() {
                        return proc;
                    }
                    GetProcAddress(gles_mod, c_name.as_ptr())
                })
            }
        }
    }

    impl Drop for HeadlessGl {
        fn drop(&mut self) {
            unsafe {
                if self.display != EGL_NO_DISPLAY {
                    (self.procs.make_current)(
                        self.display,
                        EGL_NO_SURFACE,
                        EGL_NO_SURFACE,
                        EGL_NO_CONTEXT,
                    );
                    if self.surface != EGL_NO_SURFACE {
                        (self.procs.destroy_surface)(self.display, self.surface);
                    }
                    if self.context != EGL_NO_CONTEXT {
                        (self.procs.destroy_context)(self.display, self.context);
                    }
                    if self.owns_display {
                        (self.procs.terminate)(self.display);
                    }
                }
                if self.egl_device != EGL_NO_DEVICE_EXT
                    && let Some(release_dev) = self.procs.release_device_angle
                {
                    release_dev(self.egl_device);
                }
                if let Some(release_thread) = self.procs.release_thread {
                    release_thread();
                }
                com_release(self.d3d_context);
                com_release(self.d3d_device);
                if !self.d3d11_mod.is_null() {
                    FreeLibrary(self.d3d11_mod);
                }
                if !self.gles_mod.is_null() {
                    FreeLibrary(self.gles_mod);
                }
                if !self.egl_mod.is_null() {
                    FreeLibrary(self.egl_mod);
                }
            }
            if let Ok(mut guard) = global_blob_cache().root_dir.lock() {
                *guard = None;
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use std::path::Path;

    use anyhow::{Result, bail};

    pub struct HeadlessGl;

    impl HeadlessGl {
        pub fn create(_cache_dir: &Path) -> Result<Self> {
            bail!("rune-shader-warmup headless EGL backend is only supported on Linux and Windows")
        }

        pub fn create_glow_context(&self) -> glow::Context {
            unreachable!("HeadlessGl::create always fails on unsupported targets")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cli_flags_and_defaults() {
        let defaults = parse_args(["rune-shader-warmup"]).expect("default args");
        assert_eq!(defaults.tier, default_tier());
        assert!(!defaults.json_progress);
        assert!(defaults.dump_weights.is_none());
        assert!(!defaults.show_help);

        let custom = parse_args([
            "rune-shader-warmup",
            "--tier",
            "t1",
            "--cache-dir=/tmp/rune_test_cache",
            "--dump-weights",
            "-",
            "--json-progress",
        ])
        .expect("custom args");
        assert_eq!(custom.tier, DeviceTier::T1);
        assert_eq!(custom.cache_dir, PathBuf::from("/tmp/rune_test_cache"));
        assert_eq!(custom.dump_weights.as_deref(), Some("-"));
        assert!(custom.json_progress);

        assert!(parse_args(["rune-shader-warmup", "--tier", "invalid"]).is_err());
        assert!(parse_args(["rune-shader-warmup", "--unknown"]).is_err());
    }
}
