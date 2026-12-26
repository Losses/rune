//! Native OpenGL / OpenGL ES 3.0 cover wall gradient background renderer.
//!
//! 1:1 port of `lib/shaders/gradient.frag`,
//! `lib/widgets/cover_wall_background/gradient_noise.dart`, and
//! `lib/widgets/cover_wall_background/gradient_container.dart`, with the
//! optional radial scrim from `fadeRadialGradient` (`cover_wall_layout.dart` /
//! `lyrics_layout.dart`) fused into the same single-pass fragment shader.

use std::time::Instant;

use anyhow::{Result, bail};
use glow::{Framebuffer, HasContext, PixelUnpackData, Program, Texture, VertexArray};
use log::warn;

use crate::glsl::{GlslDialect, preprocess_raw_glsl_es300};
use crate::renderer::RenderDestination;

/// Exact 2*PI constant from `lib/shaders/gradient.frag`.
pub const SHADER_TAU: f32 = 6.283_185_5;

/// Default hue shift in degrees from `gradient_container.dart`.
pub const DEFAULT_HUE_DEG: f32 = 180.0;

/// Minimum interval between cached CoverWall background renders when compositing
/// a higher-rate lyrics overlay (matches `GradientContainer._minFrameInterval`).
pub const BG_CACHE_INTERVAL_SECS: f32 = 1.0 / 30.0;

/// Consecutive frame interval at or above which `bg_cache_fbo` would have 0%
/// reuse; render directly to `target_fbo` to avoid redundant offscreen double-writes.
const BG_CACHE_DIRECT_DT_SECS: f32 = BG_CACHE_INTERVAL_SECS * 0.85;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BgCacheAction {
    DirectDraw,
    RenderCacheAndBlit,
    BlitCached,
}

// YIQ color-space conversion constants matching `gradient_container.dart`.
const RGB_TO_Y_PRIME: [f32; 3] = [0.299, 0.587, 0.114];
const RGB_TO_I: [f32; 3] = [0.596, -0.275, -0.321];
const RGB_TO_Q: [f32; 3] = [0.212, -0.523, 0.311];
const YIQ_TO_RGB: [[f32; 3]; 3] = [
    [1.0, 0.956, 0.621],
    [1.0, -0.272, -0.647],
    [1.0, -1.107, 1.704],
];

/// Parameters controlling the cover wall gradient and fused radial scrim.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoverWallParams {
    /// Primary gradient RGB (`accentColor` in dark mode, `accentColor.darkest` in light mode).
    pub color: [f32; 3],
    /// Secondary gradient RGB used in light mode (`accentColor.darkest.darken(0.7)`).
    pub color2: [f32; 3],
    /// Radial scrim RGB (`Colors.black` in dark mode, `accentColor.lightest` or `accentColor` in light mode).
    pub shadow_color: [f32; 3],
    /// Solid backdrop RGB composited underneath the cover wall alpha in light mode.
    pub bg_color: [f32; 3],
    pub mult_x: f32,
    pub mult_y: f32,
    /// Hue rotation in degrees (default `180.0`).
    pub hue_deg: f32,
    /// Base brightness (multiplied by `2.0` automatically in light mode, matching `gradient_container.dart`).
    pub brightness: f32,
    /// Pointer influence (negated automatically in light mode, matching `gradient_container.dart`).
    pub mouse_influence: f32,
    /// UV noise scale; clamped to `[0.1, 1.999]` so the 3x3 Perlin lattice invariant holds.
    pub scale: f32,
    pub noise: f32,
    /// Desaturation mix in `0.0..=1.0`.
    pub bw: f32,
    /// Normalized pointer position in `0.0..=1.0` (`(0.5, 0.5)` = center).
    pub mouse_x: f32,
    pub mouse_y: f32,
    pub is_dark: bool,
    /// Radial scrim start alpha in `0.0..=1.0` (`20/255` on `/cover_wall`, `170/255` on `/lyrics` dark).
    pub scrim_from: f32,
    /// Radial scrim end alpha in `0.0..=1.0` (default `1.0`).
    pub scrim_to: f32,
    /// Radial scrim radius multiplier (default `1.5`, matching `fadeRadialGradient`).
    pub scrim_radius: f32,
    /// Optional explicit shader time; when `None`, advances continuously at `0.1` units/s.
    pub time_override: Option<f32>,
}

impl Default for CoverWallParams {
    fn default() -> Self {
        Self {
            color: [0.28, 0.52, 0.90],
            color2: [0.05, 0.12, 0.25],
            shadow_color: [0.0, 0.0, 0.0],
            bg_color: [0.0, 0.0, 0.0],
            mult_x: 2.0,
            mult_y: 2.0,
            hue_deg: DEFAULT_HUE_DEG,
            brightness: 1.0,
            mouse_influence: -0.2,
            scale: 1.25,
            noise: 1.5,
            bw: 0.0,
            mouse_x: 0.0,
            mouse_y: 0.0,
            is_dark: true,
            scrim_from: 20.0 / 255.0,
            scrim_to: 1.0,
            scrim_radius: 1.5,
            time_override: None,
        }
    }
}

#[inline]
fn sanitize_f32(value: f32, fallback: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

#[inline]
fn sanitize_rgb(rgb: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    [
        sanitize_f32(rgb[0], fallback[0], 0.0, 1.0),
        sanitize_f32(rgb[1], fallback[1], 0.0, 1.0),
        sanitize_f32(rgb[2], fallback[2], 0.0, 1.0),
    ]
}

impl CoverWallParams {
    /// Clamp and sanitize all numeric parameters so non-finite inputs or
    /// out-of-range scales can never violate shader invariants.
    pub fn sanitized(self) -> Self {
        let def = Self::default();
        Self {
            color: sanitize_rgb(self.color, def.color),
            color2: sanitize_rgb(self.color2, def.color2),
            shadow_color: sanitize_rgb(self.shadow_color, def.shadow_color),
            bg_color: sanitize_rgb(self.bg_color, def.bg_color),
            mult_x: sanitize_f32(self.mult_x, def.mult_x, -16.0, 16.0),
            mult_y: sanitize_f32(self.mult_y, def.mult_y, -16.0, 16.0),
            hue_deg: sanitize_f32(self.hue_deg, def.hue_deg, -360.0, 360.0),
            brightness: sanitize_f32(self.brightness, def.brightness, 0.0, 8.0),
            mouse_influence: sanitize_f32(self.mouse_influence, def.mouse_influence, -4.0, 4.0),
            // Keep strictly < 2.0 so `scale_uv` stays within (-1, 1) and the 3x3 lattice covers it.
            scale: sanitize_f32(self.scale, def.scale, 0.1, 1.999),
            noise: sanitize_f32(self.noise, def.noise, 0.0, 8.0),
            bw: sanitize_f32(self.bw, def.bw, 0.0, 1.0),
            mouse_x: sanitize_f32(self.mouse_x, def.mouse_x, 0.0, 1.0),
            mouse_y: sanitize_f32(self.mouse_y, def.mouse_y, 0.0, 1.0),
            is_dark: self.is_dark,
            scrim_from: sanitize_f32(self.scrim_from, def.scrim_from, 0.0, 1.0),
            scrim_to: sanitize_f32(self.scrim_to, def.scrim_to, 0.0, 1.0),
            scrim_radius: sanitize_f32(self.scrim_radius, def.scrim_radius, 0.05, 8.0),
            time_override: self.time_override.filter(|t| t.is_finite() && *t >= 0.0),
        }
    }

    #[inline]
    pub fn effective_brightness(&self) -> f32 {
        if self.is_dark {
            self.brightness
        } else {
            self.brightness * 2.0
        }
    }

    #[inline]
    pub fn effective_mouse_influence(&self) -> f32 {
        if self.is_dark {
            self.mouse_influence
        } else {
            -self.mouse_influence
        }
    }

    #[inline]
    pub fn mouse_scaled(&self) -> [f32; 2] {
        [
            (self.mouse_x - 0.5) * self.scale,
            (self.mouse_y - 0.5) * self.scale,
        ]
    }
}

/// Computes the column-major 3x3 YIQ hue-shift matrix
/// `M_YIQToRGB * R(cos, sin) * M_RGBToYIQ` matching `gradient_container.dart`.
pub fn build_hue_shift_matrix(radians: f32) -> [f32; 9] {
    let c = radians.cos();
    let s = radians.sin();
    let a1 = [
        c * RGB_TO_I[0] - s * RGB_TO_Q[0],
        c * RGB_TO_I[1] - s * RGB_TO_Q[1],
        c * RGB_TO_I[2] - s * RGB_TO_Q[2],
    ];
    let a2 = [
        s * RGB_TO_I[0] + c * RGB_TO_Q[0],
        s * RGB_TO_I[1] + c * RGB_TO_Q[1],
        s * RGB_TO_I[2] + c * RGB_TO_Q[2],
    ];
    let mut out = [0.0_f32; 9];
    for col in 0..3 {
        let y0 = RGB_TO_Y_PRIME[col];
        let i0 = a1[col];
        let q0 = a2[col];
        for row in 0..3 {
            let m = YIQ_TO_RGB[row];
            out[col * 3 + row] = m[0] * y0 + m[1] * i0 + m[2] * q0;
        }
    }
    out
}

#[inline]
fn mod289(x: f64) -> f64 {
    x - (x / 289.0).floor() * 289.0
}

#[inline]
fn permute(x: f64) -> f64 {
    mod289(((x * 34.0) + 1.0) * x)
}

#[inline]
fn fract32(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn fade_scalar(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn time_z_uniform(shader_time: f32) -> [f32; 3] {
    let t_frac = fract32(shader_time);
    [t_frac, t_frac - 1.0, fade_scalar(t_frac)]
}

#[inline]
fn scrim_inv_half_radius(scrim_radius: f32) -> f32 {
    1.0 / (scrim_radius.max(0.05) * 0.5)
}

/// Exact normalized Perlin gradient at lattice point `(x, y, z)` matching
/// `gradientAt` in `lib/widgets/cover_wall_background/gradient_noise.dart`.
pub fn gradient_at(x: i32, y: i32, z: i32) -> [f32; 3] {
    let hash = permute(permute(permute(mod289(x as f64)) + mod289(y as f64)) + mod289(z as f64))
        as f32;
    let seventh: f32 = 1.0_f32 / 7.0_f32;
    let q = hash * seventh;
    let mut gx = fract32(q);
    let mut gy = fract32(q.floor() * seventh) - 0.5_f32;
    let gz = (0.5_f32 - gx.abs()) - gy.abs();
    if gz <= 0.0_f32 {
        gx -= if gx >= 0.0_f32 { 1.0_f32 } else { 0.0_f32 } - 0.5_f32;
        gy -= if gy >= 0.0_f32 { 1.0_f32 } else { 0.0_f32 } - 0.5_f32;
    }
    let norm = 1.792_842_9_f32 - 0.853_734_7_f32 * (gx * gx + gy * gy + gz * gz);
    [gx * norm, gy * norm, gz * norm]
}

/// Cached 3x3x2 Perlin noise corner gradients matching `NoiseLattice` in Dart.
#[derive(Clone, Debug)]
pub struct NoiseLattice {
    cached_floor: Option<i32>,
    gradients: [[f32; 3]; 18],
}

impl Default for NoiseLattice {
    fn default() -> Self {
        Self::new()
    }
}

impl NoiseLattice {
    pub fn new() -> Self {
        Self {
            cached_floor: None,
            gradients: [[0.0; 3]; 18],
        }
    }

    /// Returns the 18 corner gradients (`u_lattice0_mm..pp`, `u_lattice1_mm..pp`).
    pub fn at(&mut self, t: f32) -> &[[f32; 3]; 18] {
        let floor = t.floor() as i32;
        if self.cached_floor != Some(floor) {
            self.cached_floor = Some(floor);
            let mut idx = 0;
            for z in [floor, floor + 1] {
                for y in -1..=1 {
                    for x in -1..=1 {
                        self.gradients[idx] = gradient_at(x, y, z);
                        idx += 1;
                    }
                }
            }
        }
        &self.gradients
    }

    pub fn cached_floor(&self) -> Option<i32> {
        self.cached_floor
    }
}

/// Evaluate the exact 13-stop eased opacity ramp used by `fadeRadialGradient`.
#[cfg(test)]
fn eval_fade_level_cpu(t: f32) -> f32 {
    use crate::lyrics::{FADE_LEVELS, FADE_STOPS};
    if !t.is_finite() || t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    for i in 0..(FADE_STOPS.len() - 1) {
        let s0 = FADE_STOPS[i];
        let s1 = FADE_STOPS[i + 1];
        if t <= s1 {
            let frac = (t - s0) / (s1 - s0).max(1e-6);
            return FADE_LEVELS[i] + (FADE_LEVELS[i + 1] - FADE_LEVELS[i]) * frac;
        }
    }
    1.0
}

const COVER_WALL_VERT_SRC: &str = r#"#version 300 es
precision highp float;

out vec2 vUv;

void main() {
    // Fullscreen triangle covering [-1, 1]^2 with vUv in [0, 1]^2.
    vec2 pos = vec2(
        (gl_VertexID == 1) ? 3.0 : -1.0,
        (gl_VertexID == 2) ? 3.0 : -1.0
    );
    gl_Position = vec4(pos, 0.0, 1.0);
    vUv = pos * 0.5 + 0.5;
}
"#;

const COVER_WALL_FRAG_SRC: &str = r#"#version 300 es
precision highp float;

in vec2 vUv;
out vec4 fragColor;

uniform float uFlipY;
uniform float uTime;
uniform vec3 uTimeZ; // (fract(uTime), fract(uTime) - 1.0, fade(fract(uTime)))
uniform vec2 uMouseScaled;
uniform vec4 uParams;   // (multX, multY, hueDeg, effectiveBrightness)
uniform vec4 uParams2;  // (effectiveMouseInfluence, scale, noiseFactor, bw)
uniform vec3 uColor;
uniform vec3 uColor2;
uniform vec3 uShadowColor;
uniform vec3 uBgColor;
uniform vec3 uScrimParams; // (fromAlpha, toAlpha, invHalfRadius)
uniform float uIsDark;
uniform float uHasCoverTex;

uniform mat3 uHueSway;
uniform mat3 uHueTurn;

uniform vec3 uLattice0Mm;
uniform vec3 uLattice0Om;
uniform vec3 uLattice0Pm;
uniform vec3 uLattice0Mo;
uniform vec3 uLattice0Oo;
uniform vec3 uLattice0Po;
uniform vec3 uLattice0Mp;
uniform vec3 uLattice0Op;
uniform vec3 uLattice0Pp;
uniform vec3 uLattice1Mm;
uniform vec3 uLattice1Om;
uniform vec3 uLattice1Pm;
uniform vec3 uLattice1Mo;
uniform vec3 uLattice1Oo;
uniform vec3 uLattice1Po;
uniform vec3 uLattice1Mp;
uniform vec3 uLattice1Op;
uniform vec3 uLattice1Pp;

uniform sampler2D uCoverTex;

// Scalar cosine palette offset matching identical RGB amplitude/frequency/phase.
float paletteOffset(in float t) {
    return cos(6.28318 * (0.5 * t + 0.2)) * 0.3;
}

// hue shift using precomputed 3x3 YIQ rotation matrix
vec3 hueShift(vec3 color, mat3 matrix) {
    return matrix * color;
}

// noise
vec2 fade(vec2 t) {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

// Classic Perlin noise at (P, uTimeZ) matching lib/shaders/gradient.frag 1:1.
float cnoise(vec2 P) {
    vec2 pf0Xy = fract(P);
    vec2 pf1Xy = pf0Xy - vec2(1.0);
    vec3 Pf0 = vec3(pf0Xy, uTimeZ.x);
    vec3 Pf1 = vec3(pf1Xy, uTimeZ.y);
    vec2 cell = floor(P) + vec2(1.0);

    bool cx = cell.x > 0.5;
    bool cy = cell.y > 0.5;
    vec3 g000, g100, g010, g110;
    vec3 g001, g101, g011, g111;
    if (cy) {
        if (cx) {
            g000 = uLattice0Oo; g100 = uLattice0Po;
            g010 = uLattice0Op; g110 = uLattice0Pp;
            g001 = uLattice1Oo; g101 = uLattice1Po;
            g011 = uLattice1Op; g111 = uLattice1Pp;
        } else {
            g000 = uLattice0Mo; g100 = uLattice0Oo;
            g010 = uLattice0Mp; g110 = uLattice0Op;
            g001 = uLattice1Mo; g101 = uLattice1Oo;
            g011 = uLattice1Mp; g111 = uLattice1Op;
        }
    } else {
        if (cx) {
            g000 = uLattice0Om; g100 = uLattice0Pm;
            g010 = uLattice0Oo; g110 = uLattice0Po;
            g001 = uLattice1Om; g101 = uLattice1Pm;
            g011 = uLattice1Oo; g111 = uLattice1Po;
        } else {
            g000 = uLattice0Mm; g100 = uLattice0Om;
            g010 = uLattice0Mo; g110 = uLattice0Oo;
            g001 = uLattice1Mm; g101 = uLattice1Om;
            g011 = uLattice1Mo; g111 = uLattice1Oo;
        }
    }

    vec4 n0 = vec4(
        dot(g000, Pf0),
        dot(g100, vec3(Pf1.x, Pf0.yz)),
        dot(g010, vec3(Pf0.x, Pf1.y, Pf0.z)),
        dot(g110, vec3(Pf1.xy, Pf0.z))
    );
    vec4 n1 = vec4(
        dot(g001, vec3(Pf0.xy, Pf1.z)),
        dot(g101, vec3(Pf1.x, Pf0.y, Pf1.z)),
        dot(g011, vec3(Pf0.x, Pf1.yz)),
        dot(g111, Pf1)
    );

    vec2 fadeXy = fade(pf0Xy);
    vec4 nZ = mix(n0, n1, uTimeZ.z);
    vec2 nYz = mix(nZ.xy, nZ.zw, fadeXy.y);
    float nXyz = mix(nYz.x, nYz.y, fadeXy.x);
    return 2.2 * nXyz;
}

// Exact 13-stop eased opacity ramp from lib/utils/gradient.dart with precomputed reciprocals.
float evalFadeLevel(float t) {
    if (t <= 0.0) return 0.0;
    if (t >= 1.0) return 1.0;
    if (t <= 0.1047) return mix(0.0,    0.0101, (t - 0.0)    * 9.5510984);
    if (t <= 0.1956) return mix(0.0101, 0.0394, (t - 0.1047) * 11.001100);
    if (t <= 0.2758) return mix(0.0394, 0.0859, (t - 0.1956) * 12.468828);
    if (t <= 0.3481) return mix(0.0859, 0.1481, (t - 0.2758) * 13.831259);
    if (t <= 0.4157) return mix(0.1481, 0.2242, (t - 0.3481) * 14.792899);
    if (t <= 0.4813) return mix(0.2242, 0.3125, (t - 0.4157) * 15.243902);
    if (t <= 0.5479) return mix(0.3125, 0.4112, (t - 0.4813) * 15.015015);
    if (t <= 0.6185) return mix(0.4112, 0.5185, (t - 0.5479) * 14.164306);
    if (t <= 0.6961) return mix(0.5185, 0.6328, (t - 0.6185) * 12.886598);
    if (t <= 0.7836) return mix(0.6328, 0.7523, (t - 0.6961) * 11.428571);
    if (t <= 0.8839) return mix(0.7523, 0.8753, (t - 0.7836) * 9.9700897);
    return mix(0.8753, 1.0, (t - 0.8839) * 8.6132644);
}

void main() {
    float multX = uParams.x;
    float multY = uParams.y;
    float brightness = uParams.w;
    float mouseBrightness = uParams2.x;
    float scale = uParams2.y;
    float noiseFactor = uParams2.z;
    float bw = uParams2.w;

    vec2 uv = (uFlipY > 0.5) ? vec2(vUv.x, 1.0 - vUv.y) : vUv;
    vec2 centeredUv = uv - vec2(0.5);
    vec2 scaleUv = centeredUv * scale;

    float noise = cnoise(scaleUv) * noiseFactor;

    float cD = smoothstep(0.0, 0.6, distance(scaleUv.x, 0.5));
    vec2 mUv = scaleUv * (cD + cos(scaleUv.x * multX) * noise - sin(scaleUv.y * multY) * noise);

    float dist = smoothstep(0.3, 1.0, 1.0 - distance(mUv, uMouseScaled));

    vec3 col;
    if (uIsDark > 0.5) {
        col = uColor + vec3(paletteOffset(uTime + cos(mUv.x + mUv.y)));
        vec3 shiftCol = hueShift(col, uHueSway);
        col = mix(col, shiftCol * col + (dist * mouseBrightness), dist);
        col = hueShift(col, uHueTurn);
        col *= brightness;
        float bwCol = (col.r + col.g + col.b) * 0.3;
        col = mix(col, vec3(bwCol), bw);
        col = vec3(1.0) - col;
    } else {
        col = mix(uColor, uColor2, dist);
    }
    col = clamp(col, 0.0, 1.0);

    vec3 baseColor;
    if (uHasCoverTex > 0.5) {
        vec4 imageColor = texture(uCoverTex, uv);
        float luminance = imageColor.r * 0.299 + imageColor.g * 0.587 + imageColor.b * 0.114;
        if (uIsDark > 0.5) {
            baseColor = mix(uBgColor, vec3(luminance) * col, imageColor.a);
        } else {
            float alpha = (1.0 - luminance) * imageColor.a;
            baseColor = uBgColor * (1.0 - alpha) + col * alpha;
        }
    } else {
        baseColor = col;
    }

    // Fuse fadeRadialGradient directly in this single pass (zero extra overdraw).
    float radialT = clamp(length(centeredUv) * uScrimParams.z, 0.0, 1.0);
    float scrimAlpha = mix(uScrimParams.x, uScrimParams.y, evalFadeLevel(radialT));
    vec3 finalColor = mix(baseColor, uShadowColor, clamp(scrimAlpha, 0.0, 1.0));

    fragColor = vec4(finalColor, 1.0);
}
"#;

/// Preprocessed vertex shader source for the given GLSL dialect.
pub fn cover_wall_vertex_shader(dialect: GlslDialect) -> String {
    preprocess_raw_glsl_es300(COVER_WALL_VERT_SRC, dialect)
}

/// Preprocessed fragment shader source for the given GLSL dialect.
pub fn cover_wall_fragment_shader(dialect: GlslDialect) -> String {
    preprocess_raw_glsl_es300(COVER_WALL_FRAG_SRC, dialect)
}

struct CoverWallUniforms {
    flip_y: Option<glow::UniformLocation>,
    time: Option<glow::UniformLocation>,
    time_z: Option<glow::UniformLocation>,
    mouse_scaled: Option<glow::UniformLocation>,
    params: Option<glow::UniformLocation>,
    params2: Option<glow::UniformLocation>,
    color: Option<glow::UniformLocation>,
    color2: Option<glow::UniformLocation>,
    shadow_color: Option<glow::UniformLocation>,
    bg_color: Option<glow::UniformLocation>,
    scrim_params: Option<glow::UniformLocation>,
    is_dark: Option<glow::UniformLocation>,
    has_cover_tex: Option<glow::UniformLocation>,
    hue_sway: Option<glow::UniformLocation>,
    hue_turn: Option<glow::UniformLocation>,
    lattice0: [Option<glow::UniformLocation>; 9],
    lattice1: [Option<glow::UniformLocation>; 9],
    cover_tex: Option<glow::UniformLocation>,
}

const LATTICE0_NAMES: [&str; 9] = [
    "uLattice0Mm",
    "uLattice0Om",
    "uLattice0Pm",
    "uLattice0Mo",
    "uLattice0Oo",
    "uLattice0Po",
    "uLattice0Mp",
    "uLattice0Op",
    "uLattice0Pp",
];

const LATTICE1_NAMES: [&str; 9] = [
    "uLattice1Mm",
    "uLattice1Om",
    "uLattice1Pm",
    "uLattice1Mo",
    "uLattice1Oo",
    "uLattice1Po",
    "uLattice1Mp",
    "uLattice1Op",
    "uLattice1Pp",
];

struct PendingCoverUpload {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

struct CoverWallGpuState {
    program: Program,
    uniforms: CoverWallUniforms,
    cover_tex: Option<Texture>,
    cover_w: u32,
    cover_h: u32,
    fallback_tex: Texture,
    out_fbo: Option<Framebuffer>,
    out_tex: Option<Texture>,
    out_w: u32,
    out_h: u32,
    bg_cache_fbo: Option<Framebuffer>,
    bg_cache_tex: Option<Texture>,
    bg_cache_w: u32,
    bg_cache_h: u32,
    last_uploaded_floor: Option<i32>,
}

/// Native OpenGL / OpenGL ES 3.0 cover wall background renderer.
pub struct CoverWallGlRenderer {
    params: CoverWallParams,
    lattice: NoiseLattice,
    start_instant: Instant,
    pending_upload: Option<PendingCoverUpload>,
    pending_clear_tex: bool,
    bg_cache_valid: bool,
    bg_cache_w: u32,
    bg_cache_h: u32,
    bg_cache_flip_y: bool,
    last_bg_render_time: Option<f32>,
    last_render_time: Option<f32>,
    gpu: Option<CoverWallGpuState>,
}

impl Default for CoverWallGlRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl CoverWallGlRenderer {
    pub fn new() -> Self {
        Self {
            params: CoverWallParams::default(),
            lattice: NoiseLattice::new(),
            start_instant: Instant::now(),
            pending_upload: None,
            pending_clear_tex: false,
            bg_cache_valid: false,
            bg_cache_w: 0,
            bg_cache_h: 0,
            bg_cache_flip_y: false,
            last_bg_render_time: None,
            last_render_time: None,
            gpu: None,
        }
    }

    pub fn params(&self) -> CoverWallParams {
        self.params
    }

    pub fn set_params(&mut self, params: CoverWallParams) {
        let sanitized = params.sanitized();
        if sanitized != self.params {
            self.params = sanitized;
            self.invalidate_bg_cache();
        }
    }

    /// Invalidate the cached background FBO so the next composited frame
    /// re-renders the gradient background shader.
    pub fn invalidate_bg_cache(&mut self) {
        self.bg_cache_valid = false;
        self.last_bg_render_time = None;
    }

    /// Returns `true` when the cached CoverWall background FBO must be
    /// re-rendered for the given timestamp, viewport dimensions, and flip flag.
    pub fn should_rerender_bg_cache(
        &self,
        now_secs: f32,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> bool {
        if !self.bg_cache_valid {
            return true;
        }
        if self.bg_cache_w != width || self.bg_cache_h != height || self.bg_cache_flip_y != flip_y {
            return true;
        }
        if self.pending_upload.is_some() || self.pending_clear_tex {
            return true;
        }
        match self.last_bg_render_time {
            None => true,
            Some(last) => now_secs < last || (now_secs - last) >= BG_CACHE_INTERVAL_SECS,
        }
    }

    fn mark_bg_cache_rendered(&mut self, now_secs: f32, width: u32, height: u32, flip_y: bool) {
        self.bg_cache_valid = true;
        self.bg_cache_w = width;
        self.bg_cache_h = height;
        self.bg_cache_flip_y = flip_y;
        self.last_bg_render_time = Some(now_secs);
        self.last_render_time = Some(now_secs);
    }

    fn mark_bg_direct_rendered(&mut self, now_secs: f32) {
        self.bg_cache_valid = false;
        self.last_bg_render_time = Some(now_secs);
        self.last_render_time = Some(now_secs);
    }

    fn choose_bg_cache_action(
        &self,
        now_secs: f32,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> BgCacheAction {
        if !self.should_rerender_bg_cache(now_secs, width, height, flip_y) {
            return BgCacheAction::BlitCached;
        }
        let is_low_freq = match self.last_render_time {
            None => true,
            Some(prev) => now_secs < prev || (now_secs - prev) >= BG_CACHE_DIRECT_DT_SECS,
        };
        if is_low_freq {
            BgCacheAction::DirectDraw
        } else {
            BgCacheAction::RenderCacheAndBlit
        }
    }

    /// Queue a static RGBA8 cover-wall mosaic image for GPU upload on the next render.
    pub fn queue_upload_cover_texture(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<()> {
        if width == 0 || height == 0 {
            bail!("cover wall texture dimensions must be non-zero ({width}x{height})");
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| anyhow::anyhow!("cover wall texture size overflow"))?;
        if rgba.len() != expected {
            bail!(
                "cover wall RGBA8 length mismatch: expected {expected} bytes for {width}x{height}, got {}",
                rgba.len()
            );
        }
        self.pending_clear_tex = false;
        self.pending_upload = Some(PendingCoverUpload {
            width,
            height,
            rgba: rgba.to_vec(),
        });
        self.invalidate_bg_cache();
        Ok(())
    }

    /// Clear any uploaded cover-wall mosaic texture so the shader falls back to
    /// the pure procedural gradient background.
    pub fn queue_clear_cover_texture(&mut self) {
        self.pending_upload = None;
        self.pending_clear_tex = true;
        self.invalidate_bg_cache();
    }

    fn current_shader_time(&self) -> f32 {
        self.params
            .time_override
            .unwrap_or_else(|| self.start_instant.elapsed().as_secs_f32() / 10.0)
    }

    unsafe fn ensure_gpu(&mut self, gl: &glow::Context, dialect: GlslDialect) -> Result<()> {
        if self.gpu.is_some() {
            return Ok(());
        }
        let vs = cover_wall_vertex_shader(dialect);
        let fs = cover_wall_fragment_shader(dialect);
        let program = unsafe { compile_program(gl, "cover_wall", &vs, &fs) }?;

        let fallback_tex = match unsafe { gl.create_texture() } {
            Ok(t) => t,
            Err(err) => {
                unsafe { gl.delete_program(program) };
                bail!("glCreateTexture (cover_wall fallback) failed: {err}");
            }
        };
        let white: [u8; 4] = [255, 255, 255, 255];
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(fallback_tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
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
                glow::RGBA8 as i32,
                1,
                1,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(Some(&white)),
            );
        }

        let uniforms = unsafe {
            let mut l0 = [None; 9];
            let mut l1 = [None; 9];
            for i in 0..9 {
                l0[i] = gl.get_uniform_location(program, LATTICE0_NAMES[i]);
                l1[i] = gl.get_uniform_location(program, LATTICE1_NAMES[i]);
            }
            CoverWallUniforms {
                flip_y: gl.get_uniform_location(program, "uFlipY"),
                time: gl.get_uniform_location(program, "uTime"),
                time_z: gl.get_uniform_location(program, "uTimeZ"),
                mouse_scaled: gl.get_uniform_location(program, "uMouseScaled"),
                params: gl.get_uniform_location(program, "uParams"),
                params2: gl.get_uniform_location(program, "uParams2"),
                color: gl.get_uniform_location(program, "uColor"),
                color2: gl.get_uniform_location(program, "uColor2"),
                shadow_color: gl.get_uniform_location(program, "uShadowColor"),
                bg_color: gl.get_uniform_location(program, "uBgColor"),
                scrim_params: gl.get_uniform_location(program, "uScrimParams"),
                is_dark: gl.get_uniform_location(program, "uIsDark"),
                has_cover_tex: gl.get_uniform_location(program, "uHasCoverTex"),
                hue_sway: gl.get_uniform_location(program, "uHueSway"),
                hue_turn: gl.get_uniform_location(program, "uHueTurn"),
                lattice0: l0,
                lattice1: l1,
                cover_tex: gl.get_uniform_location(program, "uCoverTex"),
            }
        };

        self.gpu = Some(CoverWallGpuState {
            program,
            uniforms,
            cover_tex: None,
            cover_w: 0,
            cover_h: 0,
            fallback_tex,
            out_fbo: None,
            out_tex: None,
            out_w: 0,
            out_h: 0,
            bg_cache_fbo: None,
            bg_cache_tex: None,
            bg_cache_w: 0,
            bg_cache_h: 0,
            last_uploaded_floor: None,
        });
        Ok(())
    }

    unsafe fn flush_pending_texture(&mut self, gl: &glow::Context) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        if self.pending_clear_tex {
            if let Some(tex) = gpu.cover_tex.take() {
                unsafe { gl.delete_texture(tex) };
            }
            gpu.cover_w = 0;
            gpu.cover_h = 0;
            self.pending_clear_tex = false;
        }
        if let Some(upload) = self.pending_upload.take() {
            unsafe {
                gl.active_texture(glow::TEXTURE0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            }
            if let Some(tex) = gpu.cover_tex {
                unsafe { gl.bind_texture(glow::TEXTURE_2D, Some(tex)) };
                if gpu.cover_w == upload.width && gpu.cover_h == upload.height {
                    unsafe {
                        gl.tex_sub_image_2d(
                            glow::TEXTURE_2D,
                            0,
                            0,
                            0,
                            upload.width as i32,
                            upload.height as i32,
                            glow::RGBA,
                            glow::UNSIGNED_BYTE,
                            PixelUnpackData::Slice(Some(&upload.rgba)),
                        );
                    }
                } else {
                    unsafe {
                        gl.tex_image_2d(
                            glow::TEXTURE_2D,
                            0,
                            glow::RGBA8 as i32,
                            upload.width as i32,
                            upload.height as i32,
                            0,
                            glow::RGBA,
                            glow::UNSIGNED_BYTE,
                            PixelUnpackData::Slice(Some(&upload.rgba)),
                        );
                    }
                    gpu.cover_w = upload.width;
                    gpu.cover_h = upload.height;
                }
            } else {
                match unsafe { gl.create_texture() } {
                    Ok(tex) => {
                        unsafe {
                            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                            gl.tex_parameter_i32(
                                glow::TEXTURE_2D,
                                glow::TEXTURE_MIN_FILTER,
                                glow::LINEAR as i32,
                            );
                            gl.tex_parameter_i32(
                                glow::TEXTURE_2D,
                                glow::TEXTURE_MAG_FILTER,
                                glow::LINEAR as i32,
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
                                glow::RGBA8 as i32,
                                upload.width as i32,
                                upload.height as i32,
                                0,
                                glow::RGBA,
                                glow::UNSIGNED_BYTE,
                                PixelUnpackData::Slice(Some(&upload.rgba)),
                            );
                        }
                        gpu.cover_tex = Some(tex);
                        gpu.cover_w = upload.width;
                        gpu.cover_h = upload.height;
                    }
                    Err(err) => {
                        warn!("glCreateTexture (cover_wall mosaic) failed: {err}");
                    }
                }
            }
        }
    }

    /// Render the cover wall background into `destination` at `width x height`.
    /// Returns `(out_fbo, out_tex_id)` for `InternalTexture`, or `(target_fbo, 0)`
    /// for surface/external FBO destinations.
    ///
    /// # Safety
    /// Caller must guarantee `gl` is bound to a valid current GL/GLES context,
    /// `empty_vao` is valid, and `GlStateGuard` is active.
    pub unsafe fn render(
        &mut self,
        gl: &glow::Context,
        dialect: GlslDialect,
        empty_vao: VertexArray,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<(Option<Framebuffer>, u32)> {
        unsafe { self.render_with_cache(gl, dialect, empty_vao, width, height, destination, false) }
    }

    /// Render the cover wall background into `destination` at `width x height`.
    ///
    /// When `use_bg_cache` is `true` (used when compositing a higher-rate lyrics
    /// overlay), the background shader is rendered into a reusable FBO at most
    /// once per `BG_CACHE_INTERVAL_SECS` (33.33ms) or upon invalidation (params,
    /// cover texture, viewport dimensions, or `flip_y`), and intermediate frames
    /// blit the cached FBO into `destination`.
    ///
    /// When `use_bg_cache` is `false` (pure `/cover_wall` route), any cached FBO
    /// is released immediately so zero extra VRAM is used, and the shader draws
    /// directly into `destination`.
    ///
    /// # Safety
    /// Caller must guarantee `gl` is bound to a valid current GL/GLES context,
    /// `empty_vao` is valid, and `GlStateGuard` is active.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn render_with_cache(
        &mut self,
        gl: &glow::Context,
        dialect: GlslDialect,
        empty_vao: VertexArray,
        width: u32,
        height: u32,
        destination: RenderDestination,
        use_bg_cache: bool,
    ) -> Result<(Option<Framebuffer>, u32)> {
        let width = width.max(2);
        let height = height.max(2);

        unsafe { self.ensure_gpu(gl, dialect) }?;
        let has_pending_tex = self.pending_upload.is_some() || self.pending_clear_tex;
        if has_pending_tex {
            self.invalidate_bg_cache();
        }
        unsafe { self.flush_pending_texture(gl) };

        let now_secs = self.start_instant.elapsed().as_secs_f32();
        let shader_time = self.current_shader_time();
        let floor_z = shader_time.floor() as i32;
        let gradients = *self.lattice.at(shader_time);
        let sway = shader_time.sin() * SHADER_TAU / 30.0;
        let sway_mat = build_hue_shift_matrix(sway);
        let turn_mat = build_hue_shift_matrix(self.params.hue_deg.to_radians());
        let mouse_scaled = self.params.mouse_scaled();

        let (target_fbo, out_tex_id, flip_y): (Option<Framebuffer>, u32, bool) = {
            let Some(gpu) = self.gpu.as_mut() else {
                bail!("cover_wall GPU state missing after initialization");
            };
            match destination {
                RenderDestination::InternalTexture => {
                    if gpu.out_fbo.is_none() || gpu.out_w != width || gpu.out_h != height {
                        if let Some(old_fbo) = gpu.out_fbo.take() {
                            unsafe { gl.delete_framebuffer(old_fbo) };
                        }
                        if let Some(old_tex) = gpu.out_tex.take() {
                            unsafe { gl.delete_texture(old_tex) };
                        }
                        let (fbo, tex) = unsafe { create_color_fbo(gl, width, height, "out") }?;
                        gpu.out_fbo = Some(fbo);
                        gpu.out_tex = Some(tex);
                        gpu.out_w = width;
                        gpu.out_h = height;
                    }
                    let fbo = gpu.out_fbo;
                    let tex_id = gpu.out_tex.map_or(0, |t| t.0.get());
                    (fbo, tex_id, false)
                }
                RenderDestination::BoundSurface { flip_y } => (None, 0, flip_y),
                RenderDestination::ExternalFbo { fbo, flip_y } => (fbo, 0, flip_y),
            }
        };

        if !use_bg_cache {
            if let Some(gpu) = self.gpu.as_mut() {
                unsafe { release_bg_cache_gpu(gl, gpu) };
            }
            self.invalidate_bg_cache();
            self.last_render_time = None;
            unsafe {
                self.draw_shader_pass(
                    gl,
                    empty_vao,
                    target_fbo,
                    width,
                    height,
                    flip_y,
                    shader_time,
                    floor_z,
                    &gradients,
                    &sway_mat,
                    &turn_mat,
                    mouse_scaled,
                );
            }
            return Ok((target_fbo, out_tex_id));
        }

        let mut action = self.choose_bg_cache_action(now_secs, width, height, flip_y);
        if action == BgCacheAction::BlitCached {
            let cache_missing = self
                .gpu
                .as_ref()
                .is_none_or(|gpu| gpu.bg_cache_fbo.is_none() || gpu.bg_cache_w != width || gpu.bg_cache_h != height);
            if cache_missing {
                action = BgCacheAction::DirectDraw;
            }
        }

        if action == BgCacheAction::DirectDraw {
            unsafe {
                self.draw_shader_pass(
                    gl,
                    empty_vao,
                    target_fbo,
                    width,
                    height,
                    flip_y,
                    shader_time,
                    floor_z,
                    &gradients,
                    &sway_mat,
                    &turn_mat,
                    mouse_scaled,
                );
            }
            self.mark_bg_direct_rendered(now_secs);
            return Ok((target_fbo, out_tex_id));
        }

        let cache_fbo = {
            let Some(gpu) = self.gpu.as_mut() else {
                bail!("cover_wall GPU state missing after initialization");
            };
            if gpu.bg_cache_fbo.is_none() || gpu.bg_cache_w != width || gpu.bg_cache_h != height {
                unsafe { release_bg_cache_gpu(gl, gpu) };
                let (fbo, tex) = unsafe { create_color_fbo(gl, width, height, "bg_cache") }?;
                gpu.bg_cache_fbo = Some(fbo);
                gpu.bg_cache_tex = Some(tex);
                gpu.bg_cache_w = width;
                gpu.bg_cache_h = height;
                self.bg_cache_valid = false;
            }
            gpu.bg_cache_fbo
        };

        if action == BgCacheAction::RenderCacheAndBlit || !self.bg_cache_valid {
            unsafe {
                self.draw_shader_pass(
                    gl,
                    empty_vao,
                    cache_fbo,
                    width,
                    height,
                    flip_y,
                    shader_time,
                    floor_z,
                    &gradients,
                    &sway_mat,
                    &turn_mat,
                    mouse_scaled,
                );
            }
            self.mark_bg_cache_rendered(now_secs, width, height, flip_y);
        } else {
            self.last_render_time = Some(now_secs);
        }

        // Blit cached background FBO into the final destination so lyrics can
        // composite on top without mutating the cached background.
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, cache_fbo);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, target_fbo);
            gl.blit_framebuffer(
                0,
                0,
                width as i32,
                height as i32,
                0,
                0,
                width as i32,
                height as i32,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
        }

        Ok((target_fbo, out_tex_id))
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_shader_pass(
        &mut self,
        gl: &glow::Context,
        empty_vao: VertexArray,
        target_fbo: Option<Framebuffer>,
        width: u32,
        height: u32,
        flip_y: bool,
        shader_time: f32,
        floor_z: i32,
        gradients: &[[f32; 3]; 18],
        sway_mat: &[f32; 9],
        turn_mat: &[f32; 9],
        mouse_scaled: [f32; 2],
    ) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        let u = &gpu.uniforms;
        let has_cover = gpu.cover_tex.is_some();
        let active_tex = gpu.cover_tex.unwrap_or(gpu.fallback_tex);
        let p = self.params;

        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
            gl.viewport(0, 0, width as i32, height as i32);
            gl.disable(glow::BLEND);
            gl.use_program(Some(gpu.program));

            if let Some(loc) = u.flip_y.as_ref() {
                gl.uniform_1_f32(Some(loc), if flip_y { 1.0 } else { 0.0 });
            }
            if let Some(loc) = u.time.as_ref() {
                gl.uniform_1_f32(Some(loc), shader_time);
            }
            if let Some(loc) = u.time_z.as_ref() {
                let time_z = time_z_uniform(shader_time);
                gl.uniform_3_f32(Some(loc), time_z[0], time_z[1], time_z[2]);
            }
            if let Some(loc) = u.mouse_scaled.as_ref() {
                gl.uniform_2_f32(Some(loc), mouse_scaled[0], mouse_scaled[1]);
            }
            if let Some(loc) = u.params.as_ref() {
                gl.uniform_4_f32(
                    Some(loc),
                    p.mult_x,
                    p.mult_y,
                    p.hue_deg,
                    p.effective_brightness(),
                );
            }
            if let Some(loc) = u.params2.as_ref() {
                gl.uniform_4_f32(
                    Some(loc),
                    p.effective_mouse_influence(),
                    p.scale,
                    p.noise,
                    p.bw,
                );
            }
            if let Some(loc) = u.color.as_ref() {
                gl.uniform_3_f32(Some(loc), p.color[0], p.color[1], p.color[2]);
            }
            if let Some(loc) = u.color2.as_ref() {
                gl.uniform_3_f32(Some(loc), p.color2[0], p.color2[1], p.color2[2]);
            }
            if let Some(loc) = u.shadow_color.as_ref() {
                gl.uniform_3_f32(
                    Some(loc),
                    p.shadow_color[0],
                    p.shadow_color[1],
                    p.shadow_color[2],
                );
            }
            if let Some(loc) = u.bg_color.as_ref() {
                gl.uniform_3_f32(Some(loc), p.bg_color[0], p.bg_color[1], p.bg_color[2]);
            }
            if let Some(loc) = u.scrim_params.as_ref() {
                gl.uniform_3_f32(
                    Some(loc),
                    p.scrim_from,
                    p.scrim_to,
                    scrim_inv_half_radius(p.scrim_radius),
                );
            }
            if let Some(loc) = u.is_dark.as_ref() {
                gl.uniform_1_f32(Some(loc), if p.is_dark { 1.0 } else { 0.0 });
            }
            if let Some(loc) = u.has_cover_tex.as_ref() {
                gl.uniform_1_f32(Some(loc), if has_cover { 1.0 } else { 0.0 });
            }
            if let Some(loc) = u.hue_sway.as_ref() {
                gl.uniform_matrix_3_f32_slice(Some(loc), false, sway_mat);
            }
            if let Some(loc) = u.hue_turn.as_ref() {
                gl.uniform_matrix_3_f32_slice(Some(loc), false, turn_mat);
            }
            if gpu.last_uploaded_floor != Some(floor_z) {
                for i in 0..9 {
                    if let Some(loc) = u.lattice0[i].as_ref() {
                        let g = gradients[i];
                        gl.uniform_3_f32(Some(loc), g[0], g[1], g[2]);
                    }
                    if let Some(loc) = u.lattice1[i].as_ref() {
                        let g = gradients[9 + i];
                        gl.uniform_3_f32(Some(loc), g[0], g[1], g[2]);
                    }
                }
                gpu.last_uploaded_floor = Some(floor_z);
            }
            if let Some(loc) = u.cover_tex.as_ref() {
                gl.uniform_1_i32(Some(loc), 0);
            }
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(active_tex));
            gl.bind_vertex_array(Some(empty_vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    }

    /// Release all GPU resources owned by this cover wall renderer.
    ///
    /// # Safety
    /// Must be called on a thread with the owning GL context current.
    pub unsafe fn destroy(&mut self, gl: &glow::Context) {
        self.invalidate_bg_cache();
        let Some(mut gpu) = self.gpu.take() else {
            return;
        };
        unsafe {
            release_bg_cache_gpu(gl, &mut gpu);
            if let Some(tex) = gpu.cover_tex.take() {
                gl.delete_texture(tex);
            }
            if let Some(fbo) = gpu.out_fbo.take() {
                gl.delete_framebuffer(fbo);
            }
            if let Some(tex) = gpu.out_tex.take() {
                gl.delete_texture(tex);
            }
            gl.delete_texture(gpu.fallback_tex);
            gl.delete_program(gpu.program);
        }
    }
}

unsafe fn release_bg_cache_gpu(gl: &glow::Context, gpu: &mut CoverWallGpuState) {
    unsafe {
        if let Some(fbo) = gpu.bg_cache_fbo.take() {
            gl.delete_framebuffer(fbo);
        }
        if let Some(tex) = gpu.bg_cache_tex.take() {
            gl.delete_texture(tex);
        }
    }
    gpu.bg_cache_w = 0;
    gpu.bg_cache_h = 0;
}

unsafe fn create_color_fbo(
    gl: &glow::Context,
    width: u32,
    height: u32,
    label: &str,
) -> Result<(Framebuffer, Texture)> {
    let tex = unsafe { gl.create_texture() }
        .map_err(|e| anyhow::anyhow!("glCreateTexture (cover_wall {label}) failed: {e}"))?;
    let fbo = match unsafe { gl.create_framebuffer() } {
        Ok(f) => f,
        Err(e) => {
            unsafe { gl.delete_texture(tex) };
            bail!("glCreateFramebuffer (cover_wall {label}) failed: {e}");
        }
    };
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::LINEAR as i32,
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
            glow::RGBA8 as i32,
            width as i32,
            height as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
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
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        if status != glow::FRAMEBUFFER_COMPLETE {
            gl.delete_framebuffer(fbo);
            gl.delete_texture(tex);
            bail!("cover_wall {label} FBO incomplete: 0x{status:04X}");
        }
    }
    Ok((fbo, tex))
}

unsafe fn compile_program(
    gl: &glow::Context,
    name: &str,
    vs_src: &str,
    fs_src: &str,
) -> Result<Program> {
    let vs = unsafe { gl.create_shader(glow::VERTEX_SHADER) }
        .map_err(|e| anyhow::anyhow!("glCreateShader (vert {name}) failed: {e}"))?;
    unsafe {
        gl.shader_source(vs, vs_src);
        gl.compile_shader(vs);
        if !gl.get_shader_compile_status(vs) {
            let log = gl.get_shader_info_log(vs);
            gl.delete_shader(vs);
            bail!("GLSL vertex compile error in {name}: {log}");
        }
    }

    let fs = match unsafe { gl.create_shader(glow::FRAGMENT_SHADER) } {
        Ok(s) => s,
        Err(e) => {
            unsafe { gl.delete_shader(vs) };
            bail!("glCreateShader (frag {name}) failed: {e}");
        }
    };
    unsafe {
        gl.shader_source(fs, fs_src);
        gl.compile_shader(fs);
        if !gl.get_shader_compile_status(fs) {
            let log = gl.get_shader_info_log(fs);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            bail!("GLSL fragment compile error in {name}: {log}");
        }
    }

    let program = match unsafe { gl.create_program() } {
        Ok(p) => p,
        Err(e) => {
            unsafe {
                gl.delete_shader(vs);
                gl.delete_shader(fs);
            }
            bail!("glCreateProgram ({name}) failed: {e}");
        }
    };

    unsafe {
        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.link_program(program);
        gl.detach_shader(program, vs);
        gl.detach_shader(program, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            bail!("GLSL link error in {name}: {log}");
        }
    }

    Ok(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{FADE_LEVELS, FADE_STOPS};

    #[test]
    fn default_params_match_cover_wall_layout_exact_values() {
        let p = CoverWallParams::default();
        assert_eq!(p.mult_x, 2.0);
        assert_eq!(p.mult_y, 2.0);
        assert_eq!(p.hue_deg, 180.0);
        assert_eq!(p.brightness, 1.0);
        assert_eq!(p.mouse_influence, -0.2);
        assert_eq!(p.scale, 1.25);
        assert_eq!(p.noise, 1.5);
        assert_eq!(p.bw, 0.0);
        assert!(p.is_dark);
        assert!((p.scrim_from - 20.0 / 255.0).abs() < 1e-6);
        assert_eq!(p.scrim_to, 1.0);
        assert_eq!(p.scrim_radius, 1.5);
        assert_eq!(p.effective_brightness(), 1.0);
        assert_eq!(p.effective_mouse_influence(), -0.2);
    }

    #[test]
    fn sanitize_clamps_scale_and_rejects_nan() {
        let raw = CoverWallParams {
            color: [f32::NAN, -0.5, 2.0],
            scale: 2.5,
            bw: 1.8,
            scrim_radius: 0.0,
            is_dark: false,
            brightness: 1.0,
            mouse_influence: -0.2,
            ..CoverWallParams::default()
        };
        let s = raw.sanitized();
        assert_eq!(s.color[0], CoverWallParams::default().color[0]);
        assert_eq!(s.color[1], 0.0);
        assert_eq!(s.color[2], 1.0);
        assert!(s.scale < 2.0 && s.scale >= 1.99);
        assert_eq!(s.bw, 1.0);
        assert_eq!(s.scrim_radius, 0.05);
        assert_eq!(s.effective_brightness(), 2.0);
        assert_eq!(s.effective_mouse_influence(), 0.2);
    }

    #[test]
    fn hue_shift_matrix_zero_is_identity_and_180_is_involution() {
        let id = build_hue_shift_matrix(0.0);
        for col in 0..3 {
            for row in 0..3 {
                let expected = if col == row { 1.0 } else { 0.0 };
                // Matches the rounded 4-digit YIQ constants in gradient_container.dart.
                assert!(
                    (id[col * 3 + row] - expected).abs() < 2e-3,
                    "identity[{col},{row}] = {}, expected {expected}",
                    id[col * 3 + row]
                );
            }
        }

        // Rotating hue by 180 deg twice returns near-identity (within YIQ constant precision).
        let h = build_hue_shift_matrix(std::f32::consts::PI);
        for i in 0..3 {
            let mut v = [0.0_f32; 3];
            v[i] = 1.0;
            let mul = |m: &[f32; 9], x: [f32; 3]| -> [f32; 3] {
                [
                    m[0] * x[0] + m[3] * x[1] + m[6] * x[2],
                    m[1] * x[0] + m[4] * x[1] + m[7] * x[2],
                    m[2] * x[0] + m[5] * x[1] + m[8] * x[2],
                ]
            };
            let once = mul(&h, v);
            let twice = mul(&h, once);
            for c in 0..3 {
                assert!(
                    (twice[c] - v[c]).abs() < 0.01,
                    "basis {i} comp {c}: got {}, expected {}",
                    twice[c],
                    v[c]
                );
            }
        }
    }

    #[test]
    fn noise_lattice_caches_per_integer_floor_and_is_finite() {
        let mut lattice = NoiseLattice::new();
        assert_eq!(lattice.cached_floor(), None);

        let g0 = *lattice.at(0.25);
        assert_eq!(lattice.cached_floor(), Some(0));
        for v in g0 {
            assert!(v[0].is_finite() && v[1].is_finite() && v[2].is_finite());
        }

        // Same integer floor returns identical gradients.
        let g0_same = *lattice.at(0.95);
        assert_eq!(g0, g0_same);

        // Next integer shifts layer 1 into layer 0.
        let g1 = *lattice.at(1.05);
        assert_eq!(lattice.cached_floor(), Some(1));
        assert_eq!(&g0[9..18], &g1[0..9]);
    }

    #[test]
    fn shaders_preprocess_cleanly_for_es300_and_core330() {
        for dialect in [GlslDialect::Es300, GlslDialect::Core330] {
            let vs = cover_wall_vertex_shader(dialect);
            let fs = cover_wall_fragment_shader(dialect);
            match dialect {
                GlslDialect::Es300 => {
                    assert!(vs.starts_with("#version 300 es"));
                    assert!(fs.starts_with("#version 300 es"));
                }
                GlslDialect::Core330 => {
                    assert!(vs.starts_with("#version 330 core"));
                    assert!(fs.starts_with("#version 330 core"));
                }
            }
            assert!(fs.contains("cnoise("));
            assert!(fs.contains("evalFadeLevel("));
            assert!(fs.contains("paletteOffset("));
            assert!(fs.contains("uTimeZ"));
            assert!(fs.contains("uCoverTex"));
            assert!(fs.contains("uScrimParams"));
        }
    }

    #[test]
    fn scalar_palette_matches_vector_palette() {
        let base = [0.28_f32, 0.52, 0.90];
        let amp = [0.3_f32; 3];
        let freq = [0.5_f32; 3];
        let phase = [0.2_f32; 3];
        for i in 0..=2000 {
            let t = -5.0 + (i as f32) * 0.01;
            let scalar = (6.283_18_f32 * (0.5 * t + 0.2)).cos() * 0.3;
            for c in 0..3 {
                let vec_val = base[c] + amp[c] * (6.283_18_f32 * (freq[c] * t + phase[c])).cos();
                let scalar_val = base[c] + scalar;
                assert!(
                    (vec_val - scalar_val).abs() <= 1e-6,
                    "palette mismatch at t={t} c={c}: vec={vec_val} scalar={scalar_val}"
                );
            }
        }
    }

    #[test]
    fn time_z_uniform_matches_glsl_z_axis_math() {
        for i in 0..=1000 {
            let t = (i as f32) * 0.037;
            let u = time_z_uniform(t);
            let f = t - t.floor();
            let pf1_z = f - 1.0;
            let fade_z = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
            assert!((u[0] - f).abs() <= 1e-7);
            assert!((u[1] - pf1_z).abs() <= 1e-7);
            assert!((u[2] - fade_z).abs() <= 1e-7);
        }
    }

    #[test]
    fn scrim_inv_half_radius_matches_division() {
        let radii = [0.0_f32, 0.01, 0.05, 0.5, 1.0, 1.5, 2.5, 8.0];
        let lengths = [0.0_f32, 0.1, 0.25, 0.5, 0.7071];
        for r in radii {
            let inv = scrim_inv_half_radius(r);
            let denom = r.max(0.05) * 0.5;
            for len in lengths {
                let orig = (len / denom).clamp(0.0, 1.0);
                let opt = (len * inv).clamp(0.0, 1.0);
                assert!(
                    (orig - opt).abs() <= 1e-6,
                    "scrim mismatch at r={r} len={len}: orig={orig} opt={opt}"
                );
            }
        }
    }

    #[test]
    fn eval_fade_level_reciprocals_match_cpu_reference() {
        let inv_deltas: [f32; 12] = [
            9.551_098_4,
            11.001_100,
            12.468_828,
            13.831_259,
            14.792_899,
            15.243_902,
            15.015_015,
            14.164_306,
            12.886_598,
            11.428_571,
            9.970_089_7,
            8.613_264_4,
        ];
        for i in 0..=2000 {
            let t = (i as f32) / 2000.0;
            let expected = eval_fade_level_cpu(t);
            let got = if t <= 0.0 {
                0.0
            } else if t >= 1.0 {
                1.0
            } else {
                let mut val = 1.0;
                for seg in 0..12 {
                    let s0 = FADE_STOPS[seg];
                    let s1 = FADE_STOPS[seg + 1];
                    if t <= s1 {
                        let frac = (t - s0) * inv_deltas[seg];
                        val = FADE_LEVELS[seg] + (FADE_LEVELS[seg + 1] - FADE_LEVELS[seg]) * frac;
                        break;
                    }
                }
                val
            };
            assert!(
                (got - expected).abs() <= 1e-6,
                "evalFadeLevel mismatch at t={t}: got={got} expected={expected}"
            );
        }
    }

    #[test]
    fn cover_wall_texture_upload_validates_dimensions_and_length() {
        let mut r = CoverWallGlRenderer::new();
        assert!(r.queue_upload_cover_texture(0, 4, &[]).is_err());
        assert!(r.queue_upload_cover_texture(2, 2, &[0u8; 10]).is_err());
        assert!(r.queue_upload_cover_texture(2, 2, &[128u8; 16]).is_ok());
        assert!(r.pending_upload.is_some());
        r.queue_clear_cover_texture();
        assert!(r.pending_upload.is_none());
        assert!(r.pending_clear_tex);
    }

    #[test]
    fn fade_level_cpu_matches_gradient_stops() {
        for (&stop, &expected) in FADE_STOPS.iter().zip(FADE_LEVELS.iter()) {
            assert!((eval_fade_level_cpu(stop) - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn bg_cache_hits_within_interval_and_invalidates_on_changes() {
        let mut r = CoverWallGlRenderer::new();
        assert!(r.should_rerender_bg_cache(0.0, 1080, 2424, true));

        r.mark_bg_cache_rendered(1.0, 1080, 2424, true);
        // Intermediate 120 Hz frames (+8.3ms, +16.6ms, +25ms) hit cache.
        assert!(!r.should_rerender_bg_cache(1.0083, 1080, 2424, true));
        assert!(!r.should_rerender_bg_cache(1.0166, 1080, 2424, true));
        assert!(!r.should_rerender_bg_cache(1.0250, 1080, 2424, true));

        // Once 1/30s elapses, cache misses and re-renders.
        assert!(r.should_rerender_bg_cache(1.0 + BG_CACHE_INTERVAL_SECS + 1e-4, 1080, 2424, true));

        // Backwards clock jump also invalidates.
        assert!(r.should_rerender_bg_cache(0.5, 1080, 2424, true));

        // Resize or flip_y change invalidates immediately.
        assert!(r.should_rerender_bg_cache(1.0083, 1080, 2400, true));
        assert!(r.should_rerender_bg_cache(1.0083, 1080, 2424, false));

        // Identical params keep cache valid; changed params invalidate it.
        let same_params = r.params();
        r.set_params(same_params);
        assert!(!r.should_rerender_bg_cache(1.0083, 1080, 2424, true));

        let mut next_params = same_params;
        next_params.scrim_from = 0.5;
        r.set_params(next_params);
        assert!(r.should_rerender_bg_cache(1.0083, 1080, 2424, true));

        // Texture upload and clear both invalidate.
        r.mark_bg_cache_rendered(2.0, 1080, 2424, true);
        assert!(!r.should_rerender_bg_cache(2.01, 1080, 2424, true));
        r.queue_upload_cover_texture(2, 2, &[255u8; 16]).unwrap();
        assert!(r.should_rerender_bg_cache(2.01, 1080, 2424, true));

        // Simulate flush_pending_texture() before the next cached frame.
        r.pending_upload = None;
        r.mark_bg_cache_rendered(3.0, 1080, 2424, true);
        assert!(!r.should_rerender_bg_cache(3.01, 1080, 2424, true));
        r.queue_clear_cover_texture();
        assert!(r.should_rerender_bg_cache(3.01, 1080, 2424, true));
    }

    #[test]
    fn bg_cache_action_switches_between_direct_draw_and_cached_blit() {
        let mut r = CoverWallGlRenderer::new();

        // First frame draws directly without allocating or blitting bg_cache_fbo.
        assert_eq!(
            r.choose_bg_cache_action(1.000, 2340, 1024, true),
            BgCacheAction::DirectDraw
        );
        r.mark_bg_direct_rendered(1.000);
        assert!(!r.bg_cache_valid);

        // Steady ~27-30 fps frames (dt >= 33.33ms) stay on DirectDraw.
        assert_eq!(
            r.choose_bg_cache_action(1.036, 2340, 1024, true),
            BgCacheAction::DirectDraw
        );
        r.mark_bg_direct_rendered(1.036);
        assert_eq!(
            r.choose_bg_cache_action(1.072, 2340, 1024, true),
            BgCacheAction::DirectDraw
        );
        r.mark_bg_direct_rendered(1.072);

        // Sudden burst into 60 fps (dt = 16.6ms < 28.33ms) builds the cache.
        assert_eq!(
            r.choose_bg_cache_action(1.0886, 2340, 1024, true),
            BgCacheAction::RenderCacheAndBlit
        );
        r.mark_bg_cache_rendered(1.0886, 2340, 1024, true);
        assert!(r.bg_cache_valid);

        // Next 60 fps frame (+16.6ms) hits the valid cache.
        assert_eq!(
            r.choose_bg_cache_action(1.1052, 2340, 1024, true),
            BgCacheAction::BlitCached
        );
        r.last_render_time = Some(1.1052);

        // Next 60 fps frame (+33.5ms since cache render, dt = 16.9ms) refreshes cache.
        assert_eq!(
            r.choose_bg_cache_action(1.1221, 2340, 1024, true),
            BgCacheAction::RenderCacheAndBlit
        );
        r.mark_bg_cache_rendered(1.1221, 2340, 1024, true);

        // Falling back to low-frequency (~28 fps, dt = 35ms) returns to DirectDraw
        // and clears bg_cache_valid so a future 60 fps burst never reads stale pixels.
        assert_eq!(
            r.choose_bg_cache_action(1.1571, 2340, 1024, true),
            BgCacheAction::DirectDraw
        );
        r.mark_bg_direct_rendered(1.1571);
        assert!(!r.bg_cache_valid);
    }
}
