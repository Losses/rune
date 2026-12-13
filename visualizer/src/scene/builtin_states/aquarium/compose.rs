//! SIMD-accelerated, row-parallel water/light compositor (with fused bottom-up
//! `CpuSurface` packing) and SIMD-accelerated parallel underwater surface sky rasterizer.

use std::f32::consts::TAU;
use std::f64::consts::{PI as PI_F64, TAU as TAU_F64};
use std::sync::OnceLock;

use fearless_simd::{Level, Simd, dispatch, prelude::*};

use crate::scene::builtin_states::parallel::ThreadPool;
use crate::scene::rv::CpuSurface;

use super::core::{pk, unpk};

const SIN_LUT_BITS: usize = 11;
const SIN_LUT_LEN: usize = 1 << SIN_LUT_BITS;
const SIN_LUT_MASK: usize = SIN_LUT_LEN - 1;
const SIN_LUT_SCALE: f32 = SIN_LUT_LEN as f32 / TAU;
const SIN_LUT_SCALE_F64: f64 = SIN_LUT_LEN as f64 / TAU_F64;

fn sin_lut() -> &'static [f32; SIN_LUT_LEN] {
    static LUT: OnceLock<[f32; SIN_LUT_LEN]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f32; SIN_LUT_LEN];
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = ((i as f64 / SIN_LUT_LEN as f64) * TAU_F64).sin() as f32;
        }
        t
    })
}

/// 2048-entry f64 sine LUT (length + 1 for branchless linear interpolation) for
/// procedural swaying plants.
fn sin_lut_f64() -> &'static [f64; SIN_LUT_LEN + 1] {
    static LUT: OnceLock<[f64; SIN_LUT_LEN + 1]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f64; SIN_LUT_LEN + 1];
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = ((i as f64 / SIN_LUT_LEN as f64) * TAU_F64).sin();
        }
        t
    })
}

#[inline(always)]
fn fast_sin(lut: &[f32; SIN_LUT_LEN], x: f32) -> f32 {
    let idx = (x * SIN_LUT_SCALE).floor() as i32 as usize;
    lut[idx & SIN_LUT_MASK]
}

/// Fast linearly-interpolated `sin(x)` for procedural flora (`< 1.2e-6` error).
#[inline(always)]
pub fn fast_sin_f64(x: f64) -> f64 {
    let lut = sin_lut_f64();
    let scaled = x * SIN_LUT_SCALE_F64;
    let fl = scaled.floor();
    let frac = scaled - fl;
    let idx = (fl as i64 as usize) & SIN_LUT_MASK;
    let a = lut[idx];
    a + (lut[idx + 1] - a) * frac
}

/// Fast linearly-interpolated `(sin(x), cos(x))` pair for procedural flora.
#[inline(always)]
pub fn fast_sin_cos_f64(x: f64) -> (f64, f64) {
    let lut = sin_lut_f64();
    let scaled = x * SIN_LUT_SCALE_F64;
    let fl = scaled.floor();
    let frac = scaled - fl;
    let idx = (fl as i64 as usize) & SIN_LUT_MASK;
    let s0 = lut[idx];
    let s = s0 + (lut[idx + 1] - s0) * frac;
    let c_idx = (idx + (SIN_LUT_LEN >> 2)) & SIN_LUT_MASK;
    let c0 = lut[c_idx];
    let c = c0 + (lut[c_idx + 1] - c0) * frac;
    (s, c)
}

const KELP_LUT_LEN: usize = 256;

/// Fast linearly-interpolated `sin(PI * u.powf(0.65))` for kelp frond width.
#[inline(always)]
pub fn kelp_width_sin_f64(u: f64) -> f64 {
    static LUT: OnceLock<[f64; KELP_LUT_LEN + 1]> = OnceLock::new();
    let lut = LUT.get_or_init(|| {
        let mut t = [0.0f64; KELP_LUT_LEN + 1];
        for (i, slot) in t.iter_mut().enumerate() {
            let uu = (i as f64 / KELP_LUT_LEN as f64).min(1.0);
            *slot = (PI_F64 * uu.powf(0.65)).sin();
        }
        t
    });
    let scaled = u.clamp(0.0, 1.0) * KELP_LUT_LEN as f64;
    let idx = (scaled as usize).min(KELP_LUT_LEN - 1);
    let frac = scaled - idx as f64;
    let a = lut[idx];
    a + (lut[idx + 1] - a) * frac
}

/// Per-worker reusable row scratch buffers for [`compose_to_surface`].
#[derive(Default)]
pub struct ComposeRowScratch {
    lrow_r: Vec<f32>,
    lrow_g: Vec<f32>,
    lrow_b: Vec<f32>,
    lr: Vec<f32>,
    lg: Vec<f32>,
    lb: Vec<f32>,
    rv: Vec<f32>,
    row_r: Vec<f32>,
    row_g: Vec<f32>,
    row_b: Vec<f32>,
}

impl ComposeRowScratch {
    pub fn ensure(&mut self, w: usize, lw: usize) {
        if self.lrow_r.len() != lw {
            self.lrow_r.resize(lw, 0.0);
            self.lrow_g.resize(lw, 0.0);
            self.lrow_b.resize(lw, 0.0);
        }
        if self.lr.len() != w {
            self.lr.resize(w, 0.0);
            self.lg.resize(w, 0.0);
            self.lb.resize(w, 0.0);
            self.rv.resize(w, 0.0);
            self.row_r.resize(w, 0.0);
            self.row_g.resize(w, 0.0);
            self.row_b.resize(w, 0.0);
        }
    }
}

/// Immutable per-frame inputs to [`compose_to_surface`].
pub struct ComposeInputs<'a> {
    pub w: usize,
    pub h: usize,
    pub lw: usize,
    pub lh: usize,
    pub lm_has_light: bool,
    pub lm_row_x0: &'a [usize],
    pub lm_row_x1: &'a [usize],
    pub lm_r: &'a [f32],
    pub lm_g: &'a [f32],
    pub lm_b: &'a [f32],
    pub lx0: &'a [usize],
    pub lwx: &'a [f32],
    pub col: &'a [u32],
    pub fog: &'a [u8],
    pub lit: &'a [u8],
    pub fgm: &'a [u8],
    pub g_top: &'a [i16],
    pub c_sun: &'a [f32],
    pub c_tint_r: &'a [f32],
    pub c_tint_g: &'a [f32],
    pub c_tint_b: &'a [f32],
    pub row_water: &'a [f32],
    pub row_amb: &'a [f32],
    pub row_ray: &'a [f32],
    pub row_caus: &'a [f32],
    pub ray_tex: &'a [f32],
    pub caus: &'a [f32],
    pub vig: &'a [f32],
    pub bayer_rows: &'a [Vec<f32>; 4],
    pub sun_n: [f32; 3],
    pub slant: f32,
    pub o1: i32,
    pub o2: i32,
    pub o3: i32,
    pub c1y: i32,
    pub c2y: i32,
    pub t_a: i32,
    pub t_b: i32,
    pub cam_g: i32,
    pub cam_f: i32,
    pub cam4: f32,
    pub cam7: f32,
    pub qual: f32,
    pub abs_k: f32,
    pub bloom: f32,
    pub lk: f32,
    pub ck: f32,
}

#[inline(always)]
fn interp_lrow_simd<S: Simd>(simd: S, r0: &[f32], r1: &[f32], out: &mut [f32], wy: f32) {
    let n = S::f32s::LEN;
    let len = out.len();
    let vwy = S::f32s::splat(simd, wy);
    if len >= n {
        let mut x = 0;
        loop {
            let i = x.min(len - n);
            let a = S::f32s::from_slice(simd, &r0[i..i + n]);
            let b = S::f32s::from_slice(simd, &r1[i..i + n]);
            (a + (b - a) * vwy).store_slice(&mut out[i..i + n]);
            if i + n >= len {
                break;
            }
            x += n;
        }
    } else {
        for i in 0..len {
            out[i] = r0[i] + (r1[i] - r0[i]) * wy;
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn water_and_light_simd<S: Simd>(
    simd: S,
    w: usize,
    has_light: bool,
    has_ray: bool,
    wr: f32,
    wg: f32,
    wb: f32,
    ray: f32,
    sun_n: [f32; 3],
    abs_k: f32,
    lk: f32,
    rtex1: &[f32],
    rtex2: &[f32],
    rtex3: &[f32],
    c_sun: &[f32],
    c_tint_r: &[f32],
    c_tint_g: &[f32],
    c_tint_b: &[f32],
    bay_row: &[f32],
    lr: &mut [f32],
    lg: &mut [f32],
    lb: &mut [f32],
    rv: &mut [f32],
    row_r: &mut [f32],
    row_g: &mut [f32],
    row_b: &mut [f32],
) {
    let n = S::f32s::LEN;
    debug_assert!(w >= n);
    let v = |x: f32| S::f32s::splat(simd, x);
    let v_wr = v(wr);
    let v_wg = v(wg);
    let v_wb = v(wb);
    let v_one = v(1.0);
    let v_c0016 = v(0.0016);
    let v_half = v(0.5);
    let v_140 = v(140.0);
    let v_09 = v(0.9);
    let v_0064 = v(0.0064);
    let v_absk = v(abs_k);
    let v_lk = v(lk);
    let v_ray = v(ray);
    let v_14 = v(14.0);
    let v_inv14 = v(1.0 / 14.0);
    let v_055 = v(0.55);
    let v_030 = v(0.3);
    let v_020 = v(0.2);
    let v_sr = v(255.0 * sun_n[0] * 0.55);
    let v_sg = v(255.0 * sun_n[1] * 0.55);
    let v_sb = v(255.0 * sun_n[2] * 0.55);

    // When SIMD width is a multiple of 4 (SSE/NEON/AVX2/AVX-512), the 4-periodic
    // Bayer row repeats identically at every `x = k * n`, so load it once.
    let bay_periodic = n >= 4 && (n & 3) == 0;
    let v_bay_const = if bay_periodic {
        S::f32s::from_slice(simd, &bay_row[0..n])
    } else {
        v_one
    };

    let mut x = 0;
    while x + n <= w {
        let tr = S::f32s::from_slice(simd, &c_tint_r[x..x + n]);
        let tg = S::f32s::from_slice(simd, &c_tint_g[x..x + n]);
        let tb = S::f32s::from_slice(simd, &c_tint_b[x..x + n]);

        let (pr, pg, pb) = if has_ray {
            let rv_raw = S::f32s::from_slice(simd, &rtex1[x..x + n]) * v_055
                + S::f32s::from_slice(simd, &rtex2[x..x + n]) * v_030
                + S::f32s::from_slice(simd, &rtex3[x..x + n]) * v_020;
            let bay = if bay_periodic {
                v_bay_const
            } else {
                S::f32s::from_slice(simd, &bay_row[x..x + n])
            };
            let sun = S::f32s::from_slice(simd, &c_sun[x..x + n]);
            let rv_q = (rv_raw * rv_raw * v_14 + bay).floor() * v_inv14 * v_ray * sun;
            rv_q.store_slice(&mut rv[x..x + n]);
            (
                v_wr * tr + rv_q * v_sr,
                v_wg * tg + rv_q * v_sg,
                v_wb * tb + rv_q * v_sb,
            )
        } else {
            (v_wr * tr, v_wg * tg, v_wb * tb)
        };

        if has_light {
            let mut r = S::f32s::from_slice(simd, &lr[x..x + n]);
            let mut g = S::f32s::from_slice(simd, &lg[x..x + n]);
            let mut b = S::f32s::from_slice(simd, &lb[x..x + n]);
            let mask_tc = (r + g + b).simd_gt(v_one);
            r = mask_tc.select(r / (v_one + r * v_c0016), r);
            g = mask_tc.select(g / (v_one + g * v_c0016), g);
            b = mask_tc.select(b / (v_one + b * v_c0016), b);
            r.store_slice(&mut lr[x..x + n]);
            g.store_slice(&mut lg[x..x + n]);
            b.store_slice(&mut lb[x..x + n]);

            let lv = r.max(g).max(b);
            let mask_lv = lv.simd_gt(v_half);
            let att = lv.simd_gt(v_140).select(v_09, lv * v_0064);
            let ab_w = mask_lv.select(v_one - att * v_absk, v_one);

            (pr * ab_w + r * v_lk)
                .max(pr)
                .store_slice(&mut row_r[x..x + n]);
            (pg * ab_w + g * v_lk)
                .max(pg)
                .store_slice(&mut row_g[x..x + n]);
            (pb * ab_w + b * v_lk)
                .max(pb)
                .store_slice(&mut row_b[x..x + n]);
        } else {
            pr.store_slice(&mut row_r[x..x + n]);
            pg.store_slice(&mut row_g[x..x + n]);
            pb.store_slice(&mut row_b[x..x + n]);
        }
        x += n;
    }

    let sr_k = 255.0 * sun_n[0] * 0.55;
    let sg_k = 255.0 * sun_n[1] * 0.55;
    let sb_k = 255.0 * sun_n[2] * 0.55;
    let inv14 = 1.0f32 / 14.0f32;
    while x < w {
        let tr = c_tint_r[x];
        let tg = c_tint_g[x];
        let tb = c_tint_b[x];
        let (pr, pg, pb) = if has_ray {
            let rv_raw = rtex1[x] * 0.55 + rtex2[x] * 0.3 + rtex3[x] * 0.2;
            let rv_q = (rv_raw * rv_raw * 14.0 + bay_row[x]).floor() * inv14 * ray * c_sun[x];
            rv[x] = rv_q;
            (
                wr * tr + rv_q * sr_k,
                wg * tg + rv_q * sg_k,
                wb * tb + rv_q * sb_k,
            )
        } else {
            (wr * tr, wg * tg, wb * tb)
        };
        if has_light {
            let mut r = lr[x];
            let mut g = lg[x];
            let mut b = lb[x];
            if r + g + b > 1.0 {
                r /= 1.0 + r * 0.0016;
                g /= 1.0 + g * 0.0016;
                b /= 1.0 + b * 0.0016;
            }
            lr[x] = r;
            lg[x] = g;
            lb[x] = b;
            let lv = r.max(g).max(b);
            let ab_w = if lv > 0.5 {
                1.0 - (if lv > 140.0 { 0.9 } else { lv * 0.0064 }) * abs_k
            } else {
                1.0
            };
            row_r[x] = (pr * ab_w + r * lk).max(pr);
            row_g[x] = (pg * ab_w + g * lk).max(pg);
            row_b[x] = (pb * ab_w + b * lk).max(pb);
        } else {
            row_r[x] = pr;
            row_g[x] = pg;
            row_b[x] = pb;
        }
        x += 1;
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn finish_and_pack_simd<S: Simd>(
    simd: S,
    w: usize,
    has_light: bool,
    bloom: f32,
    vy_vig: f32,
    vig_x: &[f32],
    bay_row: &[f32],
    lr: &[f32],
    lg: &[f32],
    lb: &[f32],
    row_r: &[f32],
    row_g: &[f32],
    row_b: &[f32],
    dst_row: &mut [u8],
) {
    let n = S::f32s::LEN;
    let v = |x: f32| S::f32s::splat(simd, x);
    let v_bloom = v(bloom);
    let v_vy = v(vy_vig);
    let v_half = v(0.5);
    let v_five = v(5.0);
    let v_zero = v(0.0);
    let v_255 = v(255.0);
    let v_alpha = S::u32s::splat(simd, 0xFF00_0000);

    let bay_periodic = n >= 4 && (n & 3) == 0;
    let v_dither_const = if bay_periodic {
        (S::f32s::from_slice(simd, &bay_row[0..n]) - v_half) * v_five
    } else {
        v_zero
    };

    let mut tmp = [0u32; 16];
    let mut x = 0;
    while x + n <= w {
        let vx = S::f32s::from_slice(simd, &vig_x[x..x + n]) * v_vy;
        let dither = if bay_periodic {
            v_dither_const
        } else {
            (S::f32s::from_slice(simd, &bay_row[x..x + n]) - v_half) * v_five
        };
        let mut r = S::f32s::from_slice(simd, &row_r[x..x + n]);
        let mut g = S::f32s::from_slice(simd, &row_g[x..x + n]);
        let mut b = S::f32s::from_slice(simd, &row_b[x..x + n]);
        if has_light {
            r += S::f32s::from_slice(simd, &lr[x..x + n]) * v_bloom;
            g += S::f32s::from_slice(simd, &lg[x..x + n]) * v_bloom;
            b += S::f32s::from_slice(simd, &lb[x..x + n]) * v_bloom;
        }
        let ru: S::u32s = (r * vx + dither).max(v_zero).min(v_255).to_int();
        let gu: S::u32s = (g * vx + dither).max(v_zero).min(v_255).to_int();
        let bu: S::u32s = (b * vx + dither).max(v_zero).min(v_255).to_int();
        let packed = ru | (gu << 8) | (bu << 16) | v_alpha;
        packed.store_slice(&mut tmp[..n]);
        let dst_slice = &mut dst_row[x * 4..(x + n) * 4];
        for (k, &px) in tmp[..n].iter().enumerate() {
            dst_slice[k * 4..k * 4 + 4].copy_from_slice(&px.to_le_bytes());
        }
        x += n;
    }
    while x < w {
        let vx = vig_x[x] * vy_vig;
        let dither = (bay_row[x] - 0.5) * 5.0;
        let mut r = row_r[x];
        let mut g = row_g[x];
        let mut b = row_b[x];
        if has_light {
            r += lr[x] * bloom;
            g += lg[x] * bloom;
            b += lb[x] * bloom;
        }
        let o = x * 4;
        dst_row[o] = (r * vx + dither).clamp(0.0, 255.0) as u8;
        dst_row[o + 1] = (g * vx + dither).clamp(0.0, 255.0) as u8;
        dst_row[o + 2] = (b * vx + dither).clamp(0.0, 255.0) as u8;
        dst_row[o + 3] = 255;
        x += 1;
    }
}

#[inline(always)]
fn compose_one_row<S: Simd>(
    simd: S,
    inp: &ComposeInputs<'_>,
    y: usize,
    sc: &mut ComposeRowScratch,
    dst_row: &mut [u8],
) {
    let w = inp.w;
    let lw = inp.lw;
    let ro = y * w;

    let fy = (y as f32 + 0.5) * 0.5 - 0.5 + 1.0;
    let ly = (fy.floor().max(0.0) as usize).min(inp.lh.saturating_sub(2));
    let has_light = inp.lm_has_light
        && inp.lm_row_x0[ly].min(inp.lm_row_x0[ly + 1])
            <= inp.lm_row_x1[ly].max(inp.lm_row_x1[ly + 1]);

    if has_light {
        let wy = fy - ly as f32;
        let r0 = ly * lw;
        let r1 = r0 + lw;
        interp_lrow_simd(
            simd,
            &inp.lm_r[r0..r0 + lw],
            &inp.lm_r[r1..r1 + lw],
            &mut sc.lrow_r,
            wy,
        );
        interp_lrow_simd(
            simd,
            &inp.lm_g[r0..r0 + lw],
            &inp.lm_g[r1..r1 + lw],
            &mut sc.lrow_g,
            wy,
        );
        interp_lrow_simd(
            simd,
            &inp.lm_b[r0..r0 + lw],
            &inp.lm_b[r1..r1 + lw],
            &mut sc.lrow_b,
            wy,
        );

        let lrow_r = &sc.lrow_r;
        let lrow_g = &sc.lrow_g;
        let lrow_b = &sc.lrow_b;
        let mut x = 0;
        let mut k = 0;
        while x + 1 < w && k + 2 < lw {
            let r0v = lrow_r[k];
            let r1v = lrow_r[k + 1];
            let r2v = lrow_r[k + 2];
            sc.lr[x] = r0v + (r1v - r0v) * 0.75;
            sc.lr[x + 1] = r1v + (r2v - r1v) * 0.25;

            let g0v = lrow_g[k];
            let g1v = lrow_g[k + 1];
            let g2v = lrow_g[k + 2];
            sc.lg[x] = g0v + (g1v - g0v) * 0.75;
            sc.lg[x + 1] = g1v + (g2v - g1v) * 0.25;

            let b0v = lrow_b[k];
            let b1v = lrow_b[k + 1];
            let b2v = lrow_b[k + 2];
            sc.lb[x] = b0v + (b1v - b0v) * 0.75;
            sc.lb[x + 1] = b1v + (b2v - b1v) * 0.25;

            x += 2;
            k += 1;
        }
        while x < w {
            let li = inp.lx0[x];
            let wxl = inp.lwx[x];
            let r0v = lrow_r[li];
            let g0v = lrow_g[li];
            let b0v = lrow_b[li];
            sc.lr[x] = r0v + (lrow_r[li + 1] - r0v) * wxl;
            sc.lg[x] = g0v + (lrow_g[li + 1] - g0v) * wxl;
            sc.lb[x] = b0v + (lrow_b[li + 1] - b0v) * wxl;
            x += 1;
        }
    }

    let wr = inp.row_water[y * 3];
    let wg = inp.row_water[y * 3 + 1];
    let wb = inp.row_water[y * 3 + 2];
    let ar = inp.row_amb[y * 3];
    let ag = inp.row_amb[y * 3 + 1];
    let ab = inp.row_amb[y * 3 + 2];
    let ray = inp.row_ray[y];
    let has_ray = ray > 0.01;
    let cs = if inp.qual > 0.0 { inp.row_caus[y] } else { 0.0 };
    let ys = (y as f32 * inp.slant) as i32;
    let ys13 = (ys as f32 * 1.3) as i32;

    let (rtex1, rtex2, rtex3) = if has_ray {
        let i1 = (ys.wrapping_add(inp.o1) as usize) & 1023;
        let i2 = (ys.wrapping_add(inp.o2) as usize) & 1023;
        let i3 = (ys13.wrapping_add(inp.o3) as usize) & 1023;
        (
            &inp.ray_tex[i1..i1 + w],
            &inp.ray_tex[i2..i2 + w],
            &inp.ray_tex[i3..i3 + w],
        )
    } else {
        (&inp.ray_tex[..w], &inp.ray_tex[..w], &inp.ray_tex[..w])
    };

    let bay_row = &inp.bayer_rows[y & 3];
    let fog_row = &inp.fog[ro..ro + w];
    let col_row = &inp.col[ro..ro + w];
    let lit_row = &inp.lit[ro..ro + w];
    let fgm_row = &inp.fgm[ro..ro + w];

    // Fast path for the pure emissive surface sky band (fog == 0 && lit == 255 across the row):
    // skips `water_and_light_simd` completely.
    let n = S::f32s::LEN;
    let v_108 = S::f32s::splat(simd, 1.08);
    let v_mask255 = S::u32s::splat(simd, 0xFF);
    if !has_light
        && fog_row[0] == 0
        && lit_row[0] == 255
        && fog_row.iter().all(|&f| f == 0)
        && lit_row.iter().all(|&l| l == 255)
    {
        let mut x = 0usize;
        while x + n <= w {
            let packed = S::u32s::from_slice(simd, &col_row[x..x + n]);
            let rf_c = (packed & v_mask255).to_float::<S::f32s>();
            let gf_c = ((packed >> 8) & v_mask255).to_float::<S::f32s>();
            let bf_c = ((packed >> 16) & v_mask255).to_float::<S::f32s>();
            (rf_c * v_108).store_slice(&mut sc.row_r[x..x + n]);
            (gf_c * v_108).store_slice(&mut sc.row_g[x..x + n]);
            (bf_c * v_108).store_slice(&mut sc.row_b[x..x + n]);
            x += n;
        }
        while x < w {
            let (cr, cg, cb) = unpk(col_row[x]);
            sc.row_r[x] = f32::from(cr) * 1.08;
            sc.row_g[x] = f32::from(cg) * 1.08;
            sc.row_b[x] = f32::from(cb) * 1.08;
            x += 1;
        }
        finish_and_pack_simd(
            simd,
            w,
            has_light,
            inp.bloom,
            inp.vig[w + y],
            &inp.vig[..w],
            bay_row,
            &sc.lr,
            &sc.lg,
            &sc.lb,
            &sc.row_r,
            &sc.row_g,
            &sc.row_b,
            dst_row,
        );
        return;
    }

    water_and_light_simd(
        simd,
        w,
        has_light,
        has_ray,
        wr,
        wg,
        wb,
        ray,
        inp.sun_n,
        inp.abs_k,
        inp.lk,
        rtex1,
        rtex2,
        rtex3,
        inp.c_sun,
        inp.c_tint_r,
        inp.c_tint_g,
        inp.c_tint_b,
        bay_row,
        &mut sc.lr,
        &mut sc.lg,
        &mut sc.lb,
        &mut sc.rv,
        &mut sc.row_r,
        &mut sc.row_g,
        &mut sc.row_b,
    );

    // Solid / fogged pixels: branchless chunk classification for pure water (fog == 255)
    // and full-SIMD solid unlit chunks without caustics (fog < 255, lit == 0).
    let has_caus = cs > 0.02;
    let s_n = inp.sun_n;
    let caus = inp.caus;
    let inv255 = 1.0f32 / 255.0f32;
    let yi = y as i32;
    let y2 = (y * 2) as i32;
    let y145 = (y as f32 * 1.45) as i32;

    let v_ar = S::f32s::splat(simd, ar);
    let v_ag = S::f32s::splat(simd, ag);
    let v_ab = S::f32s::splat(simd, ab);
    let v_sn0 = S::f32s::splat(simd, s_n[0]);
    let v_sn1 = S::f32s::splat(simd, s_n[1]);
    let v_sn2 = S::f32s::splat(simd, s_n[2]);
    let v_11 = S::f32s::splat(simd, 1.1);
    let v_200 = S::f32s::splat(simd, 200.0);
    let v_004 = S::f32s::splat(simd, 0.004);
    let v_inv255 = S::f32s::splat(simd, inv255);
    let v_03 = S::f32s::splat(simd, 0.3);
    let v_one = S::f32s::splat(simd, 1.0);
    let mut fog_f_buf = [0.0f32; 16];

    let mut x = 0usize;
    while x + n <= w {
        let mut min_f = 255u8;
        let mut max_f = 0u8;
        let mut l_or = 0u8;
        for k in 0..n {
            let f = fog_row[x + k];
            min_f = min_f.min(f);
            max_f = max_f.max(f);
            l_or |= lit_row[x + k];
        }
        if min_f == 255 {
            x += n;
            continue;
        }
        if max_f < 255 && l_or == 0 && (!has_caus || min_f >= 200) {
            for k in 0..n {
                fog_f_buf[k] = f32::from(fog_row[x + k]);
            }
            let packed = S::u32s::from_slice(simd, &col_row[x..x + n]);
            let rf_c = (packed & v_mask255).to_float::<S::f32s>();
            let gf_c = ((packed >> 8) & v_mask255).to_float::<S::f32s>();
            let bf_c = ((packed >> 16) & v_mask255).to_float::<S::f32s>();
            let sun = S::f32s::from_slice(simd, &inp.c_sun[x..x + n]);
            let (mut kr, mut kg, mut kb) = if has_ray {
                let ray_caus = S::f32s::from_slice(simd, &sc.rv[x..x + n]) * v_11;
                (
                    v_ar * sun + ray_caus * v_sn0 * sun,
                    v_ag * sun + ray_caus * v_sn1 * sun,
                    v_ab * sun + ray_caus * v_sn2 * sun,
                )
            } else {
                (v_ar * sun, v_ag * sun, v_ab * sun)
            };
            if has_light {
                kr += S::f32s::from_slice(simd, &sc.lr[x..x + n]).min(v_200) * v_004;
                kg += S::f32s::from_slice(simd, &sc.lg[x..x + n]).min(v_200) * v_004;
                kb += S::f32s::from_slice(simd, &sc.lb[x..x + n]).min(v_200) * v_004;
            }
            let ff = S::f32s::from_slice(simd, &fog_f_buf[..n]) * v_inv255;
            let mt = v_03 + ff * v_03;
            let tr = S::f32s::from_slice(simd, &inp.c_tint_r[x..x + n]);
            let tg = S::f32s::from_slice(simd, &inp.c_tint_g[x..x + n]);
            let tb = S::f32s::from_slice(simd, &inp.c_tint_b[x..x + n]);
            let sr = rf_c * kr * (v_one + (tr - v_one) * mt);
            let sg = gf_c * kg * (v_one + (tg - v_one) * mt);
            let sb = bf_c * kb * (v_one + (tb - v_one) * mt);
            let wr_v = S::f32s::from_slice(simd, &sc.row_r[x..x + n]);
            let wg_v = S::f32s::from_slice(simd, &sc.row_g[x..x + n]);
            let wb_v = S::f32s::from_slice(simd, &sc.row_b[x..x + n]);
            (sr + (wr_v - sr) * ff).store_slice(&mut sc.row_r[x..x + n]);
            (sg + (wg_v - sg) * ff).store_slice(&mut sc.row_g[x..x + n]);
            (sb + (wb_v - sb) * ff).store_slice(&mut sc.row_b[x..x + n]);
            x += n;
            continue;
        }
        let end = x + n;
        while x < end {
            let f = fog_row[x];
            if f != 255 {
                shade_solid_px(
                    x, f, col_row[x], lit_row[x], fgm_row[x], yi, y2, y145, has_caus, cs, has_ray,
                    has_light, ar, ag, ab, s_n, inv255, inp, caus, sc,
                );
            }
            x += 1;
        }
    }
    while x < w {
        let f = fog_row[x];
        if f != 255 {
            shade_solid_px(
                x, f, col_row[x], lit_row[x], fgm_row[x], yi, y2, y145, has_caus, cs, has_ray,
                has_light, ar, ag, ab, s_n, inv255, inp, caus, sc,
            );
        }
        x += 1;
    }

    finish_and_pack_simd(
        simd,
        w,
        has_light,
        inp.bloom,
        inp.vig[w + y],
        &inp.vig[..w],
        bay_row,
        &sc.lr,
        &sc.lg,
        &sc.lb,
        &sc.row_r,
        &sc.row_g,
        &sc.row_b,
        dst_row,
    );
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn shade_solid_px(
    x: usize,
    f: u8,
    packed_col: u32,
    lit_u8: u8,
    fgm_u8: u8,
    yi: i32,
    y2: i32,
    y145: i32,
    has_caus: bool,
    cs: f32,
    has_ray: bool,
    has_light: bool,
    ar: f32,
    ag: f32,
    ab: f32,
    s_n: [f32; 3],
    inv255: f32,
    inp: &ComposeInputs<'_>,
    caus: &[f32],
    sc: &mut ComposeRowScratch,
) {
    let (cr, cg, cb) = unpk(packed_col);
    let rf_c = f32::from(cr);
    let gf_c = f32::from(cg);
    let bf_c = f32::from(cb);

    // Fully emissive pixels (including the entire surface sky band) bypass
    // ambient, caustics, tint, and point lights completely.
    if lit_u8 == 255 {
        let sr = rf_c * 1.08;
        let sg = gf_c * 1.08;
        let sb = bf_c * 1.08;
        if f == 0 {
            sc.row_r[x] = sr;
            sc.row_g[x] = sg;
            sc.row_b[x] = sb;
        } else {
            let ff = f32::from(f) * inv255;
            sc.row_r[x] = sr + (sc.row_r[x] - sr) * ff;
            sc.row_g[x] = sg + (sc.row_g[x] - sg) * ff;
            sc.row_b[x] = sb + (sc.row_b[x] - sb) * ff;
        }
        return;
    }

    let sun = inp.c_sun[x];
    let rv = if has_ray { sc.rv[x] } else { 0.0 };

    let mut cv = 0.0f32;
    if has_caus && f < 200 {
        let is_f = fgm_u8 != 0;
        let (wx, vy_c, fade) = if is_f {
            (x as i32 + inp.cam_f, yi, 0.55f32)
        } else if f >= 140 {
            (((x as f32 + inp.cam4) * 2.0) as i32, y2, 0.35f32)
        } else if f >= 70 {
            (((x as f32 + inp.cam7) * 1.45) as i32, y145, 0.6f32)
        } else {
            let gt = i32::from(inp.g_top[x]);
            let dn = yi - gt;
            if dn >= 0 {
                let fd = if dn < 14 {
                    1.0 - (dn as f32) * (1.0 / 14.0)
                } else {
                    0.0
                };
                (
                    x as i32 + inp.cam_g,
                    ((dn as f32) * 1.5 + gt as f32) as i32,
                    fd,
                )
            } else {
                (x as i32 + inp.cam_g, yi, 1.0f32)
            }
        };
        if fade > 0.0 {
            let c_a =
                caus[((((vy_c + inp.c1y) as usize) & 63) << 6) | (((wx + inp.t_a) as usize) & 63)];
            let c_b = caus[(((((vy_c as f32 * 0.9) as i32 + inp.c2y) as usize) & 63) << 6)
                | ((((wx as f32 * 0.9) as i32 - inp.t_b) as usize) & 63)]
                + 0.15;
            let cm = c_a.min(c_b);
            if cm > 0.45 {
                cv = cm * cs * sun * inp.ck * fade;
            }
        }
    }

    let ray_caus = rv * 1.1 + cv * 1.6;
    let (lr_k, lg_k, lb_k) = if has_light {
        (
            sc.lr[x].min(200.0) * 0.004,
            sc.lg[x].min(200.0) * 0.004,
            sc.lb[x].min(200.0) * 0.004,
        )
    } else {
        (0.0, 0.0, 0.0)
    };
    let kr = (ar * sun + ray_caus * s_n[0] * sun) + lr_k;
    let kg = (ag * sun + ray_caus * s_n[1] * sun) + lg_k;
    let kb = (ab * sun + ray_caus * s_n[2] * sun) + lb_k;
    let ff = f32::from(f) * inv255;
    let mt = 0.3 + ff * 0.3;
    let mut sr = rf_c * kr * (1.0 + (inp.c_tint_r[x] - 1.0) * mt);
    let mut sg = gf_c * kg * (1.0 + (inp.c_tint_g[x] - 1.0) * mt);
    let mut sb = bf_c * kb * (1.0 + (inp.c_tint_b[x] - 1.0) * mt);
    if lit_u8 != 0 {
        let l = f32::from(lit_u8) * inv255;
        sr += (rf_c * 1.08 - sr) * l;
        sg += (gf_c * 1.08 - sg) * l;
        sb += (bf_c * 1.08 - sb) * l;
    }
    if f == 0 {
        sc.row_r[x] = sr;
        sc.row_g[x] = sg;
        sc.row_b[x] = sb;
    } else {
        sc.row_r[x] = sr + (sc.row_r[x] - sr) * ff;
        sc.row_g[x] = sg + (sc.row_g[x] - sg) * ff;
        sc.row_b[x] = sb + (sc.row_b[x] - sb) * ff;
    }
}

/// Compose the full frame and pack directly into a bottom-up opaque `CpuSurface`.
pub fn compose_to_surface(
    inp: &ComposeInputs<'_>,
    workers: &mut Vec<ComposeRowScratch>,
    level: Level,
    pool: &ThreadPool,
) -> CpuSurface {
    let w = inp.w;
    let h = inp.h;
    let mut rgba = vec![0u8; w * h * 4];
    if w == 0 || h == 0 {
        return CpuSurface {
            width: w as u32,
            height: h as u32,
            rgba,
        };
    }

    let (bands, chunk) = pool.row_bands(h);
    if workers.len() < bands {
        workers.resize_with(bands, ComposeRowScratch::default);
    }
    for sc in workers.iter_mut().take(bands) {
        sc.ensure(w, inp.lw);
    }

    // Band `k` writes bottom-up destination rows `dst_y in y0..y1`, reading
    // top-down source rows `src_y = h - 1 - dst_y`.
    let stride = chunk * w * 4;
    let mut work: Vec<(&mut ComposeRowScratch, &mut [u8])> = workers[..bands]
        .iter_mut()
        .zip(rgba.chunks_mut(stride))
        .collect();

    pool.par_rows(&mut work, h, |_, (sc, dst_band), y0, y1| {
        dispatch!(level, simd => {
            for dst_y in y0..y1 {
                let src_y = h - 1 - dst_y;
                let row_off = (dst_y - y0) * w * 4;
                compose_one_row(simd, inp, src_y, sc, &mut dst_band[row_off..row_off + w * 4]);
            }
        });
    });

    CpuSurface {
        width: w as u32,
        height: h as u32,
        rgba,
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn draw_sky_row_simd<S: Simd>(
    simd: S,
    w: usize,
    half_w: f32,
    ku: f32,
    cu: f32,
    v0: f32,
    t09: f32,
    t11: f32,
    t60: f32,
    t40: f32,
    t45_23: f32,
    t30_41: f32,
    p45: f32,
    kb_p: f32,
    fade04: f32,
    br: f32,
    bg: f32,
    bb: f32,
    f_step: u8,
    f_zero: u8,
    lut: &[f32; SIN_LUT_LEN],
    caus: &[f32],
    bay_row: &[f32],
    c_tint_r: &[f32],
    c_tint_g: &[f32],
    c_tint_b: &[f32],
    c_row: &mut [u32],
    f_row: &mut [u8],
) {
    let n = S::f32s::LEN;
    let v = |x: f32| S::f32s::splat(simd, x);
    let v_br = v(br);
    let v_bg = v(bg);
    let v_bb = v(bb);
    let v_p45 = v(p45);
    let v_kb_p = v(kb_p);
    let v_085 = v(0.85);
    let v_022 = v(0.22);
    let v_060 = v(0.6);
    let v_034 = v(0.34);
    let v_one = v(1.0);
    let v_half = v(0.5);
    let v_zero = v(0.0);
    let v_fade04 = v(fade04);
    let v_245 = v(245.0);
    let v_255 = v(255.0);
    let v_alpha = S::u32s::splat(simd, 0xFF00_0000);

    let bay_periodic = n >= 4 && (n & 3) == 0;
    let v_bay_const = if bay_periodic {
        S::f32s::from_slice(simd, &bay_row[0..n]) * v_022
    } else {
        v_zero
    };

    let mut c1_buf = [0.0f32; 16];
    let mut c2_buf = [0.0f32; 16];
    let mut step_buf = [0.0f32; 16];
    let mut x = 0;

    while x + n <= w {
        for k in 0..n {
            let mut u = ((x + k) as f32 - half_w) * ku + cu;
            let vv = v0 + fast_sin(lut, u * 0.07 - t09) * 4.0;
            u += fast_sin(lut, vv * 0.09 + t11) * 6.0;
            let vy1 = ((vv + t60) as i32 as usize) & 63;
            let ux1 = ((u + t40) as i32 as usize) & 63;
            let vy2 = ((vv * 0.73 + t45_23) as i32 as usize) & 63;
            let ux2 = ((u * 0.73 + t30_41) as i32 as usize) & 63;
            c1_buf[k] = caus[(vy1 << 6) | ux1];
            c2_buf[k] = caus[(vy2 << 6) | ux2];
        }
        let c1 = S::f32s::from_slice(simd, &c1_buf[..n]);
        let c2 = S::f32s::from_slice(simd, &c2_buf[..n]);
        let val = c1.max(c2 * v_085) * v_p45 + v_kb_p;
        let bay = if bay_periodic {
            v_bay_const
        } else {
            S::f32s::from_slice(simd, &bay_row[x..x + n]) * v_022
        };
        let m_hi = val.simd_gt(v_060 + bay);
        let m_mid = val.simd_gt(v_034 + bay);
        let step = m_hi.select(v_one, m_mid.select(v_half, v_zero));
        let kk = step * v_fade04;

        let mut r0 = v_br * S::f32s::from_slice(simd, &c_tint_r[x..x + n]);
        let mut g0 = v_bg * S::f32s::from_slice(simd, &c_tint_g[x..x + n]);
        let mut b0 = v_bb * S::f32s::from_slice(simd, &c_tint_b[x..x + n]);
        let m0 = r0.max(g0).max(b0);
        let m_cap = m0.simd_gt(v_245);
        let sc = m_cap.select(v_245 / m0, v_one);
        r0 *= sc;
        g0 *= sc;
        b0 *= sc;

        let ru: S::u32s = (r0 + (v_255 - r0) * kk).max(v_zero).min(v_255).to_int();
        let gu: S::u32s = (g0 + (v_255 - g0) * kk).max(v_zero).min(v_255).to_int();
        let bu: S::u32s = (b0 + (v_255 - b0) * kk).max(v_zero).min(v_255).to_int();
        (ru | (gu << 8) | (bu << 16) | v_alpha).store_slice(&mut c_row[x..x + n]);

        step.store_slice(&mut step_buf[..n]);
        for k in 0..n {
            f_row[x + k] = if step_buf[k] > 0.0 { f_step } else { f_zero };
        }
        x += n;
    }

    while x < w {
        let mut u = (x as f32 - half_w) * ku + cu;
        let vv = v0 + fast_sin(lut, u * 0.07 - t09) * 4.0;
        u += fast_sin(lut, vv * 0.09 + t11) * 6.0;
        let vy1 = ((vv + t60) as i32 as usize) & 63;
        let ux1 = ((u + t40) as i32 as usize) & 63;
        let vy2 = ((vv * 0.73 + t45_23) as i32 as usize) & 63;
        let ux2 = ((u * 0.73 + t30_41) as i32 as usize) & 63;
        let c1 = caus[(vy1 << 6) | ux1];
        let c2 = caus[(vy2 << 6) | ux2];
        let val = c1.max(c2 * 0.85) * p45 + kb_p;
        let bay = bay_row[x] * 0.22;
        let step = if val > 0.6 + bay {
            1.0f32
        } else if val > 0.34 + bay {
            0.5f32
        } else {
            0.0f32
        };
        let kk = step * fade04;
        let mut r0 = br * c_tint_r[x];
        let mut g0 = bg * c_tint_g[x];
        let mut b0 = bb * c_tint_b[x];
        let m0 = r0.max(g0).max(b0);
        if m0 > 245.0 {
            let sc = 245.0 / m0;
            r0 *= sc;
            g0 *= sc;
            b0 *= sc;
        }
        c_row[x] = pk(
            (r0 + (255.0 - r0) * kk) as i32,
            (g0 + (255.0 - g0) * kk) as i32,
            (b0 + (255.0 - b0) * kk) as i32,
        );
        f_row[x] = if step > 0.0 { f_step } else { f_zero };
        x += 1;
    }
}

/// Fast SIMD row-parallel underwater surface sky pass using a 2048-entry sine LUT.
#[allow(clippy::too_many_arguments)]
pub fn draw_sky_parallel(
    w: usize,
    band_h: usize,
    top: [f32; 3],
    sun: [f32; 3],
    night: f32,
    kb: f32,
    t: f32,
    cam: f32,
    c_tint_r: &[f32],
    c_tint_g: &[f32],
    c_tint_b: &[f32],
    bayer_rows: &[Vec<f32>; 4],
    caus: &[f32],
    col: &mut [u32],
    fog: &mut [u8],
    lit: &mut [u8],
    level: Level,
    pool: &ThreadPool,
) {
    if w == 0 || band_h == 0 {
        return;
    }
    let lut = sin_lut();
    let inv_bh = 1.0f32 / band_h.max(1) as f32;
    let half_w = w as f32 * 0.5;
    let cu = cam * 0.24;
    let t09 = t * 0.9;
    let t11 = t * 1.1;
    let t60 = t * 6.0;
    let t40 = t * 4.0;
    let t45_23 = t * 4.5 + 23.0;
    let t30_41 = -t * 3.0 + 41.0;

    let (_, chunk) = pool.row_bands(band_h);
    let stride = chunk * w;
    let total = band_h * w;
    let mut work: Vec<(&mut [u32], &mut [u8], &mut [u8])> = col[..total]
        .chunks_mut(stride)
        .zip(fog[..total].chunks_mut(stride))
        .zip(lit[..total].chunks_mut(stride))
        .map(|((c, f), l)| (c, f, l))
        .collect();

    pool.par_rows(&mut work, band_h, |_, (c_band, f_band, l_band), y0, y1| {
        dispatch!(level, simd => {
            for y in y0..y1 {
                let p = y as f32 * inv_bh;
                let z = 1.0 / (1.0 - p * 0.6);
                let v0 = z * 115.0;
                let ku = 0.38 * z;
                let bright = (1.0 - p).powf(1.4) * (0.5 - night * 0.34);
                let m = 1.0 + bright * 0.9;
                let br = ((top[0] + (sun[0] - top[0]) * (bright * 0.25)) * m).min(255.0);
                let bg = (top[1] * m).min(255.0);
                let bb = (top[2] * m).min(255.0);
                let f_base = (255.0 * p.powf(1.6)).round().clamp(0.0, 255.0);
                let f_step = (f_base * 0.85).min(255.0) as u8;
                let f_zero = f_base as u8;
                let fade04 = (1.0 - p * 0.5) * (0.75 - night * 0.38) * 0.4;
                let p45 = 1.0 - p * 0.45;
                let kb_p = kb * (1.0 - p);

                let ro = (y - y0) * w;
                let c_row = &mut c_band[ro..ro + w];
                let f_row = &mut f_band[ro..ro + w];
                l_band[ro..ro + w].fill(255);

                draw_sky_row_simd(
                    simd,
                    w,
                    half_w,
                    ku,
                    cu,
                    v0,
                    t09,
                    t11,
                    t60,
                    t40,
                    t45_23,
                    t30_41,
                    p45,
                    kb_p,
                    fade04,
                    br,
                    bg,
                    bb,
                    f_step,
                    f_zero,
                    lut,
                    caus,
                    &bayer_rows[y & 3],
                    c_tint_r,
                    c_tint_g,
                    c_tint_b,
                    c_row,
                    f_row,
                );
            }
        });
    });
}
