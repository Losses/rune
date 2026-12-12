//! HDR bloom, underwater wobble, tonemapping, ordered Bayer dithering, and
//! vignette post-processing for the Endless Subway CPU renderer.

use std::sync::OnceLock;

use fearless_simd::{Level, dispatch};

use crate::scene::rv::CpuSurface;

use super::raster::ThreadPool;
use super::shade::BM;

/// 5-tap separable Gaussian kernel weights (`sigma ~= 1.0`, sum = `1.0`).
const GAUSS5: [f32; 5] = [0.061_36, 0.244_77, 0.387_74, 0.244_77, 0.061_36];

/// Input HDR value where `(c / (1 + 0.28*c)) * 1.12 == 1.0`: `1 / (1.12 - 0.28)`.
const TM_C_MAX: f32 = 1.0 / (1.12 - 0.28);
/// Power-of-two bias (`2^-11 = 1/2048`, IEEE bits `0x3A00_0000`) for logarithmic
/// float-bit indexing of the fused tonemap + gamma LUT.
const TM_BIAS: f32 = 1.0 / 2048.0;
const TM_MIN_IDX: u32 = 0x3A00_0000 >> 16; // 14848
const TM_MAX_IDX: u32 = 0x3F99_0000 >> 16; // 16281 (covers TM_C_MAX + TM_BIAS)
const TM_LUT_LEN: usize = (TM_MAX_IDX - TM_MIN_IDX + 1) as usize; // 1434 entries (5.7 KB)

/// Returns an L1-resident float-bit-indexed LUT for fused tonemap + gamma `1 / 2.2`
/// pre-scaled by `31.0` for ordered 31-level Bayer dithering:
/// `lut[i] = 31.0 * ((c / (1 + 0.28*c)) * 1.12)^(1 / 2.2)`.
/// Uses zero `sqrt`, zero `powf`, zero branches, and zero float-to-int casts per channel,
/// with exponentially fine resolution near zero where gamma `1/2.2` is steepest.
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

#[inline(always)]
fn fast_tm_gamma_31(c: f32, lut: &[f32; TM_LUT_LEN]) -> f32 {
    let y = c.clamp(0.0, TM_C_MAX) + TM_BIAS;
    let idx = ((y.to_bits() >> 16) - TM_MIN_IDX) as usize;
    lut[idx]
}

/// Precomputed horizontal bilinear lookup entry for bloom upsampling.
#[derive(Clone, Copy)]
struct BilinX {
    x0: usize,
    x1: usize,
    tx: f32,
}

/// Reusable intermediate HDR buffers for multi-level bloom and post-processing.
pub struct PostBuffers {
    w: usize,
    h: usize,
    b1_w: usize,
    b1_h: usize,
    b2_w: usize,
    b2_h: usize,
    b1: Vec<[f32; 3]>,
    b1_tmp: Vec<[f32; 3]>,
    b2: Vec<[f32; 3]>,
    b2_tmp: Vec<[f32; 3]>,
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
            b1: Vec::new(),
            b1_tmp: Vec::new(),
            b2: Vec::new(),
            b2_tmp: Vec::new(),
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
        self.b1.resize(self.b1_w * self.b1_h, [0.0; 3]);
        self.b1_tmp.resize(self.b1_w * self.b1_h, [0.0; 3]);
        self.b2.resize(self.b2_w * self.b2_h, [0.0; 3]);
        self.b2_tmp.resize(self.b2_w * self.b2_h, [0.0; 3]);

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

        // Precompute horizontal bilinear coordinates for non-wobble bloom upsampling
        self.b1_x = build_bilin_x(w, self.b1_w);
        self.b2_x = build_bilin_x(w, self.b2_w);
    }

    /// Run `bright_fs`, `blur_fs`, `down_fs`, and `post_fs` on the HDR frame
    /// (`hdr` has row 0 at bottom) and produce an RGBA8 `CpuSurface` with row 0
    /// at bottom and `A = 255`.
    #[allow(clippy::too_many_arguments)]
    pub fn apply(
        &mut self,
        pool: &ThreadPool,
        hdr: &[[f32; 3]],
        w: usize,
        h: usize,
        bloom_levels: u8,
        under: f32,
        time: f32,
    ) -> CpuSurface {
        self.resize(w, h);

        if bloom_levels >= 1 {
            // Fused bright-pass + horizontal Gaussian blur into b1_tmp (1 barrier)
            bright_and_blur_h_par(pool, hdr, w, h, &mut self.b1_tmp, self.b1_w, self.b1_h);
            // Vertical Gaussian blur b1_tmp -> b1 (1 barrier)
            blur_v_par(pool, &self.b1_tmp, &mut self.b1, self.b1_w, self.b1_h);
        }
        if bloom_levels >= 2 {
            // Quarter-res b2 (~120x67) is small enough that single-threaded is faster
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
        let inv_w = 1.0 / (w.max(1) as f32);
        let inv_h = 1.0 / (h.max(1) as f32);
        let use_wobble = under > 0.001;
        let lut = tonemap_gamma_31_lut();

        let b1 = self.b1.as_slice();
        let b2 = self.b2.as_slice();
        let b1_w = self.b1_w;
        let b1_h = self.b1_h;
        let b2_w = self.b2_w;
        let b2_h = self.b2_h;
        let vig_step = self.vig_step.as_slice();
        let b1_x = self.b1_x.as_slice();
        let b2_x = self.b2_x.as_slice();

        let chunks = if pool.threads() > 1 {
            (h / 12).clamp(pool.threads(), 24)
        } else {
            1
        };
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

            dispatch!(level, _simd => {
            if !use_wobble {
                let b1_hf = b1_h as f32;
                let b1_hmax = (b1_h - 1) as f32;
                let b2_hf = b2_h as f32;
                let b2_hmax = (b2_h - 1) as f32;
                // Stack-resident scanline bloom buffers for widths up to 1024px (zero heap alloc)
                let mut b1_stack = [[0.0f32; 3]; 512];
                let mut b2_stack = [[0.0f32; 3]; 256];
                let mut b1_heap = Vec::new();
                let mut b2_heap = Vec::new();
                let b1_row: &mut [[f32; 3]] = if b1_w <= 512 {
                    &mut b1_stack[..b1_w]
                } else {
                    b1_heap.resize(b1_w, [0.0; 3]);
                    &mut b1_heap
                };
                let b2_row: &mut [[f32; 3]] = if b2_w <= 256 {
                    &mut b2_stack[..b2_w]
                } else {
                    b2_heap.resize(b2_w, [0.0; 3]);
                    &mut b2_heap
                };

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

                    // Vertically blend bloom rows once per scanline (L1-resident 1D lerp per pixel)
                    if bloom_levels >= 1 {
                        let fy = (v * b1_hf - 0.5).clamp(0.0, b1_hmax);
                        let iy0 = fy as usize;
                        let iy1 = (iy0 + 1).min(b1_h - 1);
                        let ty = fy - iy0 as f32;
                        let oty = 1.0 - ty;
                        let s0 = &b1[iy0 * b1_w..iy0 * b1_w + b1_w];
                        let s1 = &b1[iy1 * b1_w..iy1 * b1_w + b1_w];
                        for i in 0..b1_w {
                            let c0 = s0[i];
                            let c1 = s1[i];
                            b1_row[i] = [
                                (c0[0] * oty + c1[0] * ty) * 0.45,
                                (c0[1] * oty + c1[1] * ty) * 0.45,
                                (c0[2] * oty + c1[2] * ty) * 0.45,
                            ];
                        }
                    }
                    if bloom_levels >= 2 {
                        let fy = (v * b2_hf - 0.5).clamp(0.0, b2_hmax);
                        let iy0 = fy as usize;
                        let iy1 = (iy0 + 1).min(b2_h - 1);
                        let ty = fy - iy0 as f32;
                        let oty = 1.0 - ty;
                        let s0 = &b2[iy0 * b2_w..iy0 * b2_w + b2_w];
                        let s1 = &b2[iy1 * b2_w..iy1 * b2_w + b2_w];
                        for i in 0..b2_w {
                            let c0 = s0[i];
                            let c1 = s1[i];
                            b2_row[i] = [
                                (c0[0] * oty + c1[0] * ty) * 0.35,
                                (c0[1] * oty + c1[1] * ty) * 0.35,
                                (c0[2] * oty + c1[2] * ty) * 0.35,
                            ];
                        }
                    }

                    let out_row = &mut out_slice[row_base * 4..(row_base + w) * 4];
                    let hdr_row = &hdr[row_base..row_base + w];
                    let vig_row = &vig_step[row_base..row_base + w];

                    if bloom_levels >= 2 {
                        for x in 0..w {
                            let mut col = hdr_row[x];
                            let bx1 = b1_x[x];
                            let c0 = b1_row[bx1.x0];
                            let c1 = b1_row[bx1.x1];
                            let t1 = bx1.tx;
                            let bx2 = b2_x[x];
                            let d0 = b2_row[bx2.x0];
                            let d1 = b2_row[bx2.x1];
                            let t2 = bx2.tx;
                            col[0] += (c0[0] + (c1[0] - c0[0]) * t1) + (d0[0] + (d1[0] - d0[0]) * t2);
                            col[1] += (c0[1] + (c1[1] - c0[1]) * t1) + (d0[1] + (d1[1] - d0[1]) * t2);
                            col[2] += (c0[2] + (c1[2] - c0[2]) * t1) + (d0[2] + (d1[2] - d0[2]) * t2);

                            let bay = bay_row[x & 3];
                            let dr = (fast_tm_gamma_31(col[0], lut) + bay) as u32 as f32;
                            let dg = (fast_tm_gamma_31(col[1], lut) + bay) as u32 as f32;
                            let db = (fast_tm_gamma_31(col[2], lut) + bay) as u32 as f32;
                            let vs = vig_row[x];
                            let o = x * 4;
                            out_row[o] = (dr * vs + 0.5) as u8;
                            out_row[o + 1] = (dg * vs + 0.5) as u8;
                            out_row[o + 2] = (db * vs + 0.5) as u8;
                            out_row[o + 3] = 255;
                        }
                    } else if bloom_levels == 1 {
                        for x in 0..w {
                            let mut col = hdr_row[x];
                            let bx1 = b1_x[x];
                            let c0 = b1_row[bx1.x0];
                            let c1 = b1_row[bx1.x1];
                            let t1 = bx1.tx;
                            col[0] += c0[0] + (c1[0] - c0[0]) * t1;
                            col[1] += c0[1] + (c1[1] - c0[1]) * t1;
                            col[2] += c0[2] + (c1[2] - c0[2]) * t1;

                            let bay = bay_row[x & 3];
                            let dr = (fast_tm_gamma_31(col[0], lut) + bay) as u32 as f32;
                            let dg = (fast_tm_gamma_31(col[1], lut) + bay) as u32 as f32;
                            let db = (fast_tm_gamma_31(col[2], lut) + bay) as u32 as f32;
                            let vs = vig_row[x];
                            let o = x * 4;
                            out_row[o] = (dr * vs + 0.5) as u8;
                            out_row[o + 1] = (dg * vs + 0.5) as u8;
                            out_row[o + 2] = (db * vs + 0.5) as u8;
                            out_row[o + 3] = 255;
                        }
                    } else {
                        for x in 0..w {
                            let col = hdr_row[x];
                            let bay = bay_row[x & 3];
                            let dr = (fast_tm_gamma_31(col[0], lut) + bay) as u32 as f32;
                            let dg = (fast_tm_gamma_31(col[1], lut) + bay) as u32 as f32;
                            let db = (fast_tm_gamma_31(col[2], lut) + bay) as u32 as f32;
                            let vs = vig_row[x];
                            let o = x * 4;
                            out_row[o] = (dr * vs + 0.5) as u8;
                            out_row[o + 1] = (dg * vs + 0.5) as u8;
                            out_row[o + 2] = (db * vs + 0.5) as u8;
                            out_row[o + 3] = 255;
                        }
                    }
                }
            } else {
                for y in y0..y1 {
                    let v = (y as f32 + 0.5) * inv_h;
                    let du = (v * 18.0 + time * 3.1).sin() * 0.0045 * under;
                    let row_base = y * w;
                    let bm_row = (y & 3) << 2;
                    let bay_row = [
                        (BM[bm_row] as f32 + 0.5) * (1.0 / 16.0),
                        (BM[bm_row + 1] as f32 + 0.5) * (1.0 / 16.0),
                        (BM[bm_row + 2] as f32 + 0.5) * (1.0 / 16.0),
                        (BM[bm_row + 3] as f32 + 0.5) * (1.0 / 16.0),
                    ];
                    let out_row = &mut out_slice[row_base * 4..(row_base + w) * 4];
                    for x in 0..w {
                        let idx = row_base + x;
                        let u = (x as f32 + 0.5) * inv_w;
                        let dv = (u * 22.0 - time * 2.7).cos() * 0.0045 * under;
                        let su = (u + du).clamp(0.0, 1.0);
                        let sv = (v + dv).clamp(0.0, 1.0);
                        let mut col = sample_bilinear(hdr, w, h, su, sv);

                        if bloom_levels >= 1 {
                            let s1 = sample_bilinear(b1, b1_w, b1_h, su, sv);
                            col[0] += s1[0] * 0.45;
                            col[1] += s1[1] * 0.45;
                            col[2] += s1[2] * 0.45;
                        }
                        if bloom_levels >= 2 {
                            let s2 = sample_bilinear(b2, b2_w, b2_h, su, sv);
                            col[0] += s2[0] * 0.35;
                            col[1] += s2[1] * 0.35;
                            col[2] += s2[2] * 0.35;
                        }

                        let bay = bay_row[x & 3];
                        let dr = ((fast_tm_gamma_31(col[0], lut) + bay) as u32).min(31) as f32;
                        let dg = ((fast_tm_gamma_31(col[1], lut) + bay) as u32).min(31) as f32;
                        let db = ((fast_tm_gamma_31(col[2], lut) + bay) as u32).min(31) as f32;

                        let vs = vig_step[idx];
                        let o = x * 4;
                        out_row[o] = (dr * vs + 0.5) as u8;
                        out_row[o + 1] = (dg * vs + 0.5) as u8;
                        out_row[o + 2] = (db * vs + 0.5) as u8;
                        out_row[o + 3] = 255;
                    }
                }
            }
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

/// Fused parallel 2x2 bright-pass + 5-tap horizontal Gaussian blur.
/// Writes directly to `dst_tmp` (`dw x dh`), avoiding an intermediate full-buffer write/read
/// and saving a thread-pool synchronization barrier.
fn bright_and_blur_h_par(
    pool: &ThreadPool,
    src: &[[f32; 3]],
    sw: usize,
    sh: usize,
    dst_tmp: &mut [[f32; 3]],
    dw: usize,
    dh: usize,
) {
    let thresh = 0.85_f32;
    let knee = 0.25_f32;
    let knee_lo = thresh - knee;
    let knee_hi = 2.0 * knee;
    let inv_4knee = 1.0 / (4.0 * knee + 1e-5);
    let bands = pool.threads().max(1);
    let rows_per_band = dh.div_ceil(bands).max(1);
    let dst_ptr = dst_tmp.as_mut_ptr() as usize;

    let level = Level::new();
    pool.par_for(bands, |b| {
        let y0 = b * rows_per_band;
        let y1 = (y0 + rows_per_band).min(dh);
        if y0 >= y1 {
            return;
        }
        let dst_slice =
            unsafe { std::slice::from_raw_parts_mut(dst_ptr as *mut [f32; 3], dw * dh) };
        dispatch!(level, _simd => {
        let mut srow_stack = [[0.0f32; 3]; 512];
        let mut srow_heap = Vec::new();
        let srow: &mut [[f32; 3]] = if dw <= 512 {
            &mut srow_stack[..dw]
        } else {
            srow_heap.resize(dw, [0.0; 3]);
            &mut srow_heap
        };

        let sw_m1 = sw - 1;
        let sh_m1 = sh - 1;
        for y in y0..y1 {
            let sy0 = (y * 2).min(sh_m1);
            let sy1 = (sy0 + 1).min(sh_m1);
            let row0 = &src[sy0 * sw..sy0 * sw + sw];
            let row1 = &src[sy1 * sw..sy1 * sw + sw];
            for (x, slot) in srow.iter_mut().enumerate() {
                let sx0 = (x * 2).min(sw_m1);
                let sx1 = (sx0 + 1).min(sw_m1);
                let c00 = row0[sx0];
                let c10 = row0[sx1];
                let c01 = row1[sx0];
                let c11 = row1[sx1];
                let c0 = (c00[0] + c10[0] + c01[0] + c11[0]) * 0.25;
                let c1 = (c00[1] + c10[1] + c01[1] + c11[1]) * 0.25;
                let c2 = (c00[2] + c10[2] + c01[2] + c11[2]) * 0.25;
                let lum = c0.max(c1).max(c2);
                if lum <= knee_lo {
                    *slot = [0.0, 0.0, 0.0];
                } else {
                    let rq = (lum - knee_lo).min(knee_hi);
                    let soft = rq * rq * inv_4knee;
                    let contrib = soft.max(lum - thresh) / lum.max(1e-5);
                    *slot = [c0 * contrib, c1 * contrib, c2 * contrib];
                }
            }
            let drow = &mut dst_slice[y * dw..y * dw + dw];
            blur_h_row(srow, drow);
        }
        });
    });
}

/// 5-tap horizontal Gaussian blur on a single scanline.
#[inline(always)]
fn blur_h_row(srow: &[[f32; 3]], drow: &mut [[f32; 3]]) {
    let w = srow.len();
    let w_i = w as isize;
    let [g0, g1, g2, g3, g4] = GAUSS5;
    if w >= 5 {
        for x in 0..2 {
            let xi = x as isize;
            let c0 = srow[(xi - 2).clamp(0, w_i - 1) as usize];
            let c1 = srow[(xi - 1).clamp(0, w_i - 1) as usize];
            let c2 = srow[x];
            let c3 = srow[x + 1];
            let c4 = srow[x + 2];
            drow[x] = [
                (c0[0] + c4[0]) * g0 + (c1[0] + c3[0]) * g1 + c2[0] * g2,
                (c0[1] + c4[1]) * g0 + (c1[1] + c3[1]) * g1 + c2[1] * g2,
                (c0[2] + c4[2]) * g0 + (c1[2] + c3[2]) * g1 + c2[2] * g2,
            ];
        }
        // Flat f32 interior loop for clean SIMD auto-vectorization (GAUSS5 is symmetric)
        let sf = srow.as_flattened();
        let df = drow.as_flattened_mut();
        let n = (w - 4) * 3;
        let s_m2 = &sf[0..n];
        let s_m1 = &sf[3..n + 3];
        let s_0 = &sf[6..n + 6];
        let s_p1 = &sf[9..n + 9];
        let s_p2 = &sf[12..n + 12];
        let d_mid = &mut df[6..n + 6];
        for i in 0..n {
            d_mid[i] = (s_m2[i] + s_p2[i]) * g0 + (s_m1[i] + s_p1[i]) * g1 + s_0[i] * g2;
        }
        for x in (w - 2)..w {
            let xi = x as isize;
            let c0 = srow[x - 2];
            let c1 = srow[x - 1];
            let c2 = srow[x];
            let c3 = srow[(xi + 1).clamp(0, w_i - 1) as usize];
            let c4 = srow[(xi + 2).clamp(0, w_i - 1) as usize];
            drow[x] = [
                (c0[0] + c4[0]) * g0 + (c1[0] + c3[0]) * g1 + c2[0] * g2,
                (c0[1] + c4[1]) * g0 + (c1[1] + c3[1]) * g1 + c2[1] * g2,
                (c0[2] + c4[2]) * g0 + (c1[2] + c3[2]) * g1 + c2[2] * g2,
            ];
        }
    } else {
        for (x, slot) in drow.iter_mut().enumerate() {
            let xi = x as isize;
            let mut acc = [0.0f32; 3];
            for (k, &wt) in [g0, g1, g2, g3, g4].iter().enumerate() {
                let sx = (xi + k as isize - 2).clamp(0, w_i - 1) as usize;
                let c = srow[sx];
                acc[0] += c[0] * wt;
                acc[1] += c[1] * wt;
                acc[2] += c[2] * wt;
            }
            *slot = acc;
        }
    }
}

/// Parallel 5-tap vertical Gaussian blur `src -> dst`.
fn blur_v_par(pool: &ThreadPool, src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize) {
    let h_i = h as isize;
    let bands = pool.threads().max(1);
    let rows_per_band = h.div_ceil(bands).max(1);
    let dst_ptr = dst.as_mut_ptr() as usize;
    let [g0, g1, g2, _, _] = GAUSS5;

    let level = Level::new();
    pool.par_for(bands, |b| {
        let y0 = b * rows_per_band;
        let y1 = (y0 + rows_per_band).min(h);
        if y0 >= y1 {
            return;
        }
        let dst_slice = unsafe { std::slice::from_raw_parts_mut(dst_ptr as *mut [f32; 3], w * h) };
        dispatch!(level, _simd => {
        let n = w * 3;
        for y in y0..y1 {
            let yi = y as isize;
            let r0 = (yi - 2).clamp(0, h_i - 1) as usize * w;
            let r1 = (yi - 1).clamp(0, h_i - 1) as usize * w;
            let r2 = y * w;
            let r3 = (yi + 1).clamp(0, h_i - 1) as usize * w;
            let r4 = (yi + 2).clamp(0, h_i - 1) as usize * w;
            let s0 = src[r0..r0 + w].as_flattened();
            let s1 = src[r1..r1 + w].as_flattened();
            let s2 = src[r2..r2 + w].as_flattened();
            let s3 = src[r3..r3 + w].as_flattened();
            let s4 = src[r4..r4 + w].as_flattened();
            let drow = dst_slice[r2..r2 + w].as_flattened_mut();
            for i in 0..n {
                drow[i] = (s0[i] + s4[i]) * g0 + (s1[i] + s3[i]) * g1 + s2[i] * g2;
            }
        }
        });
    });
}

/// Sequential 2x2 box downsample (used for small quarter-res `b2`).
fn down_pass_seq(
    src: &[[f32; 3]],
    sw: usize,
    sh: usize,
    dst: &mut [[f32; 3]],
    dw: usize,
    dh: usize,
) {
    for y in 0..dh {
        let sy0 = (y * 2).min(sh - 1);
        let sy1 = (sy0 + 1).min(sh - 1);
        let r0 = sy0 * sw;
        let r1 = sy1 * sw;
        let dr = y * dw;
        for x in 0..dw {
            let sx0 = (x * 2).min(sw - 1);
            let sx1 = (sx0 + 1).min(sw - 1);
            let c00 = src[r0 + sx0];
            let c10 = src[r0 + sx1];
            let c01 = src[r1 + sx0];
            let c11 = src[r1 + sx1];
            dst[dr + x] = [
                (c00[0] + c10[0] + c01[0] + c11[0]) * 0.25,
                (c00[1] + c10[1] + c01[1] + c11[1]) * 0.25,
                (c00[2] + c10[2] + c01[2] + c11[2]) * 0.25,
            ];
        }
    }
}

/// Sequential 5-tap separable Gaussian blur (used for small quarter-res `b2`).
fn blur_separable_seq(buf: &mut [[f32; 3]], tmp: &mut [[f32; 3]], w: usize, h: usize) {
    let h_i = h as isize;
    let [g0, g1, g2, _, _] = GAUSS5;
    let n = w * 3;
    let level = Level::new();
    dispatch!(level, _simd => {
    for y in 0..h {
        let row = y * w;
        blur_h_row(&buf[row..row + w], &mut tmp[row..row + w]);
    }
    for y in 0..h {
        let yi = y as isize;
        let r0 = (yi - 2).clamp(0, h_i - 1) as usize * w;
        let r1 = (yi - 1).clamp(0, h_i - 1) as usize * w;
        let r2 = y * w;
        let r3 = (yi + 1).clamp(0, h_i - 1) as usize * w;
        let r4 = (yi + 2).clamp(0, h_i - 1) as usize * w;
        let s0 = tmp[r0..r0 + w].as_flattened();
        let s1 = tmp[r1..r1 + w].as_flattened();
        let s2 = tmp[r2..r2 + w].as_flattened();
        let s3 = tmp[r3..r3 + w].as_flattened();
        let s4 = tmp[r4..r4 + w].as_flattened();
        let drow = buf[r2..r2 + w].as_flattened_mut();
        for i in 0..n {
            drow[i] = (s0[i] + s4[i]) * g0 + (s1[i] + s3[i]) * g1 + s2[i] * g2;
        }
    }
    });
}

#[inline]
fn sample_bilinear(buf: &[[f32; 3]], w: usize, h: usize, u: f32, v: f32) -> [f32; 3] {
    let fx = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let x0 = fx as usize;
    let y0 = fy as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let r0 = y0 * w;
    let r1 = y1 * w;
    let c00 = buf[r0 + x0];
    let c10 = buf[r0 + x1];
    let c01 = buf[r1 + x0];
    let c11 = buf[r1 + x1];
    let otx = 1.0 - tx;
    let oty = 1.0 - ty;
    let w00 = otx * oty;
    let w10 = tx * oty;
    let w01 = otx * ty;
    let w11 = tx * ty;
    [
        c00[0] * w00 + c10[0] * w10 + c01[0] * w01 + c11[0] * w11,
        c00[1] * w00 + c10[1] * w10 + c01[1] * w01 + c11[1] * w11,
        c00[2] * w00 + c10[2] * w10 + c01[2] * w01 + c11[2] * w11,
    ]
}
