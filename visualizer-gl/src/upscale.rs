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

use std::num::NonZeroU32;

use glow::{
    HasContext, NativeFramebuffer, NativeProgram, NativeTexture, NativeUniformLocation,
    NativeVertexArray, PixelUnpackData,
};
use log::warn;
use visualizer::DeviceTier;

use crate::cache::ProgramCache;
use crate::fbo::{
    FboPool, TextureFormat, TextureSampling, invalidate_color_attachments,
    supports_invalidate_framebuffer,
};
use crate::glsl::{
    GlslDialect, compile_program_pair, fullscreen_vertex_shader, preprocess_raw_glsl_es300,
};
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

/// Fallback analytical policy when `SceneCnn` or `Anime4kX2` cannot run
/// (non-2x scale, non-renderable `RGBA16F`, or no trained weight blob for
/// `(scene_name, tier)`).
///
/// All `sharpness` values are normalized to `[0.0, 1.0]`.
pub fn fallback_policy_for_scene(scene_name: &str, tier: DeviceTier) -> UpscalePolicy {
    match scene_name {
        "paperclip" | "meadow" | "crt-wall" => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Bilinear,
            sharpness: 0.0,
        },
        "armillary" => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Sgsr1,
            sharpness: 0.75,
        },
        "bellamy" | "emoji-tunnel" | "growth" | "torii-sea" => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Sgsr1,
            sharpness: 0.5,
        },
        "neon-street" => {
            if tier == DeviceTier::T0 {
                UpscalePolicy {
                    algorithm: UpscaleAlgorithm::Bilinear,
                    sharpness: 0.0,
                }
            } else {
                UpscalePolicy {
                    algorithm: UpscaleAlgorithm::Cas,
                    sharpness: 0.20,
                }
            }
        }
        _ => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Bilinear,
            sharpness: 0.0,
        },
    }
}

/// Resolve the spatial upscale policy when a scene renders at half-resolution
/// (`0.5x`) and upscales 2x to the output target.
///
/// - On `T0` / `T1`: `emoji-tunnel` and `torii-sea` use `SceneCnn` with their
///   same-tier (`t0` / `t1`) FP16 weights; `armillary` uses `Sgsr1` (`0.75`);
///   `bellamy` and `growth` use `Sgsr1` (`0.5`); `crt-wall` uses `Bilinear`;
///   `neon-street` uses `Bilinear` on `T0` and `Cas` (`0.20`) on `T1`;
///   `paperclip` and `meadow` use `Bilinear` (`nearest_blit` preserved).
/// - On `T2` / `T3` half-res: `emoji-tunnel`, `growth`, and `torii-sea` use
///   `SceneCnn` (`high` weights); `armillary` uses `Sgsr1` (`0.75`); `bellamy`
///   uses `Sgsr1` (`0.5`); `crt-wall` uses `Bilinear`; `neon-street` uses
///   `Cas` (`0.20`).
pub fn halfres_policy_for_scene(scene_name: &str, tier: DeviceTier) -> UpscalePolicy {
    match tier {
        DeviceTier::T0 | DeviceTier::T1 => match scene_name {
            "emoji-tunnel" | "torii-sea" => UpscalePolicy {
                algorithm: UpscaleAlgorithm::SceneCnn,
                sharpness: 0.0,
            },
            _ => fallback_policy_for_scene(scene_name, tier),
        },
        DeviceTier::T2 | DeviceTier::T3 => match scene_name {
            "emoji-tunnel" | "growth" | "torii-sea" => UpscalePolicy {
                algorithm: UpscaleAlgorithm::SceneCnn,
                sharpness: 0.0,
            },
            _ => fallback_policy_for_scene(scene_name, tier),
        },
    }
}

/// Resolve the default [`UpscalePolicy`] for a scene slug and device tier.
///
/// - T2 / T3 return `Bilinear` by default (full native resolution); use
///   [`halfres_policy_for_scene`] when half-res scaling is active on T2 / T3.
/// - On T0 / T1: delegates to [`halfres_policy_for_scene`].
pub fn default_policy_for_scene(scene_name: &str, tier: DeviceTier) -> UpscalePolicy {
    match tier {
        DeviceTier::T2 | DeviceTier::T3 => UpscalePolicy {
            algorithm: UpscaleAlgorithm::Bilinear,
            sharpness: 0.0,
        },
        DeviceTier::T0 | DeviceTier::T1 => halfres_policy_for_scene(scene_name, tier),
    }
}

/// Resolve the effective [`UpscalePolicy`] for [`UpscalerPipeline::draw_for_scene`]
/// given runtime GL `RGBA16F` renderability, exact-2x dimensions, and embedded
/// weight availability.
#[allow(clippy::too_many_arguments)]
pub fn resolve_scene_policy_for_capabilities(
    algo: UpscaleAlgorithm,
    scene_name: &str,
    tier: DeviceTier,
    in_size: (u32, u32),
    out_size: (u32, u32),
    sharpness: f32,
    rgba16f_renderable: bool,
    has_cnn_weights: bool,
) -> UpscalePolicy {
    match algo {
        UpscaleAlgorithm::SceneCnn => {
            if rgba16f_renderable && is_exact_2x(in_size, out_size) && has_cnn_weights {
                UpscalePolicy {
                    algorithm: UpscaleAlgorithm::SceneCnn,
                    sharpness: 0.0,
                }
            } else {
                fallback_policy_for_scene(scene_name, tier)
            }
        }
        UpscaleAlgorithm::Anime4kX2 => {
            if rgba16f_renderable && is_exact_2x(in_size, out_size) {
                UpscalePolicy {
                    algorithm: UpscaleAlgorithm::Anime4kX2,
                    sharpness: 0.0,
                }
            } else {
                fallback_policy_for_scene(scene_name, tier)
            }
        }
        other => UpscalePolicy {
            algorithm: other,
            sharpness: sharpness.clamp(0.0, 1.0),
        },
    }
}

/// Resolve the effective [`UpscalePolicy`] for direct [`UpscalerPipeline::draw`]
/// calls when `RGBA16F` renderability is unavailable (routing `Anime4kX2` to
/// `Sgsr1` instead of compiling shaders or thrashing FBO allocations).
pub fn resolve_draw_policy_for_capabilities(
    algo: UpscaleAlgorithm,
    sharpness: f32,
    rgba16f_renderable: bool,
) -> UpscalePolicy {
    if algo == UpscaleAlgorithm::Anime4kX2 && !rgba16f_renderable {
        let fallback_sharp = if sharpness > 0.0 {
            sharpness.clamp(0.0, 1.0)
        } else {
            0.5
        };
        UpscalePolicy {
            algorithm: UpscaleAlgorithm::Sgsr1,
            sharpness: fallback_sharp,
        }
    } else {
        UpscalePolicy {
            algorithm: algo,
            sharpness: sharpness.clamp(0.0, 1.0),
        }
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
    u_params: Option<NativeUniformLocation>,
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
    u_w0: Option<NativeUniformLocation>,
    u_b0: Option<NativeUniformLocation>,
    u_w1: Option<NativeUniformLocation>,
    u_b1: Option<NativeUniformLocation>,
}

impl CachedProgram {
    #[allow(clippy::too_many_arguments)]
    unsafe fn compile(
        gl: &glow::Context,
        program_cache: Option<&ProgramCache>,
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
        let program = if let Some(cache) = program_cache {
            let vs_pre = preprocess_raw_glsl_es300(vs_src, dialect);
            let fs_pre = preprocess_raw_glsl_es300(fs_src, dialect);
            unsafe { cache.compile_or_load_program(gl, &vs_pre, &fs_pre) }
                .map_err(|e| format!("{name}: {e}"))?
        } else {
            compile_program_pair(gl, dialect, name, vs_src, fs_src, None)
                .map_err(|e| e.to_string())?
        };
        let cached = unsafe {
            // Bind static sampler units once right after program compilation
            // instead of re-uploading glUniform1i on every draw call.
            gl.use_program(Some(program));
            if let Some(loc) = gl.get_uniform_location(program, src_sampler_name) {
                gl.uniform_1_i32(Some(&loc), 0);
            }
            if let Some(conv_name) = conv_sampler_name
                && let Some(loc) = gl.get_uniform_location(program, conv_name)
            {
                gl.uniform_1_i32(Some(&loc), 1);
            }
            gl.use_program(None);

            Self {
                u_params: gl.get_uniform_location(program, "uParams"),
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
    rgba16f_renderable: Option<bool>,
    cached_cnn_key: Option<(String, DeviceTier)>,
    cached_cnn_weights: Option<SceneCnnWeights>,
    uploaded_cnn_key: Option<(String, DeviceTier)>,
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

    unsafe fn probe_format_renderable(gl: &glow::Context, format: TextureFormat) -> bool {
        let drain_errors = || {
            for _ in 0..8 {
                if unsafe { gl.get_error() } == glow::NO_ERROR {
                    break;
                }
            }
        };
        drain_errors();
        let prev_draw_fbo =
            u32::try_from(unsafe { gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) })
                .ok()
                .and_then(NonZeroU32::new)
                .map(NativeFramebuffer);
        let prev_read_fbo =
            u32::try_from(unsafe { gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING) })
                .ok()
                .and_then(NonZeroU32::new)
                .map(NativeFramebuffer);
        let prev_tex = u32::try_from(unsafe { gl.get_parameter_i32(glow::TEXTURE_BINDING_2D) })
            .ok()
            .and_then(NonZeroU32::new)
            .map(NativeTexture);

        let (internal_format, pixel_format, pixel_type) = format.gl_params();
        let tex = match unsafe { gl.create_texture() } {
            Ok(t) => t,
            Err(_) => {
                drain_errors();
                return false;
            }
        };
        let fbo = match unsafe { gl.create_framebuffer() } {
            Ok(f) => f,
            Err(_) => {
                unsafe { gl.delete_texture(tex) };
                drain_errors();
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
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, prev_draw_fbo);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, prev_read_fbo);
            gl.bind_texture(glow::TEXTURE_2D, prev_tex);
            gl.delete_framebuffer(fbo);
            gl.delete_texture(tex);
            err == glow::NO_ERROR && status == glow::FRAMEBUFFER_COMPLETE
        };
        drain_errors();
        renderable
    }

    /// Probes once whether `GL_R11F_G11F_B10F` is color-renderable on the
    /// active GL / GLES context by checking `GL_FRAMEBUFFER_COMPLETE`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES 3.0+ context.
    pub unsafe fn probe_r11g11b10f_renderable(gl: &glow::Context) -> bool {
        unsafe { Self::probe_format_renderable(gl, TextureFormat::R11g11b10f) }
    }

    /// Probes once whether `GL_RGBA16F` is color-renderable on the active
    /// GL / GLES context by checking `GL_FRAMEBUFFER_COMPLETE`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES 3.0+ context.
    pub unsafe fn probe_rgba16f_renderable(gl: &glow::Context) -> bool {
        unsafe { Self::probe_format_renderable(gl, TextureFormat::Rgba16f) }
    }

    /// Return cached `GL_RGBA16F` FBO renderability, probing once per pipeline
    /// lifetime and logging a single warning if unavailable.
    unsafe fn ensure_rgba16f_renderable(&mut self, gl: &glow::Context) -> bool {
        if let Some(ok) = self.rgba16f_renderable {
            return ok;
        }
        let ok = unsafe { Self::probe_rgba16f_renderable(gl) };
        if !ok {
            warn!(
                "GL_RGBA16F is not color-renderable on this GL context; falling back from neural upscalers"
            );
        }
        self.rgba16f_renderable = Some(ok);
        ok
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
        unsafe {
            self.draw_with_cache(
                gl, None, algo, src_tex, in_size, out_size, target_fbo, flip_y, sharpness,
            )
        }
    }

    /// Upscale `src_tex` from `in_size` to `out_size` into `target_fbo`,
    /// optionally persisting compiled upscaler programs in `program_cache`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES 3.0+ context.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_with_cache(
        &mut self,
        gl: &glow::Context,
        program_cache: Option<&ProgramCache>,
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

        // Probe RGBA16F renderability BEFORE compiling Anime4kX2 shaders or
        // allocating intermediate FBOs; fall back gracefully when unavailable.
        let (algo, sharpness) = if algo == UpscaleAlgorithm::Anime4kX2
            && !unsafe { self.ensure_rgba16f_renderable(gl) }
        {
            let resolved = resolve_draw_policy_for_capabilities(algo, sharpness, false);
            (resolved.algorithm, resolved.sharpness)
        } else {
            (algo, sharpness)
        };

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
        let can_invalidate = supports_invalidate_framebuffer(gl);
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
                            program_cache,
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
                    bind_tex_unit(gl, 0, src_tex);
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
                            program_cache,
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
                    bind_tex_unit(gl, 0, src_tex);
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
                            program_cache,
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
                    bind_tex_unit(gl, 0, src_tex);
                    gl.uniform_4_f32(
                        prog.u_params.as_ref(),
                        inv_in[0],
                        inv_in[1],
                        sharpness.clamp(0.0, 1.0),
                        0.0,
                    );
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
                                program_cache,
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
                                program_cache,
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
                    bind_tex_unit(gl, 0, src_tex);
                    gl.uniform_4_f32(
                        prog.u_viewport_info.as_ref(),
                        inv_in[0],
                        inv_in[1],
                        in_w,
                        in_h,
                    );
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
                            program_cache,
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
                    bind_tex_unit(gl, 0, src_tex);
                    gl.uniform_4_f32(
                        prog.u_viewport_info.as_ref(),
                        inv_in[0],
                        inv_in[1],
                        in_w,
                        in_h,
                    );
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
                            program_cache,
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
                    bind_tex_unit(gl, 0, src_tex);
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
                            program_cache,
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
                            program_cache,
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
                    if can_invalidate {
                        invalidate_color_attachments(gl, 1);
                    }
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(easu_prog.program));
                    bind_tex_unit(gl, 0, src_tex);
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
                    bind_tex_unit(gl, 0, easu_tex);
                    gl.uniform_4_f32(
                        rcas_prog.u_rcas_con.as_ref(),
                        rcon[0],
                        rcon[1],
                        rcon[2],
                        rcon[3],
                    );
                    gl.uniform_1_f32(rcas_prog.u_flip_y_height.as_ref(), flip_h);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    if can_invalidate {
                        // Discard transient EASU FBO contents on mobile TBDR GPUs.
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(easu_fbo));
                        invalidate_color_attachments(gl, 1);
                        gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    }
                }
            }
            UpscaleAlgorithm::Anime4kX2 => {
                if self.anime4k_conv0.is_none() {
                    let src = assemble_anime4k_shader(ANIME4K_CONV0_FRAG_SRC);
                    self.anime4k_conv0 = Some(unsafe {
                        CachedProgram::compile(
                            gl,
                            program_cache,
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
                            program_cache,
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
                            program_cache,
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
                            program_cache,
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
                    if can_invalidate {
                        invalidate_color_attachments(gl, 1);
                    }
                    gl.viewport(0, 0, in_size.0 as i32, in_size.1 as i32);
                    gl.use_program(Some(conv0_prog.program));
                    bind_tex_unit(gl, 0, src_tex);
                    gl.uniform_2_f32(conv0_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    // Pass 1: conv0 -> conv1 (RGBA16F at in_size)
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c1_fbo));
                    if can_invalidate {
                        invalidate_color_attachments(gl, 1);
                    }
                    gl.use_program(Some(conv1_prog.program));
                    bind_tex_unit(gl, 0, c0_tex);
                    gl.uniform_2_f32(conv1_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    if can_invalidate {
                        // Discard conv0 now that conv1 has consumed it.
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c0_fbo));
                        invalidate_color_attachments(gl, 1);
                    }

                    // Pass 2: conv1 -> conv2 (RGBA16F at in_size)
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c2_fbo));
                    if can_invalidate {
                        invalidate_color_attachments(gl, 1);
                    }
                    gl.use_program(Some(conv2_prog.program));
                    bind_tex_unit(gl, 0, c1_tex);
                    gl.uniform_2_f32(conv2_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    if can_invalidate {
                        // Discard conv1 now that conv2 has consumed it.
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c1_fbo));
                        invalidate_color_attachments(gl, 1);
                    }

                    // Pass 3: Depth-to-Space 2x + base blend -> target_fbo (out_size)
                    gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
                    gl.use_program(Some(d2s_prog.program));
                    bind_tex_unit(gl, 0, src_tex);
                    bind_tex_unit(gl, 1, c2_tex);
                    gl.uniform_2_f32(d2s_prog.u_inv_out_size.as_ref(), inv_out[0], inv_out[1]);
                    gl.uniform_1_f32(d2s_prog.u_flip_y_height.as_ref(), flip_h);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);

                    if can_invalidate {
                        // Discard conv2 now that d2s has consumed it.
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c2_fbo));
                        invalidate_color_attachments(gl, 1);
                        gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                    }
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
    /// weights for `(scene_slug, tier)` if `out_size == (2 * in_w, 2 * in_h)`,
    /// `RGBA16F` render targets are supported, and a weight blob exists;
    /// otherwise automatically falls back to [`fallback_policy_for_scene`]
    /// (`Sgsr1`, `Cas`, or `Bilinear`).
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
        unsafe {
            self.draw_for_scene_with_cache(
                gl, None, algo, scene_slug, tier, src_tex, in_size, out_size, target_fbo, flip_y,
                sharpness,
            )
        }
    }

    /// Like [`Self::draw_for_scene`], persisting compiled upscaler programs
    /// through `program_cache` when available.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES 3.0+ context.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_for_scene_with_cache(
        &mut self,
        gl: &glow::Context,
        program_cache: Option<&ProgramCache>,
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
        if algo != UpscaleAlgorithm::SceneCnn && algo != UpscaleAlgorithm::Anime4kX2 {
            return unsafe {
                self.draw_with_cache(
                    gl,
                    program_cache,
                    algo,
                    src_tex,
                    in_size,
                    out_size,
                    target_fbo,
                    flip_y,
                    sharpness,
                )
            };
        }

        let exact_2x = is_exact_2x(in_size, out_size);
        let rgba16f_ok = exact_2x && unsafe { self.ensure_rgba16f_renderable(gl) };
        let has_weights = if algo == UpscaleAlgorithm::SceneCnn && rgba16f_ok {
            let needs_reload = !matches!(
                &self.cached_cnn_key,
                Some((cached_slug, cached_tier))
                    if cached_slug == scene_slug && *cached_tier == tier
            );
            if needs_reload {
                self.cached_cnn_weights = load_scene_cnn_weights(scene_slug, tier);
                self.cached_cnn_key = Some((scene_slug.to_string(), tier));
                self.uploaded_cnn_key = None;
            }
            self.cached_cnn_weights.is_some()
        } else {
            false
        };

        let resolved = resolve_scene_policy_for_capabilities(
            algo,
            scene_slug,
            tier,
            in_size,
            out_size,
            sharpness,
            rgba16f_ok,
            has_weights,
        );

        if resolved.algorithm == UpscaleAlgorithm::SceneCnn {
            return unsafe {
                self.draw_scene_cnn_internal(
                    gl,
                    program_cache,
                    None,
                    Some((scene_slug, tier)),
                    src_tex,
                    in_size,
                    out_size,
                    target_fbo,
                    flip_y,
                )
            };
        }

        unsafe {
            self.draw_with_cache(
                gl,
                program_cache,
                resolved.algorithm,
                src_tex,
                in_size,
                out_size,
                target_fbo,
                flip_y,
                resolved.sharpness,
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
        if !unsafe { self.ensure_rgba16f_renderable(gl) } {
            return Err(
                "Algorithm 'scene_cnn' requires RGBA16F render targets, which are unsupported on this GL context"
                    .to_string(),
            );
        }
        unsafe {
            self.draw_scene_cnn_internal(
                gl,
                None,
                Some(weights),
                None,
                src_tex,
                in_size,
                out_size,
                target_fbo,
                flip_y,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_scene_cnn_internal(
        &mut self,
        gl: &glow::Context,
        program_cache: Option<&ProgramCache>,
        explicit_weights: Option<&SceneCnnWeights>,
        cache_key: Option<(&str, DeviceTier)>,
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
        let can_invalidate = supports_invalidate_framebuffer(gl);

        if self.scene_cnn_conv0.is_none() {
            self.scene_cnn_conv0 = Some(unsafe {
                CachedProgram::compile(
                    gl,
                    program_cache,
                    dialect,
                    false,
                    "upscale_scene_cnn_conv0",
                    SCENE_CNN_CONV0_FRAG_SRC,
                    "uInput",
                    None,
                )?
            });
            self.uploaded_cnn_key = None;
        }
        if self.scene_cnn_conv1.is_none() {
            self.scene_cnn_conv1 = Some(unsafe {
                CachedProgram::compile(
                    gl,
                    program_cache,
                    dialect,
                    false,
                    "upscale_scene_cnn_conv1",
                    SCENE_CNN_CONV1_FRAG_SRC,
                    "uConv0",
                    None,
                )?
            });
            self.uploaded_cnn_key = None;
        }
        if self.scene_cnn_d2s.is_none() {
            self.scene_cnn_d2s = Some(unsafe {
                CachedProgram::compile(
                    gl,
                    program_cache,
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

        let weights_already_uploaded = match (explicit_weights, cache_key) {
            (None, Some((slug, tier))) => matches!(
                &self.uploaded_cnn_key,
                Some((uploaded_slug, uploaded_tier))
                    if uploaded_slug == slug && *uploaded_tier == tier
            ),
            _ => false,
        };
        let weights = explicit_weights
            .or(self.cached_cnn_weights.as_ref())
            .ok_or_else(|| "SceneCnn weights not loaded".to_string())?;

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
            if can_invalidate {
                invalidate_color_attachments(gl, 1);
            }
            gl.viewport(0, 0, in_size.0 as i32, in_size.1 as i32);
            gl.use_program(Some(conv0_prog.program));
            bind_tex_unit(gl, 0, src_tex);
            gl.uniform_2_f32(conv0_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
            if !weights_already_uploaded {
                gl.uniform_4_f32_slice(conv0_prog.u_w0.as_ref(), &weights.conv0_weights);
                gl.uniform_4_f32(
                    conv0_prog.u_b0.as_ref(),
                    weights.conv0_bias[0],
                    weights.conv0_bias[1],
                    weights.conv0_bias[2],
                    weights.conv0_bias[3],
                );
            }
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // Pass 1: CReLU(conv0) -> conv1 (4 luma residuals, RGBA16F at in_size)
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c1_fbo));
            if can_invalidate {
                invalidate_color_attachments(gl, 1);
            }
            gl.use_program(Some(conv1_prog.program));
            bind_tex_unit(gl, 0, c0_tex);
            gl.uniform_2_f32(conv1_prog.u_inv_size.as_ref(), inv_in[0], inv_in[1]);
            if !weights_already_uploaded {
                gl.uniform_4_f32_slice(conv1_prog.u_w1.as_ref(), &weights.conv1_weights);
                gl.uniform_4_f32(
                    conv1_prog.u_b1.as_ref(),
                    weights.conv1_bias[0],
                    weights.conv1_bias[1],
                    weights.conv1_bias[2],
                    weights.conv1_bias[3],
                );
            }
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // Discard conv0 now that conv1 has consumed it.
            if can_invalidate {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c0_fbo));
                invalidate_color_attachments(gl, 1);
            }

            // Pass 2: Depth-to-Space 2x + GL_LINEAR base blend -> target_fbo (out_size)
            gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
            gl.viewport(0, 0, out_size.0 as i32, out_size.1 as i32);
            gl.use_program(Some(d2s_prog.program));
            bind_tex_unit(gl, 0, src_tex);
            bind_tex_unit(gl, 1, c1_tex);
            gl.uniform_2_f32(d2s_prog.u_inv_out_size.as_ref(), inv_out[0], inv_out[1]);
            gl.uniform_1_f32(d2s_prog.u_flip_y_height.as_ref(), flip_h);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // Discard conv1 now that d2s has consumed it.
            if can_invalidate {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(c1_fbo));
                invalidate_color_attachments(gl, 1);
                gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
            }
            gl.bind_vertex_array(None);
        }

        if explicit_weights.is_some() {
            self.uploaded_cnn_key = None;
        } else if !weights_already_uploaded && let Some((slug, tier)) = cache_key {
            self.uploaded_cnn_key = Some((slug.to_string(), tier));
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
        self.uploaded_cnn_key = None;
        self.rgba16f_renderable = None;
        if let Some(vao) = self.vao.take() {
            unsafe { gl.delete_vertex_array(vao) };
        }
        unsafe { self.fbo_pool.destroy_all(gl) };
    }
}

unsafe fn bind_tex_unit(gl: &glow::Context, unit: u32, texture: glow::Texture) {
    unsafe {
        gl.active_texture(glow::TEXTURE0 + unit);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
        let cnn_t0_t1_winners = ["emoji-tunnel", "torii-sea"];
        let cnn_high_winners = ["emoji-tunnel", "growth", "torii-sea"];
        let continuous = [
            "armillary",
            "bellamy",
            "crt-wall",
            "emoji-tunnel",
            "growth",
            "neon-street",
            "torii-sea",
        ];

        // Every policy sharpness value across all scenes and tiers must be normalized to [0.0, 1.0].
        for scene in pixel_art.iter().chain(continuous.iter()) {
            for tier in [
                DeviceTier::T0,
                DeviceTier::T1,
                DeviceTier::T2,
                DeviceTier::T3,
            ] {
                for policy in [
                    default_policy_for_scene(scene, tier),
                    halfres_policy_for_scene(scene, tier),
                    fallback_policy_for_scene(scene, tier),
                ] {
                    assert!(
                        (0.0..=1.0).contains(&policy.sharpness),
                        "sharpness out of [0, 1] for {scene} on {tier:?}: {}",
                        policy.sharpness
                    );
                }
            }
        }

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
            assert!((p.sharpness - 0.5).abs() < 1e-6);
        }

        for tier in [
            DeviceTier::T0,
            DeviceTier::T1,
            DeviceTier::T2,
            DeviceTier::T3,
        ] {
            let arm = halfres_policy_for_scene("armillary", tier);
            assert_eq!(arm.algorithm, UpscaleAlgorithm::Sgsr1);
            assert!((arm.sharpness - 0.75).abs() < 1e-6);

            let bel = halfres_policy_for_scene("bellamy", tier);
            assert_eq!(bel.algorithm, UpscaleAlgorithm::Sgsr1);
            assert!((bel.sharpness - 0.5).abs() < 1e-6);

            let crt = halfres_policy_for_scene("crt-wall", tier);
            assert_eq!(crt.algorithm, UpscaleAlgorithm::Bilinear);
        }

        let neon_t0 = default_policy_for_scene("neon-street", DeviceTier::T0);
        assert_eq!(neon_t0.algorithm, UpscaleAlgorithm::Bilinear);
        let neon_t1 = default_policy_for_scene("neon-street", DeviceTier::T1);
        assert_eq!(neon_t1.algorithm, UpscaleAlgorithm::Cas);
        assert!((neon_t1.sharpness - 0.20).abs() < 1e-6);
        for tier in [DeviceTier::T2, DeviceTier::T3] {
            let neon_hp = halfres_policy_for_scene("neon-street", tier);
            assert_eq!(neon_hp.algorithm, UpscaleAlgorithm::Cas);
            assert!((neon_hp.sharpness - 0.20).abs() < 1e-6);
        }

        for scene in cnn_high_winners {
            for tier in [DeviceTier::T2, DeviceTier::T3] {
                let hp = halfres_policy_for_scene(scene, tier);
                assert_eq!(hp.algorithm, UpscaleAlgorithm::SceneCnn);
            }
        }
    }

    #[test]
    fn rgba16f_non_renderable_routes_to_fallback_policy() {
        // SceneCnn at exact 2x with RGBA16F supported and weights present stays SceneCnn.
        let ok = resolve_scene_policy_for_capabilities(
            UpscaleAlgorithm::SceneCnn,
            "torii-sea",
            DeviceTier::T0,
            (512, 384),
            (1024, 768),
            0.0,
            true,
            true,
        );
        assert_eq!(ok.algorithm, UpscaleAlgorithm::SceneCnn);

        // When RGBA16F is not renderable, SceneCnn routes directly to fallback_policy_for_scene.
        let fallback = resolve_scene_policy_for_capabilities(
            UpscaleAlgorithm::SceneCnn,
            "torii-sea",
            DeviceTier::T0,
            (512, 384),
            (1024, 768),
            0.0,
            false,
            true,
        );
        assert_eq!(
            fallback,
            fallback_policy_for_scene("torii-sea", DeviceTier::T0)
        );
        assert_eq!(fallback.algorithm, UpscaleAlgorithm::Sgsr1);

        // Non-2x dimensions also route to fallback_policy_for_scene even if RGBA16F is supported.
        let odd_fallback = resolve_scene_policy_for_capabilities(
            UpscaleAlgorithm::SceneCnn,
            "emoji-tunnel",
            DeviceTier::T1,
            (320, 240),
            (641, 481),
            0.0,
            true,
            true,
        );
        assert_eq!(
            odd_fallback,
            fallback_policy_for_scene("emoji-tunnel", DeviceTier::T1)
        );

        // Anime4kX2 without RGBA16F routes to Sgsr1 fallback instead of failing FBO creation.
        let a4k_fallback =
            resolve_draw_policy_for_capabilities(UpscaleAlgorithm::Anime4kX2, 0.0, false);
        assert_eq!(a4k_fallback.algorithm, UpscaleAlgorithm::Sgsr1);
        assert!((0.0..=1.0).contains(&a4k_fallback.sharpness));

        let a4k_ok = resolve_draw_policy_for_capabilities(UpscaleAlgorithm::Anime4kX2, 0.0, true);
        assert_eq!(a4k_ok.algorithm, UpscaleAlgorithm::Anime4kX2);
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
            ("bilinear", BILINEAR_FRAG_SRC),
            ("sharp_bilinear", SHARP_BILINEAR_FRAG_SRC),
            ("cas_generic", CAS_FRAG_SRC),
            ("sgsr1_generic", SGSR1_FRAG_SRC),
            ("sgsr1_fixed_2x", sgsr1_2x.as_str()),
            ("sgsr1_edge", SGSR1_EDGE_FRAG_SRC),
            ("fsr1_easu", FSR1_EASU_FRAG_SRC),
            ("fsr1_rcas", FSR1_RCAS_FRAG_SRC),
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
