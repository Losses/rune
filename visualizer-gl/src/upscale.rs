//! GPU image upscaling pipeline for Rune's OpenGL / OpenGL ES 3.0 visualizer.
//!
//! Provides a lazy-compiling, FBO-pooled multi-pass upscaler supporting:
//! - Hardware bilinear baseline (`Bilinear`)
//! - Pixel-art anti-aliased sharp bilinear (`SharpBilinear`)
//! - Contrast-Adaptive Sharpening (`Cas`)
//! - Qualcomm Snapdragon Game Super Resolution v1 (`Sgsr1`, `Sgsr1Edge`)
//! - AMD FidelityFX Super Resolution 1.0 (`Fsr1Easu`, `Fsr1Full`)
//! - Anime4K v4.0 3DGraphics x2 CNN (`Anime4kX2`)
//! - Per-scene 2-layer luma-residual CNN (`SceneCnn`)

use glow::{HasContext, NativeProgram, NativeUniformLocation, NativeVertexArray, PixelUnpackData};
use visualizer::DeviceTier;

use crate::fbo::{FboPool, TextureFormat, TextureSampling, invalidate_color_attachments};
use crate::glsl::{GlslDialect, compile_program_pair, fullscreen_vertex_shader};
use crate::upscale_cnn_weights::{SceneCnnWeights, load_scene_cnn_weights};

const BILINEAR_FRAG_SRC: &str = r#"#version 300 es
precision mediump float;
precision highp int;
precision mediump sampler2D;

layout(location = 0) out mediump vec4 fragColor;

uniform sampler2D uSrcTex;
uniform highp vec2 uInvOutSize;
uniform highp float uFlipYHeight;

void main() {
  highp vec2 fragCoord = vec2(
    gl_FragCoord.x,
    (uFlipYHeight > 0.5) ? (uFlipYHeight - gl_FragCoord.y) : gl_FragCoord.y
  );
  highp vec2 uv = fragCoord * uInvOutSize;
  fragColor = vec4(textureLod(uSrcTex, uv, 0.0).rgb, 1.0);
}
"#;

const SHARP_BILINEAR_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/sharp_bilinear.frag");
const CAS_FRAG_SRC: &str = include_str!("../../lib/shaders/visualizer/upscale/cas.frag");
const SGSR1_FRAG_SRC: &str = include_str!("../../lib/shaders/visualizer/upscale/sgsr1.frag");
const SGSR1_EDGE_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/sgsr1_edge.frag");
const FSR1_EASU_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/fsr1_easu.frag");
const FSR1_RCAS_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/fsr1_rcas.frag");
const ANIME4K_CORE_GLSL: &str =
    include_str!("../../lib/shaders/visualizer/upscale/anime4k_core.glsl");
const ANIME4K_CONV0_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/anime4k_conv0.frag");
const ANIME4K_CONV1_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/anime4k_conv1.frag");
const ANIME4K_CONV2_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/anime4k_conv2.frag");
const ANIME4K_D2S_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/anime4k_d2s.frag");
const SCENE_CNN_CONV0_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/scene_cnn_conv0.frag");
const SCENE_CNN_CONV1_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/scene_cnn_conv1.frag");
const SCENE_CNN_D2S_FRAG_SRC: &str =
    include_str!("../../lib/shaders/visualizer/upscale/scene_cnn_d2s.frag");

const ANIME4K_CORE_INCLUDE_MARKER: &str = "// @include anime4k_core.glsl";

/// Inline `anime4k_core.glsl` into an Anime4K shader so all convolution
/// weights, biases, activations, and NaN/Inf guards live in one source file.
pub fn assemble_anime4k_shader(source: &str) -> String {
    source.replace(ANIME4K_CORE_INCLUDE_MARKER, ANIME4K_CORE_GLSL)
}

const FBO_FSR1_EASU: &str = "upscale_fsr1_easu";
const FBO_A4K_CONV0: &str = "upscale_a4k_conv0";
const FBO_A4K_CONV1: &str = "upscale_a4k_conv1";
const FBO_A4K_CONV2: &str = "upscale_a4k_conv2";

/// Supported GPU spatial upscaling algorithms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UpscaleAlgorithm {
    /// Single-tap hardware bilinear sampling baseline.
    Bilinear,
    /// Single-tap sharp-bilinear pixel-art upscaler.
    SharpBilinear,
    /// Single-pass Contrast-Adaptive Sharpening (CAS/RCAS style).
    Cas,
    /// Snapdragon Game Super Resolution v1 (isotropic Lanczos2).
    Sgsr1,
    /// Snapdragon Game Super Resolution v1 (edge-direction Lanczos2).
    Sgsr1Edge,
    /// AMD FidelityFX Super Resolution 1.0 EASU pass only.
    Fsr1Easu,
    /// Full AMD FidelityFX Super Resolution 1.0 (EASU + RCAS).
    Fsr1Full,
    /// Anime4K v4.0 3DGraphics CNN x2 (4-pass, requires exact 2x scale).
    Anime4kX2,
    /// Per-scene 2-layer luma-residual CNN x2 (3-pass, requires exact 2x scale).
    SceneCnn,
}

impl UpscaleAlgorithm {
    /// All supported algorithms in benchmark order.
    pub const ALL: &'static [Self] = &[
        Self::Bilinear,
        Self::SharpBilinear,
        Self::Cas,
        Self::Sgsr1,
        Self::Sgsr1Edge,
        Self::Fsr1Easu,
        Self::Fsr1Full,
        Self::Anime4kX2,
        Self::SceneCnn,
    ];

    /// Short canonical identifier for logs, tables, and config files.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bilinear => "bilinear",
            Self::SharpBilinear => "sharp_bilinear",
            Self::Cas => "cas",
            Self::Sgsr1 => "sgsr1",
            Self::Sgsr1Edge => "sgsr1_edge",
            Self::Fsr1Easu => "fsr1_easu",
            Self::Fsr1Full => "fsr1_full",
            Self::Anime4kX2 => "anime4k_x2",
            Self::SceneCnn => "scene_cnn",
        }
    }

    /// Returns `true` if the algorithm requires `out_size == (2 * in_w, 2 * in_h)`.
    pub const fn requires_fixed_2x(self) -> bool {
        matches!(self, Self::Anime4kX2 | Self::SceneCnn)
    }

    /// Number of fullscreen render passes executed per frame.
    pub const fn pass_count(self) -> usize {
        match self {
            Self::Bilinear
            | Self::SharpBilinear
            | Self::Cas
            | Self::Sgsr1
            | Self::Sgsr1Edge
            | Self::Fsr1Easu => 1,
            Self::Fsr1Full => 2,
            Self::SceneCnn => 3,
            Self::Anime4kX2 => 4,
        }
    }
}

/// Per-scene spatial upscale policy selected for the active device tier.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UpscalePolicy {
    /// Spatial upscaling algorithm to execute in the SDR bypass path.
    pub algorithm: UpscaleAlgorithm,
    /// Algorithm sharpness parameter.
    pub sharpness: f32,
}

/// Fallback analytical policy when `SceneCnn` cannot run (non-2x scale or no
/// trained weight blob for `(scene_name, tier)`).
pub fn fallback_policy_for_scene(scene_name: &str, tier: DeviceTier) -> UpscalePolicy {
    match scene_name {
        "paperclip" | "meadow" => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Bilinear,
            sharpness: 0.0,
        },
        "armillary" | "emoji-tunnel" | "growth" | "torii-sea" => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Sgsr1,
            sharpness: 2.0,
        },
        "bellamy" | "crt-wall" | "neon-street" => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Cas,
            sharpness: if tier == DeviceTier::T0 { 0.35 } else { 0.25 },
        },
        _ => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Bilinear,
            sharpness: 0.0,
        },
    }
}

/// Resolve the spatial upscale policy when a scene renders at half-resolution
/// (`0.5x`) and upscales 2x to the output target.
///
/// - On `T0` / `T1`: the 4 winning continuous 3D scenes (`armillary`,
///   `bellamy`, `emoji-tunnel`, `torii-sea`) use `SceneCnn` with their
///   same-tier (`t0` / `t1`) FP16 weights; `growth` uses `Sgsr1` (`2.0`);
///   `crt-wall` and `neon-street` use `Cas` (`0.35` on `T0`, `0.25` on `T1`);
///   `paperclip` and `meadow` use `Bilinear` (`nearest_blit` preserved).
/// - On `T2` / `T3` half-res: the 5 winning continuous scenes (`armillary`,
///   `bellamy`, `emoji-tunnel`, `growth`, `torii-sea`) use `SceneCnn` (`high`
///   weights); `crt-wall` and `neon-street` use `Cas` (`0.25`).
pub fn halfres_policy_for_scene(scene_name: &str, tier: DeviceTier) -> UpscalePolicy {
    match tier {
        DeviceTier::T0 | DeviceTier::T1 => match scene_name {
            "paperclip" | "meadow" => UpscalePolicy {
                algorithm: UpscaleAlgorithm::Bilinear,
                sharpness: 0.0,
            },
            "armillary" | "bellamy" | "emoji-tunnel" | "torii-sea" => UpscalePolicy {
                algorithm: UpscaleAlgorithm::SceneCnn,
                sharpness: 0.0,
            },
            "growth" | "crt-wall" | "neon-street" => fallback_policy_for_scene(scene_name, tier),
            _ => UpscalePolicy {
                algorithm: UpscaleAlgorithm::Bilinear,
                sharpness: 0.0,
            },
        },
        DeviceTier::T2 | DeviceTier::T3 => match scene_name {
            "armillary" | "bellamy" | "emoji-tunnel" | "growth" | "torii-sea" => UpscalePolicy {
                algorithm: UpscaleAlgorithm::SceneCnn,
                sharpness: 0.0,
            },
            "crt-wall" | "neon-street" => UpscalePolicy {
                algorithm: UpscaleAlgorithm::Cas,
                sharpness: 0.25,
            },
            _ => UpscalePolicy {
                algorithm: UpscaleAlgorithm::Bilinear,
                sharpness: 0.0,
            },
        },
    }
}

/// Resolve the default [`UpscalePolicy`] for a scene slug and device tier.
///
/// - T2 / T3 return `Bilinear` by default (full native resolution); use
///   [`halfres_policy_for_scene`] when half-res scaling is active on T2 / T3.
/// - On T0 / T1:
///   - `"paperclip"` and `"meadow"` return `Bilinear` so `nearest_blit`
///     preserves their pixel-art grid undistorted.
///   - Winning same-tier scenes (`"armillary"`, `"bellamy"`, `"emoji-tunnel"`,
///     `"torii-sea"`) use `SceneCnn`; `"growth"` uses `Sgsr1`; `"crt-wall"` and
///     `"neon-street"` use `Cas`.
pub fn default_policy_for_scene(scene_name: &str, tier: DeviceTier) -> UpscalePolicy {
    match tier {
        DeviceTier::T2 | DeviceTier::T3 => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Bilinear,
            sharpness: 0.0,
        },
        DeviceTier::T0 | DeviceTier::T1 => halfres_policy_for_scene(scene_name, tier),
    }
}

/// Compute AMD FSR 1.0 EASU uniform constants matching `fsr1_easu.frag`.
///
/// Returns `(uCon0, uCon1, uCon2, uCon3)`:
/// - `uCon0`: `xy = in / out`, `zw = 0.5 * in / out - 0.5`
/// - `uCon1`: `xy = 1.0 / in`, `zw = (1.0, -1.0) / in`
/// - `uCon2`: `xy = (-1.0, 2.0) / in`, `zw = (1.0, 2.0) / in`
/// - `uCon3`: `xy = (0.0, 4.0) / in`, `zw = (inW - 1, inH - 1)`
pub fn fsr_easu_con(
    in_size: (u32, u32),
    out_size: (u32, u32),
) -> ([f32; 4], [f32; 4], [f32; 4], [f32; 4]) {
    let in_w = in_size.0.max(1) as f32;
    let in_h = in_size.1.max(1) as f32;
    let out_w = out_size.0.max(1) as f32;
    let out_h = out_size.1.max(1) as f32;

    let inv_w = 1.0 / in_w;
    let inv_h = 1.0 / in_h;
    let scale_x = in_w / out_w;
    let scale_y = in_h / out_h;

    let con0 = [scale_x, scale_y, 0.5 * scale_x - 0.5, 0.5 * scale_y - 0.5];
    let con1 = [inv_w, inv_h, inv_w, -inv_h];
    let con2 = [-inv_w, 2.0 * inv_h, inv_w, 2.0 * inv_h];
    let con3 = [0.0, 4.0 * inv_h, in_w - 1.0, in_h - 1.0];
    (con0, con1, con2, con3)
}

/// Compute AMD FSR 1.0 RCAS uniform constant matching `fsr1_rcas.frag`.
///
/// `sharpness_stops` is in FSR attenuation stops (`0.0` = maximum sharpening,
/// `2.0` = minimal sharpening). `uRcasCon.x = exp2(-sharpness_stops)`.
pub fn fsr_rcas_con(sharpness_stops: f32, size: (u32, u32)) -> [f32; 4] {
    let max_x = size.0.saturating_sub(1) as f32;
    let max_y = size.1.saturating_sub(1) as f32;
    let stops = sharpness_stops.clamp(0.0, 2.0);
    [(-stops).exp2(), 0.0, max_x, max_y]
}

struct CachedProgram {
    program: NativeProgram,
    u_src_tex: Option<NativeUniformLocation>,
    u_params: Option<NativeUniformLocation>,
    u_out_size: Option<NativeUniformLocation>,
    u_inv_out_size: Option<NativeUniformLocation>,
    u_inv_size: Option<NativeUniformLocation>,
    u_flip_y_height: Option<NativeUniformLocation>,
    u_viewport_info: Option<NativeUniformLocation>,
    u_sharpness: Option<NativeUniformLocation>,
    u_con0: Option<NativeUniformLocation>,
    u_con1: Option<NativeUniformLocation>,
    u_con2: Option<NativeUniformLocation>,
    u_con3: Option<NativeUniformLocation>,
    u_rcas_con: Option<NativeUniformLocation>,
    u_conv_tex: Option<NativeUniformLocation>,
    u_w0: Option<NativeUniformLocation>,
    u_b0: Option<NativeUniformLocation>,
    u_w1: Option<NativeUniformLocation>,
    u_b1: Option<NativeUniformLocation>,
}

impl CachedProgram {
    unsafe fn compile(
        gl: &glow::Context,
        dialect: GlslDialect,
        use_es310: bool,
        name: &str,
        fs_source: &str,
        src_sampler_name: &str,
        conv_sampler_name: Option<&str>,
    ) -> Result<Self, String> {
        let vs_raw = fullscreen_vertex_shader(dialect);
        let (vs_owned, fs_owned);
        let (vs_src, fs_src) = if use_es310 && dialect == GlslDialect::Es300 {
            vs_owned = promote_es310(vs_raw);
            fs_owned = promote_es310(fs_source);
            (vs_owned.as_str(), fs_owned.as_str())
        } else {
            (vs_raw, fs_source)
        };
        let program = compile_program_pair(gl, dialect, name, vs_src, fs_src, None)
            .map_err(|e| e.to_string())?;
        let cached = unsafe {
            Self {
                u_src_tex: gl.get_uniform_location(program, src_sampler_name),
                u_params: gl.get_uniform_location(program, "uParams"),
                u_out_size: gl.get_uniform_location(program, "uOutSize"),
                u_inv_out_size: gl.get_uniform_location(program, "uInvOutSize"),
                u_inv_size: gl.get_uniform_location(program, "uInvSize"),
                u_flip_y_height: gl.get_uniform_location(program, "uFlipYHeight"),
                u_viewport_info: gl.get_uniform_location(program, "uViewportInfo"),
                u_sharpness: gl.get_uniform_location(program, "uSharpness"),
                u_con0: gl.get_uniform_location(program, "uCon0"),
                u_con1: gl.get_uniform_location(program, "uCon1"),
                u_con2: gl.get_uniform_location(program, "uCon2"),
                u_con3: gl.get_uniform_location(program, "uCon3"),
                u_rcas_con: gl.get_uniform_location(program, "uRcasCon"),
                u_conv_tex: conv_sampler_name.and_then(|s| gl.get_uniform_location(program, s)),
                u_w0: gl.get_uniform_location(program, "uW0"),
                u_b0: gl.get_uniform_location(program, "uB0"),
                u_w1: gl.get_uniform_location(program, "uW1"),
                u_b1: gl.get_uniform_location(program, "uB1"),
                program,
            }
        };
        Ok(cached)
    }

    unsafe fn destroy(self, gl: &glow::Context) {
        unsafe { gl.delete_program(self.program) };
    }
}

/// Lazy-compiling GPU upscaling pipeline with pooled intermediate FBOs.
///
/// Automatically selects the single-source `UPSCALE_FIXED_2X` specialized
/// shader variant for [`UpscaleAlgorithm::Sgsr1`] whenever
/// `out_size == (in_size.0 * 2, in_size.1 * 2)`, compiling it lazily on first
/// use and falling back seamlessly to the generic variant for any non-2x
/// scale. (`Cas` remains on its generic single-pass shader because
/// `textureLodOffset` regresses on Mali-G52 Bifrost.)
///
/// [`UpscaleAlgorithm::Anime4kX2`] stays on the 4-pass fragment pipeline
/// sharing a single-source convolution core (`anime4k_core.glsl`). A 2-stage
/// GLES 3.1 compute + shared-memory fusion (`conv0+conv1` and `conv2+d2s`) was
/// benchmarked on Mali-G52 r1 (Panfrost Mesa 22.3.6) and rejected: even at
/// 2 threads with zero spills, halo recomputation, L1/L2-backed shared-memory
/// LS pressure (`12.0 ldst`), `imageStore` + blit overhead, and a Panfrost
/// Mesa 22.3.6 shared-memory race regressed `512x384 -> 1024x768` from
/// `12.04 ms` to `15.10–16.43 ms`.
#[derive(Default)]
pub struct UpscalerPipeline {
    fbo_pool: FboPool,
    vao: Option<NativeVertexArray>,
    disable_fixed_2x: bool,
    bilinear: Option<CachedProgram>,
    sharp_bilinear: Option<CachedProgram>,
    cas: Option<CachedProgram>,
    sgsr1: Option<CachedProgram>,
    sgsr1_2x: Option<CachedProgram>,
    sgsr1_edge: Option<CachedProgram>,
    fsr1_easu: Option<CachedProgram>,
    fsr1_rcas: Option<CachedProgram>,
    anime4k_conv0: Option<CachedProgram>,
    anime4k_conv1: Option<CachedProgram>,
    anime4k_conv2: Option<CachedProgram>,
    anime4k_d2s: Option<CachedProgram>,
    scene_cnn_conv0: Option<CachedProgram>,
    scene_cnn_conv1: Option<CachedProgram>,
    scene_cnn_d2s: Option<CachedProgram>,
    cached_cnn_key: Option<(String, DeviceTier)>,
    cached_cnn_weights: Option<SceneCnnWeights>,
}

/// Preprocessor directive injected after `#version` to compile exact-2x
/// specialized variants from the single-source `.frag` shaders.
pub const UPSCALE_FIXED_2X_DEFINE: &str = "#define UPSCALE_FIXED_2X 1";

/// Returns `true` when `out_size` is an exact 2x upscale of `in_size`.
pub const fn is_exact_2x(in_size: (u32, u32), out_size: (u32, u32)) -> bool {
    in_size.0 > 0
        && in_size.1 > 0
        && out_size.0 == in_size.0.saturating_mul(2)
        && out_size.1 == in_size.1.saturating_mul(2)
}

/// Inject a preprocessor directive immediately after the `#version` line so a
/// single `.frag` source file can be compiled into specialized variants.
pub fn inject_glsl_define(source: &str, define_line: &str) -> String {
    if let Some((first, rest)) = source.split_once('\n') {
        format!("{first}\n{define_line}\n{rest}")
    } else {
        format!("{source}\n{define_line}\n")
    }
}

/// Promote `#version 300 es` to `#version 310 es` on OpenGL ES 3.1+ contexts
/// so shaders with `#if __VERSION__ >= 310` can use native `textureGather`.
pub fn promote_es310(source: &str) -> String {
    if let Some(rest) = source.strip_prefix("#version 300 es") {
        format!("#version 310 es{rest}")
    } else {
        source.replacen("#version 300 es", "#version 310 es", 1)
    }
}

impl UpscalerPipeline {
    pub fn new() -> Self {
        let disable_fixed_2x =
            std::env::var("RUNE_UPSCALE_NO_FIXED_2X").ok().as_deref() == Some("1");
        Self {
            disable_fixed_2x,
            ..Self::default()
        }
    }

    /// Enable or disable automatic `UPSCALE_FIXED_2X` fast-path selection
    /// (useful for A/B benchmarking and pixel-parity verification).
    pub fn set_fixed_2x_enabled(&mut self, enabled: bool) {
        self.disable_fixed_2x = !enabled;
    }

    fn dialect_for_context(gl: &glow::Context) -> GlslDialect {
        if gl.version().is_embedded {
            GlslDialect::Es300
        } else {
            GlslDialect::Core330
        }
    }

    /// Returns `true` when the active context is OpenGL ES 3.1 or newer
    /// (supports `#version 310 es` and core `textureGather`).
    pub fn is_gles31_plus(gl: &glow::Context) -> bool {
        let v = gl.version();
        v.is_embedded && (v.major > 3 || (v.major == 3 && v.minor >= 1))
    }

    /// Probes once whether `GL_R11F_G11F_B10F` is color-renderable on the
    /// active GL / GLES context by checking `GL_FRAMEBUFFER_COMPLETE`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES 3.0+ context.
    pub unsafe fn probe_r11g11b10f_renderable(gl: &glow::Context) -> bool {
        while unsafe { gl.get_error() } != glow::NO_ERROR {}
        let (internal_format, pixel_format, pixel_type) = TextureFormat::R11g11b10f.gl_params();
        let tex = match unsafe { gl.create_texture() } {
            Ok(t) => t,
            Err(_) => return false,
        };
        let fbo = match unsafe { gl.create_framebuffer() } {
            Ok(f) => f,
            Err(_) => {
                unsafe { gl.delete_texture(tex) };
                return false;
            }
        };
        let renderable = unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal_format,
                4,
                4,
                0,
                pixel_format,
                pixel_type,
                PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            let err = gl.get_error();
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.delete_framebuffer(fbo);
            gl.delete_texture(tex);
            err == glow::NO_ERROR && status == glow::FRAMEBUFFER_COMPLETE
        };
        while unsafe { gl.get_error() } != glow::NO_ERROR {}
        renderable
    }

    unsafe fn ensure_vao(&mut self, gl: &glow::Context) -> Result<NativeVertexArray, String> {
        if let Some(vao) = self.vao {
            return Ok(vao);
        }
        let vao = unsafe { gl.create_vertex_array() }?;
        self.vao = Some(vao);
        Ok(vao)
    }

    /// Upscale `src_tex` from `in_size` to `out_size` into `target_fbo`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES 3.0+ context.
    /// Callers using `Bilinear`, `SharpBilinear`, `Cas`, `Sgsr1`, `Sgsr1Edge`,
    /// or `Anime4kX2` should ensure `src_tex` uses `GL_LINEAR` + `CLAMP_TO_EDGE`.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &mut self,
        gl: &glow::Context,
        algo: UpscaleAlgorithm,
        src_tex: glow::Texture,
        in_size: (u32, u32),
        out_size: (u32, u32),
        target_fbo: Option<glow::Framebuffer>,
        flip_y: bool,
        sharpness: f32,
    ) -> Result<(), String> {
        if in_size.0 == 0 || in_size.1 == 0 || out_size.0 == 0 || out_size.1 == 0 {
            return Err(format!(
                "Invalid upscale dimensions: in={in_size:?}, out={out_size:?}"
            ));
        }
        if algo.requires_fixed_2x()
            && (out_size.0 != in_size.0.saturating_mul(2)
                || out_size.1 != in_size.1.saturating_mul(2))
        {
            return Err(format!(
                "Algorithm '{}' requires exact 2x scale (got {in_size:?} -> {out_size:?})",
                algo.as_str()
            ));
        }

        let dialect = Self::dialect_for_context(gl);
        let use_es310 = Self::is_gles31_plus(gl);
        let use_fixed_2x = !self.disable_fixed_2x && is_exact_2x(in_size, out_size);
        let vao = unsafe { self.ensure_vao(gl) }?;
        let flip_h = if flip_y { out_size.1 as f32 } else { 0.0 };
        let in_w = in_size.0 as f32;
        let in_h = in_size.1 as f32;
        let inv_in = [1.0 / in_w, 1.0 / in_h];
        let out_w = out_size.0 as f32;
        let out_h = out_size.1 as f32;
        let inv_out = [1.0 / out_w, 1.0 / out_h];

        unsafe {
            gl.bind_vertex_array(Some(vao));
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::CULL_FACE);
        }

        match algo {
            UpscaleAlgorithm::Bilinear => {
                if self.bilinear.is_none() {
                    self.bilinear = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            false,
                            "upscale_bilinear",
                            BILINEAR_FRAG_SRC,
                            "uSrcTex",
                            None,
                        )?
                    });
                }
                let prog = self.bilinear.as_ref().unwrap();
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(prog.program));
                    bind_tex_unit(gl, 0, src_tex, prog.u_src_tex.as_ref());
                    gl.uniform_2_f32(prog.u_out_size.as_ref(), out_w, out_h);
                    gl.uniform_2_f32(prog.u_inv_out_size.as_ref(), inv_out[0], inv_out[1]);
                    gl.uniform_1_f32(prog.u_flip_y_height.as_ref(), flip_h);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
            UpscaleAlgorithm::SharpBilinear => {
                if self.sharp_bilinear.is_none() {
                    self.sharp_bilinear = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            false,
                            "upscale_sharp_bilinear",
                            SHARP_BILINEAR_FRAG_SRC,
                            "uSrcTex",
                            None,
                        )?
                    });
                }
                let prog = self.sharp_bilinear.as_ref().unwrap();
                let scale_x = (out_w * inv_in[0]).max(1.0);
                let scale_y = (out_h * inv_in[1]).max(1.0);
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(prog.program));
                    bind_tex_unit(gl, 0, src_tex, prog.u_src_tex.as_ref());
                    gl.uniform_4_f32(
                        prog.u_params.as_ref(),
                        inv_in[0],
                        inv_in[1],
                        sharpness.clamp(0.0, 1.0),
                        0.0,
                    );
                    gl.uniform_4_f32(
                        prog.u_viewport_info.as_ref(),
                        in_w * inv_out[0],
                        in_h * inv_out[1],
                        scale_x,
                        scale_y,
                    );
                    gl.uniform_2_f32(prog.u_inv_out_size.as_ref(), inv_out[0], inv_out[1]);
                    gl.uniform_1_f32(prog.u_flip_y_height.as_ref(), flip_h);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
            UpscaleAlgorithm::Cas => {
                if self.cas.is_none() {
                    self.cas = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            false,
                            "upscale_cas",
                            CAS_FRAG_SRC,
                            "uSrcTex",
                            None,
                        )?
                    });
                }
                let prog = self.cas.as_ref().unwrap();
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(prog.program));
                    bind_tex_unit(gl, 0, src_tex, prog.u_src_tex.as_ref());
                    gl.uniform_4_f32(
                        prog.u_params.as_ref(),
                        inv_in[0],
                        inv_in[1],
                        sharpness.clamp(0.0, 1.0),
                        0.0,
                    );
                    gl.uniform_2_f32(prog.u_out_size.as_ref(), out_w, out_h);
                    gl.uniform_2_f32(prog.u_inv_out_size.as_ref(), inv_out[0], inv_out[1]);
                    gl.uniform_1_f32(prog.u_flip_y_height.as_ref(), flip_h);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
            UpscaleAlgorithm::Sgsr1 => {
                let prog = if use_fixed_2x {
                    if self.sgsr1_2x.is_none() {
                        let src_2x = inject_glsl_define(SGSR1_FRAG_SRC, UPSCALE_FIXED_2X_DEFINE);
                        self.sgsr1_2x = Some(unsafe {
                            CachedProgram::compile(
                                gl,
                                dialect,
                                use_es310,
                                "upscale_sgsr1_2x",
                                &src_2x,
                                "uTex",
                                None,
                            )?
                        });
                    }
                    self.sgsr1_2x.as_ref().unwrap()
                } else {
                    if self.sgsr1.is_none() {
                        self.sgsr1 = Some(unsafe {
                            CachedProgram::compile(
                                gl,
                                dialect,
                                use_es310,
                                "upscale_sgsr1",
                                SGSR1_FRAG_SRC,
                                "uTex",
                                None,
                            )?
                        });
                    }
                    self.sgsr1.as_ref().unwrap()
                };
                let sgsr_sharp = (sharpness.clamp(0.0, 1.0) * 2.0).max(0.0);
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(prog.program));
                    bind_tex_unit(gl, 0, src_tex, prog.u_src_tex.as_ref());
                    gl.uniform_4_f32(
                        prog.u_viewport_info.as_ref(),
                        inv_in[0],
                        inv_in[1],
                        in_w,
                        in_h,
                    );
                    gl.uniform_2_f32(prog.u_out_size.as_ref(), out_w, out_h);
                    gl.uniform_2_f32(prog.u_inv_out_size.as_ref(), inv_out[0], inv_out[1]);
                    gl.uniform_1_f32(prog.u_flip_y_height.as_ref(), flip_h);
                    gl.uniform_1_f32(prog.u_sharpness.as_ref(), sgsr_sharp);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
            UpscaleAlgorithm::Sgsr1Edge => {
                if self.sgsr1_edge.is_none() {
                    self.sgsr1_edge = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            use_es310,
                            "upscale_sgsr1_edge",
                            SGSR1_EDGE_FRAG_SRC,
                            "uTex",
                            None,
                        )?
                    });
                }
                let prog = self.sgsr1_edge.as_ref().unwrap();
                let sgsr_sharp = (sharpness.clamp(0.0, 1.0) * 2.0).max(0.0);
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(prog.program));
                    bind_tex_unit(gl, 0, src_tex, prog.u_src_tex.as_ref());
                    gl.uniform_4_f32(
                        prog.u_viewport_info.as_ref(),
                        inv_in[0],
                        inv_in[1],
                        in_w,
                        in_h,
                    );
                    gl.uniform_2_f32(prog.u_out_size.as_ref(), out_w, out_h);
                    gl.uniform_2_f32(prog.u_inv_out_size.as_ref(), inv_out[0], inv_out[1]);
                    gl.uniform_1_f32(prog.u_flip_y_height.as_ref(), flip_h);
                    gl.uniform_1_f32(prog.u_sharpness.as_ref(), sgsr_sharp);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
            UpscaleAlgorithm::Fsr1Easu => {
                if self.fsr1_easu.is_none() {
                    self.fsr1_easu = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            use_es310,
                            "upscale_fsr1_easu",
                            FSR1_EASU_FRAG_SRC,
                            "uSource",
                            None,
                        )?
                    });
                }
                let (c0, c1, c2, c3) = fsr_easu_con(in_size, out_size);
                let prog = self.fsr1_easu.as_ref().unwrap();
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(prog.program));
                    bind_tex_unit(gl, 0, src_tex, prog.u_src_tex.as_ref());
                    gl.uniform_4_f32(prog.u_con0.as_ref(), c0[0], c0[1], c0[2], c0[3]);
                    gl.uniform_4_f32(prog.u_con1.as_ref(), c1[0], c1[1], c1[2], c1[3]);
                    gl.uniform_4_f32(prog.u_con2.as_ref(), c2[0], c2[1], c2[2], c2[3]);
                    gl.uniform_4_f32(prog.u_con3.as_ref(), c3[0], c3[1], c3[2], c3[3]);
                    gl.uniform_1_f32(prog.u_flip_y_height.as_ref(), flip_h);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
            UpscaleAlgorithm::Fsr1Full => {
                if self.fsr1_easu.is_none() {
                    self.fsr1_easu = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            use_es310,
                            "upscale_fsr1_easu",
                            FSR1_EASU_FRAG_SRC,
                            "uSource",
                            None,
                        )?
                    });
                }
                if self.fsr1_rcas.is_none() {
                    self.fsr1_rcas = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            false,
                            "upscale_fsr1_rcas",
                            FSR1_RCAS_FRAG_SRC,
                            "uSource",
                            None,
                        )?
                    });
                }

                // Keep RGBA8 for the EASU -> RCAS intermediate target: R11G11B10F uses the
                // same 4 B/px bandwidth but its 6/5-bit mantissa causes 8..10/255 max diff
                // after RCAS sharpening on both AMD Radeon 780M and Mali-G52.
                let (easu_fbo, easu_tex) = unsafe {
                    self.fbo_pool
                        .ensure_target_with_format(
                            gl,
                            FBO_FSR1_EASU,
                            out_size.0,
                            out_size.1,
                            TextureFormat::Rgba8,
                            TextureSampling::nearest_clamp(),
                        )
                        .map_err(|e| e.to_string())?
                };

                let (c0, c1, c2, c3) = fsr_easu_con(in_size, out_size);
                let easu_prog = self.fsr1_easu.as_ref().unwrap();
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(easu_fbo));
                    invalidate_color_attachments(gl, 1);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(easu_prog.program));
                    bind_tex_unit(gl, 0, src_tex, easu_prog.u_src_tex.as_ref());
                    gl.uniform_4_f32(easu_prog.u_con0.as_ref(), c0[0], c0[1], c0[2], c0[3]);
                    gl.uniform_4_f32(easu_prog.u_con1.as_ref(), c1[0], c1[1], c1[2], c1[3]);
                    gl.uniform_4_f32(easu_prog.u_con2.as_ref(), c2[0], c2[1], c2[2], c2[3]);
                    gl.uniform_4_f32(easu_prog.u_con3.as_ref(), c3[0], c3[1], c3[2], c3[3]);
                    gl.uniform_1_f32(easu_prog.u_flip_y_height.as_ref(), 0.0);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }

                // Map normalized sharpness [0.0, 1.0] (1.0 = sharpest) to FSR stops [2.0, 0.0].
                let rcas_stops = (1.0 - sharpness.clamp(0.0, 1.0)) * 2.0;
                let rcon = fsr_rcas_con(rcas_stops, out_size);
                let rcas_prog = self.fsr1_rcas.as_ref().unwrap();
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(rcas_prog.program));
                    bind_tex_unit(gl, 0, easu_tex, rcas_prog.u_src_tex.as_ref());
                    gl.uniform_4_f32(
                        rcas_prog.u_rcas_con.as_ref(),
                        rcon[0],
                        rcon[1],
                        rcon[2],
                        rcon[3],
                    );
                    gl.uniform_1_f32(rcas_prog.u_flip_y_height.as_ref(), flip_h);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    // Discard transient EASU FBO contents on mobile TBDR GPUs.
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(easu_fbo));
                    invalidate_color_attachments(gl, 1);
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                }
            }
            UpscaleAlgorithm::Anime4kX2 => {
                if self.anime4k_conv0.is_none() {
                    let src = assemble_anime4k_shader(ANIME4K_CONV0_FRAG_SRC);
                    self.anime4k_conv0 = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            false,
                            "upscale_anime4k_conv0",
                            &src,
                            "uInput",
                            None,
                        )?
                    });
                }
                if self.anime4k_conv1.is_none() {
                    let src = assemble_anime4k_shader(ANIME4K_CONV1_FRAG_SRC);
                    self.anime4k_conv1 = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            false,
                            "upscale_anime4k_conv1",
                            &src,
                            "uConv0",
                            None,
                        )?
                    });
                }
                if self.anime4k_conv2.is_none() {
                    let src = assemble_anime4k_shader(ANIME4K_CONV2_FRAG_SRC);
                    self.anime4k_conv2 = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            false,
                            "upscale_anime4k_conv2",
                            &src,
                            "uConv1",
                            None,
                        )?
                    });
                }
                if self.anime4k_d2s.is_none() {
                    self.anime4k_d2s = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            dialect,
                            false,
                            "upscale_anime4k_d2s",
                            ANIME4K_D2S_FRAG_SRC,
                            "uInput",
                            Some("uConv2"),
                        )?
                    });
                }

                let (c0_fbo, c0_tex) = unsafe {
                    self.fbo_pool
                        .ensure_target_with_format(
                            gl,
                            FBO_A4K_CONV0,
                            in_size.0,
                            in_size.1,
                            TextureFormat::Rgba16f,
                            TextureSampling::nearest_clamp(),
                        )
                        .map_err(|e| e.to_string())?
                };
                let (c1_fbo, c1_tex) = unsafe {
                    self.fbo_pool
                        .ensure_target_with_format(
                            gl,
                            FBO_A4K_CONV1,
                            in_size.0,
                            in_size.1,
                            TextureFormat::Rgba16f,
                            TextureSampling::nearest_clamp(),
                        )
                        .map_err(|e| e.to_string())?
                };
                let (c2_fbo, c2_tex) = unsafe {
                    self.fbo_pool
                        .ensure_target_with_format(
                            gl,
                            FBO_A4K_CONV2,
                            in_size.0,
                            in_size.1,
                            TextureFormat::Rgba16f,
                            TextureSampling::nearest_clamp(),
                        )
                        .map_err(|e| e.to_string())?
                };

                let conv0_prog = self.anime4k_conv0.as_ref().unwrap();
                let conv1_prog = self.anime4k_conv1.as_ref().unwrap();
                let conv2_prog = self.anime4k_conv2.as_ref().unwrap();
                let d2s_prog = self.anime4k_d2s.as_ref().unwrap();

                unsafe {
                    // Pass 0: Input -> conv0 (RGBA16F at in_size)
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c0_fbo));
                    invalidate_color_attachments(gl, 1);
                    gl.viewport(0, 0, in_size.0 as i32, in_size.1 as i32);
                    gl.use_program(Some(conv0_prog.program));
                    bind_tex_unit(gl, 0, src_tex, conv0_prog.u_src_tex.as_ref());
                    gl.uniform_2_f32(conv0_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    // Pass 1: conv0 -> conv1 (RGBA16F at in_size)
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c1_fbo));
                    invalidate_color_attachments(gl, 1);
                    gl.use_program(Some(conv1_prog.program));
                    bind_tex_unit(gl, 0, c0_tex, conv1_prog.u_src_tex.as_ref());
                    gl.uniform_2_f32(conv1_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    // Discard conv0 now that conv1 has consumed it.
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c0_fbo));
                    invalidate_color_attachments(gl, 1);

                    // Pass 2: conv1 -> conv2 (RGBA16F at in_size)
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c2_fbo));
                    invalidate_color_attachments(gl, 1);
                    gl.use_program(Some(conv2_prog.program));
                    bind_tex_unit(gl, 0, c1_tex, conv2_prog.u_src_tex.as_ref());
                    gl.uniform_2_f32(conv2_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    // Discard conv1 now that conv2 has consumed it.
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c1_fbo));
                    invalidate_color_attachments(gl, 1);

                    // Pass 3: Depth-to-Space 2x + base blend -> target_fbo (out_size)
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(d2s_prog.program));
                    bind_tex_unit(gl, 0, src_tex, d2s_prog.u_src_tex.as_ref());
                    bind_tex_unit(gl, 1, c2_tex, d2s_prog.u_conv_tex.as_ref());
                    gl.uniform_2_f32(d2s_prog.u_inv_out_size.as_ref(), inv_out[0], inv_out[1]);
                    gl.uniform_1_f32(d2s_prog.u_flip_y_height.as_ref(), flip_h);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    // Discard conv2 now that d2s has consumed it.
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c2_fbo));
                    invalidate_color_attachments(gl, 1);
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                }
            }
            UpscaleAlgorithm::SceneCnn => {
                unsafe {
                    gl.bind_vertex_array(None);
                }
                return Err(
                    "UpscaleAlgorithm::SceneCnn requires per-scene weights; call draw_for_scene or draw_scene_cnn_with_weights"
                        .to_string(),
                );
            }
        }

        unsafe {
            gl.bind_vertex_array(None);
        }
        Ok(())
    }

    /// Upscale `src_tex` for a specific `(scene_slug, tier)`.
    ///
    /// When `algo == UpscaleAlgorithm::SceneCnn`, uses the embedded FP16
    /// weights for `(scene_slug, tier)` if `out_size == (2 * in_w, 2 * in_h)`
    /// and a weight blob exists; otherwise automatically falls back to
    /// [`fallback_policy_for_scene`] (`Sgsr1`, `Cas`, or `Bilinear`).
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES 3.0+ context.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_for_scene(
        &mut self,
        gl: &glow::Context,
        algo: UpscaleAlgorithm,
        scene_slug: &str,
        tier: DeviceTier,
        src_tex: glow::Texture,
        in_size: (u32, u32),
        out_size: (u32, u32),
        target_fbo: Option<glow::Framebuffer>,
        flip_y: bool,
        sharpness: f32,
    ) -> Result<(), String> {
        if algo != UpscaleAlgorithm::SceneCnn {
            return unsafe {
                self.draw(
                    gl, algo, src_tex, in_size, out_size, target_fbo, flip_y, sharpness,
                )
            };
        }

        if is_exact_2x(in_size, out_size) {
            let needs_reload = match &self.cached_cnn_key {
                Some((cached_slug, cached_tier)) => {
                    cached_slug != scene_slug || *cached_tier != tier
                }
                None => true,
            };
            if needs_reload {
                self.cached_cnn_weights = load_scene_cnn_weights(scene_slug, tier);
                self.cached_cnn_key = Some((scene_slug.to_string(), tier));
            }
            if let Some(weights) = self.cached_cnn_weights.clone() {
                return unsafe {
                    self.draw_scene_cnn_with_weights(
                        gl, &weights, src_tex, in_size, out_size, target_fbo, flip_y,
                    )
                };
            }
        }

        let fallback = fallback_policy_for_scene(scene_slug, tier);
        unsafe {
            self.draw(
                gl,
                fallback.algorithm,
                src_tex,
                in_size,
                out_size,
                target_fbo,
                flip_y,
                fallback.sharpness,
            )
        }
    }

    /// Execute the 3-pass `SceneCnn` 2x upscaler directly with decoded
    /// [`SceneCnnWeights`].
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES 3.0+ context.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_scene_cnn_with_weights(
        &mut self,
        gl: &glow::Context,
        weights: &SceneCnnWeights,
        src_tex: glow::Texture,
        in_size: (u32, u32),
        out_size: (u32, u32),
        target_fbo: Option<glow::Framebuffer>,
        flip_y: bool,
    ) -> Result<(), String> {
        if !is_exact_2x(in_size, out_size) {
            return Err(format!(
                "Algorithm 'scene_cnn' requires exact 2x scale (got {in_size:?} -> {out_size:?})"
            ));
        }

        let dialect = Self::dialect_for_context(gl);
        let vao = unsafe { self.ensure_vao(gl) }?;
        let flip_h = if flip_y { out_size.1 as f32 } else { 0.0 };
        let inv_in = [1.0 / (in_size.0 as f32), 1.0 / (in_size.1 as f32)];
        let inv_out = [1.0 / (out_size.0 as f32), 1.0 / (out_size.1 as f32)];

        if self.scene_cnn_conv0.is_none() {
            self.scene_cnn_conv0 = Some(unsafe {
                CachedProgram::compile(
                    gl,
                    dialect,
                    false,
                    "upscale_scene_cnn_conv0",
                    SCENE_CNN_CONV0_FRAG_SRC,
                    "uInput",
                    None,
                )?
            });
        }
        if self.scene_cnn_conv1.is_none() {
            self.scene_cnn_conv1 = Some(unsafe {
                CachedProgram::compile(
                    gl,
                    dialect,
                    false,
                    "upscale_scene_cnn_conv1",
                    SCENE_CNN_CONV1_FRAG_SRC,
                    "uConv0",
                    None,
                )?
            });
        }
        if self.scene_cnn_d2s.is_none() {
            self.scene_cnn_d2s = Some(unsafe {
                CachedProgram::compile(
                    gl,
                    dialect,
                    false,
                    "upscale_scene_cnn_d2s",
                    SCENE_CNN_D2S_FRAG_SRC,
                    "uInput",
                    Some("uConv1"),
                )?
            });
        }

        // Reuse the pooled RGBA16F input-resolution intermediate targets.
        let (c0_fbo, c0_tex) = unsafe {
            self.fbo_pool
                .ensure_target_with_format(
                    gl,
                    FBO_A4K_CONV0,
                    in_size.0,
                    in_size.1,
                    TextureFormat::Rgba16f,
                    TextureSampling::nearest_clamp(),
                )
                .map_err(|e| e.to_string())?
        };
        let (c1_fbo, c1_tex) = unsafe {
            self.fbo_pool
                .ensure_target_with_format(
                    gl,
                    FBO_A4K_CONV1,
                    in_size.0,
                    in_size.1,
                    TextureFormat::Rgba16f,
                    TextureSampling::nearest_clamp(),
                )
                .map_err(|e| e.to_string())?
        };

        let conv0_prog = self.scene_cnn_conv0.as_ref().unwrap();
        let conv1_prog = self.scene_cnn_conv1.as_ref().unwrap();
        let d2s_prog = self.scene_cnn_d2s.as_ref().unwrap();

        unsafe {
            gl.bind_vertex_array(Some(vao));
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::CULL_FACE);

            // Pass 0: RGB input -> conv0 (4 signed channels, RGBA16F at in_size)
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c0_fbo));
            invalidate_color_attachments(gl, 1);
            gl.viewport(0, 0, in_size.0 as i32, in_size.1 as i32);
            gl.use_program(Some(conv0_prog.program));
            bind_tex_unit(gl, 0, src_tex, conv0_prog.u_src_tex.as_ref());
            gl.uniform_2_f32(conv0_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
            gl.uniform_4_f32_slice(conv0_prog.u_w0.as_ref(), &weights.conv0_weights);
            gl.uniform_4_f32(
                conv0_prog.u_b0.as_ref(),
                weights.conv0_bias[0],
                weights.conv0_bias[1],
                weights.conv0_bias[2],
                weights.conv0_bias[3],
            );
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // Pass 1: CReLU(conv0) -> conv1 (4 luma residuals, RGBA16F at in_size)
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c1_fbo));
            invalidate_color_attachments(gl, 1);
            gl.use_program(Some(conv1_prog.program));
            bind_tex_unit(gl, 0, c0_tex, conv1_prog.u_src_tex.as_ref());
            gl.uniform_2_f32(conv1_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
            gl.uniform_4_f32_slice(conv1_prog.u_w1.as_ref(), &weights.conv1_weights);
            gl.uniform_4_f32(
                conv1_prog.u_b1.as_ref(),
                weights.conv1_bias[0],
                weights.conv1_bias[1],
                weights.conv1_bias[2],
                weights.conv1_bias[3],
            );
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // Discard conv0 now that conv1 has consumed it.
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c0_fbo));
            invalidate_color_attachments(gl, 1);

            // Pass 2: Depth-to-Space 2x + GL_LINEAR base blend -> target_fbo (out_size)
            gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
            gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
            gl.use_program(Some(d2s_prog.program));
            bind_tex_unit(gl, 0, src_tex, d2s_prog.u_src_tex.as_ref());
            bind_tex_unit(gl, 1, c1_tex, d2s_prog.u_conv_tex.as_ref());
            gl.uniform_2_f32(d2s_prog.u_inv_out_size.as_ref(), inv_out[0], inv_out[1]);
            gl.uniform_1_f32(d2s_prog.u_flip_y_height.as_ref(), flip_h);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // Discard conv1 now that d2s has consumed it.
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c1_fbo));
            invalidate_color_attachments(gl, 1);
            gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
            gl.bind_vertex_array(None);
        }
        Ok(())
    }

    /// Release all compiled programs, the fullscreen VAO, and pooled FBOs.
    ///
    /// # Safety
    /// Must be called with the same valid, current OpenGL context used for `draw`.
    pub unsafe fn destroy(&mut self, gl: &glow::Context) {
        for slot in [
            &mut self.bilinear,
            &mut self.sharp_bilinear,
            &mut self.cas,
            &mut self.sgsr1,
            &mut self.sgsr1_2x,
            &mut self.sgsr1_edge,
            &mut self.fsr1_easu,
            &mut self.fsr1_rcas,
            &mut self.anime4k_conv0,
            &mut self.anime4k_conv1,
            &mut self.anime4k_conv2,
            &mut self.anime4k_d2s,
            &mut self.scene_cnn_conv0,
            &mut self.scene_cnn_conv1,
            &mut self.scene_cnn_d2s,
        ] {
            if let Some(prog) = slot.take() {
                unsafe { prog.destroy(gl) };
            }
        }
        self.cached_cnn_key = None;
        self.cached_cnn_weights = None;
        if let Some(vao) = self.vao.take() {
            unsafe { gl.delete_vertex_array(vao) };
        }
        unsafe { self.fbo_pool.destroy_all(gl) };
    }
}

unsafe fn bind_tex_unit(
    gl: &glow::Context,
    unit: u32,
    texture: glow::Texture,
    loc: Option<&NativeUniformLocation>,
) {
    unsafe {
        gl.active_texture(glow::TEXTURE0 + unit);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        if let Some(l) = loc {
            gl.uniform_1_i32(Some(l), unit as i32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glsl::preprocess_raw_glsl_es300;

    #[test]
    fn algorithm_metadata_is_consistent() {
        assert_eq!(UpscaleAlgorithm::ALL.len(), 9);
        assert!(UpscaleAlgorithm::Anime4kX2.requires_fixed_2x());
        assert!(UpscaleAlgorithm::SceneCnn.requires_fixed_2x());
        assert!(!UpscaleAlgorithm::Fsr1Full.requires_fixed_2x());
        assert_eq!(UpscaleAlgorithm::Bilinear.pass_count(), 1);
        assert_eq!(UpscaleAlgorithm::Fsr1Full.pass_count(), 2);
        assert_eq!(UpscaleAlgorithm::SceneCnn.pass_count(), 3);
        assert_eq!(UpscaleAlgorithm::Anime4kX2.pass_count(), 4);
    }

    #[test]
    fn fsr_constants_match_contract() {
        let (c0, c1, c2, c3) = fsr_easu_con((256, 192), (512, 384));
        assert!((c0[0] - 0.5).abs() < 1e-6);
        assert!((c0[1] - 0.5).abs() < 1e-6);
        assert!((c0[2] - (-0.25)).abs() < 1e-6);
        assert!((c0[3] - (-0.25)).abs() < 1e-6);
        assert!((c1[0] - 1.0 / 256.0).abs() < 1e-6);
        assert!((c1[1] - 1.0 / 192.0).abs() < 1e-6);
        assert!((c2[0] - (-1.0 / 256.0)).abs() < 1e-6);
        assert!((c3[2] - 255.0).abs() < 1e-6);
        assert!((c3[3] - 191.0).abs() < 1e-6);

        let r0 = fsr_rcas_con(0.0, (512, 384));
        assert!((r0[0] - 1.0).abs() < 1e-6);
        assert!((r0[2] - 511.0).abs() < 1e-6);
        assert!((r0[3] - 383.0).abs() < 1e-6);

        let r2 = fsr_rcas_con(2.0, (512, 384));
        assert!((r2[0] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn all_upscale_shaders_preprocess_for_es300_and_core330() {
        let sources = [
            ("bilinear", BILINEAR_FRAG_SRC),
            ("sharp_bilinear", SHARP_BILINEAR_FRAG_SRC),
            ("cas", CAS_FRAG_SRC),
            ("sgsr1", SGSR1_FRAG_SRC),
            ("sgsr1_edge", SGSR1_EDGE_FRAG_SRC),
            ("fsr1_easu", FSR1_EASU_FRAG_SRC),
            ("fsr1_rcas", FSR1_RCAS_FRAG_SRC),
            ("anime4k_conv0", ANIME4K_CONV0_FRAG_SRC),
            ("anime4k_conv1", ANIME4K_CONV1_FRAG_SRC),
            ("anime4k_conv2", ANIME4K_CONV2_FRAG_SRC),
            ("anime4k_d2s", ANIME4K_D2S_FRAG_SRC),
            ("scene_cnn_conv0", SCENE_CNN_CONV0_FRAG_SRC),
            ("scene_cnn_conv1", SCENE_CNN_CONV1_FRAG_SRC),
            ("scene_cnn_d2s", SCENE_CNN_D2S_FRAG_SRC),
        ];

        for (name, src) in sources {
            let es = preprocess_raw_glsl_es300(src, GlslDialect::Es300);
            assert!(
                es.starts_with("#version 300 es"),
                "{name} Es300 missing #version 300 es"
            );
            let core = preprocess_raw_glsl_es300(src, GlslDialect::Core330);
            assert!(
                core.starts_with("#version 330 core"),
                "{name} Core330 missing #version 330 core"
            );
        }
    }

    #[test]
    fn promote_es310_upgrades_gather_shaders() {
        for (name, src) in [
            ("sgsr1", SGSR1_FRAG_SRC),
            ("sgsr1_edge", SGSR1_EDGE_FRAG_SRC),
            ("fsr1_easu", FSR1_EASU_FRAG_SRC),
        ] {
            let promoted = promote_es310(src);
            assert!(
                promoted.starts_with("#version 310 es"),
                "{name} failed to promote to #version 310 es"
            );
            assert_eq!(
                promoted.lines().next(),
                Some("#version 310 es"),
                "{name} first line should be #version 310 es"
            );
        }
    }

    #[test]
    fn default_policy_covers_all_scenes_and_tiers() {
        let pixel_art = ["paperclip", "meadow"];
        let cnn_high_winners = [
            "armillary",
            "bellamy",
            "emoji-tunnel",
            "growth",
            "torii-sea",
        ];
        let cnn_high_pruned = ["crt-wall", "neon-street"];
        let continuous = [
            "armillary",
            "bellamy",
            "crt-wall",
            "emoji-tunnel",
            "growth",
            "neon-street",
            "torii-sea",
        ];

        for scene in pixel_art.iter().chain(continuous.iter()) {
            for tier in [DeviceTier::T2, DeviceTier::T3] {
                let p = default_policy_for_scene(scene, tier);
                assert_eq!(
                    p.algorithm,
                    UpscaleAlgorithm::Bilinear,
                    "{scene} on {tier:?} should default to Bilinear at native resolution"
                );
            }
        }

        for scene in pixel_art {
            for tier in [
                DeviceTier::T0,
                DeviceTier::T1,
                DeviceTier::T2,
                DeviceTier::T3,
            ] {
                let p = default_policy_for_scene(scene, tier);
                assert_eq!(p.algorithm, UpscaleAlgorithm::Bilinear);
                let hp = halfres_policy_for_scene(scene, tier);
                assert_eq!(hp.algorithm, UpscaleAlgorithm::Bilinear);
            }
        }

        let cnn_t0_t1_winners = ["armillary", "bellamy", "emoji-tunnel", "torii-sea"];
        for scene in cnn_t0_t1_winners {
            for tier in [DeviceTier::T0, DeviceTier::T1] {
                let p = default_policy_for_scene(scene, tier);
                assert_eq!(
                    p.algorithm,
                    UpscaleAlgorithm::SceneCnn,
                    "{scene} on {tier:?} should use SceneCnn"
                );
            }
        }

        for tier in [DeviceTier::T0, DeviceTier::T1] {
            let p = default_policy_for_scene("growth", tier);
            assert_eq!(p.algorithm, UpscaleAlgorithm::Sgsr1);
            assert!((p.sharpness - 2.0).abs() < 1e-6);
        }

        for scene in ["crt-wall", "neon-street"] {
            let p0 = default_policy_for_scene(scene, DeviceTier::T0);
            assert_eq!(p0.algorithm, UpscaleAlgorithm::Cas);
            assert!((p0.sharpness - 0.35).abs() < 1e-6);
            let p1 = default_policy_for_scene(scene, DeviceTier::T1);
            assert_eq!(p1.algorithm, UpscaleAlgorithm::Cas);
            assert!((p1.sharpness - 0.25).abs() < 1e-6);
        }

        for scene in cnn_high_winners {
            for tier in [DeviceTier::T2, DeviceTier::T3] {
                let hp = halfres_policy_for_scene(scene, tier);
                assert_eq!(hp.algorithm, UpscaleAlgorithm::SceneCnn);
            }
        }

        for scene in cnn_high_pruned {
            for tier in [DeviceTier::T2, DeviceTier::T3] {
                let hp = halfres_policy_for_scene(scene, tier);
                assert_eq!(hp.algorithm, UpscaleAlgorithm::Cas);
                assert!((hp.sharpness - 0.25).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn exact_2x_detection_and_define_injection_work() {
        assert!(is_exact_2x((512, 384), (1024, 768)));
        assert!(is_exact_2x((224, 168), (448, 336)));
        assert!(!is_exact_2x((0, 0), (0, 0)));
        assert!(!is_exact_2x((512, 384), (1024, 767)));
        assert!(!is_exact_2x((512, 384), (1536, 1152)));

        let injected = inject_glsl_define(SGSR1_FRAG_SRC, UPSCALE_FIXED_2X_DEFINE);
        let mut lines = injected.lines();
        assert_eq!(lines.next(), Some("#version 300 es"));
        assert_eq!(lines.next(), Some(UPSCALE_FIXED_2X_DEFINE));

        let promoted = promote_es310(&injected);
        let mut plines = promoted.lines();
        assert_eq!(plines.next(), Some("#version 310 es"));
        assert_eq!(plines.next(), Some(UPSCALE_FIXED_2X_DEFINE));
    }

    #[test]
    fn glslang_validates_upscale_generic_and_fixed_2x_variants() {
        use std::process::Command;

        let has_glslang = Command::new("glslangValidator")
            .arg("--version")
            .output()
            .is_ok();
        if !has_glslang {
            if std::env::var_os("RUNE_REQUIRE_GLSLANG").is_some() {
                panic!("glslangValidator not found in PATH");
            }
            return;
        }

        let tmp_dir = std::env::temp_dir().join(format!(
            "visualizer_gl_upscale_glslang_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");

        let sgsr1_2x = inject_glsl_define(SGSR1_FRAG_SRC, UPSCALE_FIXED_2X_DEFINE);
        let a4k_conv0 = assemble_anime4k_shader(ANIME4K_CONV0_FRAG_SRC);
        let a4k_conv1 = assemble_anime4k_shader(ANIME4K_CONV1_FRAG_SRC);
        let a4k_conv2 = assemble_anime4k_shader(ANIME4K_CONV2_FRAG_SRC);

        let variants = [
            ("cas_generic", CAS_FRAG_SRC),
            ("sgsr1_generic", SGSR1_FRAG_SRC),
            ("sgsr1_fixed_2x", sgsr1_2x.as_str()),
            ("anime4k_conv0", a4k_conv0.as_str()),
            ("anime4k_conv1", a4k_conv1.as_str()),
            ("anime4k_conv2", a4k_conv2.as_str()),
            ("anime4k_d2s", ANIME4K_D2S_FRAG_SRC),
            ("scene_cnn_conv0", SCENE_CNN_CONV0_FRAG_SRC),
            ("scene_cnn_conv1", SCENE_CNN_CONV1_FRAG_SRC),
            ("scene_cnn_d2s", SCENE_CNN_D2S_FRAG_SRC),
        ];

        for (label, raw) in variants {
            let dialects = [
                ("es300", preprocess_raw_glsl_es300(raw, GlslDialect::Es300)),
                (
                    "es310",
                    promote_es310(&preprocess_raw_glsl_es300(raw, GlslDialect::Es300)),
                ),
                (
                    "core330",
                    preprocess_raw_glsl_es300(raw, GlslDialect::Core330),
                ),
            ];
            for (dialect_label, src) in dialects {
                let path = tmp_dir.join(format!("{label}_{dialect_label}.frag"));
                std::fs::write(&path, &src).expect("write shader");
                let out = Command::new("glslangValidator")
                    .arg(&path)
                    .output()
                    .expect("run glslangValidator");
                assert!(
                    out.status.success(),
                    "glslangValidator failed for {label} ({dialect_label}):\n{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr),
                );
            }
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
