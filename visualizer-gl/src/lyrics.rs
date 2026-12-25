//! Native OpenGL / OpenGL ES 3.0 lyrics renderer.
//!
//! Renders pre-rasterized premultiplied RGBA8 lyric line bitmaps directly onto
//! a transparent host surface / FBO using:
//! - Compact little-endian binary frame protocol (zero JSON overhead).
//! - LRU-cached `GL_RGBA8` line textures (max 64 slots).
//! - Exact 13-stop eased top/bottom viewport fade mask matching `lib/utils/gradient.dart`.
//! - Sharp/active composite pass with per-word horizontal sweep highlight (up to
//!   32 word rects per line or `whole_line`) and radial Gaussian glow halo.
//! - 2-pass separable Gaussian blur via two reusable pooled scratch FBOs.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use glow::{Framebuffer, HasContext, PixelUnpackData, Program, Texture, VertexArray};
use log::warn;

use crate::fbo::{
    RenderTarget, TextureSampling, invalidate_color_attachments, supports_invalidate_framebuffer,
};
use crate::glsl::{GlslDialect, preprocess_raw_glsl_es300};
use crate::renderer::RenderDestination;

/// Current binary frame protocol version.
pub const LYRICS_FRAME_VERSION: u32 = 1;

/// Byte size of the binary frame header:
/// `version (u32) + dpr (f32) + fade_fraction (f32) + line_count (u32) + word_count (u32)`.
pub const HEADER_BYTES: usize = 20;

/// Byte size of one serialized [`LyricRenderLine`]:
/// `13 * 4` bytes.
pub const LINE_BYTES: usize = 52;

/// Byte size of one serialized [`LyricWordRect`]:
/// `5 * 4` bytes.
pub const WORD_BYTES: usize = 20;

/// Maximum number of lyric line textures retained in the GPU LRU cache.
/// Covers ~10-12 visible lines on mobile plus prefetch buffer on both sides
/// while keeping RGBA8 + cached R8 blur memory tightly bounded.
pub const MAX_CACHED_LINES: usize = 24;

/// Maximum number of word rects forwarded to the sharp composite shader per line.
pub const MAX_WORDS_PER_LINE: usize = 32;

/// Maximum half-kernel radius (in taps) for the separable Gaussian blur shader.
pub const MAX_BLUR_RADIUS: usize = 24;

/// Line flag bit: highlight the entire line instead of clipping per word rect.
pub const LYRIC_FLAG_WHOLE_LINE: u32 = 1 << 0;

/// Exact 13-stop gradient positions from `lib/utils/gradient.dart` (`fadeStops`).
pub const FADE_STOPS: [f32; 13] = [
    0.0, 0.1047, 0.1956, 0.2758, 0.3481, 0.4157, 0.4813, 0.5479, 0.6185, 0.6961, 0.7836, 0.8839,
    1.0,
];

/// Exact 13-stop opacity levels from `lib/utils/gradient.dart` (`fadeLevels`).
pub const FADE_LEVELS: [f32; 13] = [
    0.0, 0.0101, 0.0394, 0.0859, 0.1481, 0.2242, 0.3125, 0.4112, 0.5185, 0.6328, 0.7523, 0.8753,
    1.0,
];

/// Per-line layout and visual parameters decoded from the binary frame packet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LyricRenderLine {
    pub line_id: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Blur radius in logical pixels (shader multiplies by `dpr`).
    pub blur_sigma: f32,
    /// Glow halo strength in `0.0..=5.0`.
    pub glow_strength: f32,
    pub opacity: f32,
    pub base_alpha: f32,
    pub highlight_alpha: f32,
    pub flags: u32,
    pub word_offset: u32,
    pub word_count: u32,
}

impl LyricRenderLine {
    #[inline]
    pub fn whole_line(&self) -> bool {
        (self.flags & LYRIC_FLAG_WHOLE_LINE) != 0
    }
}

/// Line-local physical pixel rectangle and sweep progress for one word.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LyricWordRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub progress: f32,
}

/// Fully decoded binary lyrics frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricFrame {
    pub version: u32,
    pub dpr: f32,
    pub fade_fraction: f32,
    pub lines: Vec<LyricRenderLine>,
    pub words: Vec<LyricWordRect>,
}

/// Error returned when decoding a malformed or truncated binary frame packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameDecodeError {
    TooShort,
    UnsupportedVersion(u32),
    InvalidHeaderValue,
    SizeOverflow,
    LengthMismatch { expected: usize, actual: usize },
    WordRangeOutOfBounds { line_id: u32 },
}

impl std::fmt::Display for FrameDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort => write!(f, "lyrics frame shorter than header ({HEADER_BYTES} bytes)"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported lyrics frame version {v}"),
            Self::InvalidHeaderValue => write!(f, "invalid non-finite or negative header value"),
            Self::SizeOverflow => write!(f, "lyrics frame size overflow"),
            Self::LengthMismatch { expected, actual } => {
                write!(
                    f,
                    "lyrics frame length mismatch: expected {expected}, got {actual}"
                )
            }
            Self::WordRangeOutOfBounds { line_id } => {
                write!(f, "word slice out of bounds for line_id={line_id}")
            }
        }
    }
}

impl std::error::Error for FrameDecodeError {}

#[inline]
fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_le_bytes(arr))
}

#[inline]
fn read_f32_le(bytes: &[u8], offset: usize) -> Option<f32> {
    read_u32_le(bytes, offset).map(f32::from_bits)
}

/// Decode a compact little-endian binary lyrics frame without panicking.
pub fn decode_lyric_frame(bytes: &[u8]) -> Result<LyricFrame, FrameDecodeError> {
    if bytes.len() < HEADER_BYTES {
        return Err(FrameDecodeError::TooShort);
    }

    let version = read_u32_le(bytes, 0).ok_or(FrameDecodeError::TooShort)?;
    if version != LYRICS_FRAME_VERSION {
        return Err(FrameDecodeError::UnsupportedVersion(version));
    }

    let dpr = read_f32_le(bytes, 4).ok_or(FrameDecodeError::TooShort)?;
    let fade_fraction = read_f32_le(bytes, 8).ok_or(FrameDecodeError::TooShort)?;
    let line_count = read_u32_le(bytes, 12).ok_or(FrameDecodeError::TooShort)? as usize;
    let word_count = read_u32_le(bytes, 16).ok_or(FrameDecodeError::TooShort)? as usize;

    if !dpr.is_finite() || dpr <= 0.0 || !fade_fraction.is_finite() || fade_fraction < 0.0 {
        return Err(FrameDecodeError::InvalidHeaderValue);
    }

    let lines_len = line_count
        .checked_mul(LINE_BYTES)
        .ok_or(FrameDecodeError::SizeOverflow)?;
    let words_len = word_count
        .checked_mul(WORD_BYTES)
        .ok_or(FrameDecodeError::SizeOverflow)?;
    let expected = HEADER_BYTES
        .checked_add(lines_len)
        .and_then(|v| v.checked_add(words_len))
        .ok_or(FrameDecodeError::SizeOverflow)?;

    if bytes.len() != expected {
        return Err(FrameDecodeError::LengthMismatch {
            expected,
            actual: bytes.len(),
        });
    }

    let mut lines = Vec::with_capacity(line_count);
    let mut off = HEADER_BYTES;
    for _ in 0..line_count {
        let line_id = read_u32_le(bytes, off).ok_or(FrameDecodeError::TooShort)?;
        let x = read_f32_le(bytes, off + 4).ok_or(FrameDecodeError::TooShort)?;
        let y = read_f32_le(bytes, off + 8).ok_or(FrameDecodeError::TooShort)?;
        let width = read_f32_le(bytes, off + 12).ok_or(FrameDecodeError::TooShort)?;
        let height = read_f32_le(bytes, off + 16).ok_or(FrameDecodeError::TooShort)?;
        let blur_sigma = read_f32_le(bytes, off + 20).ok_or(FrameDecodeError::TooShort)?;
        let glow_strength = read_f32_le(bytes, off + 24).ok_or(FrameDecodeError::TooShort)?;
        let opacity = read_f32_le(bytes, off + 28).ok_or(FrameDecodeError::TooShort)?;
        let base_alpha = read_f32_le(bytes, off + 32).ok_or(FrameDecodeError::TooShort)?;
        let highlight_alpha = read_f32_le(bytes, off + 36).ok_or(FrameDecodeError::TooShort)?;
        let flags = read_u32_le(bytes, off + 40).ok_or(FrameDecodeError::TooShort)?;
        let word_offset = read_u32_le(bytes, off + 44).ok_or(FrameDecodeError::TooShort)?;
        let line_word_count = read_u32_le(bytes, off + 48).ok_or(FrameDecodeError::TooShort)?;
        off += LINE_BYTES;

        let end = (word_offset as usize)
            .checked_add(line_word_count as usize)
            .ok_or(FrameDecodeError::WordRangeOutOfBounds { line_id })?;
        if end > word_count {
            return Err(FrameDecodeError::WordRangeOutOfBounds { line_id });
        }

        lines.push(LyricRenderLine {
            line_id,
            x,
            y,
            width,
            height,
            blur_sigma,
            glow_strength,
            opacity,
            base_alpha,
            highlight_alpha,
            flags,
            word_offset,
            word_count: line_word_count,
        });
    }

    let mut words = Vec::with_capacity(word_count);
    for _ in 0..word_count {
        let x = read_f32_le(bytes, off).ok_or(FrameDecodeError::TooShort)?;
        let y = read_f32_le(bytes, off + 4).ok_or(FrameDecodeError::TooShort)?;
        let w = read_f32_le(bytes, off + 8).ok_or(FrameDecodeError::TooShort)?;
        let h = read_f32_le(bytes, off + 12).ok_or(FrameDecodeError::TooShort)?;
        let progress = read_f32_le(bytes, off + 16).ok_or(FrameDecodeError::TooShort)?;
        off += WORD_BYTES;

        words.push(LyricWordRect {
            x,
            y,
            w,
            h,
            progress,
        });
    }

    Ok(LyricFrame {
        version,
        dpr,
        fade_fraction: fade_fraction.clamp(0.0, 0.5),
        lines,
        words,
    })
}

/// Evaluate the exact 13-stop eased opacity ramp from `lib/utils/gradient.dart`.
pub fn eval_fade_level(t: f32) -> f32 {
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
            let span = (s1 - s0).max(1e-6);
            let frac = (t - s0) / span;
            let l0 = FADE_LEVELS[i];
            let l1 = FADE_LEVELS[i + 1];
            return l0 + (l1 - l0) * frac;
        }
    }
    1.0
}

/// Evaluate the top/bottom viewport fade mask at normalized Y (`0.0` top .. `1.0` bottom).
pub fn eval_viewport_fade_mask(y_norm: f32, fade_fraction: f32) -> f32 {
    if !fade_fraction.is_finite() || fade_fraction <= 0.0001 {
        return 1.0;
    }
    let y = y_norm.clamp(0.0, 1.0);
    let top_t = (y / fade_fraction).clamp(0.0, 1.0);
    let bot_t = ((1.0 - y) / fade_fraction).clamp(0.0, 1.0);
    eval_fade_level(top_t.min(bot_t))
}

/// Compute normalized symmetric 1D Gaussian weights for half-kernel offsets
/// `0..=radius` (so the full kernel sum `w[0] + 2 * sum(w[1..=radius]) == 1.0`).
///
/// Returns `(weights, radius, step_px)` where `step_px` scales tap spacing when
/// `ceil(3 * sigma_px)` exceeds [`MAX_BLUR_RADIUS`].
pub fn compute_gaussian_kernel(sigma_px: f32) -> ([f32; MAX_BLUR_RADIUS + 1], usize, f32) {
    let mut weights = [0.0_f32; MAX_BLUR_RADIUS + 1];
    if !sigma_px.is_finite() || sigma_px <= 0.001 {
        weights[0] = 1.0;
        return (weights, 0, 1.0);
    }

    let desired_radius = (3.0 * sigma_px).ceil().max(1.0);
    let radius = (desired_radius as usize).min(MAX_BLUR_RADIUS);
    let step_px = if desired_radius > MAX_BLUR_RADIUS as f32 {
        desired_radius / MAX_BLUR_RADIUS as f32
    } else {
        1.0
    };
    let inv_2_sigma2 = 1.0 / (2.0 * sigma_px * sigma_px);

    let mut sum = 0.0_f32;
    for i in 0..=radius {
        let d = i as f32 * step_px;
        let w = (-d * d * inv_2_sigma2).exp();
        weights[i] = w;
        sum += if i == 0 { w } else { 2.0 * w };
    }

    if sum > 0.0 {
        let inv_sum = 1.0 / sum;
        for w in &mut weights[..=radius] {
            *w *= inv_sum;
        }
    } else {
        weights[0] = 1.0;
    }

    (weights, radius, step_px)
}

/// Single-channel `GL_R8` offscreen render target (4x smaller than `RGBA8`)
/// used for the horizontal blur scratch buffer and per-line cached blur maps.
struct AlphaTarget {
    fbo: Framebuffer,
    texture: Texture,
    width: u32,
    height: u32,
}

impl AlphaTarget {
    unsafe fn create(gl: &glow::Context, width: u32, height: u32) -> Result<Self> {
        let width = width.max(2);
        let height = height.max(2);
        let texture = unsafe { gl.create_texture() }
            .map_err(|e| anyhow::anyhow!("glCreateTexture (lyrics R8) failed: {e}"))?;
        let fbo = match unsafe { gl.create_framebuffer() } {
            Ok(f) => f,
            Err(e) => {
                unsafe { gl.delete_texture(texture) };
                bail!("glCreateFramebuffer (lyrics R8) failed: {e}");
            }
        };

        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_BASE_LEVEL, 0);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 0);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::R8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RED,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(None),
            );

            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(texture);
                bail!("lyrics R8 framebuffer incomplete: status=0x{status:04X} ({width}x{height})");
            }
        }

        Ok(Self {
            fbo,
            texture,
            width,
            height,
        })
    }

    unsafe fn destroy(self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.texture);
        }
    }
}

/// Cached 2D Gaussian-blurred alpha map for one lyric line at a specific sigma.
struct CachedBlur {
    target: AlphaTarget,
    sigma_bits: u32,
    pad_px: f32,
    used_w: u32,
    used_h: u32,
}

#[inline]
fn blur_cache_matches(
    cached_sigma_bits: u32,
    cached_used_w: u32,
    cached_used_h: u32,
    sigma_px: f32,
    padded_w: u32,
    padded_h: u32,
) -> bool {
    cached_sigma_bits == sigma_px.to_bits()
        && cached_used_w == padded_w
        && cached_used_h == padded_h
}

#[inline]
fn line_intersects_viewport(y: f32, height: f32, pad_px: f32, vp_h: f32) -> bool {
    (y + height + pad_px) >= 0.0 && (y - pad_px) <= vp_h
}

/// Extract the alpha byte from each premultiplied RGBA8 pixel (`4` bytes/px -> `1` byte/px).
pub fn extract_alpha_from_rgba(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4).map(|px| px[3]).collect()
}

/// Cached lyric line texture entry (`GL_R8` alpha-only, 4x smaller than `RGBA8`)
/// with optional per-line blurred alpha map.
struct LineTextureSlot {
    texture: Texture,
    width: u32,
    height: u32,
    last_used_frame: u64,
    cached_blur: Option<CachedBlur>,
}

impl LineTextureSlot {
    unsafe fn destroy_blur(&mut self, gl: &glow::Context) {
        if let Some(blur) = self.cached_blur.take() {
            unsafe { blur.target.destroy(gl) };
        }
    }

    unsafe fn destroy(mut self, gl: &glow::Context) {
        unsafe {
            self.destroy_blur(gl);
            gl.delete_texture(self.texture);
        }
    }
}

/// Pending single-channel `R8` alpha bitmap upload queued from the C ABI.
struct PendingUpload {
    line_id: u32,
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

/// Selects up to `excess` least-recently-used keys from `(id, last_used_frame)`
/// pairs, never panicking.
fn select_lru_evictions(entries: &[(u32, u64)], max_capacity: usize) -> Vec<u32> {
    if entries.len() <= max_capacity {
        return Vec::new();
    }
    let mut sorted = entries.to_vec();
    sorted.sort_by_key(|&(id, last_used)| (last_used, id));
    let evict_count = sorted.len() - max_capacity;
    sorted
        .into_iter()
        .take(evict_count)
        .map(|(id, _)| id)
        .collect()
}

const LYRICS_QUAD_VERT_SRC: &str = r#"#version 300 es
precision highp float;

uniform vec4 uQuadRect;   // (x, y, w, h) in physical pixels, top-left origin
uniform vec2 uViewport;   // (vw, vh) in physical pixels
uniform float uFlipY;     // 1.0 when bound surface expects row 0 at top (Android)

out vec2 vLocalUv;
out float vViewportYNorm;

void main() {
    // 2 triangles covering [0, 1]^2 from gl_VertexID 0..5.
    vec2 corner = vec2(0.0);
    if (gl_VertexID == 1 || gl_VertexID == 4) {
        corner = vec2(1.0, 0.0);
    } else if (gl_VertexID == 2 || gl_VertexID == 3) {
        corner = vec2(0.0, 1.0);
    } else if (gl_VertexID == 5) {
        corner = vec2(1.0, 1.0);
    }

    vec2 px = uQuadRect.xy + corner * uQuadRect.zw;
    vec2 safeVp = max(uViewport, vec2(1.0));
    float yNorm = px.y / safeVp.y;
    float ndcX = (px.x / safeVp.x) * 2.0 - 1.0;
    float ndcY = (uFlipY > 0.5) ? (yNorm * 2.0 - 1.0) : (1.0 - yNorm * 2.0);

    gl_Position = vec4(ndcX, ndcY, 0.0, 1.0);
    vLocalUv = corner;
    vViewportYNorm = yNorm;
}
"#;

const LYRICS_FADE_HELPER_GLSL: &str = r#"
float evalFadeLevel(float t) {
    if (t <= 0.0) return 0.0;
    if (t >= 1.0) return 1.0;
    if (t <= 0.1047) return mix(0.0,    0.0101, (t - 0.0)    / (0.1047 - 0.0));
    if (t <= 0.1956) return mix(0.0101, 0.0394, (t - 0.1047) / (0.1956 - 0.1047));
    if (t <= 0.2758) return mix(0.0394, 0.0859, (t - 0.1956) / (0.2758 - 0.1956));
    if (t <= 0.3481) return mix(0.0859, 0.1481, (t - 0.2758) / (0.3481 - 0.2758));
    if (t <= 0.4157) return mix(0.1481, 0.2242, (t - 0.3481) / (0.4157 - 0.3481));
    if (t <= 0.4813) return mix(0.2242, 0.3125, (t - 0.4157) / (0.4813 - 0.4157));
    if (t <= 0.5479) return mix(0.3125, 0.4112, (t - 0.4813) / (0.5479 - 0.4813));
    if (t <= 0.6185) return mix(0.4112, 0.5185, (t - 0.5479) / (0.6185 - 0.5479));
    if (t <= 0.6961) return mix(0.5185, 0.6328, (t - 0.6185) / (0.6961 - 0.6185));
    if (t <= 0.7836) return mix(0.6328, 0.7523, (t - 0.6961) / (0.7836 - 0.6961));
    if (t <= 0.8839) return mix(0.7523, 0.8753, (t - 0.7836) / (0.8839 - 0.7836));
    return mix(0.8753, 1.0, (t - 0.8839) / (1.0 - 0.8839));
}

float evalViewportFade(float yNorm, float fadeFraction) {
    if (fadeFraction <= 0.0001) return 1.0;
    float y = clamp(yNorm, 0.0, 1.0);
    float topT = clamp(y / fadeFraction, 0.0, 1.0);
    float botT = clamp((1.0 - y) / fadeFraction, 0.0, 1.0);
    return evalFadeLevel(min(topT, botT));
}
"#;

fn sharp_frag_src() -> String {
    format!(
        r#"#version 300 es
precision highp float;

in vec2 vLocalUv;
in float vViewportYNorm;

uniform sampler2D uLineTex;
uniform vec2 uLineSize;
uniform float uDpr;
uniform float uFadeFraction;
uniform float uOpacity;
uniform float uBaseAlpha;
uniform float uHighlightAlpha;
uniform float uGlowStrength;
uniform int uWholeLine;
uniform int uWordCount;
uniform vec4 uWords[{MAX_WORDS_PER_LINE}];
uniform float uWordProgress[{MAX_WORDS_PER_LINE}];

out vec4 fragColor;
{LYRICS_FADE_HELPER_GLSL}
float sampleAlphaClamped(vec2 uv) {{
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {{
        return 0.0;
    }}
    return texture(uLineTex, uv).r;
}}

void main() {{
    vec2 safeSize = max(uLineSize, vec2(1.0));
    vec2 localPx = vLocalUv * safeSize;
    float baseTexA = sampleAlphaClamped(vLocalUv);

    float hi = 0.0;
    if (uWholeLine != 0) {{
        hi = 1.0;
    }} else {{
        int count = clamp(uWordCount, 0, {MAX_WORDS_PER_LINE});
        for (int i = 0; i < {MAX_WORDS_PER_LINE}; ++i) {{
            if (i >= count) break;
            vec4 r = uWords[i];
            if (localPx.x >= r.x && localPx.x <= (r.x + r.z) &&
                localPx.y >= r.y && localPx.y <= (r.y + r.w)) {{
                float prog = clamp(uWordProgress[i], 0.0, 1.0);
                float edge = r.x + r.z * prog;
                float fill = clamp((edge - localPx.x) + 0.5, 0.0, 1.0);
                hi = max(hi, fill);
            }}
        }}
    }}

    float glyphA = baseTexA * mix(uBaseAlpha, uHighlightAlpha, hi);
    float outA = glyphA;

    if (uGlowStrength > 0.001) {{
        float radius = uGlowStrength * 2.0 * uDpr;
        float glowAlpha = (clamp(uGlowStrength, 0.0, 5.0) / 5.0) * 0.65;
        vec2 texel = radius / safeSize;
        float acc = baseTexA * 0.20;
        // Precomputed unit-circle offsets for inner ring (6 taps at 0.55 * radius)
        // and outer ring (6 taps at 1.0 * radius, rotated 30 deg).
        const vec2 kInnerOffsets[6] = vec2[6](
            vec2( 0.55,        0.0),
            vec2( 0.275,       0.47631397),
            vec2(-0.275,       0.47631397),
            vec2(-0.55,        0.0),
            vec2(-0.275,      -0.47631397),
            vec2( 0.275,      -0.47631397)
        );
        const vec2 kOuterOffsets[6] = vec2[6](
            vec2( 0.8660254,   0.5),
            vec2( 0.0,         1.0),
            vec2(-0.8660254,   0.5),
            vec2(-0.8660254,  -0.5),
            vec2( 0.0,        -1.0),
            vec2( 0.8660254,  -0.5)
        );
        for (int i = 0; i < 6; ++i) {{
            acc += sampleAlphaClamped(vLocalUv + kInnerOffsets[i] * texel) * 0.08;
        }}
        for (int i = 0; i < 6; ++i) {{
            acc += sampleAlphaClamped(vLocalUv + kOuterOffsets[i] * texel) * 0.0533333;
        }}
        float glowA = clamp(acc * glowAlpha * max(hi, 0.25), 0.0, 1.0);
        outA = glyphA + glowA * (1.0 - glyphA);
    }}

    float mask = evalViewportFade(vViewportYNorm, uFadeFraction);
    float finalA = clamp(outA * uOpacity * mask, 0.0, 1.0);
    fragColor = vec4(finalA, finalA, finalA, finalA);
}}
"#
    )
}

fn blur_frag_src() -> String {
    let kernel_len = MAX_BLUR_RADIUS + 1;
    format!(
        r#"#version 300 es
precision highp float;

in vec2 vLocalUv;
in float vViewportYNorm;

uniform sampler2D uSrcTex;
uniform vec2 uSrcUvMin;
uniform vec2 uSrcUvMax;
uniform vec2 uDirection;    // texel step along blur axis in source UV space
uniform float uStepPx;
uniform int uRadius;
uniform float uWeights[{kernel_len}];
uniform int uApplyComposite;
uniform int uReadRed;
uniform int uOutputRed;
uniform float uFadeFraction;
uniform float uOpacity;
uniform float uBaseAlpha;

out vec4 fragColor;
{LYRICS_FADE_HELPER_GLSL}
float sampleSrcAlpha(vec2 uv) {{
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {{
        return 0.0;
    }}
    vec4 s = texture(uSrcTex, uv);
    return (uReadRed != 0) ? s.r : s.a;
}}

void main() {{
    vec2 baseUv = mix(uSrcUvMin, uSrcUvMax, vLocalUv);
    float sum = sampleSrcAlpha(baseUv) * uWeights[0];
    int radius = clamp(uRadius, 0, {MAX_BLUR_RADIUS});
    for (int i = 1; i <= {MAX_BLUR_RADIUS}; ++i) {{
        if (i > radius) break;
        vec2 off = uDirection * (float(i) * uStepPx);
        sum += (sampleSrcAlpha(baseUv + off) + sampleSrcAlpha(baseUv - off)) * uWeights[i];
    }}

    if (uApplyComposite != 0) {{
        float mask = evalViewportFade(vViewportYNorm, uFadeFraction);
        float a = clamp(sum * uBaseAlpha * uOpacity * mask, 0.0, 1.0);
        fragColor = vec4(a, a, a, a);
    }} else if (uOutputRed != 0) {{
        fragColor = vec4(sum, 0.0, 0.0, 1.0);
    }} else {{
        fragColor = vec4(sum, sum, sum, sum);
    }}
}}
"#
    )
}

struct SharpUniforms {
    quad_rect: Option<glow::UniformLocation>,
    viewport: Option<glow::UniformLocation>,
    flip_y: Option<glow::UniformLocation>,
    line_tex: Option<glow::UniformLocation>,
    line_size: Option<glow::UniformLocation>,
    dpr: Option<glow::UniformLocation>,
    fade_fraction: Option<glow::UniformLocation>,
    opacity: Option<glow::UniformLocation>,
    base_alpha: Option<glow::UniformLocation>,
    highlight_alpha: Option<glow::UniformLocation>,
    glow_strength: Option<glow::UniformLocation>,
    whole_line: Option<glow::UniformLocation>,
    word_count: Option<glow::UniformLocation>,
    words: Option<glow::UniformLocation>,
    word_progress: Option<glow::UniformLocation>,
}

struct BlurUniforms {
    quad_rect: Option<glow::UniformLocation>,
    viewport: Option<glow::UniformLocation>,
    flip_y: Option<glow::UniformLocation>,
    src_tex: Option<glow::UniformLocation>,
    src_uv_min: Option<glow::UniformLocation>,
    src_uv_max: Option<glow::UniformLocation>,
    direction: Option<glow::UniformLocation>,
    step_px: Option<glow::UniformLocation>,
    radius: Option<glow::UniformLocation>,
    weights: Option<glow::UniformLocation>,
    apply_composite: Option<glow::UniformLocation>,
    read_red: Option<glow::UniformLocation>,
    output_red: Option<glow::UniformLocation>,
    fade_fraction: Option<glow::UniformLocation>,
    opacity: Option<glow::UniformLocation>,
    base_alpha: Option<glow::UniformLocation>,
}

struct LyricsGpuState {
    sharp_program: Program,
    sharp_uniforms: SharpUniforms,
    blur_program: Program,
    blur_uniforms: BlurUniforms,
    supports_invalidate: bool,
    scratch_a: Option<AlphaTarget>,
    out_target: Option<RenderTarget>,
    textures: HashMap<u32, LineTextureSlot>,
}

/// Native OpenGL / OpenGL ES 3.0 lyrics renderer with LRU texture caching,
/// per-line cached `GL_R8` blurred alpha maps, and a single pooled scratch FBO.
pub struct LyricsGlRenderer {
    frame_counter: u64,
    current_frame: Option<LyricFrame>,
    last_frame_bytes: Vec<u8>,
    pending_uploads: HashMap<u32, PendingUpload>,
    pending_removals: HashSet<u32>,
    pending_clear: bool,
    gpu: Option<LyricsGpuState>,
}

impl Default for LyricsGlRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsGlRenderer {
    pub fn new() -> Self {
        Self {
            frame_counter: 0,
            current_frame: None,
            last_frame_bytes: Vec::new(),
            pending_uploads: HashMap::new(),
            pending_removals: HashSet::new(),
            pending_clear: false,
            gpu: None,
        }
    }

    /// Queue a lyric line bitmap for GPU upload on the next render.
    /// Accepts either premultiplied RGBA8 (`width * height * 4` bytes, converted
    /// to lossless `GL_R8` alpha-only) or packed R8 alpha (`width * height` bytes).
    pub fn queue_upload_line(
        &mut self,
        line_id: u32,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<()> {
        if width == 0 || height == 0 {
            bail!("lyric line bitmap dimensions must be non-zero ({width}x{height})");
        }
        let expected_r8 = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| anyhow::anyhow!("lyric line bitmap size overflow"))?;
        let expected_rgba = expected_r8
            .checked_mul(4)
            .ok_or_else(|| anyhow::anyhow!("lyric line bitmap size overflow"))?;
        let alpha = if pixels.len() == expected_r8 {
            pixels.to_vec()
        } else if pixels.len() == expected_rgba {
            extract_alpha_from_rgba(pixels)
        } else {
            bail!(
                "lyric line pixel length mismatch: expected {expected_r8} (R8) or {expected_rgba} (RGBA8) bytes for {width}x{height}, got {}",
                pixels.len()
            );
        };
        self.pending_removals.remove(&line_id);
        self.pending_uploads.insert(
            line_id,
            PendingUpload {
                line_id,
                width,
                height,
                alpha,
            },
        );
        Ok(())
    }

    /// Queue removal of a cached lyric line texture.
    pub fn queue_remove_line(&mut self, line_id: u32) {
        self.pending_uploads.remove(&line_id);
        self.pending_removals.insert(line_id);
    }

    /// Queue eviction of all cached lyric line textures and clear the current frame.
    pub fn queue_clear(&mut self) {
        self.pending_clear = true;
        self.pending_uploads.clear();
        self.pending_removals.clear();
        self.current_frame = None;
        self.last_frame_bytes.clear();
    }

    /// Decode and install the latest binary lyric frame.
    /// Skips re-decoding when the incoming bytes match the previously installed frame.
    pub fn set_frame_bytes(&mut self, bytes: &[u8]) -> Result<(), FrameDecodeError> {
        if self.current_frame.is_some() && self.last_frame_bytes.as_slice() == bytes {
            return Ok(());
        }
        let frame = decode_lyric_frame(bytes)?;
        self.current_frame = Some(frame);
        self.last_frame_bytes.clear();
        self.last_frame_bytes.extend_from_slice(bytes);
        Ok(())
    }

    unsafe fn ensure_gpu(&mut self, gl: &glow::Context, dialect: GlslDialect) -> Result<()> {
        if self.gpu.is_some() {
            return Ok(());
        }

        let vs = preprocess_raw_glsl_es300(LYRICS_QUAD_VERT_SRC, dialect);
        let sharp_fs = preprocess_raw_glsl_es300(&sharp_frag_src(), dialect);
        let blur_fs = preprocess_raw_glsl_es300(&blur_frag_src(), dialect);

        let sharp_program = unsafe { compile_program(gl, "lyrics_sharp", &vs, &sharp_fs) }?;
        let blur_program = match unsafe { compile_program(gl, "lyrics_blur", &vs, &blur_fs) } {
            Ok(prog) => prog,
            Err(err) => {
                unsafe { gl.delete_program(sharp_program) };
                return Err(err);
            }
        };

        let sharp_uniforms = unsafe {
            SharpUniforms {
                quad_rect: gl.get_uniform_location(sharp_program, "uQuadRect"),
                viewport: gl.get_uniform_location(sharp_program, "uViewport"),
                flip_y: gl.get_uniform_location(sharp_program, "uFlipY"),
                line_tex: gl.get_uniform_location(sharp_program, "uLineTex"),
                line_size: gl.get_uniform_location(sharp_program, "uLineSize"),
                dpr: gl.get_uniform_location(sharp_program, "uDpr"),
                fade_fraction: gl.get_uniform_location(sharp_program, "uFadeFraction"),
                opacity: gl.get_uniform_location(sharp_program, "uOpacity"),
                base_alpha: gl.get_uniform_location(sharp_program, "uBaseAlpha"),
                highlight_alpha: gl.get_uniform_location(sharp_program, "uHighlightAlpha"),
                glow_strength: gl.get_uniform_location(sharp_program, "uGlowStrength"),
                whole_line: gl.get_uniform_location(sharp_program, "uWholeLine"),
                word_count: gl.get_uniform_location(sharp_program, "uWordCount"),
                words: gl.get_uniform_location(sharp_program, "uWords"),
                word_progress: gl.get_uniform_location(sharp_program, "uWordProgress"),
            }
        };

        let blur_uniforms = unsafe {
            BlurUniforms {
                quad_rect: gl.get_uniform_location(blur_program, "uQuadRect"),
                viewport: gl.get_uniform_location(blur_program, "uViewport"),
                flip_y: gl.get_uniform_location(blur_program, "uFlipY"),
                src_tex: gl.get_uniform_location(blur_program, "uSrcTex"),
                src_uv_min: gl.get_uniform_location(blur_program, "uSrcUvMin"),
                src_uv_max: gl.get_uniform_location(blur_program, "uSrcUvMax"),
                direction: gl.get_uniform_location(blur_program, "uDirection"),
                step_px: gl.get_uniform_location(blur_program, "uStepPx"),
                radius: gl.get_uniform_location(blur_program, "uRadius"),
                weights: gl.get_uniform_location(blur_program, "uWeights"),
                apply_composite: gl.get_uniform_location(blur_program, "uApplyComposite"),
                read_red: gl.get_uniform_location(blur_program, "uReadRed"),
                output_red: gl.get_uniform_location(blur_program, "uOutputRed"),
                fade_fraction: gl.get_uniform_location(blur_program, "uFadeFraction"),
                opacity: gl.get_uniform_location(blur_program, "uOpacity"),
                base_alpha: gl.get_uniform_location(blur_program, "uBaseAlpha"),
            }
        };

        let supports_invalidate = supports_invalidate_framebuffer(gl);

        self.gpu = Some(LyricsGpuState {
            sharp_program,
            sharp_uniforms,
            blur_program,
            blur_uniforms,
            supports_invalidate,
            scratch_a: None,
            out_target: None,
            textures: HashMap::new(),
        });
        Ok(())
    }

    unsafe fn flush_pending_textures(&mut self, gl: &glow::Context) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        if self.pending_clear {
            for (_, slot) in gpu.textures.drain() {
                unsafe { slot.destroy(gl) };
            }
            self.pending_clear = false;
        }

        if !self.pending_removals.is_empty() {
            for line_id in self.pending_removals.drain() {
                if let Some(slot) = gpu.textures.remove(&line_id) {
                    unsafe { slot.destroy(gl) };
                }
            }
        }

        if !self.pending_uploads.is_empty() {
            unsafe {
                gl.active_texture(glow::TEXTURE0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            }
            for (_, upload) in self.pending_uploads.drain() {
                if let Some(slot) = gpu.textures.get_mut(&upload.line_id) {
                    unsafe {
                        // Invalidate any cached blurred alpha map when the source bitmap changes.
                        slot.destroy_blur(gl);
                        gl.bind_texture(glow::TEXTURE_2D, Some(slot.texture));
                    }
                    if slot.width == upload.width && slot.height == upload.height {
                        unsafe {
                            gl.tex_sub_image_2d(
                                glow::TEXTURE_2D,
                                0,
                                0,
                                0,
                                upload.width as i32,
                                upload.height as i32,
                                glow::RED,
                                glow::UNSIGNED_BYTE,
                                PixelUnpackData::Slice(Some(&upload.alpha)),
                            );
                        }
                    } else {
                        unsafe {
                            gl.tex_image_2d(
                                glow::TEXTURE_2D,
                                0,
                                glow::R8 as i32,
                                upload.width as i32,
                                upload.height as i32,
                                0,
                                glow::RED,
                                glow::UNSIGNED_BYTE,
                                PixelUnpackData::Slice(Some(&upload.alpha)),
                            );
                        }
                        slot.width = upload.width;
                        slot.height = upload.height;
                    }
                    slot.last_used_frame = self.frame_counter;
                    continue;
                }

                let texture = match unsafe { gl.create_texture() } {
                    Ok(tex) => tex,
                    Err(err) => {
                        warn!(
                            "glCreateTexture (lyrics line {}) failed: {err}",
                            upload.line_id
                        );
                        continue;
                    }
                };
                unsafe {
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
                        glow::R8 as i32,
                        upload.width as i32,
                        upload.height as i32,
                        0,
                        glow::RED,
                        glow::UNSIGNED_BYTE,
                        PixelUnpackData::Slice(Some(&upload.alpha)),
                    );
                }
                gpu.textures.insert(
                    upload.line_id,
                    LineTextureSlot {
                        texture,
                        width: upload.width,
                        height: upload.height,
                        last_used_frame: self.frame_counter,
                        cached_blur: None,
                    },
                );
            }

            if gpu.textures.len() > MAX_CACHED_LINES {
                let meta: Vec<(u32, u64)> = gpu
                    .textures
                    .iter()
                    .map(|(&id, s)| (id, s.last_used_frame))
                    .collect();
                for evict_id in select_lru_evictions(&meta, MAX_CACHED_LINES) {
                    if let Some(removed) = gpu.textures.remove(&evict_id) {
                        unsafe { removed.destroy(gl) };
                    }
                }
            }
        }
    }

    /// Returns `true` when a decoded lyric frame is currently installed.
    #[inline]
    pub fn has_frame(&self) -> bool {
        self.current_frame.is_some()
    }

    /// Render the current lyrics frame into `destination` at `width x height`,
    /// clearing the target to transparent premultiplied black first.
    ///
    /// # Safety
    /// Caller must guarantee `gl` is bound to a valid current GL/GLES context
    /// and `empty_vao` is a valid VAO on that context. `GlStateGuard` must be held.
    pub unsafe fn render(
        &mut self,
        gl: &glow::Context,
        dialect: GlslDialect,
        empty_vao: VertexArray,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<u32> {
        unsafe {
            self.render_inner(
                gl,
                dialect,
                empty_vao,
                width,
                height,
                destination,
                true,
                true,
            )
        }
    }

    /// Render the current lyrics frame on a dedicated/isolated GL context without
    /// querying or restoring external caller blend/clear-color state.
    ///
    /// # Safety
    /// Caller must own an isolated GL/GLES context and guarantee `empty_vao` is valid.
    pub(crate) unsafe fn render_isolated(
        &mut self,
        gl: &glow::Context,
        dialect: GlslDialect,
        empty_vao: VertexArray,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<u32> {
        unsafe {
            self.render_inner(
                gl,
                dialect,
                empty_vao,
                width,
                height,
                destination,
                true,
                false,
            )
        }
    }

    /// Composite the current lyrics frame directly on top of the active scene
    /// already rendered into `destination` (NO `glClear`), inside the same FBO
    /// and EGL context so both background and lyrics finish in one swap.
    ///
    /// # Safety
    /// Caller must guarantee `gl` is bound to a valid current GL/GLES context
    /// and `empty_vao` is a valid VAO on that context. `GlStateGuard` must be held.
    pub unsafe fn render_overlay(
        &mut self,
        gl: &glow::Context,
        dialect: GlslDialect,
        empty_vao: VertexArray,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<()> {
        if self.current_frame.is_none() {
            return Ok(());
        }
        let _ = unsafe {
            self.render_inner(
                gl,
                dialect,
                empty_vao,
                width,
                height,
                destination,
                false,
                true,
            )
        }?;
        Ok(())
    }

    /// Composite the current lyrics frame on a dedicated/isolated GL context
    /// without querying or restoring external caller blend state.
    ///
    /// # Safety
    /// Caller must own an isolated GL/GLES context and guarantee `empty_vao` is valid.
    pub(crate) unsafe fn render_overlay_isolated(
        &mut self,
        gl: &glow::Context,
        dialect: GlslDialect,
        empty_vao: VertexArray,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<()> {
        if self.current_frame.is_none() {
            return Ok(());
        }
        let _ = unsafe {
            self.render_inner(
                gl,
                dialect,
                empty_vao,
                width,
                height,
                destination,
                false,
                false,
            )
        }?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render_inner(
        &mut self,
        gl: &glow::Context,
        dialect: GlslDialect,
        empty_vao: VertexArray,
        width: u32,
        height: u32,
        destination: RenderDestination,
        clear_target: bool,
        save_caller_state: bool,
    ) -> Result<u32> {
        let width = width.max(2);
        let height = height.max(2);
        self.frame_counter = self.frame_counter.wrapping_add(1);

        unsafe { self.ensure_gpu(gl, dialect) }?;
        unsafe { self.flush_pending_textures(gl) };

        let Some(gpu) = self.gpu.as_mut() else {
            bail!("lyrics GPU state missing after initialization");
        };

        let (target_fbo, out_tex_id, flip_y): (Option<Framebuffer>, u32, bool) = match destination {
            RenderDestination::InternalTexture => {
                let needs_alloc = match gpu.out_target.as_ref() {
                    Some(t) => t.width != width || t.height != height,
                    None => true,
                };
                if needs_alloc {
                    if let Some(old) = gpu.out_target.take() {
                        unsafe { old.destroy(gl) };
                    }
                    let created = unsafe {
                        RenderTarget::create(gl, width, height, TextureSampling::linear_clamp())
                    }?;
                    gpu.out_target = Some(created);
                }
                match gpu.out_target.as_ref() {
                    Some(t) => (
                        Some(t.fbo),
                        glow::NativeTexture::from(t.texture).0.get(),
                        false,
                    ),
                    None => bail!("lyrics output target allocation failed"),
                }
            }
            RenderDestination::BoundSurface { flip_y } => (None, 0, flip_y),
            RenderDestination::ExternalFbo { fbo, flip_y } => (fbo, 0, flip_y),
        };

        // Save blend state (and clear color only when clearing) on shared GL
        // contexts; skip all queries on isolated contexts.
        let saved_state = if save_caller_state {
            let mut prev_clear = [0.0_f32; 4];
            let prev_blend_src_rgb = unsafe { gl.get_parameter_i32(glow::BLEND_SRC_RGB) } as u32;
            let prev_blend_dst_rgb = unsafe { gl.get_parameter_i32(glow::BLEND_DST_RGB) } as u32;
            let prev_blend_src_a = unsafe { gl.get_parameter_i32(glow::BLEND_SRC_ALPHA) } as u32;
            let prev_blend_dst_a = unsafe { gl.get_parameter_i32(glow::BLEND_DST_ALPHA) } as u32;
            if clear_target {
                unsafe { gl.get_parameter_f32_slice(glow::COLOR_CLEAR_VALUE, &mut prev_clear) };
            }
            Some((
                prev_clear,
                prev_blend_src_rgb,
                prev_blend_dst_rgb,
                prev_blend_src_a,
                prev_blend_dst_a,
            ))
        } else {
            None
        };

        let mut vao_bound = false;

        if let Some(frame) = self.current_frame.as_ref() {
            let vp_w = width as f32;
            let vp_h = height as f32;
            let flip_y_f = if flip_y { 1.0_f32 } else { 0.0_f32 };

            enum DrawItem {
                Sharp {
                    line_idx: usize,
                    line_tex: Texture,
                },
                Blur {
                    line_idx: usize,
                    pad_px: f32,
                    padded_w_f: f32,
                    padded_h_f: f32,
                    padded_w: u32,
                    padded_h: u32,
                    sigma_px: f32,
                    cache_hit: bool,
                },
            }

            let mut draw_list = Vec::with_capacity(frame.lines.len());
            let mut max_scratch_w = 0_u32;
            let mut max_scratch_h = 0_u32;
            let mut has_blur_miss = false;

            // Scan visible lines once to separate offscreen blur preparation
            // from the final composite pass into `target_fbo`.
            for (line_idx, line) in frame.lines.iter().enumerate() {
                if line.opacity <= 0.001 || line.width <= 0.0 || line.height <= 0.0 {
                    continue;
                }
                let Some(slot) = gpu.textures.get_mut(&line.line_id) else {
                    continue;
                };
                slot.last_used_frame = self.frame_counter;
                let line_tex = slot.texture;

                let sigma_px = (line.blur_sigma * frame.dpr).max(0.0);
                if sigma_px <= 0.001 {
                    let glow_pad = if line.glow_strength > 0.001 {
                        (line.glow_strength * 2.0 * frame.dpr).ceil().max(0.0)
                    } else {
                        0.0
                    };
                    if !line_intersects_viewport(line.y, line.height, glow_pad, vp_h) {
                        continue;
                    }
                    draw_list.push(DrawItem::Sharp { line_idx, line_tex });
                } else {
                    let pad_px = (3.0 * sigma_px).ceil().max(1.0);
                    if !line_intersects_viewport(line.y, line.height, pad_px, vp_h) {
                        continue;
                    }
                    let padded_w_f = line.width + 2.0 * pad_px;
                    let padded_h_f = line.height + 2.0 * pad_px;
                    let padded_w = (padded_w_f.ceil() as u32).max(2);
                    let padded_h = (padded_h_f.ceil() as u32).max(2);
                    let cache_hit = slot.cached_blur.as_ref().is_some_and(|c| {
                        blur_cache_matches(
                            c.sigma_bits,
                            c.used_w,
                            c.used_h,
                            sigma_px,
                            padded_w,
                            padded_h,
                        )
                    });
                    if !cache_hit {
                        has_blur_miss = true;
                        max_scratch_w = max_scratch_w.max(padded_w);
                        max_scratch_h = max_scratch_h.max(padded_h);
                    }
                    draw_list.push(DrawItem::Blur {
                        line_idx,
                        pad_px,
                        padded_w_f,
                        padded_h_f,
                        padded_w,
                        padded_h,
                        sigma_px,
                        cache_hit,
                    });
                }
            }

            // Phase 1: Render all missing per-line blurred R8 alpha maps BEFORE
            // binding `target_fbo`. On tile-based GPUs (Adreno 640 TBDR), switching
            // away from and back to the full-screen `target_fbo` mid-frame forces
            // full-screen GMEM tile store+reload round-trips to DRAM.
            if has_blur_miss {
                let grow_scratch = match gpu.scratch_a.as_ref() {
                    Some(s) => max_scratch_w > s.width || max_scratch_h > s.height,
                    None => true,
                };
                if grow_scratch {
                    let new_w = gpu
                        .scratch_a
                        .as_ref()
                        .map_or(max_scratch_w, |s| s.width.max(max_scratch_w));
                    let new_h = gpu
                        .scratch_a
                        .as_ref()
                        .map_or(max_scratch_h, |s| s.height.max(max_scratch_h));
                    if let Some(old) = gpu.scratch_a.take() {
                        unsafe { old.destroy(gl) };
                    }
                    gpu.scratch_a = Some(unsafe { AlphaTarget::create(gl, new_w, new_h) }?);
                }

                let bu = &gpu.blur_uniforms;
                unsafe {
                    gl.bind_vertex_array(Some(empty_vao));
                    vao_bound = true;
                    gl.disable(glow::BLEND);
                    gl.use_program(Some(gpu.blur_program));
                    gl.active_texture(glow::TEXTURE0);
                    if let Some(loc) = bu.src_tex.as_ref() {
                        gl.uniform_1_i32(Some(loc), 0);
                    }
                    if let Some(loc) = bu.fade_fraction.as_ref() {
                        gl.uniform_1_f32(Some(loc), frame.fade_fraction);
                    }
                    if let Some(loc) = bu.flip_y.as_ref() {
                        gl.uniform_1_f32(Some(loc), 1.0);
                    }
                    if let Some(loc) = bu.apply_composite.as_ref() {
                        gl.uniform_1_i32(Some(loc), 0);
                    }
                    if let Some(loc) = bu.read_red.as_ref() {
                        gl.uniform_1_i32(Some(loc), 1);
                    }
                    if let Some(loc) = bu.output_red.as_ref() {
                        gl.uniform_1_i32(Some(loc), 1);
                    }
                }

                let mut scratch_a_dirty = false;
                for item in &draw_list {
                    let DrawItem::Blur {
                        line_idx,
                        pad_px,
                        padded_w_f,
                        padded_h_f,
                        padded_w,
                        padded_h,
                        sigma_px,
                        cache_hit: false,
                    } = *item
                    else {
                        continue;
                    };
                    let line = &frame.lines[line_idx];
                    let Some(slot) = gpu.textures.get_mut(&line.line_id) else {
                        continue;
                    };
                    let line_tex = slot.texture;

                    // Reuse the existing per-line R8 target whenever its capacity fits.
                    let needs_new_target = slot
                        .cached_blur
                        .as_ref()
                        .is_none_or(|c| c.target.width < padded_w || c.target.height < padded_h);
                    if needs_new_target {
                        let alloc_w = slot
                            .cached_blur
                            .as_ref()
                            .map_or(padded_w, |c| c.target.width.max(padded_w));
                        let alloc_h = slot
                            .cached_blur
                            .as_ref()
                            .map_or(padded_h, |c| c.target.height.max(padded_h));
                        unsafe { slot.destroy_blur(gl) };
                        let target = unsafe { AlphaTarget::create(gl, alloc_w, alloc_h) }?;
                        slot.cached_blur = Some(CachedBlur {
                            target,
                            sigma_bits: sigma_px.to_bits(),
                            pad_px,
                            used_w: padded_w,
                            used_h: padded_h,
                        });
                    } else if let Some(cached) = slot.cached_blur.as_mut() {
                        cached.sigma_bits = sigma_px.to_bits();
                        cached.pad_px = pad_px;
                        cached.used_w = padded_w;
                        cached.used_h = padded_h;
                    }

                    let (Some(scratch_a), Some(cached)) =
                        (gpu.scratch_a.as_ref(), slot.cached_blur.as_ref())
                    else {
                        continue;
                    };
                    let scratch_w = scratch_a.width as f32;
                    let scratch_h = scratch_a.height as f32;
                    let cached_w = cached.target.width as f32;
                    let cached_h = cached.target.height as f32;
                    let (weights, radius, step_px) = compute_gaussian_kernel(sigma_px);
                    let uv_pad_x = pad_px / line.width.max(1.0);
                    let uv_pad_y = pad_px / line.height.max(1.0);

                    unsafe {
                        if let Some(loc) = bu.step_px.as_ref() {
                            gl.uniform_1_f32(Some(loc), step_px);
                        }
                        if let Some(loc) = bu.radius.as_ref() {
                            gl.uniform_1_i32(Some(loc), radius as i32);
                        }
                        if let Some(loc) = bu.weights.as_ref() {
                            gl.uniform_1_f32_slice(Some(loc), &weights);
                        }

                        // Pass 1: Horizontal blur from line_tex (R8 .r) -> scratch_a (R8 .r).
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(scratch_a.fbo));
                        if gpu.supports_invalidate {
                            invalidate_color_attachments(gl, 1);
                        }
                        gl.viewport(0, 0, scratch_a.width as i32, scratch_a.height as i32);
                        gl.bind_texture(glow::TEXTURE_2D, Some(line_tex));
                        if let Some(loc) = bu.quad_rect.as_ref() {
                            gl.uniform_4_f32(Some(loc), 0.0, 0.0, padded_w_f, padded_h_f);
                        }
                        if let Some(loc) = bu.viewport.as_ref() {
                            gl.uniform_2_f32(Some(loc), scratch_w, scratch_h);
                        }
                        if let Some(loc) = bu.src_uv_min.as_ref() {
                            gl.uniform_2_f32(Some(loc), -uv_pad_x, -uv_pad_y);
                        }
                        if let Some(loc) = bu.src_uv_max.as_ref() {
                            gl.uniform_2_f32(Some(loc), 1.0 + uv_pad_x, 1.0 + uv_pad_y);
                        }
                        if let Some(loc) = bu.direction.as_ref() {
                            gl.uniform_2_f32(Some(loc), 1.0 / line.width.max(1.0), 0.0);
                        }
                        gl.draw_arrays(glow::TRIANGLES, 0, 6);

                        // Pass 2: Vertical blur from scratch_a (R8 .r) -> per-line cached R8 target.
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(cached.target.fbo));
                        if gpu.supports_invalidate {
                            invalidate_color_attachments(gl, 1);
                        }
                        gl.viewport(
                            0,
                            0,
                            cached.target.width as i32,
                            cached.target.height as i32,
                        );
                        gl.bind_texture(glow::TEXTURE_2D, Some(scratch_a.texture));
                        if let Some(loc) = bu.quad_rect.as_ref() {
                            gl.uniform_4_f32(Some(loc), 0.0, 0.0, padded_w_f, padded_h_f);
                        }
                        if let Some(loc) = bu.viewport.as_ref() {
                            gl.uniform_2_f32(Some(loc), cached_w, cached_h);
                        }
                        if let Some(loc) = bu.src_uv_min.as_ref() {
                            gl.uniform_2_f32(Some(loc), 0.0, 0.0);
                        }
                        if let Some(loc) = bu.src_uv_max.as_ref() {
                            gl.uniform_2_f32(
                                Some(loc),
                                padded_w_f / scratch_w,
                                padded_h_f / scratch_h,
                            );
                        }
                        if let Some(loc) = bu.direction.as_ref() {
                            gl.uniform_2_f32(Some(loc), 0.0, 1.0 / scratch_h);
                        }
                        gl.draw_arrays(glow::TRIANGLES, 0, 6);
                        scratch_a_dirty = true;
                    }
                }

                if scratch_a_dirty
                    && gpu.supports_invalidate
                    && let Some(scratch_a) = gpu.scratch_a.as_ref()
                {
                    unsafe {
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(scratch_a.fbo));
                        invalidate_color_attachments(gl, 1);
                    }
                }
            }

            // Phase 2: Bind `target_fbo` EXACTLY ONCE and composite all visible
            // lines in original draw order with zero mid-frame FBO switches.
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                gl.viewport(0, 0, width as i32, height as i32);
                if clear_target {
                    gl.clear_color(0.0, 0.0, 0.0, 0.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                }
                gl.enable(glow::BLEND);
                gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                if !vao_bound {
                    gl.bind_vertex_array(Some(empty_vao));
                }
                gl.active_texture(glow::TEXTURE0);
            }

            let mut words_buf = [0.0_f32; MAX_WORDS_PER_LINE * 4];
            let mut progress_buf = [0.0_f32; MAX_WORDS_PER_LINE];
            let mut one_tap = [0.0_f32; MAX_BLUR_RADIUS + 1];
            one_tap[0] = 1.0;

            #[derive(Clone, Copy, PartialEq, Eq)]
            enum ActiveProg {
                None,
                Sharp,
                BlurComposite,
            }
            let mut active_prog = ActiveProg::None;

            for item in &draw_list {
                match *item {
                    DrawItem::Sharp { line_idx, line_tex } => {
                        let line = &frame.lines[line_idx];
                        let u = &gpu.sharp_uniforms;
                        let word_count = if line.whole_line() {
                            0usize
                        } else {
                            (line.word_count as usize).min(MAX_WORDS_PER_LINE)
                        };
                        if word_count > 0 {
                            let start = line.word_offset as usize;
                            for i in 0..word_count {
                                if let Some(w) = frame.words.get(start + i) {
                                    words_buf[i * 4] = w.x;
                                    words_buf[i * 4 + 1] = w.y;
                                    words_buf[i * 4 + 2] = w.w;
                                    words_buf[i * 4 + 3] = w.h;
                                    progress_buf[i] = w.progress;
                                }
                            }
                        }

                        unsafe {
                            if active_prog != ActiveProg::Sharp {
                                gl.use_program(Some(gpu.sharp_program));
                                if let Some(loc) = u.line_tex.as_ref() {
                                    gl.uniform_1_i32(Some(loc), 0);
                                }
                                if let Some(loc) = u.viewport.as_ref() {
                                    gl.uniform_2_f32(Some(loc), vp_w, vp_h);
                                }
                                if let Some(loc) = u.flip_y.as_ref() {
                                    gl.uniform_1_f32(Some(loc), flip_y_f);
                                }
                                if let Some(loc) = u.dpr.as_ref() {
                                    gl.uniform_1_f32(Some(loc), frame.dpr);
                                }
                                if let Some(loc) = u.fade_fraction.as_ref() {
                                    gl.uniform_1_f32(Some(loc), frame.fade_fraction);
                                }
                                active_prog = ActiveProg::Sharp;
                            }
                            gl.bind_texture(glow::TEXTURE_2D, Some(line_tex));
                            if let Some(loc) = u.quad_rect.as_ref() {
                                gl.uniform_4_f32(
                                    Some(loc),
                                    line.x,
                                    line.y,
                                    line.width,
                                    line.height,
                                );
                            }
                            if let Some(loc) = u.line_size.as_ref() {
                                gl.uniform_2_f32(Some(loc), line.width, line.height);
                            }
                            if let Some(loc) = u.opacity.as_ref() {
                                gl.uniform_1_f32(Some(loc), line.opacity.clamp(0.0, 1.0));
                            }
                            if let Some(loc) = u.base_alpha.as_ref() {
                                gl.uniform_1_f32(Some(loc), line.base_alpha.clamp(0.0, 1.0));
                            }
                            if let Some(loc) = u.highlight_alpha.as_ref() {
                                gl.uniform_1_f32(Some(loc), line.highlight_alpha.clamp(0.0, 1.0));
                            }
                            if let Some(loc) = u.glow_strength.as_ref() {
                                gl.uniform_1_f32(Some(loc), line.glow_strength.clamp(0.0, 5.0));
                            }
                            if let Some(loc) = u.whole_line.as_ref() {
                                gl.uniform_1_i32(Some(loc), i32::from(line.whole_line()));
                            }
                            if let Some(loc) = u.word_count.as_ref() {
                                gl.uniform_1_i32(Some(loc), word_count as i32);
                            }
                            if word_count > 0 {
                                if let Some(loc) = u.words.as_ref() {
                                    gl.uniform_4_f32_slice(Some(loc), &words_buf[..word_count * 4]);
                                }
                                if let Some(loc) = u.word_progress.as_ref() {
                                    gl.uniform_1_f32_slice(Some(loc), &progress_buf[..word_count]);
                                }
                            }
                            gl.draw_arrays(glow::TRIANGLES, 0, 6);
                        }
                    }
                    DrawItem::Blur {
                        line_idx,
                        padded_w_f,
                        padded_h_f,
                        ..
                    } => {
                        let line = &frame.lines[line_idx];
                        let Some(slot) = gpu.textures.get(&line.line_id) else {
                            continue;
                        };
                        let Some(cached) = slot.cached_blur.as_ref() else {
                            continue;
                        };
                        let cached_uv_max_x =
                            (padded_w_f / cached.target.width as f32).clamp(0.0, 1.0);
                        let cached_uv_max_y =
                            (padded_h_f / cached.target.height as f32).clamp(0.0, 1.0);
                        let bu = &gpu.blur_uniforms;

                        unsafe {
                            if active_prog != ActiveProg::BlurComposite {
                                gl.use_program(Some(gpu.blur_program));
                                if let Some(loc) = bu.src_tex.as_ref() {
                                    gl.uniform_1_i32(Some(loc), 0);
                                }
                                if let Some(loc) = bu.viewport.as_ref() {
                                    gl.uniform_2_f32(Some(loc), vp_w, vp_h);
                                }
                                if let Some(loc) = bu.flip_y.as_ref() {
                                    gl.uniform_1_f32(Some(loc), flip_y_f);
                                }
                                if let Some(loc) = bu.fade_fraction.as_ref() {
                                    gl.uniform_1_f32(Some(loc), frame.fade_fraction);
                                }
                                if let Some(loc) = bu.src_uv_min.as_ref() {
                                    gl.uniform_2_f32(Some(loc), 0.0, 0.0);
                                }
                                if let Some(loc) = bu.direction.as_ref() {
                                    gl.uniform_2_f32(Some(loc), 0.0, 0.0);
                                }
                                if let Some(loc) = bu.step_px.as_ref() {
                                    gl.uniform_1_f32(Some(loc), 1.0);
                                }
                                if let Some(loc) = bu.radius.as_ref() {
                                    gl.uniform_1_i32(Some(loc), 0);
                                }
                                if let Some(loc) = bu.weights.as_ref() {
                                    gl.uniform_1_f32_slice(Some(loc), &one_tap);
                                }
                                if let Some(loc) = bu.apply_composite.as_ref() {
                                    gl.uniform_1_i32(Some(loc), 1);
                                }
                                if let Some(loc) = bu.read_red.as_ref() {
                                    gl.uniform_1_i32(Some(loc), 1);
                                }
                                if let Some(loc) = bu.output_red.as_ref() {
                                    gl.uniform_1_i32(Some(loc), 0);
                                }
                                active_prog = ActiveProg::BlurComposite;
                            }
                            gl.bind_texture(glow::TEXTURE_2D, Some(cached.target.texture));
                            if let Some(loc) = bu.quad_rect.as_ref() {
                                gl.uniform_4_f32(
                                    Some(loc),
                                    line.x - cached.pad_px,
                                    line.y - cached.pad_px,
                                    padded_w_f,
                                    padded_h_f,
                                );
                            }
                            if let Some(loc) = bu.src_uv_max.as_ref() {
                                gl.uniform_2_f32(Some(loc), cached_uv_max_x, cached_uv_max_y);
                            }
                            if let Some(loc) = bu.opacity.as_ref() {
                                gl.uniform_1_f32(Some(loc), line.opacity.clamp(0.0, 1.0));
                            }
                            if let Some(loc) = bu.base_alpha.as_ref() {
                                gl.uniform_1_f32(Some(loc), line.base_alpha.clamp(0.0, 1.0));
                            }
                            gl.draw_arrays(glow::TRIANGLES, 0, 6);
                        }
                    }
                }
            }
        } else if clear_target {
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
                gl.viewport(0, 0, width as i32, height as i32);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
        }

        // Restore caller blend equations (and clear color only when cleared)
        // on shared contexts; on isolated contexts just disable BLEND cleanly.
        unsafe {
            if let Some((
                prev_clear,
                prev_blend_src_rgb,
                prev_blend_dst_rgb,
                prev_blend_src_a,
                prev_blend_dst_a,
            )) = saved_state
            {
                if clear_target {
                    gl.clear_color(prev_clear[0], prev_clear[1], prev_clear[2], prev_clear[3]);
                }
                gl.blend_func_separate(
                    prev_blend_src_rgb,
                    prev_blend_dst_rgb,
                    prev_blend_src_a,
                    prev_blend_dst_a,
                );
            } else {
                gl.disable(glow::BLEND);
            }
        }

        Ok(out_tex_id)
    }

    /// Release all GPU resources owned by this lyrics renderer.
    ///
    /// # Safety
    /// Must be called on a thread with the owning GL context current.
    pub unsafe fn destroy(&mut self, gl: &glow::Context) {
        let Some(mut gpu) = self.gpu.take() else {
            return;
        };
        unsafe {
            for (_, slot) in gpu.textures.drain() {
                slot.destroy(gl);
            }
            if let Some(s) = gpu.scratch_a.take() {
                s.destroy(gl);
            }
            if let Some(o) = gpu.out_target.take() {
                o.destroy(gl);
            }
            gl.delete_program(gpu.sharp_program);
            gl.delete_program(gpu.blur_program);
        }
    }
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

    fn encode_frame(
        version: u32,
        dpr: f32,
        fade_fraction: f32,
        lines: &[LyricRenderLine],
        words: &[LyricWordRect],
    ) -> Vec<u8> {
        let mut buf =
            Vec::with_capacity(HEADER_BYTES + lines.len() * LINE_BYTES + words.len() * WORD_BYTES);
        buf.extend_from_slice(&version.to_le_bytes());
        buf.extend_from_slice(&dpr.to_le_bytes());
        buf.extend_from_slice(&fade_fraction.to_le_bytes());
        buf.extend_from_slice(&(lines.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(words.len() as u32).to_le_bytes());
        for l in lines {
            buf.extend_from_slice(&l.line_id.to_le_bytes());
            buf.extend_from_slice(&l.x.to_le_bytes());
            buf.extend_from_slice(&l.y.to_le_bytes());
            buf.extend_from_slice(&l.width.to_le_bytes());
            buf.extend_from_slice(&l.height.to_le_bytes());
            buf.extend_from_slice(&l.blur_sigma.to_le_bytes());
            buf.extend_from_slice(&l.glow_strength.to_le_bytes());
            buf.extend_from_slice(&l.opacity.to_le_bytes());
            buf.extend_from_slice(&l.base_alpha.to_le_bytes());
            buf.extend_from_slice(&l.highlight_alpha.to_le_bytes());
            buf.extend_from_slice(&l.flags.to_le_bytes());
            buf.extend_from_slice(&l.word_offset.to_le_bytes());
            buf.extend_from_slice(&l.word_count.to_le_bytes());
        }
        for w in words {
            buf.extend_from_slice(&w.x.to_le_bytes());
            buf.extend_from_slice(&w.y.to_le_bytes());
            buf.extend_from_slice(&w.w.to_le_bytes());
            buf.extend_from_slice(&w.h.to_le_bytes());
            buf.extend_from_slice(&w.progress.to_le_bytes());
        }
        buf
    }

    #[test]
    fn decodes_valid_binary_frame_roundtrip() {
        let lines = vec![
            LyricRenderLine {
                line_id: 7,
                x: 120.0,
                y: 420.5,
                width: 600.0,
                height: 84.0,
                blur_sigma: 0.0,
                glow_strength: 2.5,
                opacity: 0.9,
                base_alpha: 0.35,
                highlight_alpha: 1.0,
                flags: 0,
                word_offset: 0,
                word_count: 2,
            },
            LyricRenderLine {
                line_id: 8,
                x: 120.0,
                y: 520.0,
                width: 480.0,
                height: 84.0,
                blur_sigma: 3.0,
                glow_strength: 0.0,
                opacity: 1.0,
                base_alpha: 0.25,
                highlight_alpha: 0.25,
                flags: LYRIC_FLAG_WHOLE_LINE,
                word_offset: 2,
                word_count: 0,
            },
        ];
        let words = vec![
            LyricWordRect {
                x: 0.0,
                y: 0.0,
                w: 180.0,
                h: 84.0,
                progress: 1.0,
            },
            LyricWordRect {
                x: 190.0,
                y: 0.0,
                w: 210.0,
                h: 84.0,
                progress: 0.42,
            },
        ];

        let encoded = encode_frame(LYRICS_FRAME_VERSION, 2.75, 0.30, &lines, &words);
        let decoded = decode_lyric_frame(&encoded).expect("valid frame should decode");
        assert_eq!(decoded.version, LYRICS_FRAME_VERSION);
        assert_eq!(decoded.dpr, 2.75);
        assert_eq!(decoded.fade_fraction, 0.30);
        assert_eq!(decoded.lines, lines);
        assert_eq!(decoded.words, words);
        assert!(!decoded.lines[0].whole_line());
        assert!(decoded.lines[1].whole_line());
    }

    #[test]
    fn rejects_malformed_and_truncated_frames_without_panic() {
        assert_eq!(decode_lyric_frame(&[]), Err(FrameDecodeError::TooShort));
        assert_eq!(
            decode_lyric_frame(&[1u8; HEADER_BYTES - 1]),
            Err(FrameDecodeError::TooShort)
        );

        let bad_version = encode_frame(99, 1.0, 0.30, &[], &[]);
        assert_eq!(
            decode_lyric_frame(&bad_version),
            Err(FrameDecodeError::UnsupportedVersion(99))
        );

        let bad_dpr = encode_frame(1, f32::NAN, 0.30, &[], &[]);
        assert_eq!(
            decode_lyric_frame(&bad_dpr),
            Err(FrameDecodeError::InvalidHeaderValue)
        );

        let valid = encode_frame(
            1,
            2.0,
            0.30,
            &[LyricRenderLine {
                line_id: 1,
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 20.0,
                blur_sigma: 0.0,
                glow_strength: 0.0,
                opacity: 1.0,
                base_alpha: 0.5,
                highlight_alpha: 1.0,
                flags: 0,
                word_offset: 0,
                word_count: 1,
            }],
            &[LyricWordRect {
                x: 0.0,
                y: 0.0,
                w: 50.0,
                h: 20.0,
                progress: 0.5,
            }],
        );
        // Truncated packet
        assert!(matches!(
            decode_lyric_frame(&valid[..valid.len() - 4]),
            Err(FrameDecodeError::LengthMismatch { .. })
        ));
        // Trailing byte
        let mut with_extra = valid.clone();
        with_extra.push(0);
        assert!(matches!(
            decode_lyric_frame(&with_extra),
            Err(FrameDecodeError::LengthMismatch { .. })
        ));

        // Word range out of bounds
        let oob = encode_frame(
            1,
            2.0,
            0.30,
            &[LyricRenderLine {
                line_id: 42,
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 20.0,
                blur_sigma: 0.0,
                glow_strength: 0.0,
                opacity: 1.0,
                base_alpha: 0.5,
                highlight_alpha: 1.0,
                flags: 0,
                word_offset: 0,
                word_count: 3,
            }],
            &[],
        );
        assert_eq!(
            decode_lyric_frame(&oob),
            Err(FrameDecodeError::WordRangeOutOfBounds { line_id: 42 })
        );
    }

    #[test]
    fn fade_curve_matches_gradient_dart_stops_exactly() {
        for (&stop, &expected_level) in FADE_STOPS.iter().zip(FADE_LEVELS.iter()) {
            let actual = eval_fade_level(stop);
            assert!(
                (actual - expected_level).abs() < 1e-6,
                "at stop {stop}: expected {expected_level}, got {actual}"
            );
        }

        // Viewport mask is symmetric and solid in the middle 40% for fade_fraction = 0.30.
        assert_eq!(eval_viewport_fade_mask(0.0, 0.30), 0.0);
        assert_eq!(eval_viewport_fade_mask(1.0, 0.30), 0.0);
        assert_eq!(eval_viewport_fade_mask(0.5, 0.30), 1.0);
        assert_eq!(eval_viewport_fade_mask(0.30, 0.30), 1.0);
        assert_eq!(eval_viewport_fade_mask(0.70, 0.30), 1.0);
        assert!(
            (eval_viewport_fade_mask(0.15, 0.30) - eval_viewport_fade_mask(0.85, 0.30)).abs()
                < 1e-6
        );
    }

    #[test]
    fn gaussian_kernel_is_normalized_and_monotonic() {
        let (w0, r0, _) = compute_gaussian_kernel(0.0);
        assert_eq!(r0, 0);
        assert!((w0[0] - 1.0).abs() < 1e-6);

        for sigma in [1.0_f32, 3.0, 6.0, 12.0] {
            let (weights, radius, step_px) = compute_gaussian_kernel(sigma);
            assert!(radius >= 1 && radius <= MAX_BLUR_RADIUS);
            assert!(step_px >= 1.0);

            let mut sum = weights[0];
            for i in 1..=radius {
                sum += 2.0 * weights[i];
                assert!(
                    weights[i] <= weights[i - 1] + 1e-6,
                    "sigma={sigma}: weight[{i}]={} > weight[{}]={}",
                    weights[i],
                    i - 1,
                    weights[i - 1]
                );
            }
            assert!(
                (sum - 1.0).abs() < 1e-4,
                "sigma={sigma}: kernel weights sum to {sum}, expected 1.0"
            );
        }
    }

    #[test]
    fn lru_eviction_removes_oldest_entries_first() {
        let count = MAX_CACHED_LINES as u32 + 6;
        let entries: Vec<(u32, u64)> = (0..count).map(|id| (id, id as u64 * 10)).collect();
        let evicted = select_lru_evictions(&entries, MAX_CACHED_LINES);
        assert_eq!(evicted, vec![0, 1, 2, 3, 4, 5]);

        let small: Vec<(u32, u64)> = vec![(1, 10), (2, 20)];
        assert!(select_lru_evictions(&small, MAX_CACHED_LINES).is_empty());
    }

    #[test]
    fn blur_cache_matches_exact_sigma_and_dimensions() {
        let sigma = 3.5_f32;
        assert!(blur_cache_matches(
            sigma.to_bits(),
            512,
            128,
            3.5_f32,
            512,
            128
        ));
        assert!(!blur_cache_matches(
            sigma.to_bits(),
            512,
            128,
            3.6_f32,
            512,
            128
        ));
        assert!(!blur_cache_matches(
            sigma.to_bits(),
            512,
            128,
            3.5_f32,
            520,
            128
        ));
        assert!(!blur_cache_matches(
            sigma.to_bits(),
            512,
            128,
            3.5_f32,
            512,
            132
        ));
    }

    #[test]
    fn set_frame_bytes_deduplicates_identical_packets_and_resets_on_clear() {
        let mut renderer = LyricsGlRenderer::new();
        let frame = encode_frame(
            LYRICS_FRAME_VERSION,
            2.0,
            0.30,
            &[LyricRenderLine {
                line_id: 1,
                x: 0.0,
                y: 100.0,
                width: 400.0,
                height: 80.0,
                blur_sigma: 3.0,
                glow_strength: 0.0,
                opacity: 1.0,
                base_alpha: 0.6,
                highlight_alpha: 0.6,
                flags: LYRIC_FLAG_WHOLE_LINE,
                word_offset: 0,
                word_count: 0,
            }],
            &[],
        );

        renderer.set_frame_bytes(&frame).expect("first frame ok");
        assert!(renderer.current_frame.is_some());
        assert_eq!(renderer.last_frame_bytes, frame);

        // Identical bytes succeed via fast-path without clearing cached state.
        renderer
            .set_frame_bytes(&frame)
            .expect("duplicate frame ok");
        assert!(renderer.current_frame.is_some());

        // Clear drops both current_frame and cached bytes so subsequent frame installs cleanly.
        renderer.queue_clear();
        assert!(renderer.current_frame.is_none());
        assert!(renderer.last_frame_bytes.is_empty());

        renderer
            .set_frame_bytes(&frame)
            .expect("post-clear frame ok");
        assert!(renderer.current_frame.is_some());
    }

    #[test]
    fn extract_alpha_from_rgba_matches_channel_3_exactly() {
        let rgba = [
            255, 10, 20, 0, 255, 255, 255, 128, 0, 0, 0, 255, 12, 34, 56, 77,
        ];
        assert_eq!(extract_alpha_from_rgba(&rgba), vec![0, 128, 255, 77]);
    }

    #[test]
    fn queue_upload_line_accepts_rgba8_and_r8_and_rejects_bad_length() {
        let mut renderer = LyricsGlRenderer::new();
        let rgba = vec![255u8; 4 * 3 * 4]; // 4x3 RGBA8
        renderer
            .queue_upload_line(1, 4, 3, &rgba)
            .expect("RGBA8 upload accepted");
        assert_eq!(renderer.pending_uploads[&1].alpha.len(), 12);

        let r8 = vec![180u8; 4 * 3]; // 4x3 R8
        renderer
            .queue_upload_line(2, 4, 3, &r8)
            .expect("R8 upload accepted");
        assert_eq!(renderer.pending_uploads[&2].alpha, r8);

        assert!(renderer.queue_upload_line(3, 4, 3, &[0u8; 10]).is_err());
    }

    #[test]
    fn line_intersects_viewport_respects_padding_bounds() {
        assert!(line_intersects_viewport(100.0, 50.0, 0.0, 800.0));
        assert!(line_intersects_viewport(-40.0, 30.0, 15.0, 800.0));
        assert!(!line_intersects_viewport(-60.0, 30.0, 15.0, 800.0));
        assert!(line_intersects_viewport(810.0, 30.0, 15.0, 800.0));
        assert!(!line_intersects_viewport(820.0, 30.0, 15.0, 800.0));
    }
}
