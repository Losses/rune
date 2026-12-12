//! HDR bloom, underwater wobble, flash/underwater grading, tonemapping, ordered
//! Bayer dithering, and vignette post-processing for the Endless Subway CPU renderer.
//!
//! Matches `bright_fs`, `down_fs`, `blur_fs`, and `post_fs` in `subway-loop-v12.html` 1:1.

use std::f32::consts::{LN_2, LOG2_E};
use std::sync::OnceLock;

use fearless_simd::{Level, Simd, dispatch, prelude::*};

use crate::scene::rv::CpuSurface;

use super::raster::ThreadPool;
use super::shade::BM;

/// Exact 9-tap separable Gaussian kernel weights decomposed from `blur_fs` in
/// `subway-loop-v12.html`:
/// - center (0): `0.2270270` (`84 / 370`)
/// - +/-1: `0.3162162 * (1 - 0.3846154) = 0.1945946` (`72 / 370`)
/// - +/-2: `0.3162162 * 0.3846154       = 0.1216216` (`45 / 370`)
/// - +/-3: `0.0702703 * (1 - 0.2307692) = 0.0540541` (`20 / 370`)
/// - +/-4: `0.0702703 * 0.2307692       = 0.0162162` (`6 / 370`)
const GAUSS9_HALF: [f32; 5] = [
    0.227_027_03,
    0.194_594_6,
    0.121_621_62,
    0.054_054_05,
    0.016_216_22,
];

/// Input HDR value where `(c / (1 + 0.28*c)) * 1.12 == 1.0`: `1 / (1.12 - 0.28)`.
const TM_C_MAX: f32 = 1.0 / (1.12 - 0.28);
/// Power-of-two bias (`2^-11 = 1/2048`, IEEE bits `0x3A00_0000`) for logarithmic
/// float-bit indexing of the fused tonemap + gamma LUT.
const TM_BIAS: f32 = 1.0 / 2048.0;
const TM_MIN_IDX: u32 = 0x3A00_0000 >> 16; // 14848
const TM_MAX_IDX: u32 = 0x3F99_0000 >> 16; // 16281 (covers TM_C_MAX + TM_BIAS)
const TM_LUT_LEN: usize = (TM_MAX_IDX - TM_MIN_IDX + 1) as usize; // 1434 entries (5.7 KB)

/// Per-frame post-processing parameters matching `post_fs` uniforms in `subway-loop-v12.html`.
#[derive(Clone, Copy, Debug)]
pub struct PostParams {
    pub bloom_levels: u8,
    pub flash: f32,
    pub under: f32,
    pub time: f32,
}

/// Returns an L1-resident float-bit-indexed LUT for fused tonemap + gamma `1 / 2.2`
/// pre-scaled by `31.0` for ordered 31-level Bayer dithering:
/// `lut[i] = 31.0 * ((c / (1 + 0.28*c)) * 1.12)^(1 / 2.2)`.
#[inline]
fn tonemap_gamma_31_lut() -> &'static [f32; TM_LUT_LEN] {
    static LUT: OnceLock<[f32; TM_LUT_LEN]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f32; TM_LUT_LEN];
        let inv_gamma = 1.0_f32 / 2.2;
        for (i, slot) in t.iter_mut().enumerate() {
            let bits = ((TM_MIN_IDX + i as u32) << 16) | (1 << 15);
            let c = (f32::from_bits(bits) - TM_BIAS).max(0.0);
            let tm = ((c / (1.0 + 0.28 * c)) * 1.12).clamp(0.0, 1.0);
            *slot = tm.powf(inv_gamma) * 31.0;
        }
        t[0] = 0.0;
        t[TM_LUT_LEN - 1] = 31.0;
        t
    })
}

/// NaN-safe and out-of-range-safe fused tonemap + gamma LUT lookup.
#[inline(always)]
fn fast_tm_gamma_31(c: f32, lut: &[f32; TM_LUT_LEN]) -> f32 {
    let safe = if c > 0.0 { c.min(TM_C_MAX) } else { 0.0 };
    let y = safe + TM_BIAS;
    let idx = ((y.to_bits() >> 16).saturating_sub(TM_MIN_IDX) as usize).min(TM_LUT_LEN - 1);
    lut[idx]
}

/// SIMD fused tonemap + gamma `1 / 2.2` pre-scaled by `31.0`:
/// `31.0 * clamp((c / (1 + 0.28*c)) * 1.12, 0, 1)^(1 / 2.2)`.
/// NaN-safe, zero-safe, and accurate to `< 2e-5` in `[0, 1]` (`< 6e-4` in `[0, 31]`).
#[inline(always)]
fn fast_tm_gamma_31_simd<S: Simd>(simd: S, c: S::f32s) -> S::f32s {
    let zero = S::f32s::splat(simd, 0.0);
    let one = S::f32s::splat(simd, 1.0);
    let pos_mask = c.simd_gt(zero);
    let safe_c = pos_mask.select(c.min(S::f32s::splat(simd, TM_C_MAX)), zero);
    let tm = (safe_c / (one + safe_c * 0.28) * 1.12).min(one);

    // Clamp lower bound to 1e-10 before IEEE log2 so zero/subnormals never corrupt exponent
    let eps = S::f32s::splat(simd, 1e-10);
    let x = tm.max(eps);
    let bits: S::u32s = x.bitcast();
    let exp_i: S::i32s = (bits >> 23).bitcast::<S::i32s>() - 127;
    let exp_f: S::f32s = exp_i.to_float();
    let mant_bits: S::u32s = (bits & 0x007f_ffff) | 0x3f80_0000;
    let m: S::f32s = mant_bits.bitcast();

    // 0-division log2(m) for m in [1, 2) via y = (m - 1.5) * (2/3) in [-1/3, 1/3)
    let y_m = (m - S::f32s::splat(simd, 1.5)) * (2.0_f32 / 3.0);
    let log2_m = S::f32s::splat(simd, 0.584_962_5)
        + y_m
            * (S::f32s::splat(simd, LOG2_E)
                + y_m
                    * (S::f32s::splat(simd, -0.721_347_5)
                        + y_m
                            * (S::f32s::splat(simd, 0.480_898_3)
                                + y_m
                                    * (S::f32s::splat(simd, -0.360_673_8)
                                        + y_m * 0.288_539))));
    let y = (exp_f + log2_m) * (1.0_f32 / 2.2);

    // exp2(y) = 2^yi * 2^yf with yf in [0, 1)
    let yi_f = y.floor();
    let yf = y - yi_f;
    let yi_i: S::i32s = yi_f.to_int();
    let pow2_i: S::f32s = ((yi_i + 127).bitcast::<S::u32s>() << 23).bitcast();
    let pow2_f = one
        + yf * (S::f32s::splat(simd, LN_2)
            + yf * (S::f32s::splat(simd, 0.240_226_5)
                + yf * (S::f32s::splat(simd, 0.055_504_1)
                    + yf * (S::f32s::splat(simd, 0.009_618_1) + yf * 0.001_504_1))));
    let gamma = pow2_i * pow2_f * 31.0;
    pos_mask.select(gamma.min(S::f32s::splat(simd, 31.0)), zero)
}

/// Precomputed horizontal bilinear lookup entry for bloom upsampling.
#[derive(Clone, Copy)]
struct BilinX {
    x0: usize,
    x1: usize,
    tx: f32,
}

/// Structure-of-Arrays planar RGB float buffer for contiguous SIMD Gaussian blurs.
struct PlanarRgb {
    r: Vec<f32>,
    g: Vec<f32>,
    b: Vec<f32>,
}

impl PlanarRgb {
    fn new() -> Self {
        Self {
            r: Vec::new(),
            g: Vec::new(),
            b: Vec::new(),
        }
    }

    fn resize(&mut self, len: usize) {
        self.r.resize(len, 0.0);
        self.g.resize(len, 0.0);
        self.b.resize(len, 0.0);
    }

    #[inline]
    fn as_slices(&self) -> [&[f32]; 3] {
        [&self.r, &self.g, &self.b]
    }

    #[inline]
    fn as_mut_ptrs(&mut self) -> [usize; 3] {
        [
            self.r.as_mut_ptr() as usize,
            self.g.as_mut_ptr() as usize,
            self.b.as_mut_ptr() as usize,
        ]
    }
}

/// Reusable intermediate HDR buffers for multi-level bloom and post-processing.
pub struct PostBuffers {
    w: usize,
    h: usize,
    b1_w: usize,
    b1_h: usize,
    b2_w: usize,
    b2_h: usize,
    b1: PlanarRgb,
    b1_tmp: PlanarRgb,
    b1_row_nonzero: Vec<u8>,
    b2: PlanarRgb,
    b2_tmp: PlanarRgb,
    /// Precomputed `vignette(x, y) * (255.0 / 31.0)` per output pixel.
    vig_step: Vec<f32>,
    /// Precomputed horizontal bilinear taps for `b1` and `b2`.
    b1_x: Vec<BilinX>,
    b2_x: Vec<BilinX>,
}

impl PostBuffers {
    pub fn new(w: usize, h: usize) -> Self {
        let mut s = Self {
            w: 0,
            h: 0,
            b1_w: 0,
            b1_h: 0,
            b2_w: 0,
            b2_h: 0,
            b1: PlanarRgb::new(),
            b1_tmp: PlanarRgb::new(),
            b1_row_nonzero: Vec::new(),
            b2: PlanarRgb::new(),
            b2_tmp: PlanarRgb::new(),
            vig_step: Vec::new(),
            b1_x: Vec::new(),
            b2_x: Vec::new(),
        };
        s.resize(w, h);
        s
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        if self.w == w && self.h == h {
            return;
        }
        self.w = w;
        self.h = h;
        self.b1_w = (w / 2).max(1);
        self.b1_h = (h / 2).max(1);
        self.b2_w = (self.b1_w / 2).max(1);
        self.b2_h = (self.b1_h / 2).max(1);
        self.b1.resize(self.b1_w * self.b1_h);
        self.b1_tmp.resize(self.b1_w * self.b1_h);
        self.b1_row_nonzero.resize(self.b1_h, 0);
        self.b2.resize(self.b2_w * self.b2_h);
        self.b2_tmp.resize(self.b2_w * self.b2_h);

        // Precompute vignette table once per resolution change
        self.vig_step.resize(w * h, 255.0 / 31.0);
        let inv_w = 1.0 / (w.max(1) as f32);
        let inv_h = 1.0 / (h.max(1) as f32);
        let scale = 255.0 / 31.0;
        for y in 0..h {
            let vy = (y as f32 + 0.5) * inv_h - 0.5;
            let vy2 = vy * vy;
            let row = y * w;
            for x in 0..w {
                let vx = (x as f32 + 0.5) * inv_w - 0.5;
                let d2 = vx * vx + vy2;
                let vig = (1.0 - 0.55 * (d2 * 1.6).powf(1.6)).clamp(0.0, 1.0);
                self.vig_step[row + x] = vig * scale;
            }
        }

        // Precompute horizontal bilinear coordinates for bloom upsampling
        self.b1_x = build_bilin_x(w, self.b1_w);
        self.b2_x = build_bilin_x(w, self.b2_w);
    }

    /// Run `bright_fs`, `blur_fs`, `down_fs`, and `post_fs` on the HDR frame
    /// (`hdr` has row 0 at bottom) and produce an RGBA8 `CpuSurface` with row 0
    /// at bottom and `A = 255`.
    pub fn apply(
        &mut self,
        pool: &ThreadPool,
        hdr: &[[f32; 3]],
        w: usize,
        h: usize,
        params: PostParams,
    ) -> CpuSurface {
        self.resize(w, h);
        let bloom_levels = params.bloom_levels;
        let flash = params.flash;
        let under = params.under;
        let time = params.time;

        if bloom_levels >= 1 {
            // Fused bright-pass + 9-tap horizontal Gaussian blur into b1_tmp (1 barrier)
            bright_and_blur_h_par(
                pool,
                hdr,
                w,
                h,
                &mut self.b1_tmp,
                &mut self.b1_row_nonzero,
                self.b1_w,
                self.b1_h,
            );
            // 9-tap vertical Gaussian blur b1_tmp -> b1 (1 barrier)
            blur_v_par(
                pool,
                &self.b1_tmp,
                &self.b1_row_nonzero,
                &mut self.b1,
                self.b1_w,
                self.b1_h,
            );
        }
        if bloom_levels >= 2 {
            // Quarter-res b2 (~120x67) is small enough that single-threaded SIMD is faster
            // than 5 thread-pool barriers.
            down_pass_seq(
                &self.b1,
                self.b1_w,
                self.b1_h,
                &mut self.b2,
                self.b2_w,
                self.b2_h,
            );
            blur_separable_seq(&mut self.b2, &mut self.b2_tmp, self.b2_w, self.b2_h);
            blur_separable_seq(&mut self.b2, &mut self.b2_tmp, self.b2_w, self.b2_h);
        }

        let total_bytes = w * h * 4;
        let mut rgba: Vec<u8> = Vec::with_capacity(total_bytes);
        let inv_h = 1.0 / (h.max(1) as f32);
        let use_wobble = under > 0.0;
        let lut = tonemap_gamma_31_lut();

        // Verbatim `post_fs` flash & underwater tint grading:
        //   c += vec3(0.9, 0.95, 1.0) * uFlash * 0.25;
        //   c *= mix(vec3(1.0), vec3(0.72, 0.96, 1.0), uUnder);
        let flash_r = 0.9 * flash * 0.25;
        let flash_g = 0.95 * flash * 0.25;
        let flash_b = 1.0 * flash * 0.25;
        let under_r = 1.0 + (0.72 - 1.0) * under;
        let under_g = 1.0 + (0.96 - 1.0) * under;
        let under_b = 1.0_f32;

        let b1 = self.b1.as_slices();
        let b2 = self.b2.as_slices();
        let b1_w = self.b1_w;
        let b1_h = self.b1_h;
        let b2_w = self.b2_w;
        let b2_h = self.b2_h;
        let vig_step = self.vig_step.as_slice();
        let b1_x = self.b1_x.as_slice();
        let b2_x = self.b2_x.as_slice();

        let chunks = pool.threads().max(1);
        let rows_per_chunk = h.div_ceil(chunks).max(1);
        let rgba_ptr = rgba.as_mut_ptr() as usize;

        let level = Level::new();
        pool.par_for(chunks, |band| {
            let y0 = band * rows_per_chunk;
            let y1 = (y0 + rows_per_chunk).min(h);
            if y0 >= y1 {
                return;
            }
            let out_slice =
                unsafe { std::slice::from_raw_parts_mut(rgba_ptr as *mut u8, w * h * 4) };

            dispatch!(level, simd => {
                composite_band(
                    simd,
                    y0,
                    y1,
                    w,
                    inv_h,
                    bloom_levels,
                    use_wobble,
                    under,
                    time,
                    [flash_r, flash_g, flash_b],
                    [under_r, under_g, under_b],
                    hdr,
                    b1,
                    b1_w,
                    b1_h,
                    b2,
                    b2_w,
                    b2_h,
                    vig_step,
                    b1_x,
                    b2_x,
                    lut,
                    out_slice,
                );
            });
        });

        // SAFETY: Every row `y in 0..h` and every pixel `x in 0..w` was written by
        // `pool.par_for`, initializing all `total_bytes = w * h * 4` bytes.
        unsafe {
            rgba.set_len(total_bytes);
        }

        CpuSurface {
            width: w as u32,
            height: h as u32,
            rgba,
        }
    }
}

#[inline(always)]
fn blend_row_simd<S: Simd>(simd: S, s0: &[f32], s1: &[f32], dst: &mut [f32], w0: f32, w1: f32) {
    let n = dst.len();
    let lanes = S::f32s::LEN;
    let vw0 = S::f32s::splat(simd, w0);
    let vw1 = S::f32s::splat(simd, w1);
    let mut i = 0;
    while i + lanes <= n {
        let a = S::f32s::from_slice(simd, &s0[i..i + lanes]);
        let b = S::f32s::from_slice(simd, &s1[i..i + lanes]);
        (a * vw0 + b * vw1).store_slice(&mut dst[i..i + lanes]);
        i += lanes;
    }
    while i < n {
        dst[i] = s0[i] * w0 + s1[i] * w1;
        i += 1;
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn composite_band<S: Simd>(
    simd: S,
    y0: usize,
    y1: usize,
    w: usize,
    inv_h: f32,
    bloom_levels: u8,
    use_wobble: bool,
    under: f32,
    time: f32,
    flash: [f32; 3],
    under_tint: [f32; 3],
    hdr: &[[f32; 3]],
    b1: [&[f32]; 3],
    b1_w: usize,
    b1_h: usize,
    b2: [&[f32]; 3],
    b2_w: usize,
    b2_h: usize,
    vig_step: &[f32],
    b1_x: &[BilinX],
    b2_x: &[BilinX],
    lut: &[f32; TM_LUT_LEN],
    out_slice: &mut [u8],
) {
    let b1_hf = b1_h as f32;
    let b1_hmax = (b1_h - 1) as f32;
    let b2_hf = b2_h as f32;
    let b2_hmax = (b2_h - 1) as f32;

    let mut b1_stack = [[0.0f32; 512]; 3];
    let mut b2_stack = [[0.0f32; 256]; 3];
    let mut b1_heap: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut b2_heap: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    if b1_w > 512 {
        for v in &mut b1_heap {
            v.resize(b1_w, 0.0);
        }
    }
    if b2_w > 256 {
        for v in &mut b2_heap {
            v.resize(b2_w, 0.0);
        }
    }

    let w_max_i = (w - 1) as i32;
    let lanes = S::f32s::LEN;
    let v_flash_r = S::f32s::splat(simd, flash[0]);
    let v_flash_g = S::f32s::splat(simd, flash[1]);
    let v_flash_b = S::f32s::splat(simd, flash[2]);
    let v_31 = S::f32s::splat(simd, 31.0);
    let v_half = S::f32s::splat(simd, 0.5);

    let mut r_tmp = [0.0f32; 16];
    let mut g_tmp = [0.0f32; 16];
    let mut b_tmp = [0.0f32; 16];
    let mut rgba_tmp = [0u32; 16];
    let mut bay_buf = [0.0f32; 16];
    let v_alpha = S::u32s::splat(simd, 0xff00_0000);

    for y in y0..y1 {
        let v = (y as f32 + 0.5) * inv_h;
        let row_base = y * w;
        let bm_row = (y & 3) << 2;
        let bay_row = [
            (BM[bm_row] as f32 + 0.5) * (1.0 / 16.0),
            (BM[bm_row + 1] as f32 + 0.5) * (1.0 / 16.0),
            (BM[bm_row + 2] as f32 + 0.5) * (1.0 / 16.0),
            (BM[bm_row + 3] as f32 + 0.5) * (1.0 / 16.0),
        ];

        // Vertically blend bloom rows once per scanline with verbatim `post_fs` weights:
        //   c += (b1 * 0.32 + b2 * 0.55) * uBloom;
        if bloom_levels >= 1 {
            let fy = (v * b1_hf - 0.5).clamp(0.0, b1_hmax);
            let iy0 = fy as usize;
            let iy1 = (iy0 + 1).min(b1_h - 1);
            let ty = fy - iy0 as f32;
            let w0 = (1.0 - ty) * 0.32;
            let w1 = ty * 0.32;
            for c in 0..3 {
                let s0 = &b1[c][iy0 * b1_w..iy0 * b1_w + b1_w];
                let s1 = &b1[c][iy1 * b1_w..iy1 * b1_w + b1_w];
                let dst = if b1_w <= 512 {
                    &mut b1_stack[c][..b1_w]
                } else {
                    &mut b1_heap[c][..b1_w]
                };
                blend_row_simd(simd, s0, s1, dst, w0, w1);
            }
        }
        if bloom_levels >= 2 {
            let fy = (v * b2_hf - 0.5).clamp(0.0, b2_hmax);
            let iy0 = fy as usize;
            let iy1 = (iy0 + 1).min(b2_h - 1);
            let ty = fy - iy0 as f32;
            let w0 = (1.0 - ty) * 0.55;
            let w1 = ty * 0.55;
            for c in 0..3 {
                let s0 = &b2[c][iy0 * b2_w..iy0 * b2_w + b2_w];
                let s1 = &b2[c][iy1 * b2_w..iy1 * b2_w + b2_w];
                let dst = if b2_w <= 256 {
                    &mut b2_stack[c][..b2_w]
                } else {
                    &mut b2_heap[c][..b2_w]
                };
                blend_row_simd(simd, s0, s1, dst, w0, w1);
            }
        }

        let b1_r: &[f32] = if b1_w <= 512 {
            &b1_stack[0][..b1_w]
        } else {
            &b1_heap[0][..b1_w]
        };
        let b1_g: &[f32] = if b1_w <= 512 {
            &b1_stack[1][..b1_w]
        } else {
            &b1_heap[1][..b1_w]
        };
        let b1_b: &[f32] = if b1_w <= 512 {
            &b1_stack[2][..b1_w]
        } else {
            &b1_heap[2][..b1_w]
        };
        let b2_r: &[f32] = if b2_w <= 256 {
            &b2_stack[0][..b2_w]
        } else {
            &b2_heap[0][..b2_w]
        };
        let b2_g: &[f32] = if b2_w <= 256 {
            &b2_stack[1][..b2_w]
        } else {
            &b2_heap[1][..b2_w]
        };
        let b2_b: &[f32] = if b2_w <= 256 {
            &b2_stack[2][..b2_w]
        } else {
            &b2_heap[2][..b2_w]
        };

        let out_row = &mut out_slice[row_base * 4..(row_base + w) * 4];
        let hdr_row = &hdr[row_base..row_base + w];
        let vig_row = &vig_step[row_base..row_base + w];

        if !use_wobble {
            let mut x = 0;
            if lanes > 1 && lanes <= 16 {
                for (k, slot) in bay_buf.iter_mut().enumerate().take(lanes) {
                    *slot = bay_row[k & 3];
                }
                let v_bay_aligned = S::f32s::from_slice(simd, &bay_buf[..lanes]);
                let bay_is_aligned = (lanes & 3) == 0;

                while x + lanes <= w {
                    if bloom_levels >= 2 {
                        for k in 0..lanes {
                            let xi = x + k;
                            let col = hdr_row[xi];
                            let bx1 = b1_x[xi];
                            let bx2 = b2_x[xi];
                            let t1 = bx1.tx;
                            let t2 = bx2.tx;
                            r_tmp[k] = col[0]
                                + (b1_r[bx1.x0] + (b1_r[bx1.x1] - b1_r[bx1.x0]) * t1)
                                + (b2_r[bx2.x0] + (b2_r[bx2.x1] - b2_r[bx2.x0]) * t2);
                            g_tmp[k] = col[1]
                                + (b1_g[bx1.x0] + (b1_g[bx1.x1] - b1_g[bx1.x0]) * t1)
                                + (b2_g[bx2.x0] + (b2_g[bx2.x1] - b2_g[bx2.x0]) * t2);
                            b_tmp[k] = col[2]
                                + (b1_b[bx1.x0] + (b1_b[bx1.x1] - b1_b[bx1.x0]) * t1)
                                + (b2_b[bx2.x0] + (b2_b[bx2.x1] - b2_b[bx2.x0]) * t2);
                        }
                    } else if bloom_levels == 1 {
                        for k in 0..lanes {
                            let xi = x + k;
                            let col = hdr_row[xi];
                            let bx1 = b1_x[xi];
                            let t1 = bx1.tx;
                            r_tmp[k] = col[0] + (b1_r[bx1.x0] + (b1_r[bx1.x1] - b1_r[bx1.x0]) * t1);
                            g_tmp[k] = col[1] + (b1_g[bx1.x0] + (b1_g[bx1.x1] - b1_g[bx1.x0]) * t1);
                            b_tmp[k] = col[2] + (b1_b[bx1.x0] + (b1_b[bx1.x1] - b1_b[bx1.x0]) * t1);
                        }
                    } else {
                        for k in 0..lanes {
                            let col = hdr_row[x + k];
                            r_tmp[k] = col[0];
                            g_tmp[k] = col[1];
                            b_tmp[k] = col[2];
                        }
                    }

                    let vr = S::f32s::from_slice(simd, &r_tmp[..lanes]) + v_flash_r;
                    let vg = S::f32s::from_slice(simd, &g_tmp[..lanes]) + v_flash_g;
                    let vb = S::f32s::from_slice(simd, &b_tmp[..lanes]) + v_flash_b;

                    let v_bay = if bay_is_aligned {
                        v_bay_aligned
                    } else {
                        for (k, slot) in bay_buf.iter_mut().enumerate().take(lanes) {
                            *slot = bay_row[(x + k) & 3];
                        }
                        S::f32s::from_slice(simd, &bay_buf[..lanes])
                    };

                    let dr = (fast_tm_gamma_31_simd(simd, vr) + v_bay).floor().min(v_31);
                    let dg = (fast_tm_gamma_31_simd(simd, vg) + v_bay).floor().min(v_31);
                    let db = (fast_tm_gamma_31_simd(simd, vb) + v_bay).floor().min(v_31);

                    let vs = S::f32s::from_slice(simd, &vig_row[x..x + lanes]);
                    let ri: S::u32s = (dr * vs + v_half).to_int::<S::i32s>().bitcast();
                    let gi: S::u32s = (dg * vs + v_half).to_int::<S::i32s>().bitcast();
                    let bi: S::u32s = (db * vs + v_half).to_int::<S::i32s>().bitcast();
                    let packed: S::u32s = ri | (gi << 8) | (bi << 16) | v_alpha;
                    packed.store_slice(&mut rgba_tmp[..lanes]);

                    #[cfg(target_endian = "little")]
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            rgba_tmp.as_ptr() as *const u8,
                            out_row.as_mut_ptr().add(x * 4),
                            lanes * 4,
                        );
                    }
                    #[cfg(not(target_endian = "little"))]
                    for (k, &px) in rgba_tmp.iter().enumerate().take(lanes) {
                        let o = (x + k) * 4;
                        out_row[o..o + 4].copy_from_slice(&px.to_le_bytes());
                    }
                    x += lanes;
                }
            }

            // Scalar tail for remaining `w % lanes` pixels
            while x < w {
                let mut col = hdr_row[x];
                if bloom_levels >= 1 {
                    let bx1 = b1_x[x];
                    let t1 = bx1.tx;
                    col[0] += b1_r[bx1.x0] + (b1_r[bx1.x1] - b1_r[bx1.x0]) * t1;
                    col[1] += b1_g[bx1.x0] + (b1_g[bx1.x1] - b1_g[bx1.x0]) * t1;
                    col[2] += b1_b[bx1.x0] + (b1_b[bx1.x1] - b1_b[bx1.x0]) * t1;
                }
                if bloom_levels >= 2 {
                    let bx2 = b2_x[x];
                    let t2 = bx2.tx;
                    col[0] += b2_r[bx2.x0] + (b2_r[bx2.x1] - b2_r[bx2.x0]) * t2;
                    col[1] += b2_g[bx2.x0] + (b2_g[bx2.x1] - b2_g[bx2.x0]) * t2;
                    col[2] += b2_b[bx2.x0] + (b2_b[bx2.x1] - b2_b[bx2.x0]) * t2;
                }
                col[0] += flash[0];
                col[1] += flash[1];
                col[2] += flash[2];

                let bay = bay_row[x & 3];
                let dr = ((fast_tm_gamma_31(col[0], lut) + bay) as u32).min(31) as f32;
                let dg = ((fast_tm_gamma_31(col[1], lut) + bay) as u32).min(31) as f32;
                let db = ((fast_tm_gamma_31(col[2], lut) + bay) as u32).min(31) as f32;
                let vs = vig_row[x];
                let o = x * 4;
                out_row[o] = (dr * vs + 0.5) as u8;
                out_row[o + 1] = (dg * vs + 0.5) as u8;
                out_row[o + 2] = (db * vs + 0.5) as u8;
                out_row[o + 3] = 255;
                x += 1;
            }
        } else {
            // Verbatim `post_fs` crisp integer-pixel underwater wobble:
            //   float wob = sin(float(ap.y) * 0.13 + uTime * 2.1)
            //             + 0.6 * sin(float(ap.y) * 0.31 - uTime * 3.3);
            //   ap.x += int(floor(wob * 0.9 * uUnder + 0.5));
            let wob = (y as f32 * 0.13 + time * 2.1).sin()
                + 0.6 * (y as f32 * 0.31 - time * 3.3).sin();
            let dx = (wob * 0.9 * under + 0.5).floor() as i32;

            for x in 0..w {
                let ap_x = (x as i32 + dx).clamp(0, w_max_i) as usize;
                let mut col = hdr_row[ap_x];

                if bloom_levels >= 1 {
                    let bx1 = b1_x[ap_x];
                    let t1 = bx1.tx;
                    col[0] += b1_r[bx1.x0] + (b1_r[bx1.x1] - b1_r[bx1.x0]) * t1;
                    col[1] += b1_g[bx1.x0] + (b1_g[bx1.x1] - b1_g[bx1.x0]) * t1;
                    col[2] += b1_b[bx1.x0] + (b1_b[bx1.x1] - b1_b[bx1.x0]) * t1;
                }
                if bloom_levels >= 2 {
                    let bx2 = b2_x[x];
                    let t2 = bx2.tx;
                    col[0] += b2_r[bx2.x0] + (b2_r[bx2.x1] - b2_r[bx2.x0]) * t2;
                    col[1] += b2_g[bx2.x0] + (b2_g[bx2.x1] - b2_g[bx2.x0]) * t2;
                    col[2] += b2_b[bx2.x0] + (b2_b[bx2.x1] - b2_b[bx2.x0]) * t2;
                }

                col[0] = (col[0] + flash[0]) * under_tint[0];
                col[1] = (col[1] + flash[1]) * under_tint[1];
                col[2] = (col[2] + flash[2]) * under_tint[2];

                let bay = bay_row[ap_x & 3];
                let dr = ((fast_tm_gamma_31(col[0], lut) + bay) as u32).min(31) as f32;
                let dg = ((fast_tm_gamma_31(col[1], lut) + bay) as u32).min(31) as f32;
                let db = ((fast_tm_gamma_31(col[2], lut) + bay) as u32).min(31) as f32;
                let vs = vig_row[x];
                let o = x * 4;
                out_row[o] = (dr * vs + 0.5) as u8;
                out_row[o + 1] = (dg * vs + 0.5) as u8;
                out_row[o + 2] = (db * vs + 0.5) as u8;
                out_row[o + 3] = 255;
            }
        }
    }
}

fn build_bilin_x(dst_w: usize, src_w: usize) -> Vec<BilinX> {
    let inv_w = 1.0 / (dst_w.max(1) as f32);
    let sw_f = src_w as f32;
    let sw_max = (src_w - 1) as f32;
    let mut out = Vec::with_capacity(dst_w);
    for x in 0..dst_w {
        let u = (x as f32 + 0.5) * inv_w;
        let fx = (u * sw_f - 0.5).clamp(0.0, sw_max);
        let x0 = fx as usize;
        let x1 = (x0 + 1).min(src_w - 1);
        out.push(BilinX {
            x0,
            x1,
            tx: fx - x0 as f32,
        });
    }
    out
}

/// Fused parallel 2x2 bright-pass (hard `0.85` threshold + `8.0` clamp verbatim
/// from `bright_fs`) + 9-tap horizontal Gaussian blur into planar `dst_tmp`.
#[allow(clippy::too_many_arguments)]
fn bright_and_blur_h_par(
    pool: &ThreadPool,
    src: &[[f32; 3]],
    sw: usize,
    sh: usize,
    dst_tmp: &mut PlanarRgb,
    row_nonzero: &mut [u8],
    dw: usize,
    dh: usize,
) {
    let bands = pool.threads().max(1);
    let rows_per_band = dh.div_ceil(bands).max(1);
    let dst_ptrs = dst_tmp.as_mut_ptrs();
    let nz_ptr = row_nonzero.as_mut_ptr() as usize;

    let level = Level::new();
    pool.par_for(bands, |b| {
        let y0 = b * rows_per_band;
        let y1 = (y0 + rows_per_band).min(dh);
        if y0 >= y1 {
            return;
        }
        let dst_r = unsafe { std::slice::from_raw_parts_mut(dst_ptrs[0] as *mut f32, dw * dh) };
        let dst_g = unsafe { std::slice::from_raw_parts_mut(dst_ptrs[1] as *mut f32, dw * dh) };
        let dst_b = unsafe { std::slice::from_raw_parts_mut(dst_ptrs[2] as *mut f32, dw * dh) };
        let nz_slice = unsafe { std::slice::from_raw_parts_mut(nz_ptr as *mut u8, dh) };
        dispatch!(level, simd => {
            bright_and_blur_h_band(simd, src, sw, sh, y0, y1, dw, dst_r, dst_g, dst_b, nz_slice);
        });
    });
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn bright_and_blur_h_band<S: Simd>(
    simd: S,
    src: &[[f32; 3]],
    sw: usize,
    sh: usize,
    y0: usize,
    y1: usize,
    dw: usize,
    dst_r: &mut [f32],
    dst_g: &mut [f32],
    dst_b: &mut [f32],
    row_nonzero: &mut [u8],
) {
    let mut srow_stack = [[0.0f32; 512]; 3];
    let mut srow_heap: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    if dw > 512 {
        for v in &mut srow_heap {
            v.resize(dw, 0.0);
        }
    }

    let sw_m1 = sw - 1;
    let sh_m1 = sh - 1;

    for (y, nz_slot) in row_nonzero.iter_mut().enumerate().take(y1).skip(y0) {
        let sy0 = (y * 2).min(sh_m1);
        let sy1 = (sy0 + 1).min(sh_m1);
        let row0 = &src[sy0 * sw..sy0 * sw + sw];
        let row1 = &src[sy1 * sw..sy1 * sw + sw];

        let (sr, sg, sb): (&mut [f32], &mut [f32], &mut [f32]) = if dw <= 512 {
            let [a, b, c] = &mut srow_stack;
            (&mut a[..dw], &mut b[..dw], &mut c[..dw])
        } else {
            let [a, b, c] = &mut srow_heap;
            (&mut a[..dw], &mut b[..dw], &mut c[..dw])
        };

        // Fused 2x2 box average + hard 0.85 threshold + 8.0 clamp (skips div on ~90% dark pixels)
        let mut any_bright = false;
        for x in 0..dw {
            let sx0 = (x * 2).min(sw_m1);
            let sx1 = (sx0 + 1).min(sw_m1);
            let c00 = row0[sx0];
            let c10 = row0[sx1];
            let c01 = row1[sx0];
            let c11 = row1[sx1];
            let c0 = (c00[0] + c10[0] + c01[0] + c11[0]) * 0.25;
            let c1 = (c00[1] + c10[1] + c01[1] + c11[1]) * 0.25;
            let c2 = (c00[2] + c10[2] + c01[2] + c11[2]) * 0.25;
            let l = c0.max(c1).max(c2);
            if l <= 0.85 {
                sr[x] = 0.0;
                sg[x] = 0.0;
                sb[x] = 0.0;
            } else {
                any_bright = true;
                let scale = (l - 0.85) / l.max(1e-3);
                sr[x] = (c0 * scale).min(8.0);
                sg[x] = (c1 * scale).min(8.0);
                sb[x] = (c2 * scale).min(8.0);
            }
        }

        let off = y * dw;
        if any_bright {
            *nz_slot = 1;
            blur_h_plane(simd, sr, &mut dst_r[off..off + dw]);
            blur_h_plane(simd, sg, &mut dst_g[off..off + dw]);
            blur_h_plane(simd, sb, &mut dst_b[off..off + dw]);
        } else {
            *nz_slot = 0;
            dst_r[off..off + dw].fill(0.0);
            dst_g[off..off + dw].fill(0.0);
            dst_b[off..off + dw].fill(0.0);
        }
    }
}

/// SIMD 9-tap horizontal Gaussian blur on a single planar scanline (exact `blur_fs` kernel).
#[inline(always)]
fn blur_h_plane<S: Simd>(simd: S, src: &[f32], dst: &mut [f32]) {
    let w = src.len();
    let w_i = w as isize;
    let [w0, w1, w2, w3, w4] = GAUSS9_HALF;
    if w >= 9 {
        for x in 0..4 {
            let xi = x as isize;
            let cm4 = src[(xi - 4).clamp(0, w_i - 1) as usize];
            let cm3 = src[(xi - 3).clamp(0, w_i - 1) as usize];
            let cm2 = src[(xi - 2).clamp(0, w_i - 1) as usize];
            let cm1 = src[(xi - 1).clamp(0, w_i - 1) as usize];
            dst[x] = (cm4 + src[x + 4]) * w4
                + (cm3 + src[x + 3]) * w3
                + (cm2 + src[x + 2]) * w2
                + (cm1 + src[x + 1]) * w1
                + src[x] * w0;
        }

        let lanes = S::f32s::LEN;
        let vw0 = S::f32s::splat(simd, w0);
        let vw1 = S::f32s::splat(simd, w1);
        let vw2 = S::f32s::splat(simd, w2);
        let vw3 = S::f32s::splat(simd, w3);
        let vw4 = S::f32s::splat(simd, w4);
        let end = w - 4;
        let mut x = 4;
        while x + lanes <= end {
            let m4 = S::f32s::from_slice(simd, &src[x - 4..x - 4 + lanes]);
            let p4 = S::f32s::from_slice(simd, &src[x + 4..x + 4 + lanes]);
            let m3 = S::f32s::from_slice(simd, &src[x - 3..x - 3 + lanes]);
            let p3 = S::f32s::from_slice(simd, &src[x + 3..x + 3 + lanes]);
            let m2 = S::f32s::from_slice(simd, &src[x - 2..x - 2 + lanes]);
            let p2 = S::f32s::from_slice(simd, &src[x + 2..x + 2 + lanes]);
            let m1 = S::f32s::from_slice(simd, &src[x - 1..x - 1 + lanes]);
            let p1 = S::f32s::from_slice(simd, &src[x + 1..x + 1 + lanes]);
            let c0 = S::f32s::from_slice(simd, &src[x..x + lanes]);
            let acc = (m4 + p4) * vw4
                + (m3 + p3) * vw3
                + (m2 + p2) * vw2
                + (m1 + p1) * vw1
                + c0 * vw0;
            acc.store_slice(&mut dst[x..x + lanes]);
            x += lanes;
        }
        while x < end {
            dst[x] = (src[x - 4] + src[x + 4]) * w4
                + (src[x - 3] + src[x + 3]) * w3
                + (src[x - 2] + src[x + 2]) * w2
                + (src[x - 1] + src[x + 1]) * w1
                + src[x] * w0;
            x += 1;
        }

        for x in (w - 4)..w {
            let xi = x as isize;
            let cp1 = src[(xi + 1).clamp(0, w_i - 1) as usize];
            let cp2 = src[(xi + 2).clamp(0, w_i - 1) as usize];
            let cp3 = src[(xi + 3).clamp(0, w_i - 1) as usize];
            let cp4 = src[(xi + 4).clamp(0, w_i - 1) as usize];
            dst[x] = (src[x - 4] + cp4) * w4
                + (src[x - 3] + cp3) * w3
                + (src[x - 2] + cp2) * w2
                + (src[x - 1] + cp1) * w1
                + src[x] * w0;
        }
    } else {
        for (x, slot) in dst.iter_mut().enumerate() {
            let xi = x as isize;
            let cm4 = src[(xi - 4).clamp(0, w_i - 1) as usize];
            let cm3 = src[(xi - 3).clamp(0, w_i - 1) as usize];
            let cm2 = src[(xi - 2).clamp(0, w_i - 1) as usize];
            let cm1 = src[(xi - 1).clamp(0, w_i - 1) as usize];
            let cp1 = src[(xi + 1).clamp(0, w_i - 1) as usize];
            let cp2 = src[(xi + 2).clamp(0, w_i - 1) as usize];
            let cp3 = src[(xi + 3).clamp(0, w_i - 1) as usize];
            let cp4 = src[(xi + 4).clamp(0, w_i - 1) as usize];
            *slot = (cm4 + cp4) * w4
                + (cm3 + cp3) * w3
                + (cm2 + cp2) * w2
                + (cm1 + cp1) * w1
                + src[x] * w0;
        }
    }
}

/// SIMD 9-tap vertical Gaussian blur on a band of rows for a single plane.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn blur_v_plane_band<S: Simd>(
    simd: S,
    src: &[f32],
    row_nonzero: Option<&[u8]>,
    dst: &mut [f32],
    w: usize,
    h: usize,
    y0: usize,
    y1: usize,
) {
    let h_i = h as isize;
    let [w0, w1, w2, w3, w4] = GAUSS9_HALF;
    let lanes = S::f32s::LEN;
    let vw0 = S::f32s::splat(simd, w0);
    let vw1 = S::f32s::splat(simd, w1);
    let vw2 = S::f32s::splat(simd, w2);
    let vw3 = S::f32s::splat(simd, w3);
    let vw4 = S::f32s::splat(simd, w4);

    for y in y0..y1 {
        let yi = y as isize;
        let ym4 = (yi - 4).clamp(0, h_i - 1) as usize;
        let ym3 = (yi - 3).clamp(0, h_i - 1) as usize;
        let ym2 = (yi - 2).clamp(0, h_i - 1) as usize;
        let ym1 = (yi - 1).clamp(0, h_i - 1) as usize;
        let yp1 = (yi + 1).clamp(0, h_i - 1) as usize;
        let yp2 = (yi + 2).clamp(0, h_i - 1) as usize;
        let yp3 = (yi + 3).clamp(0, h_i - 1) as usize;
        let yp4 = (yi + 4).clamp(0, h_i - 1) as usize;
        let r0 = y * w;
        if let Some(nz) = row_nonzero
            && (nz[ym4]
                | nz[ym3]
                | nz[ym2]
                | nz[ym1]
                | nz[y]
                | nz[yp1]
                | nz[yp2]
                | nz[yp3]
                | nz[yp4])
                == 0
        {
            dst[r0..r0 + w].fill(0.0);
            continue;
        }
        let rm4 = ym4 * w;
        let rm3 = ym3 * w;
        let rm2 = ym2 * w;
        let rm1 = ym1 * w;
        let rp1 = yp1 * w;
        let rp2 = yp2 * w;
        let rp3 = yp3 * w;
        let rp4 = yp4 * w;

        let sm4 = &src[rm4..rm4 + w];
        let sm3 = &src[rm3..rm3 + w];
        let sm2 = &src[rm2..rm2 + w];
        let sm1 = &src[rm1..rm1 + w];
        let s0 = &src[r0..r0 + w];
        let sp1 = &src[rp1..rp1 + w];
        let sp2 = &src[rp2..rp2 + w];
        let sp3 = &src[rp3..rp3 + w];
        let sp4 = &src[rp4..rp4 + w];
        let drow = &mut dst[r0..r0 + w];

        let mut x = 0;
        while x + lanes <= w {
            let acc = (S::f32s::from_slice(simd, &sm4[x..x + lanes])
                + S::f32s::from_slice(simd, &sp4[x..x + lanes]))
                * vw4
                + (S::f32s::from_slice(simd, &sm3[x..x + lanes])
                    + S::f32s::from_slice(simd, &sp3[x..x + lanes]))
                    * vw3
                + (S::f32s::from_slice(simd, &sm2[x..x + lanes])
                    + S::f32s::from_slice(simd, &sp2[x..x + lanes]))
                    * vw2
                + (S::f32s::from_slice(simd, &sm1[x..x + lanes])
                    + S::f32s::from_slice(simd, &sp1[x..x + lanes]))
                    * vw1
                + S::f32s::from_slice(simd, &s0[x..x + lanes]) * vw0;
            acc.store_slice(&mut drow[x..x + lanes]);
            x += lanes;
        }
        while x < w {
            drow[x] = (sm4[x] + sp4[x]) * w4
                + (sm3[x] + sp3[x]) * w3
                + (sm2[x] + sp2[x]) * w2
                + (sm1[x] + sp1[x]) * w1
                + s0[x] * w0;
            x += 1;
        }
    }
}

/// Parallel 9-tap vertical Gaussian blur `src -> dst` (exact `blur_fs` kernel).
fn blur_v_par(
    pool: &ThreadPool,
    src: &PlanarRgb,
    row_nonzero: &[u8],
    dst: &mut PlanarRgb,
    w: usize,
    h: usize,
) {
    let bands = pool.threads().max(1);
    let rows_per_band = h.div_ceil(bands).max(1);
    let src_s = src.as_slices();
    let dst_ptrs = dst.as_mut_ptrs();

    let level = Level::new();
    pool.par_for(bands, |b| {
        let y0 = b * rows_per_band;
        let y1 = (y0 + rows_per_band).min(h);
        if y0 >= y1 {
            return;
        }
        let dst_r = unsafe { std::slice::from_raw_parts_mut(dst_ptrs[0] as *mut f32, w * h) };
        let dst_g = unsafe { std::slice::from_raw_parts_mut(dst_ptrs[1] as *mut f32, w * h) };
        let dst_b = unsafe { std::slice::from_raw_parts_mut(dst_ptrs[2] as *mut f32, w * h) };
        dispatch!(level, simd => {
            blur_v_plane_band(simd, src_s[0], Some(row_nonzero), dst_r, w, h, y0, y1);
            blur_v_plane_band(simd, src_s[1], Some(row_nonzero), dst_g, w, h, y0, y1);
            blur_v_plane_band(simd, src_s[2], Some(row_nonzero), dst_b, w, h, y0, y1);
        });
    });
}

/// Sequential 2x2 box downsample on planar RGB (used for small quarter-res `b2`).
fn down_pass_seq(
    src: &PlanarRgb,
    sw: usize,
    sh: usize,
    dst: &mut PlanarRgb,
    dw: usize,
    dh: usize,
) {
    let sw_m1 = sw - 1;
    let sh_m1 = sh - 1;
    for (s_plane, d_plane) in [
        (&src.r, &mut dst.r),
        (&src.g, &mut dst.g),
        (&src.b, &mut dst.b),
    ] {
        for y in 0..dh {
            let sy0 = (y * 2).min(sh_m1);
            let sy1 = (sy0 + 1).min(sh_m1);
            let r0 = &s_plane[sy0 * sw..sy0 * sw + sw];
            let r1 = &s_plane[sy1 * sw..sy1 * sw + sw];
            let dr = &mut d_plane[y * dw..y * dw + dw];
            for (x, slot) in dr.iter_mut().enumerate() {
                let sx0 = (x * 2).min(sw_m1);
                let sx1 = (sx0 + 1).min(sw_m1);
                *slot = (r0[sx0] + r0[sx1] + r1[sx0] + r1[sx1]) * 0.25;
            }
        }
    }
}

/// Sequential SIMD 9-tap separable Gaussian blur on planar RGB (used for small quarter-res `b2`).
fn blur_separable_seq(buf: &mut PlanarRgb, tmp: &mut PlanarRgb, w: usize, h: usize) {
    let level = Level::new();
    dispatch!(level, simd => {
        for (b_plane, t_plane) in [
            (&mut buf.r, &mut tmp.r),
            (&mut buf.g, &mut tmp.g),
            (&mut buf.b, &mut tmp.b),
        ] {
            for y in 0..h {
                let row = y * w;
                blur_h_plane(simd, &b_plane[row..row + w], &mut t_plane[row..row + w]);
            }
            blur_v_plane_band(simd, t_plane, None, b_plane, w, h, 0, h);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lut_is_nan_and_inf_safe() {
        let lut = tonemap_gamma_31_lut();
        assert_eq!(fast_tm_gamma_31(f32::NAN, lut), 0.0);
        assert_eq!(fast_tm_gamma_31(f32::NEG_INFINITY, lut), 0.0);
        assert_eq!(fast_tm_gamma_31(-10.0, lut), 0.0);
        assert_eq!(fast_tm_gamma_31(f32::INFINITY, lut), 31.0);
        assert_eq!(fast_tm_gamma_31(1e9, lut), 31.0);
    }

    #[test]
    fn simd_tonemap_gamma_matches_exact_powf() {
        let level = Level::new();
        let samples: [f32; 16] = [
            0.0, -1.0, f32::NAN, 0.001, 0.01, 0.05, 0.1, 0.25, 0.5, 0.75, 1.0, 1.15, TM_C_MAX,
            5.0, 100.0, f32::INFINITY,
        ];
        let mut out = [0.0f32; 16];
        fn eval_simd<S: Simd>(simd: S, samples: &[f32], out: &mut [f32]) {
            let lanes = S::f32s::LEN;
            let mut i = 0;
            while i + lanes <= samples.len() {
                let v = S::f32s::from_slice(simd, &samples[i..i + lanes]);
                fast_tm_gamma_31_simd(simd, v).store_slice(&mut out[i..i + lanes]);
                i += lanes;
            }
            while i < samples.len() {
                let c = samples[i];
                let safe = if c > 0.0 { c.min(TM_C_MAX) } else { 0.0 };
                let tm = ((safe / (1.0 + 0.28 * safe)) * 1.12).clamp(0.0, 1.0);
                out[i] = tm.powf(1.0 / 2.2) * 31.0;
                i += 1;
            }
        }
        dispatch!(level, simd => eval_simd(simd, &samples, &mut out));
        for (&c, &got) in samples.iter().zip(out.iter()) {
            let safe = if c > 0.0 { c.min(TM_C_MAX) } else { 0.0 };
            let tm = ((safe / (1.0 + 0.28 * safe)) * 1.12).clamp(0.0, 1.0);
            let want = tm.powf(1.0 / 2.2) * 31.0;
            assert!(
                (got - want).abs() < 0.01,
                "c={c}: got={got}, want={want}"
            );
        }
    }

    #[test]
    fn gauss9_weights_sum_to_one() {
        let [w0, w1, w2, w3, w4] = GAUSS9_HALF;
        let sum = w0 + 2.0 * (w1 + w2 + w3 + w4);
        assert!((sum - 1.0).abs() < 1e-6, "sum={sum}");
    }

    #[test]
    fn flash_and_underwater_tint_apply_cleanly() {
        let pool = ThreadPool::new(1);
        let mut post = PostBuffers::new(16, 16);
        let hdr = vec![[0.5, 0.5, 0.5]; 16 * 16];
        let base = post.apply(
            &pool,
            &hdr,
            16,
            16,
            PostParams {
                bloom_levels: 0,
                flash: 0.0,
                under: 0.0,
                time: 0.0,
            },
        );
        let flashed = post.apply(
            &pool,
            &hdr,
            16,
            16,
            PostParams {
                bloom_levels: 0,
                flash: 1.0,
                under: 0.0,
                time: 0.0,
            },
        );
        let underwater = post.apply(
            &pool,
            &hdr,
            16,
            16,
            PostParams {
                bloom_levels: 0,
                flash: 0.0,
                under: 1.0,
                time: 1.0,
            },
        );
        let center = (8 * 16 + 8) * 4;
        assert!(flashed.rgba[center] > base.rgba[center]);
        assert!(underwater.rgba[center] < base.rgba[center]);
        assert!(underwater.rgba[center + 2] >= underwater.rgba[center]);
    }
}
