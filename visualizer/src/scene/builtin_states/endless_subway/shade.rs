//! Software fragment shaders for Endless Subway (`common`, `scene_fs`,
//! `sky_fs`, `water_fs`, and `part_fs`), ported 1:1 from `subway-loop-v12.html`.

use std::sync::OnceLock;

use super::atlas::Atlas;
use super::covers::CoverBank;
use super::math::{CS, PAL_LIN, WIN, mat};
use super::world::World;

pub const TX: f32 = 24.0;
pub const LS: f32 = 3.1;

/// 4x4 ordered Bayer dither matrix.
pub const BM: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

const CEIL_LUT_N: usize = 256;
const CEIL_D2_MAX: f32 = 42.0;
const CEIL_LUT_SCALE: f32 = CEIL_LUT_N as f32 / CEIL_D2_MAX;

/// Precomputed `(inv_sqrt(d2), att(d2))` for ceiling area lights (`d2 in [0, 42)`).
/// Fits in 2 KB (L1 cache), eliminating 1 `sqrt` + 2 divisions per ceiling light per pixel.
#[inline(always)]
fn ceil_att_lut() -> &'static [[f32; 2]; CEIL_LUT_N] {
    static LUT: OnceLock<[[f32; 2]; CEIL_LUT_N]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [[0.0f32; 2]; CEIL_LUT_N];
        for (i, slot) in t.iter_mut().enumerate() {
            let d2 = ((i as f32 + 0.5) / CEIL_LUT_N as f32) * CEIL_D2_MAX;
            let inv_dl = d2.sqrt().max(1e-4).recip();
            let ta = 1.0 - d2 * (1.0 / CEIL_D2_MAX);
            let att = (ta * ta) / (1.0 + 0.32 * d2);
            *slot = [inv_dl, att];
        }
        t
    })
}

const SEC_LUT_N: usize = 128;
const SEC_D2_MAX: f32 = 24.0;
const SEC_LUT_SCALE: f32 = SEC_LUT_N as f32 / SEC_D2_MAX;

/// Precomputed `(inv_sqrt(d2), att(d2))` for secondary point lights (`d2 in [0, 24)`).
#[inline(always)]
fn sec_att_lut() -> &'static [[f32; 2]; SEC_LUT_N] {
    static LUT: OnceLock<[[f32; 2]; SEC_LUT_N]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [[0.0f32; 2]; SEC_LUT_N];
        for (i, slot) in t.iter_mut().enumerate() {
            let d2 = ((i as f32 + 0.5) / SEC_LUT_N as f32) * SEC_D2_MAX;
            let inv_dl = d2.sqrt().max(1e-4).recip();
            let ta = 1.0 - d2 * (1.0 / SEC_D2_MAX);
            let att = (ta * ta) / (1.0 + 0.45 * d2);
            *slot = [inv_dl, att];
        }
        t
    })
}

/// Precomputed `sqrt(PAL_LIN[i])` for wall stripe albedo (avoids 3 `sqrt`s per wall band pixel).
#[inline(always)]
fn pal_sqrt_col(idx: u8) -> [f32; 3] {
    static LUT: OnceLock<[[f32; 3]; 16]> = OnceLock::new();
    let t = LUT.get_or_init(|| {
        let mut out = [[0.0f32; 3]; 16];
        for i in 0..16 {
            let c = PAL_LIN[i];
            out[i] = [c[0].sqrt(), c[1].sqrt(), c[2].sqrt()];
        }
        out
    });
    t[(idx as usize) & 15]
}

/// Fast accurate `exp(-x)` for `x >= 0.0` (max error < 1.5e-4, ~6x faster than libm `expf`).
#[inline(always)]
pub fn fast_exp_neg(x: f32) -> f32 {
    use std::f32::consts::{LN_2, LOG2_E};
    if x <= 0.0 {
        return 1.0;
    }
    if x >= 87.0 {
        return 0.0;
    }
    let t = x * LOG2_E;
    let n = t as i32;
    let f = t - n as f32;
    let p = 1.0 + f * (-LN_2 + f * (0.240_226_5 + f * (-0.055_504_1 + f * 0.008_556_9)));
    let pow2_neg_n = f32::from_bits(((127 - n) as u32) << 23);
    p * pow2_neg_n
}

/// Exact integer-exponent power via binary exponentiation (~15x faster than `powf`).
#[inline(always)]
pub fn pow_u8(mut base: f32, mut exp: u8) -> f32 {
    let mut acc = 1.0_f32;
    while exp != 0 {
        if (exp & 1) != 0 {
            acc *= base;
        }
        base *= base;
        exp >>= 1;
    }
    acc
}

/// Fast 2D Euclidean length without IEEE overflow-guard branching.
#[inline(always)]
fn len2(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

/// Fast accurate `atan2(y, x)` (max error < 5e-5 rad, ~8x faster than libm `atan2f`).
#[inline(always)]
fn fast_atan2(y: f32, x: f32) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI};
    let ax = x.abs();
    let ay = y.abs();
    let mn = ax.min(ay);
    let mx = ax.max(ay);
    if mx == 0.0 {
        return 0.0;
    }
    let a = mn / mx;
    let s = a * a;
    let mut r = (((-0.046_496_474 * s + 0.159_314_22) * s - 0.327_622_76) * s + 0.999_866) * a;
    if ay > ax {
        r = FRAC_PI_2 - r;
    }
    if x < 0.0 {
        r = PI - r;
    }
    if y < 0.0 { -r } else { r }
}

/// Fast accurate `asin(x)` for `x in [-1, 1]` (Abramowitz & Stegun 4.4.45, max error < 7e-5 rad).
#[inline(always)]
fn fast_asin(x: f32) -> f32 {
    use std::f32::consts::FRAC_PI_2;
    let ax = x.abs().min(1.0);
    let r = FRAC_PI_2
        - (1.0 - ax).sqrt()
            * (1.570_728_8 + ax * (-0.212_114_4 + ax * (0.074_261_0 - ax * 0.018_729_3)));
    if x < 0.0 { -r } else { r }
}

/// Fast periodic `sin(x)` (parabolic + refinement, max error < 1.1e-3, ~5x faster than libm `sinf`).
#[inline(always)]
fn fast_sin(x: f32) -> f32 {
    use std::f32::consts::{FRAC_1_PI, PI};
    // Wrap to [-pi, pi]
    let k = (x * (0.5 * FRAC_1_PI) + 0.5).floor();
    let y = x - k * (2.0 * PI);
    let s = y * (4.0 * FRAC_1_PI) - y * y.abs() * (4.0 * FRAC_1_PI * FRAC_1_PI);
    0.225 * (s * s.abs() - s) + s
}

#[inline]
pub fn bay4(x: i32, y: i32) -> f32 {
    (BM[((x & 3) + ((y & 3) << 2)) as usize] as f32 + 0.5) / 16.0
}

#[inline]
pub fn hu(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline]
pub fn hi2(x: i32, y: i32) -> f32 {
    let h = hu((x as u32)
        .wrapping_mul(1973)
        .wrapping_add(hu((y as u32).wrapping_mul(9277).wrapping_add(26699))));
    (h & 0x00ff_ffff) as f32 / 16_777_216.0
}

#[inline]
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Branchless inline `floor(x) as i32` (avoids `libm::floorf` calls on SSE2).
#[inline(always)]
pub fn fast_floor_i(x: f32) -> i32 {
    let i = x as i32;
    i - (x < i as f32) as i32
}

#[inline(always)]
pub fn fract(x: f32) -> f32 {
    x - fast_floor_i(x) as f32
}

#[inline]
pub fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
pub fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
pub fn mul3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

#[inline]
pub fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
pub fn norm3(a: [f32; 3]) -> [f32; 3] {
    let l2 = dot3(a, a);
    if l2 > 1e-12 {
        let inv = l2.sqrt().recip();
        [a[0] * inv, a[1] * inv, a[2] * inv]
    } else {
        [0.0, 1.0, 0.0]
    }
}

#[inline(always)]
pub fn vnoise(x: f32, y: f32) -> f32 {
    let ix = fast_floor_i(x);
    let iy = fast_floor_i(y);
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hi2(ix, iy);
    let b = hi2(ix + 1, iy);
    let c = hi2(ix, iy + 1);
    let d = hi2(ix + 1, iy + 1);
    mix(mix(a, b, ux), mix(c, d, ux), uy)
}

#[inline]
pub fn water_h(px: f32, pz: f32, water: [f32; 4], bore: f32) -> f32 {
    if water[3] <= 0.0 {
        return -10.0;
    }
    let x = water[2] - len2(px - water[0], pz - water[1]);
    if x <= 0.0 {
        return -10.0;
    }
    water[3] * (1.0 - fast_exp_neg(x * 0.1))
        + bore * 0.45 * (1.0 - fast_exp_neg(x * 4.0)) * fast_exp_neg(x * (1.0 / 3.0))
}

/// Exact length of segment `cam -> p` (total length `dist`) submerged in water.
#[inline]
pub fn water_path(cam: [f32; 3], p: [f32; 3], dist: f32, water: [f32; 4], bore: f32) -> f32 {
    if water[3] <= 0.0 || dist <= 1e-5 {
        return 0.0;
    }
    let dx = p[0] - cam[0];
    let dz = p[2] - cam[2];
    let ox = cam[0] - water[0];
    let oz = cam[2] - water[1];
    let r = water[2];
    let a = dx * dx + dz * dz;
    let b = ox * dx + oz * dz;
    let c = ox * ox + oz * oz - r * r;

    let (t0, t1) = if a < 1e-8 {
        if c >= 0.0 {
            return 0.0;
        }
        (0.0_f32, 1.0_f32)
    } else {
        let disc = b * b - a * c;
        if disc <= 0.0 {
            return 0.0;
        }
        let sd = disc.sqrt();
        let lo = ((-b - sd) / a).clamp(0.0, 1.0);
        let hi = ((-b + sd) / a).clamp(0.0, 1.0);
        if hi <= lo {
            return 0.0;
        }
        (lo, hi)
    };

    let tm = 0.5 * (t0 + t1);
    let hm = water_h(cam[0] + dx * tm, cam[2] + dz * tm, water, bore);
    if hm <= -9.0 {
        return 0.0;
    }
    let dy = p[1] - cam[1];
    let y0 = cam[1] + dy * t0;
    let y1 = cam[1] + dy * t1;
    if y0 >= hm && y1 >= hm {
        return 0.0;
    }
    if y0 < hm && y1 < hm {
        return (t1 - t0) * dist;
    }
    if dy.abs() < 1e-6 {
        return 0.0;
    }
    let tc = ((hm - cam[1]) / dy).clamp(t0, t1);
    if y0 < hm {
        (tc - t0) * dist
    } else {
        (t1 - tc) * dist
    }
}

#[inline]
pub fn water_tint(col: [f32; 3], path: f32, bay: f32, glow: [f32; 3]) -> [f32; 3] {
    if path <= 1e-5 {
        return col;
    }
    let ab = [
        fast_exp_neg(path * 0.34),
        fast_exp_neg(path * 0.10),
        fast_exp_neg(path * 0.08),
    ];
    let f = (((1.0 - fast_exp_neg(path * 0.2)) * 9.0 + bay).floor() * (1.0 / 9.0)).clamp(0.0, 1.0);
    let wc = [0.010 + glow[0], 0.040 + glow[1], 0.050 + glow[2]];
    [
        mix(col[0] * ab[0], wc[0], f),
        mix(col[1] * ab[1], wc[1], f),
        mix(col[2] * ab[2], wc[2], f),
    ]
}

#[inline]
pub fn caustic(px: f32, pz: f32, t: f32) -> f32 {
    let qx = px * 1.7;
    let qz = pz * 1.7;
    let a = (qx + (qz * 0.7 + t * 0.9).sin() * 1.6 + t * 0.5).sin();
    let b = (qz * 1.1 + (qx * 0.8 - t * 0.7).sin() * 1.4 - t * 0.6).sin();
    let v = (1.0 - (a + b).abs() * 0.5).clamp(0.0, 1.0);
    let v2 = v * v;
    let v4 = v2 * v2;
    v4 * v2 * v
}

/// Pre-unpacked per-cell lighting and occlusion record for fast 3x3 shading.
#[derive(Clone, Copy, Default)]
pub struct CellLightData {
    pub ceil: f32,
    pub occ_b: [f32; 4],
    pub has_occ: bool,
    pub ceil_axis_z: bool,
    pub ceil_y: f32,
    pub ceil_bright: f32,
    pub ceil_bright_ls: f32,
    pub ceil_lcol: [f32; 3],
    pub sec_pos: [f32; 3],
    pub sec_col: [f32; 3],
    pub sec_str: f32,
    pub dy0: f32,
    pub dy_rgb: [f32; 3],
    /// 9-bit mask (bit = (dj+1)*3 + (di+1)): neighbor has active ceiling light AND open portal.
    pub ceil_mask: u16,
    /// 9-bit mask (bit = (dj+1)*3 + (di+1)): neighbor has active secondary light AND open portal.
    pub sec_mask: u16,
    /// 9-bit mask (bit = (dj+1)*3 + (di+1)): neighbor has active ceiling light (for water pass).
    pub water_ceil_mask: u16,
}

/// Precomputed `WIN * WIN` lighting/portal lookup grid rebuilt once per frame (< 0.02 ms).
pub struct LightGrid {
    pub cells: Vec<CellLightData>,
}

impl Default for LightGrid {
    fn default() -> Self {
        Self::new()
    }
}

impl LightGrid {
    pub fn new() -> Self {
        Self {
            cells: vec![CellLightData::default(); WIN * WIN],
        }
    }

    #[inline(always)]
    pub fn cell(&self, i: i32, j: i32) -> &CellLightData {
        let idx = ((j & 31) as usize) * WIN + ((i & 31) as usize);
        &self.cells[idx]
    }

    /// Unpack `world.stat` and `dyn_lights` once per frame into cache-friendly `CellLightData`,
    /// pre-resolving portal visibility masks and active 3x3 light masks.
    pub fn build(&mut self, world: &World, dyn_lights: &[[f32; 4]], emer: f32, time: f32) {
        let mut edges = [0u8; WIN * WIN];
        let mut has_ceil = [false; WIN * WIN];
        let mut has_sec = [false; WIN * WIN];
        let emer_pulse = 0.95 * (0.5 + 0.5 * (time * 5.0).sin());
        let stat = &world.stat;

        for j in 0..WIN {
            let row0 = j * WIN;
            let row1 = (j + WIN) * WIN;
            let row2 = (j + 2 * WIN) * WIN;
            for i in 0..WIN {
                let idx = row0 + i;
                let s0 = stat.get(idx).copied().unwrap_or([0.0; 4]);
                let s1 = stat.get(row1 + i).copied().unwrap_or([0.0; 4]);
                let s2 = stat.get(row2 + i).copied().unwrap_or([0.0; 4]);
                let d0 = dyn_lights.get(idx).copied().unwrap_or([0.0; 4]);

                let fl = s0[0].round() as i32;
                edges[idx] = (s0[1].round() as i32) as u8;
                let ceil = s0[2].max(2.6);
                let occ_valid = s1[2] > s1[0] && s1[3] > s1[1];

                let active_ceil = (fl & 2) != 0 && d0[0] > 0.005;
                has_ceil[idx] = active_ceil;
                let mut lcol = [d0[1].max(0.1), d0[2].max(0.1), d0[3].max(0.1)];
                if emer > 0.01 {
                    lcol = mix3(lcol, [1.0, 0.16, 0.10], emer);
                }

                let active_sec = (fl & 8) != 0;
                has_sec[idx] = active_sec;
                let (sec_col, sec_str) = if active_sec {
                    match s2[3].round() as i32 {
                        1 => ([1.0, 0.72, 0.35], 0.85),
                        2 => ([0.18, 0.95, 0.42], 0.70),
                        3 => ([1.0, 0.14, 0.10], emer_pulse),
                        4 => ([1.0, 0.62, 0.16], 1.15),
                        5 => ([0.22, 0.88, 1.0], 0.90),
                        _ => ([0.95, 0.88, 0.72], 0.65),
                    }
                } else {
                    ([0.0; 3], 0.0)
                };

                self.cells[idx] = CellLightData {
                    ceil,
                    occ_b: s1,
                    has_occ: occ_valid,
                    ceil_axis_z: s0[3] > 0.5,
                    ceil_y: ceil - 0.12,
                    ceil_bright: d0[0],
                    ceil_bright_ls: d0[0] * LS,
                    ceil_lcol: lcol,
                    sec_pos: [s2[0], s2[1], s2[2]],
                    sec_col,
                    sec_str,
                    dy0: d0[0],
                    dy_rgb: [d0[1], d0[2], d0[3]],
                    ceil_mask: 0,
                    sec_mask: 0,
                    water_ceil_mask: 0,
                };
            }
        }

        let pass_x = |i0: i32, i1: i32, j: i32| -> bool {
            if i0 == i1 {
                return true;
            }
            let ci = if i1 > i0 { i0 } else { i1 };
            let c = edges[((j & 31) as usize) * WIN + ((ci & 31) as usize)] & 3;
            c == 0 || c == 2
        };
        let pass_z = |i: i32, j0: i32, j1: i32| -> bool {
            if j0 == j1 {
                return true;
            }
            let cj = if j1 > j0 { j0 } else { j1 };
            let c = (edges[((cj & 31) as usize) * WIN + ((i & 31) as usize)] >> 2) & 3;
            c == 0 || c == 2
        };

        for j in 0..WIN as i32 {
            for i in 0..WIN as i32 {
                let mut cm = 0u16;
                let mut sm = 0u16;
                let mut wm = 0u16;
                for dj in -1..=1 {
                    for di in -1..=1 {
                        let bit = ((dj + 1) * 3 + (di + 1)) as u32;
                        let li = i + di;
                        let lj = j + dj;
                        let nidx = ((lj & 31) as usize) * WIN + ((li & 31) as usize);
                        let hc = has_ceil[nidx];
                        let hs = has_sec[nidx];
                        if hc {
                            wm |= 1u16 << bit;
                        }
                        if !hc && !hs {
                            continue;
                        }
                        let portal_ok = if di != 0 && dj == 0 {
                            pass_x(i, li, j)
                        } else if dj != 0 && di == 0 {
                            pass_z(i, j, lj)
                        } else if di != 0 && dj != 0 {
                            (pass_x(i, li, j) && pass_z(li, j, lj))
                                || (pass_z(i, j, lj) && pass_x(i, li, lj))
                        } else {
                            true
                        };
                        if portal_ok {
                            if hc {
                                cm |= 1u16 << bit;
                            }
                            if hs {
                                sm |= 1u16 << bit;
                            }
                        }
                    }
                }
                let idx = (j as usize) * WIN + (i as usize);
                self.cells[idx].ceil_mask = cm;
                self.cells[idx].sec_mask = sm;
                self.cells[idx].water_ceil_mask = wm;
            }
        }
    }
}

/// Shared read-only frame context passed to every fragment shader.
pub struct SceneCtx<'a> {
    pub light_grid: &'a LightGrid,
    pub atlas: &'a Atlas,
    pub covers: &'a CoverBank,
    pub poster_slots: &'a [[f32; 4]; 64],
    pub mirror_buf: Option<&'a [[f32; 3]]>,
    pub mirror_w: usize,
    pub mirror_h: usize,
    pub inv_w: f32,
    pub inv_h: f32,
    pub eye: [f32; 3],
    pub time: f32,
    pub wtime: f32,
    pub sign: f32,
    pub emer: f32,
    pub poster_glow: f32,
    pub flash: f32,
    pub fog: [f32; 3],
    pub hue: [f32; 3],
    pub water: [f32; 4],
    pub bore: f32,
    pub rain: [f32; 2],
    pub mirror_pass: bool,
    pub refl_on: bool,
}

impl<'a> SceneCtx<'a> {
    /// Slab AABB intersection test of segment `p -> l` against `[b[0], 0, b[1]]..[b[2], top, b[3]]`.
    #[inline(always)]
    fn occ(b: [f32; 4], top: f32, p: [f32; 3], l: [f32; 3]) -> bool {
        // Fast 2D bounding-box trivial reject (skips all 3 divisions >90% of the time)
        if (p[0] < b[0] && l[0] < b[0])
            || (p[0] > b[2] && l[0] > b[2])
            || (p[2] < b[1] && l[2] < b[1])
            || (p[2] > b[3] && l[2] > b[3])
        {
            return false;
        }

        let dx = l[0] - p[0];
        let dy = l[1] - p[1];
        let dz = l[2] - p[2];

        let mut tmin = 0.02_f32;
        let mut tmax = 0.98_f32;

        // X slab
        if dx.abs() < 1e-6 {
            if p[0] < b[0] || p[0] > b[2] {
                return false;
            }
        } else {
            let inv = 1.0 / dx;
            let t0 = (b[0] - p[0]) * inv;
            let t1 = (b[2] - p[0]) * inv;
            tmin = tmin.max(t0.min(t1));
            tmax = tmax.min(t0.max(t1));
            if tmax <= tmin {
                return false;
            }
        }

        // Y slab (skip division when both endpoints lie strictly inside [0, top])
        if p[1] < 0.0 || p[1] > top || l[1] < 0.0 || l[1] > top {
            if dy.abs() < 1e-6 {
                if p[1] < 0.0 || p[1] > top {
                    return false;
                }
            } else {
                let inv = 1.0 / dy;
                let t0 = -p[1] * inv;
                let t1 = (top - p[1]) * inv;
                tmin = tmin.max(t0.min(t1));
                tmax = tmax.min(t0.max(t1));
                if tmax <= tmin {
                    return false;
                }
            }
        }

        // Z slab
        if dz.abs() < 1e-6 {
            if p[2] < b[1] || p[2] > b[3] {
                return false;
            }
        } else {
            let inv = 1.0 / dz;
            let t0 = (b[1] - p[2]) * inv;
            let t1 = (b[3] - p[2]) * inv;
            tmin = tmin.max(t0.min(t1));
            tmax = tmax.min(t0.max(t1));
        }

        tmax > tmin
    }

    /// Fast pillar/desk occlusion test (portal visibility already resolved in `LightGrid`).
    #[inline(always)]
    fn occ_shadow(
        c_cell: &CellLightData,
        l_cell: &CellLightData,
        same_cell: bool,
        p: [f32; 3],
        l: [f32; 3],
    ) -> bool {
        if c_cell.has_occ && Self::occ(c_cell.occ_b, c_cell.ceil, p, l) {
            return true;
        }
        if !same_cell && l_cell.has_occ && Self::occ(l_cell.occ_b, l_cell.ceil, p, l) {
            return true;
        }
        false
    }
}

/// Interpolated per-pixel fragment inputs from the rasterizer.
#[derive(Clone, Copy)]
pub struct FragIn {
    pub sx: i32,
    pub sy: i32,
    pub pos: [f32; 3],
    pub nrm: [f32; 3],
    /// True when `nrm` is already pre-normalized (flat-shaded triangle).
    pub nrm_unit: bool,
    pub nrm_w: f32,
    /// Pre-decoded skin ID (`>= 0`) when constant across the triangle, or `-1` to decode from `nrm_w`.
    pub flat_skin_id: i8,
    pub flat_skin_mix: f32,
    pub uv: [f32; 2],
    pub fuv: [f32; 2],
    pub mat: [u8; 4],
    /// Screen-space UV derivatives (populated only for `void` skin triangles).
    pub duv_dx: [f32; 2],
    pub duv_dy: [f32; 2],
    /// Screen-space face-UV derivatives (populated only for `void` skin triangles).
    pub dfu_dx: [f32; 2],
    pub dfu_dy: [f32; 2],
}

const LIGHT_CACHE_SIZE: usize = 128;
const LIGHT_CACHE_MASK: usize = LIGHT_CACHE_SIZE - 1;

#[derive(Clone, Copy)]
struct LightCacheEntry {
    key: u64,
    gen_id: u32,
    raw_ao: f32,
    light: [f32; 3],
    spec_raw: [f32; 3],
    water_glow: [f32; 3],
}

impl Default for LightCacheEntry {
    fn default() -> Self {
        Self {
            key: 0,
            gen_id: 0,
            raw_ao: 1.0,
            light: [0.0; 3],
            spec_raw: [0.0; 3],
            water_glow: [0.0; 3],
        }
    }
}

/// Per-thread L1-resident (14 KB) generation-stamped direct-mapped cache for
/// 24 texel/m world-snapped lighting. Captures both horizontal and vertical 2D
/// texel coherence across rows with O(1) per-pass invalidation (zero memset).
pub struct LightCache {
    gen_id: u32,
    entries: [LightCacheEntry; LIGHT_CACHE_SIZE],
}

impl LightCache {
    pub fn new() -> Self {
        Self {
            gen_id: 1,
            entries: [LightCacheEntry::default(); LIGHT_CACHE_SIZE],
        }
    }

    /// O(1) invalidation between passes (only memsets on 32-bit wrap-around).
    #[inline]
    pub fn next_gen(&mut self) {
        self.gen_id = self.gen_id.wrapping_add(1);
        if self.gen_id == 0 {
            self.gen_id = 1;
            self.entries.fill(LightCacheEntry::default());
        }
    }
}

impl Default for LightCache {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
struct MatOut {
    alb: [f32; 3],
    em: [f32; 3],
    spec: f32,
    shin: u8,
    refl: f32,
    cut: bool,
}

impl Default for MatOut {
    fn default() -> Self {
        Self {
            alb: [0.5, 0.5, 0.5],
            em: [0.0, 0.0, 0.0],
            spec: 0.15,
            shin: 16,
            refl: 0.0,
            cut: false,
        }
    }
}

#[inline]
fn pal_col(idx: u8) -> [f32; 3] {
    PAL_LIN[(idx as usize) & 15]
}

#[inline]
fn srgb_to_lin_approx(c: [f32; 3]) -> [f32; 3] {
    [c[0] * c[0], c[1] * c[1], c[2] * c[2]]
}

#[inline]
fn decode_skin(nrm_w: f32) -> (i32, f32) {
    let sw = (nrm_w.clamp(0.0, 1.0) * 127.0 + 0.5).floor();
    let id = (sw / 18.0).floor() as i32;
    let amt = (sw % 18.0) / 17.0;
    (id, amt)
}

/// Evaluate all 11 procedural and textured materials.
fn eval_material(ctx: &SceneCtx, f: &FragIn, skin_id: i32, skin_mix: f32, bay: f32) -> MatOut {
    let mut o = MatOut::default();
    let m = f.mat[0];
    let p1 = f.mat[1];
    let p2 = f.mat[2];
    let _p3 = f.mat[3];
    let u = f.uv[0];
    let v = f.uv[1];

    match m {
        // 1: WALL ceramic subway tile
        mat::WALL => {
            let tx = u * 4.0;
            let ty = v * 8.0;
            let ix = fast_floor_i(tx);
            let iy = fast_floor_i(ty);
            let fx = tx - ix as f32;
            let fy = ty - iy as f32;
            let grout = fx < 0.05 || fx > 0.95 || fy < 0.07 || fy > 0.93;
            let mut base = [0.87, 0.87, 0.83];
            // Colored station band stripe around mid-wall
            if f.pos[1] > 1.32 && f.pos[1] < 1.56 && p1 > 0 {
                base = pal_sqrt_col(p1);
            }
            let jitter = (hi2(ix, iy) - 0.5) * 0.055;
            if grout {
                o.alb = [0.46, 0.46, 0.44];
                o.spec = 0.04;
                o.shin = 8;
            } else {
                let bevel = if fy > 0.85 {
                    0.03
                } else if fy < 0.14 {
                    -0.03
                } else {
                    0.0
                };
                o.alb = [
                    (base[0] + jitter + bevel).clamp(0.0, 1.0),
                    (base[1] + jitter + bevel).clamp(0.0, 1.0),
                    (base[2] + jitter + bevel).clamp(0.0, 1.0),
                ];
                o.spec = 0.34;
                o.shin = 36;
            }
            o.alb = srgb_to_lin_approx(o.alb);
        }

        // 2: FLOOR (0 terrazzo, 1 checker, 2 ribbed stair rubber)
        mat::FLOOR => {
            let sub = p1;
            if sub == 0 {
                // Terrazzo
                let gx = fast_floor_i(u * TX);
                let gy = fast_floor_i(v * TX);
                let seam = fract(u * 2.0) < 0.025 || fract(v * 2.0) < 0.025;
                let h = hi2(gx, gy);
                let mut c = [0.58, 0.58, 0.56];
                if h > 0.86 {
                    c = [0.76, 0.74, 0.70];
                } else if h < 0.14 {
                    c = [0.36, 0.37, 0.39];
                } else if h > 0.78 && h <= 0.86 {
                    c = [0.64, 0.56, 0.48];
                }
                if seam {
                    c = scale3(c, 0.72);
                }
                o.alb = srgb_to_lin_approx(c);
                o.spec = 0.28;
                o.shin = 28;
                o.refl = 0.38;
            } else if sub == 1 {
                // Checker tiles
                let tu = u * 3.0;
                let tv = v * 3.0;
                let ix = fast_floor_i(tu);
                let iy = fast_floor_i(tv);
                let odd = ((ix + iy) & 1) != 0;
                let fx = tu - ix as f32;
                let fy = tv - iy as f32;
                let grout = fx < 0.04 || fy < 0.04;
                let mut c = if odd {
                    [0.24, 0.26, 0.28]
                } else {
                    [0.72, 0.71, 0.68]
                };
                let n = (hi2(ix, iy) - 0.5) * 0.04;
                c = [c[0] + n, c[1] + n, c[2] + n];
                if grout {
                    c = [0.18, 0.19, 0.20];
                }
                o.alb = srgb_to_lin_approx(c);
                o.spec = 0.36;
                o.shin = 36;
                o.refl = 0.48;
            } else {
                // 2: Ribbed stair rubber
                let rib = ((v * 26.0).sin() * 0.5 + 0.5) * 0.14;
                let c = [0.24 + rib, 0.25 + rib, 0.27 + rib];
                o.alb = srgb_to_lin_approx(c);
                o.spec = 0.16;
                o.shin = 14;
                o.refl = 0.12;
            }
        }

        // 3: TACT (0 grooves, 1 dots, 2 border)
        mat::TACT => {
            let mut c = [0.88, 0.74, 0.16];
            let sub = p1;
            if sub == 0 {
                // Parallel directional grooves
                let bar = fract(u * 10.0);
                if bar < 0.22 || bar > 0.78 {
                    c = scale3(c, 0.72);
                } else {
                    c = scale3(c, 1.05);
                }
            } else if sub == 1 {
                // Warning dots
                let dx = fract(u * 8.0) - 0.5;
                let dy = fract(v * 8.0) - 0.5;
                let r2 = dx * dx + dy * dy;
                if r2 < 0.085 {
                    c = scale3(c, 1.08);
                } else if r2 < 0.13 {
                    c = scale3(c, 0.74);
                }
            } else {
                let edge = fract(u * 4.0) < 0.08 || fract(v * 4.0) < 0.08;
                if edge {
                    c = scale3(c, 0.70);
                }
            }
            o.alb = srgb_to_lin_approx(c);
            o.spec = 0.18;
            o.shin = 16;
            o.refl = 0.08;
        }

        // 4: CEIL (slats or acoustic panels)
        mat::CEIL => {
            if p1 == 0 {
                // Linear metallic slats
                let slat = fract(u * 12.0);
                let c = if slat < 0.18 {
                    [0.14, 0.15, 0.17]
                } else {
                    [0.44, 0.45, 0.47]
                };
                o.alb = srgb_to_lin_approx(c);
                o.spec = 0.22;
                o.shin = 20;
            } else {
                // Acoustic tile panels
                let fx = fract(u * 2.0);
                let fy = fract(v * 2.0);
                let frame = fx < 0.04 || fx > 0.96 || fy < 0.04 || fy > 0.96;
                let gx = fast_floor_i(u * TX);
                let gy = fast_floor_i(v * TX);
                let stip = (hi2(gx, gy) - 0.5) * 0.08;
                let c = if frame {
                    [0.32, 0.33, 0.35]
                } else {
                    [0.64 + stip, 0.64 + stip, 0.62 + stip]
                };
                o.alb = srgb_to_lin_approx(c);
                o.spec = 0.08;
                o.shin = 10;
            }
        }

        // 5: FIXT (fixture diffuser / matte utility housing)
        mat::FIXT => {
            let base = pal_col(p1);
            if p2 > 0 {
                // Frosted ceiling light diffuser
                let rib = 0.92 + 0.08 * (u * 32.0).sin().abs();
                let lum = ctx
                    .light_grid
                    .cell(fast_floor_i(f.pos[0] * 0.25), fast_floor_i(f.pos[2] * 0.25))
                    .dy0
                    .max(0.25);
                o.alb = scale3(base, rib);
                o.em = scale3([0.92, 0.96, 1.0], lum * 0.85 * rib);
                o.spec = 0.25;
                o.shin = 24;
            } else {
                let gx = fast_floor_i(u * TX);
                let gy = fast_floor_i(v * TX);
                let n = 0.94 + hi2(gx, gy) * 0.12;
                o.alb = scale3(base, n);
                o.spec = 0.14;
                o.shin = 14;
            }
        }

        // 6: METAL (palette + brushed steel grain + wood + mirror p2==1 + old green pipe p2==3)
        mat::METAL => {
            let mut base = pal_col(p1);
            if p2 == 3 {
                // Old green painted pipe
                base = srgb_to_lin_approx([0.24, 0.42, 0.32]);
            }
            let gx = fast_floor_i(u * TX * 0.5);
            let gy = fast_floor_i(v * TX * 2.5);
            let grain = (hi2(gx, gy) - 0.5) * 0.08;
            if p1 == 15 || p2 == 2 {
                // Wood grain
                let ring = ((u * 9.0 + vnoise(u * 2.0, v * 6.0) * 2.2).sin() * 0.5 + 0.5) * 0.22;
                o.alb = scale3(base, 0.86 + ring);
                o.spec = 0.18;
                o.shin = 18;
            } else if p2 == 1 {
                // Mirror metal
                o.alb = [
                    (base[0] + grain * 0.4).clamp(0.0, 1.0),
                    (base[1] + grain * 0.4).clamp(0.0, 1.0),
                    (base[2] + grain * 0.4).clamp(0.0, 1.0),
                ];
                o.spec = 0.78;
                o.shin = 64;
                o.refl = 0.82;
            } else {
                o.alb = [
                    (base[0] + grain).clamp(0.0, 1.0),
                    (base[1] + grain).clamp(0.0, 1.0),
                    (base[2] + grain).clamp(0.0, 1.0),
                ];
                o.spec = 0.48;
                o.shin = 40;
                o.refl = 0.22;
            }
        }

        // 7: ATLAS (signs, decals, props, doors) with otherworld row-tearing
        mat::ATLAS => {
            let mut su = u;
            let sv = v;
            if skin_id == 3 && skin_mix > 0.3 {
                let row = fast_floor_i(sv * 48.0);
                let tstep = fast_floor_i(ctx.time * 5.0);
                let tear = hi2(row, tstep);
                if tear > 0.72 {
                    su += (hi2(row + 17, tstep) - 0.5) * 0.06 * skin_mix;
                }
            }
            let tex = ctx.atlas.sample_nearest(su, sv);
            if tex[3] < 0.5 {
                o.cut = true;
                return o;
            }
            o.alb = srgb_to_lin_approx([tex[0], tex[1], tex[2]]);
            if p2 > 0 {
                // Illuminated signage
                let boost = (0.35 + 0.85 * ctx.sign).max(0.15);
                o.em = scale3(o.alb, boost);
            }
            o.spec = 0.22;
            o.shin = 24;
        }

        // 8: POSTER (64x64 album cover + Bayer/hash dissolve + caption text + adblank)
        mat::POSTER => {
            let ps_idx = (p1 as usize).min(63);
            let slot_info = ctx.poster_slots[ps_idx];
            let mut old_cov_idx = slot_info[0].max(0.0) as usize;
            let mut new_cov_idx = slot_info[1].max(0.0) as usize;
            let prog = slot_info[2].clamp(0.0, 1.0);
            if skin_id == 3 && skin_mix > 0.3 {
                old_cov_idx = 0;
                new_cov_idx = 0;
            }
            let fx = u.clamp(0.0, 1.0);
            let fy = v.clamp(0.0, 1.0);
            let mut c: [f32; 3];
            let mut glow = 0.42 + 0.58 * ctx.poster_glow;

            if p2 == 1 {
                // Blank ad lightbox
                let rect = ctx.atlas.adblank_uv;
                let au = rect[0] + rect[2] * fx;
                let av = rect[1] + rect[3] * fy;
                let tex = ctx.atlas.sample_nearest(au, av);
                c = [tex[0], tex[1], tex[2]];
                glow *= 0.45;
            } else if fy < 0.78 {
                // Cover art region (64x64)
                let cx = ((fx * 64.0) as usize).min(63);
                let cy = (((fy * (1.0 / 0.78)) * 64.0) as usize).min(63);
                if prog > 0.01 && prog < 0.99 {
                    let cell_h = hi2(cx as i32 >> 1, cy as i32 >> 1) * 0.7 + bay * 0.3;
                    let edge = (cell_h - prog).abs();
                    if cell_h < prog {
                        c = ctx.covers.fetch_texel(new_cov_idx, cx, cy);
                    } else {
                        c = ctx.covers.fetch_texel(old_cov_idx, cx, cy);
                    }
                    if edge < 0.06 {
                        o.em = add3(o.em, [1.4, 0.95, 0.45]);
                    }
                } else {
                    c = ctx.covers.fetch_texel(new_cov_idx, cx, cy);
                }
            } else {
                // Caption strip below cover (`cap0`..`cap3`)
                let rect = ctx.atlas.cap_uv[ps_idx & 3];
                let au = rect[0] + rect[2] * fx;
                let av = rect[1] + rect[3] * ((fy - 0.78) * (1.0 / 0.22)).clamp(0.0, 1.0);
                let tex = ctx.atlas.sample_nearest(au, av);
                let bg = ctx.covers.avg_color(new_cov_idx);
                c = mix3(scale3(bg, 0.35), [tex[0], tex[1], tex[2]], tex[3]);
            }

            // Thin metallic border
            if fx < 0.03 || fx > 0.97 || fy < 0.02 || fy > 0.98 {
                c = [0.16, 0.17, 0.19];
                glow = 0.0;
            }
            o.alb = srgb_to_lin_approx(c);
            o.em = add3(o.em, scale3(o.alb, glow));
            o.spec = 0.42;
            o.shin = 48;
        }

        // 9: LAMP (fluorescent tube / emergency lamp)
        mat::LAMP => {
            let ci = fast_floor_i(f.pos[0] * 0.25);
            let cj = fast_floor_i(f.pos[2] * 0.25);
            let cell = ctx.light_grid.cell(ci, cj);
            let b = cell.dy0.max(0.05);
            let tint = if ctx.emer > 0.01 {
                mix3(
                    [
                        cell.dy_rgb[0].max(0.5),
                        cell.dy_rgb[1].max(0.5),
                        cell.dy_rgb[2].max(0.5),
                    ],
                    [1.0, 0.18, 0.12],
                    ctx.emer,
                )
            } else {
                [
                    cell.dy_rgb[0].max(0.75),
                    cell.dy_rgb[1].max(0.80),
                    cell.dy_rgb[2].max(0.85),
                ]
            };
            o.alb = tint;
            o.em = scale3(tint, 1.85 * b);
            o.spec = 0.1;
            o.shin = 8;
        }

        // 10: BALLAST (crushed track bed gravel)
        mat::BALLAST => {
            let gx = fast_floor_i(u * TX * 1.5);
            let gy = fast_floor_i(v * TX * 1.5);
            let h1 = hi2(gx, gy);
            let h2 = hi2(gx + 31, gy - 17);
            let g = 0.16 + h1 * 0.18 + h2 * 0.08;
            let c = [g * 1.04, g * 1.0, g * 0.96];
            o.alb = srgb_to_lin_approx(c);
            o.spec = 0.05;
            o.shin = 6;
        }

        // 11: PLANT (foliage / bioluminescent mushrooms with alpha cutout)
        mat::PLANT => {
            let tex = ctx.atlas.sample_nearest(u, v);
            if tex[3] < 0.5 {
                o.cut = true;
                return o;
            }
            o.alb = srgb_to_lin_approx([tex[0], tex[1], tex[2]]);
            // Bioluminescent mushroom cap emission
            if p1 == 1 || p2 > 0 || (tex[2] > 0.55 && tex[1] > 0.45 && tex[0] < 0.65) {
                let pulse = 0.75 + 0.25 * (ctx.time * 2.4 + f.pos[0] * 0.7 + f.pos[2] * 0.7).sin();
                o.em = scale3(o.alb, 1.45 * pulse);
            }
            o.spec = 0.12;
            o.shin = 12;
        }

        _ => {
            o.alb = pal_col(p1);
        }
    }

    o
}

/// Void wireframe / cutaway hologram surface (`skin_id == 4`).
fn void_surface(
    ctx: &SceneCtx,
    f: &FragIn,
    bay: f32,
    ray_dir: [f32; 3],
    base_alb: [f32; 3],
) -> Option<[f32; 3]> {
    let m = f.mat[0];
    let dist = dot3(sub3(f.pos, ctx.eye), sub3(f.pos, ctx.eye)).sqrt();

    // Scanline hologram for signs, posters, and plants
    if m == mat::ATLAS || m == mat::POSTER || m == mat::PLANT {
        let scan = ((f.sy & 1) == 0) as i32 as f32;
        if scan < 0.5 && bay > 0.45 {
            return None;
        }
        let holo_col = mix3([0.12, 0.88, 1.0], base_alb, 0.45);
        return Some(scale3(holo_col, 1.15));
    }

    // 1-pixel anti-aliased face edge coverage `e_cov`
    let fw_x = len2(f.dfu_dx[0], f.dfu_dy[0]).max(1e-4);
    let fw_y = len2(f.dfu_dx[1], f.dfu_dy[1]).max(1e-4);
    let ex = f.fuv[0].min(1.0 - f.fuv[0]) / fw_x;
    let ey = f.fuv[1].min(1.0 - f.fuv[1]) / fw_y;
    let e_cov = (1.0 - ex.min(ey).clamp(0.0, 1.0)).clamp(0.0, 1.0);

    // 3-scale distance-faded wireframe grid (`c1`, `c2`, `c4`)
    let gu_x = len2(f.duv_dx[0], f.duv_dy[0]).max(1e-4);
    let gu_y = len2(f.duv_dx[1], f.duv_dy[1]).max(1e-4);
    let grid_line = |scale: f32| -> f32 {
        let gx = fract(f.uv[0] * scale);
        let gy = fract(f.uv[1] * scale);
        let dx = gx.min(1.0 - gx) / (gu_x * scale);
        let dy = gy.min(1.0 - gy) / (gu_y * scale);
        (1.0 - dx.min(dy).clamp(0.0, 1.0)).clamp(0.0, 1.0)
    };
    let c1 = grid_line(1.0) * smoothstep(24.0, 4.0, dist);
    let c2 = grid_line(2.0) * smoothstep(14.0, 2.0, dist) * 0.65;
    let c4 = grid_line(4.0) * smoothstep(8.0, 1.0, dist) * 0.35;
    let g_cov = (c1.max(c2).max(c4)).clamp(0.0, 1.0);

    // Breathing foot ring `f_cov` on floor near camera XZ
    let mut f_cov = 0.0_f32;
    if f.pos[1] < 0.12 && f.nrm[1] > 0.5 {
        let r = len2(f.pos[0] - ctx.eye[0], f.pos[2] - ctx.eye[2]);
        let ring_r = 0.85 + 0.12 * (ctx.time * 2.2).sin();
        f_cov = (1.0 - ((r - ring_r).abs() * (1.0 / 0.07)).clamp(0.0, 1.0)) * 0.9;
    }

    // Expanding scan wave pulse
    let wave_r = fract(ctx.time * 0.16) * 28.0;
    let wave_d = (dist - wave_r).abs();
    let scan_wave = (1.0 - (wave_d / 0.65).clamp(0.0, 1.0)) * 0.85;

    let wire = (e_cov * 0.95)
        .max(g_cov * 0.72)
        .max(f_cov)
        .max(scan_wave * 0.6);

    // Cutaway faces reveal starfield when interior is dark
    if wire < 0.08 {
        let sky = shade_sky(ray_dir, ctx.time, ctx.hue);
        return Some(sky);
    }

    let line_col = mix3([0.15, 0.78, 1.0], ctx.hue, 0.35);
    let bg_sky = shade_sky(ray_dir, ctx.time, ctx.hue);
    let glow = 1.0 + scan_wave * 0.9;
    Some(mix3(bg_sky, scale3(line_col, glow), wire.clamp(0.0, 1.0)))
}

/// Apply weather skin modifiers (`1` rusted, `2` abandoned, `3` otherworld, `5` oldDays).
fn apply_weather(
    ctx: &SceneCtx,
    f: &FragIn,
    o: &mut MatOut,
    skin_id: i32,
    skin_mix: f32,
    bay: f32,
) {
    let m = f.mat[0];
    let px = f.pos[0];
    let py = f.pos[1];
    let pz = f.pos[2];
    let n1 = vnoise(px * 0.85 + pz * 0.45, py * 1.1 + pz * 0.65);
    let n2 = vnoise(px * 2.7 - pz * 1.9, py * 2.9 + px * 0.8);
    let gate = n1 * 0.75 + n2 * 0.25 + (bay - 0.5) * 0.12;

    match skin_id {
        // 1: Rusted (peeling paint/primer/orange puddles with drip ripples/tide rings)
        1 => {
            if f.nrm[1] > 0.5 && py < 0.08 {
                // Orange floor puddles with drip ripples
                let puddle = smoothstep(0.58 - skin_mix * 0.32, 0.68 - skin_mix * 0.32, n1);
                if puddle > 0.05 {
                    let drop_t = fract(ctx.time * 0.9 + hi2(fast_floor_i(px), fast_floor_i(pz)));
                    let dr = len2(fract(px * 0.5) - 0.5, fract(pz * 0.5) - 0.5);
                    let rip = (1.0 - ((dr - drop_t * 0.45).abs() * (1.0 / 0.03)).clamp(0.0, 1.0))
                        * (1.0 - drop_t);
                    o.alb = mix3(
                        o.alb,
                        [0.22 + rip * 0.18, 0.08 + rip * 0.08, 0.03],
                        puddle * skin_mix,
                    );
                    o.refl = mix(o.refl, 0.75, puddle * skin_mix);
                    o.spec = mix(o.spec, 0.65, puddle * skin_mix);
                }
            } else if f.nrm[1] < -0.5 {
                // Tide rings on ceiling
                let ring = ((n1 * 12.0).sin() * 0.5 + 0.5) * smoothstep(0.42, 0.72, n1);
                o.alb = mix3(o.alb, [0.18, 0.09, 0.04], ring * skin_mix * 0.75);
            } else if gate > 1.0 - skin_mix * 0.85 {
                // Peeling paint -> primer -> deep rust
                let rust_lvl = (gate - (1.0 - skin_mix * 0.85)) / (skin_mix * 0.85 + 1e-4);
                let rust_col = if rust_lvl < 0.32 {
                    [0.22, 0.20, 0.19] // dark primer edge
                } else {
                    mix3([0.34, 0.09, 0.02], [0.52, 0.16, 0.03], n2)
                };
                o.alb = mix3(o.alb, rust_col, 0.88);
                o.spec *= 0.25;
            }
        }

        // 2: Abandoned (moss, cracks, fallen tiles, missing ceiling panels)
        2 => {
            if f.nrm[1] < -0.5 && m == mat::CEIL {
                // Missing ceiling panels exposing dark void above
                let tx = fast_floor_i(f.uv[0] * 2.0);
                let ty = fast_floor_i(f.uv[1] * 2.0);
                if hi2(tx * 7 + 3, ty * 11 + 5) < skin_mix * 0.32 {
                    o.alb = [0.015, 0.018, 0.020];
                    o.spec = 0.0;
                }
            } else {
                // Fallen wall tiles
                if m == mat::WALL {
                    let tx = fast_floor_i(f.uv[0] * 4.0);
                    let ty = fast_floor_i(f.uv[1] * 8.0);
                    if hi2(tx * 13 + 1, ty * 19 + 7) < skin_mix * 0.22 {
                        o.alb = [0.09, 0.09, 0.085];
                        o.spec = 0.02;
                    }
                }
                // Procedural cracks
                let cr = (vnoise(px * 3.8 + py * 1.7, pz * 3.8 - py * 2.1) - 0.5).abs();
                if cr < 0.028 * skin_mix {
                    o.alb = scale3(o.alb, 0.28);
                }
                // Moss near seams & lower walls
                let moss_bias = smoothstep(1.3, 0.0, py) * 0.35 + 0.15;
                if n1 + moss_bias > 1.02 - skin_mix * 0.55 {
                    let moss_col = mix3([0.04, 0.12, 0.03], [0.10, 0.22, 0.05], n2);
                    o.alb = mix3(o.alb, moss_col, 0.82 * skin_mix);
                    o.spec *= 0.2;
                }
            }
        }

        // 3: Otherworld (desaturated, animated crawl black veins climbing floor/ceil with glowing tips, wet splashes, 2-tone posters)
        3 => {
            let lum = o.alb[0] * 0.299 + o.alb[1] * 0.587 + o.alb[2] * 0.114;
            let desat = [lum * 0.72, lum * 0.68, lum * 0.76];
            o.alb = mix3(o.alb, desat, skin_mix * 0.78);

            if m == mat::POSTER {
                // High-contrast 2-tone poster
                let hi = if lum + (bay - 0.5) * 0.15 > 0.22 {
                    0.85
                } else {
                    0.04
                };
                o.alb = mix3(o.alb, [hi * 0.95, hi * 0.22, hi * 0.20], skin_mix * 0.85);
            } else if m == mat::METAL {
                // Subtle eerie rail glow
                o.em = add3(o.em, scale3([0.45, 0.06, 0.08], skin_mix * 0.45));
            }

            // Animated black veins climbing from floor (y=0) and ceiling (y=2.9)
            let crawl =
                fract(ctx.time * 0.18 + hi2(fast_floor_i(px * 0.5), fast_floor_i(pz * 0.5)));
            let reach = (0.35 + crawl * 1.45) * skin_mix;
            let from_floor = py < reach;
            let from_ceil = (2.9 - py) < reach * 0.75;
            if from_floor || from_ceil {
                let vn = (vnoise(px * 4.2 + ctx.time * 0.25, py * 3.1 + pz * 4.2) - 0.5).abs();
                if vn < 0.055 * skin_mix {
                    o.alb = [0.012, 0.010, 0.014];
                    o.spec = 0.55;
                    // Glowing crimson/amber vein tips
                    let tip_dist = if from_floor {
                        (reach - py).abs()
                    } else {
                        (reach * 0.75 - (2.9 - py)).abs()
                    };
                    if tip_dist < 0.14 {
                        let beat = 0.75 + 0.55 * ctx.poster_glow;
                        o.em = add3(o.em, scale3([1.2, 0.18, 0.08], beat * skin_mix));
                    }
                }
            }

            // Wet floor splashes
            if f.nrm[1] > 0.5 && py < 0.08 && n2 > 0.56 {
                o.alb = scale3(o.alb, 0.55);
                o.refl = mix(o.refl, 0.72, skin_mix);
            }
        }

        // 5: Old Days (mint #5c9473 / cream #ccb98c walls, dark band at 1.25m, terrazzo chips, faded warm posters)
        5 => {
            if m == mat::WALL {
                let mint = srgb_to_lin_approx([0.361, 0.580, 0.451]); // #5c9473
                let cream = srgb_to_lin_approx([0.800, 0.725, 0.549]); // #ccb98c
                let dark = srgb_to_lin_approx([0.16, 0.22, 0.18]);
                let target = if (py - 1.25).abs() < 0.07 {
                    dark
                } else if py < 1.25 {
                    mint
                } else {
                    cream
                };
                o.alb = mix3(o.alb, target, skin_mix * 0.88);
            } else if m == mat::FLOOR {
                let gx = fast_floor_i(px * 14.0);
                let gz = fast_floor_i(pz * 14.0);
                let h = hi2(gx, gz);
                let warm = if h > 0.82 {
                    [0.48, 0.36, 0.22]
                } else if h < 0.18 {
                    [0.14, 0.19, 0.16]
                } else {
                    [0.36, 0.33, 0.26]
                };
                o.alb = mix3(o.alb, warm, skin_mix * 0.65);
            } else if m == mat::POSTER {
                let lum = o.alb[0] * 0.299 + o.alb[1] * 0.587 + o.alb[2] * 0.114;
                let sepia = [lum * 1.08, lum * 0.92, lum * 0.66];
                o.alb = mix3(o.alb, sepia, skin_mix * 0.62);
            }
        }

        _ => {}
    }
}

/// Rain overlay (`rain[0] > 0.01 && m != POSTER && m != LAMP`).
fn apply_rain(ctx: &SceneCtx, f: &FragIn, o: &mut MatOut, bay: f32) {
    let amt = ctx.rain[0];
    let wet = vnoise(f.pos[0] * 1.4, f.pos[2] * 1.4) * 0.75 + bay * 0.25;
    if wet > amt * 1.15 {
        return;
    }

    if f.nrm[1] > 0.5 && f.pos[1] < 0.12 {
        // Reflective wet floor with expanding concentric raindrop ripples
        o.alb = scale3(o.alb, mix(1.0, 0.62, amt));
        o.refl = mix(o.refl, 0.78, amt);
        o.spec = mix(o.spec, 0.72, amt);
        let gx = fast_floor_i(f.pos[0] * 2.2);
        let gz = fast_floor_i(f.pos[2] * 2.2);
        let phase = fract(ctx.time * 1.45 + hi2(gx, gz));
        let rx = fract(f.pos[0] * 2.2) - 0.5;
        let rz = fract(f.pos[2] * 2.2) - 0.5;
        let r = len2(rx, rz);
        let ring = (1.0 - ((r - phase * 0.44).abs() * 40.0).clamp(0.0, 1.0)) * (1.0 - phase);
        o.spec += ring * 0.45 * amt;
    } else if f.nrm[1].abs() < 0.5 {
        // Darkened wet walls with animated sliding water beads
        o.alb = scale3(o.alb, mix(1.0, 0.74, amt));
        o.spec = mix(o.spec, 0.55, amt);
        let col_x = fast_floor_i((f.pos[0] + f.pos[2]) * 6.0);
        let speed = 0.65 + hi2(col_x, 19) * 0.9;
        let bead_y = fract(f.pos[1] * 0.9 + ctx.time * speed + hi2(col_x, 73));
        let bx = fract((f.pos[0] + f.pos[2]) * 6.0) - 0.5;
        if bx.abs() < 0.14 && bead_y < 0.16 {
            o.spec += 0.55 * amt;
            o.alb = mix3(o.alb, [0.45, 0.52, 0.58], 0.22 * amt);
        }
    }
}

/// Representative reflection-ray point on axis-aligned ceiling tube segment (`len = 1.24`).
#[inline(always)]
fn spec_rep_on_ceil_seg(p: [f32; 3], r: [f32; 3], seg_a: [f32; 3], axis_z: bool) -> [f32; 3] {
    const LEN: f32 = 1.24;
    const LEN2: f32 = LEN * LEN;
    let l0 = sub3(seg_a, p);
    let r_dot_l0 = dot3(r, l0);
    if axis_z {
        let r_dot_ld = r[2] * LEN;
        let l0_dot_ld = l0[2] * LEN;
        let denom = LEN2 - r_dot_ld * r_dot_ld;
        let t = if denom.abs() > 1e-5 {
            ((r_dot_l0 * r_dot_ld - l0_dot_ld) / denom).clamp(0.0, 1.0)
        } else {
            0.5
        };
        [seg_a[0], seg_a[1], seg_a[2] + LEN * t]
    } else {
        let r_dot_ld = r[0] * LEN;
        let l0_dot_ld = l0[0] * LEN;
        let denom = LEN2 - r_dot_ld * r_dot_ld;
        let t = if denom.abs() > 1e-5 {
            ((r_dot_l0 * r_dot_ld - l0_dot_ld) / denom).clamp(0.0, 1.0)
        } else {
            0.5
        };
        [seg_a[0] + LEN * t, seg_a[1], seg_a[2]]
    }
}

/// Exact Blinn-Phong `pow(dot(n, normalize(l_unit + v_dir)), shin)` without computing
/// `sqrt(|l_unit + v_dir|^2)`. All material `shin` values are even (`6..=64`), so
/// `ndoth^shin == (ndoth^2)^(shin / 2)` is exact.
#[inline(always)]
fn blinn_spec(n: [f32; 3], l_unit: [f32; 3], v_dir: [f32; 3], ndotv: f32, shin: u8) -> f32 {
    let h_num = dot3(n, l_unit) + ndotv;
    if h_num <= 0.0 {
        return 0.0;
    }
    let h_len2 = 2.0 + 2.0 * dot3(l_unit, v_dir);
    if h_len2 <= 1e-12 {
        return 0.0;
    }
    let ndoth2 = (h_num * h_num) / h_len2;
    // For shin >= 16, ndoth2 < 0.15 yields < 2.5e-7 (invisible after 6-level sqrt quantization)
    if shin >= 16 && ndoth2 < 0.15 {
        return 0.0;
    }
    pow_u8(ndoth2, shin >> 1)
}

#[inline(always)]
fn quant_sqrt_inv(v: f32, levels: f32, inv_levels: f32, bay: f32) -> f32 {
    if v <= 0.0 {
        return 0.0;
    }
    let q = ((v.sqrt() * levels + bay) as u32) as f32 * inv_levels;
    q * q
}

/// Main `scene_fs` fragment shader. Returns `None` on alpha cutout discard.
#[inline(always)]
pub fn shade_scene(
    ctx: &SceneCtx,
    f: &FragIn,
    mut light_cache: Option<&mut LightCache>,
) -> Option<[f32; 3]> {
    let bay = bay4(f.sx, f.sy);
    let (skin_id, skin_mix) = if f.flat_skin_id >= 0 {
        (f.flat_skin_id as i32, f.flat_skin_mix)
    } else {
        decode_skin(f.nrm_w)
    };

    // Evaluate base material first (handles alpha cutout for ATLAS / PLANT before any sqrt/div)
    let mut mt = eval_material(ctx, f, skin_id, skin_mix, bay);
    if mt.cut {
        return None;
    }

    let p = f.pos;
    let n = if f.nrm_unit { f.nrm } else { norm3(f.nrm) };
    let to_eye = sub3(ctx.eye, p);
    let dist = dot3(to_eye, to_eye).sqrt().max(1e-5);
    let v_dir = scale3(to_eye, dist.recip());

    // Void skin gate (`skin.x == 4 && skin.y > 0.01`)
    if skin_id == 4 && skin_mix > 0.01 {
        let tc_x = (f.uv[0] * TX).floor();
        let tc_y = (f.uv[1] * TX).floor();
        let g = vnoise(
            (tc_x + 0.5) / TX * 0.55 + 23.0,
            (tc_y + 0.5) / TX * 0.55 + 23.0,
        ) * 0.85
            + bay * 0.15;
        if g < skin_mix * 1.08 {
            return void_surface(ctx, f, bay, scale3(v_dir, -1.0), mt.alb);
        }
    } else if skin_id > 0 && skin_mix > 0.01 {
        apply_weather(ctx, f, &mut mt, skin_id, skin_mix, bay);
    }

    // Rain overlay (`rain.x > 0.01 && m != 8 && m != 9`)
    if ctx.rain[0] > 0.01 && f.mat[0] != mat::POSTER && f.mat[0] != mat::LAMP {
        apply_rain(ctx, f, &mut mt, bay);
    }

    let ndotv = dot3(n, v_dir).clamp(0.0, 1.0);
    let has_spec = mt.spec > 0.01;
    let has_water = ctx.water[3] > 0.0;

    // 24 texel/m world-snapped lighting lookup / evaluation
    let qx = fast_floor_i(p[0] * TX);
    let qy = fast_floor_i(p[1] * TX);
    let qz = fast_floor_i(p[2] * TX);
    let shin_key = if has_spec { mt.shin } else { 0 };
    let nx_k = ((n[0] * 15.0 + 15.5) as i32).clamp(0, 31) as u64;
    let ny_k = ((n[1] * 15.0 + 15.5) as i32).clamp(0, 31) as u64;
    let nz_k = ((n[2] * 15.0 + 15.5) as i32).clamp(0, 31) as u64;
    let cache_key = (1u64 << 63)
        | ((qx as u64) & 0x3fff)
        | (((qy as u64) & 0xff) << 14)
        | (((qz as u64) & 0x3fff) << 22)
        | ((nx_k | (ny_k << 5) | (nz_k << 10)) << 36)
        | (((shin_key as u64) & 0x7f) << 51);
    let cache_slot = ((qx.wrapping_mul(73) ^ qy.wrapping_mul(31) ^ qz.wrapping_mul(131)) as usize)
        & LIGHT_CACHE_MASK;

    let (light, spec_raw, water_glow, raw_ao) = if let Some(ref cache) = light_cache
        && cache.entries[cache_slot].gen_id == cache.gen_id
        && cache.entries[cache_slot].key == cache_key
    {
        let e = cache.entries[cache_slot];
        (e.light, e.spec_raw, e.water_glow, e.raw_ao)
    } else {
        // 3x3 cell lighting loop accelerated via precomputed `LightGrid` bitmasks
        const OFFSETS: [(i32, i32); 9] = [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (0, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ];

        const INV_TX: f32 = 1.0 / TX;
        let ps = [
            (qx as f32 + 0.5) * INV_TX,
            (qy as f32 + 0.5) * INV_TX,
            (qz as f32 + 0.5) * INV_TX,
        ];
        // Since 4.0 * 24 = 96 is exact, `ps` is guaranteed in the exact same cell as `p`.
        let ci = qx.div_euclid(96);
        let cj = qz.div_euclid(96);
        let c_cell = ctx.light_grid.cell(ci, cj);
        let vs = v_dir;
        let ndotv_s = dot3(n, vs);
        let refl_dir = if has_spec {
            sub3(scale3(n, 2.0 * ndotv_s), vs)
        } else {
            [0.0; 3]
        };

        let mut light = [0.055, 0.060, 0.068];
        let mut spec_raw = [0.0_f32; 3];
        let mut water_glow = [0.0_f32; 3];

        // Active secondary lights in 3x3 neighborhood (portal-culled)
        let mut sm = c_cell.sec_mask;
        if sm != 0 {
            let slut = sec_att_lut();
            while sm != 0 {
                let bit = sm.trailing_zeros() as usize;
                sm &= sm - 1;
                let (di, dj) = OFFSETS[bit];
                let li = ci + di;
                let lj = cj + dj;
                let l_cell = ctx.light_grid.cell(li, lj);
                let lp = l_cell.sec_pos;
                let lvec = sub3(lp, ps);
                let d2 = dot3(lvec, lvec);
                if d2 < SEC_D2_MAX {
                    let n_dot_lvec = dot3(n, lvec);
                    if n_dot_lvec > 0.0 {
                        let [inv_dl, att] = if d2 >= 0.08 {
                            slut[(d2 * SEC_LUT_SCALE) as usize]
                        } else {
                            let inv_dl = d2.sqrt().max(1e-4).recip();
                            let ta = 1.0 - d2 * (1.0 / SEC_D2_MAX);
                            [inv_dl, (ta * ta) / (1.0 + 0.45 * d2)]
                        };
                        let w = att * l_cell.sec_str;
                        if w > 1e-4 && !SceneCtx::occ_shadow(c_cell, l_cell, bit == 4, ps, lp) {
                            let scol = l_cell.sec_col;
                            let lw = (n_dot_lvec * inv_dl) * w;
                            light[0] += scol[0] * lw;
                            light[1] += scol[1] * lw;
                            light[2] += scol[2] * lw;
                            if has_spec {
                                let ln = scale3(lvec, inv_dl);
                                let sp = blinn_spec(n, ln, vs, ndotv_s, mt.shin) * w;
                                spec_raw[0] += scol[0] * sp;
                                spec_raw[1] += scol[1] * sp;
                                spec_raw[2] += scol[2] * sp;
                            }
                        }
                    }
                }
            }
        }

        // Active ceiling line-segment area lights in 3x3 neighborhood (portal-culled)
        let mut cm = c_cell.ceil_mask;
        if cm != 0 {
            let clut = ceil_att_lut();
            while cm != 0 {
                let bit = cm.trailing_zeros() as usize;
                cm &= cm - 1;
                let (di, dj) = OFFSETS[bit];
                let li = ci + di;
                let lj = cj + dj;
                let l_cell = ctx.light_grid.cell(li, lj);

                let cx = (li as f32 + 0.5) * CS;
                let cz = (lj as f32 + 0.5) * CS;
                let cy = l_cell.ceil_y;
                let (seg_a, seg_b, lp) = if l_cell.ceil_axis_z {
                    let a = [cx, cy, cz - 0.62];
                    let b = [cx, cy, cz + 0.62];
                    let lp = [cx, cy, ps[2].clamp(a[2], b[2])];
                    (a, b, lp)
                } else {
                    let a = [cx - 0.62, cy, cz];
                    let b = [cx + 0.62, cy, cz];
                    let lp = [ps[0].clamp(a[0], b[0]), cy, cz];
                    (a, b, lp)
                };

                let lvec = sub3(lp, ps);
                let d2 = dot3(lvec, lvec);
                if d2 < CEIL_D2_MAX {
                    let n_dot_lvec = dot3(n, lvec);
                    if !has_water
                        && n_dot_lvec <= 0.0
                        && (!has_spec
                            || (dot3(n, sub3(seg_a, ps)) <= 0.0 && dot3(n, sub3(seg_b, ps)) <= 0.0))
                    {
                        continue;
                    }
                    let [inv_dl, att] = if d2 >= 0.08 {
                        clut[(d2 * CEIL_LUT_SCALE) as usize]
                    } else {
                        let inv_dl = d2.sqrt().max(1e-4).recip();
                        let ta = 1.0 - d2 * (1.0 / CEIL_D2_MAX);
                        [inv_dl, (ta * ta) / (1.0 + 0.32 * d2)]
                    };
                    let ln_y = lvec[1] * inv_dl;
                    let em = 0.3 + 0.7 * (ln_y * 1.2).clamp(0.0, 1.0);
                    let w = att * em * l_cell.ceil_bright_ls;
                    if w > 1e-4 && !SceneCtx::occ_shadow(c_cell, l_cell, bit == 4, ps, lp) {
                        let lcol = l_cell.ceil_lcol;
                        let ndotl = (n_dot_lvec * inv_dl).max(0.0);
                        let lw = ndotl * w;
                        light[0] += lcol[0] * lw;
                        light[1] += lcol[1] * lw;
                        light[2] += lcol[2] * lw;

                        if has_water {
                            let wg = att * l_cell.ceil_bright;
                            water_glow[0] += lcol[0] * wg * 0.02;
                            water_glow[1] += lcol[1] * wg * 0.03;
                            water_glow[2] += lcol[2] * wg * 0.04;
                        }

                        if has_spec && dot3(refl_dir, lvec) > -0.62 {
                            let sp_pt =
                                spec_rep_on_ceil_seg(ps, refl_dir, seg_a, l_cell.ceil_axis_z);
                            let slv_raw = sub3(sp_pt, ps);
                            let sl2 = dot3(slv_raw, slv_raw);
                            let inv_sl = if (0.08..CEIL_D2_MAX).contains(&sl2) {
                                clut[(sl2 * CEIL_LUT_SCALE) as usize][0]
                            } else {
                                sl2.sqrt().max(1e-4).recip()
                            };
                            let slv = scale3(slv_raw, inv_sl);
                            let sp = blinn_spec(n, slv, vs, ndotv_s, mt.shin) * w * 0.85;
                            spec_raw[0] += lcol[0] * sp;
                            spec_raw[1] += lcol[1] * sp;
                            spec_raw[2] += lcol[2] * sp;
                        }
                    }
                }
            }
        }

        // Analytic cell AO
        let lx = fract(ps[0] * 0.25);
        let lz = fract(ps[2] * 0.25);
        let wall_d = lx.min(1.0 - lx).min(lz.min(1.0 - lz));
        let ceil_y = c_cell.ceil;
        let vert_d = ps[1].max(0.0).min((ceil_y - ps[1]).max(0.0));
        let raw_ao = (0.52 + 0.48 * smoothstep(0.0, 0.26, wall_d) * smoothstep(0.0, 0.35, vert_d))
            .clamp(0.35, 1.0);

        if let Some(ref mut cache) = light_cache {
            cache.entries[cache_slot] = LightCacheEntry {
                key: cache_key,
                gen_id: cache.gen_id,
                raw_ao,
                light,
                spec_raw,
                water_glow,
            };
        }
        (light, spec_raw, water_glow, raw_ao)
    };

    let ao = ((raw_ao * 6.0 + bay) as u32 as f32 * (1.0 / 6.0)).clamp(0.35, 1.0);
    let spec = [
        spec_raw[0] * mt.spec,
        spec_raw[1] * mt.spec,
        spec_raw[2] * mt.spec,
    ];

    // Quantize `light` to 9 sqrt levels + Bayer, `spec` to 6 sqrt levels + Bayer
    const INV_9: f32 = 1.0 / 9.0;
    const INV_6: f32 = 1.0 / 6.0;
    let ql = [
        quant_sqrt_inv(light[0] * ao, 9.0, INV_9, bay),
        quant_sqrt_inv(light[1] * ao, 9.0, INV_9, bay),
        quant_sqrt_inv(light[2] * ao, 9.0, INV_9, bay),
    ];
    let qs = if spec[0] > 0.0 || spec[1] > 0.0 || spec[2] > 0.0 {
        [
            quant_sqrt_inv(spec[0], 6.0, INV_6, bay),
            quant_sqrt_inv(spec[1], 6.0, INV_6, bay),
            quant_sqrt_inv(spec[2], 6.0, INV_6, bay),
        ]
    } else {
        [0.0; 3]
    };

    let mut col = add3(add3(mul3(mt.alb, ql), qs), mt.em);

    // Underwater caustics & waterline rim (`|p.y - lvl| < 0.035`)
    if has_water {
        let lvl = water_h(p[0], p[2], ctx.water, ctx.bore);
        if lvl > -9.0 {
            if p[1] < lvl {
                let ca = caustic(p[0], p[2], ctx.wtime);
                let depth_fade = fast_exp_neg((lvl - p[1]) * 0.55);
                let ca_str = ca * depth_fade * 0.42 * (0.35 + 0.65 * n[1].max(0.0));
                col[0] += ca_str * 0.35;
                col[1] += ca_str * 0.85;
                col[2] += ca_str * 0.95;
            }
            let rim = (p[1] - lvl).abs();
            if rim < 0.035 {
                let rf = (1.0 - rim * (1.0 / 0.035)) * 0.38;
                col[0] += rf * 0.55;
                col[1] += rf * 0.85;
                col[2] += rf * 0.95;
            }
        }
    }

    // Mirror floor reflection lookup with per-tile jitter `0.008` and Fresnel
    if !ctx.mirror_pass
        && ctx.refl_on
        && mt.refl > 0.01
        && n[1] > 0.5
        && p[1] < 0.05
        && let Some(mbuf) = ctx.mirror_buf
    {
        let tx = (p[0] * 2.0).floor() as i32;
        let tz = (p[2] * 2.0).floor() as i32;
        let jx = (hi2(tx, tz) - 0.5) * 0.016;
        let jy = (hi2(tx + 41, tz - 29) - 0.5) * 0.016;
        let su = ((f.sx as f32 + 0.5) * ctx.inv_w + jx).clamp(0.0, 0.9999);
        let sv = ((f.sy as f32 + 0.5) * ctx.inv_h + jy).clamp(0.0, 0.9999);
        let mx = ((su * ctx.mirror_w as f32) as usize).min(ctx.mirror_w - 1);
        let my = ((sv * ctx.mirror_h as f32) as usize).min(ctx.mirror_h - 1);
        let rcol = mbuf[my * ctx.mirror_w + mx];
        let om = 1.0 - ndotv;
        let om2 = om * om;
        let f_pow = om2 * om2;
        let fresnel = mix(0.07, 0.32, f_pow) * mt.refl;
        col = mix3(col, rcol, fresnel.clamp(0.0, 0.65));
    }

    // Flash `+ flash * mt.alb * 0.9`
    if ctx.flash > 0.001 {
        let fl_s = ctx.flash * 0.9;
        col[0] += mt.alb[0] * fl_s;
        col[1] += mt.alb[1] * fl_s;
        col[2] += mt.alb[2] * fl_s;
    }

    // 10-step quantized fog `1 - exp(-max(dist - wpth, 0) * 0.04)`
    let wpth = if has_water {
        water_path(ctx.eye, p, dist, ctx.water, ctx.bore)
    } else {
        0.0
    };
    let air_d = (dist - wpth).max(0.0);
    let fog_f = (((1.0 - fast_exp_neg(air_d * 0.04)) * 10.0 + bay) as u32 as f32 * 0.1).min(1.0);
    col = mix3(col, ctx.fog, fog_f);

    // Underwater absorption + tint
    if wpth > 1e-5 {
        col = water_tint(col, wpth, bay, water_glow);
    }

    Some(col)
}

/// `sky_fs`: Nebula gas bands, 3-scale quantized direction stars with twinkle
/// & color tint, and wireframe ringed planet at `normalize(0.62, 0.24, -0.74)`.
pub fn shade_sky(rd_in: [f32; 3], time: f32, hue: [f32; 3]) -> [f32; 3] {
    const P_DIR: [f32; 3] = [0.623_359_3, 0.241_300_4, -0.744_009_5];
    const R_NRM: [f32; 3] = [0.220_876_7, 0.913_626_5, 0.341_354_9];
    const P_DIST: f32 = 10.0;
    const P_RAD: f32 = 1.15;
    const PC: [f32; 3] = [P_DIR[0] * P_DIST, P_DIR[1] * P_DIST, P_DIR[2] * P_DIST];
    const PC_DOT_RNRM: f32 = PC[0] * R_NRM[0] + PC[1] * R_NRM[1] + PC[2] * R_NRM[2];

    let rd = norm3(rd_in);

    // Nebula gas bands
    let band = fast_sin(rd[1] * 4.5 + fast_sin(rd[0] * 3.1 + rd[2] * 2.7) * 0.85) * 0.5 + 0.5;
    let neb1 = vnoise(rd[0] * 3.5 + rd[2] * 2.0, rd[1] * 4.0 + time * 0.015);
    let neb2 = vnoise(rd[2] * 6.5 - rd[0] * 3.0, rd[1] * 7.0 - time * 0.01);
    let g_raw = band * neb1 * 0.65 + neb2 * 0.25;
    let gas = g_raw * g_raw;
    let base_a = [0.006, 0.009, 0.022];
    let neb_col = mix3([0.06, 0.04, 0.16], scale3(hue, 0.18), 0.35);
    let mut col = add3(base_a, scale3(neb_col, gas * 0.85));

    // 3-scale quantized direction stars (using fast_atan2 / fast_asin)
    let phi = fast_atan2(rd[2], rd[0]);
    let theta = fast_asin(rd[1]);
    for &(scale, thresh, gain) in &[
        (42.0_f32, 0.965_f32, 1.35_f32),
        (88.0, 0.978, 0.95),
        (156.0, 0.986, 0.65),
    ] {
        let px = phi * scale;
        let py = theta * scale;
        let sx_f = px.floor();
        let sy_f = py.floor();
        let sx = sx_f as i32;
        let sy = sy_f as i32;
        let h = hi2(sx, sy);
        if h > thresh {
            let fx = (px - sx_f) - 0.5;
            let fy = (py - sy_f) - 0.5;
            let d2 = fx * fx + fy * fy;
            if d2 < 0.26 * 0.26 {
                let d = d2.sqrt();
                let tw = 0.62 + 0.38 * (time * (2.2 + hi2(sx + 7, sy) * 3.5) + h * 40.0).sin();
                let b = (1.0 - d * (1.0 / 0.26)) * tw * gain;
                let tint_h = hi2(sx - 13, sy + 29);
                let scol = if tint_h < 0.33 {
                    [0.72, 0.86, 1.0]
                } else if tint_h < 0.66 {
                    [1.0, 0.92, 0.78]
                } else {
                    [0.85, 0.96, 1.0]
                };
                col[0] += scol[0] * b;
                col[1] += scol[1] * b;
                col[2] += scol[2] * b;
            }
        }
    }

    // Bounding-cone reject: planet + outer ring subtend < 16 deg around P_DIR (b_proj > 9.4)
    let b_proj = dot3(rd, PC);
    if b_proj > 9.4 {
        let mut hit_sphere = false;
        let mut t_sphere = f32::INFINITY;

        let d2 = P_DIST * P_DIST - b_proj * b_proj;
        if d2 < P_RAD * P_RAD {
            t_sphere = b_proj - (P_RAD * P_RAD - d2).sqrt();
            hit_sphere = true;
            let hp = sub3(scale3(rd, t_sphere), PC);
            let hn = scale3(hp, 1.0 / P_RAD);
            let lon = fast_atan2(hn[2], hn[0]) + time * 0.08;
            let lat = fast_asin(hn[1]);
            let g_lon = (fract(lon * 3.819_718_6) - 0.5).abs(); // 12 meridians
            let g_lat = (fract(lat * 3.819_718_6) - 0.5).abs();
            let wire = smoothstep(0.06, 0.015, g_lon.min(g_lat));
            let lm = (1.0 - (-dot3(hn, rd)).max(0.0)).max(0.0);
            let limb = lm * lm * lm.sqrt().sqrt();
            let pcol = mix3([0.08, 0.24, 0.42], [0.35, 0.85, 1.0], wire.max(limb * 0.75));
            col = mix3([0.01, 0.02, 0.04], pcol, 0.92);
        }

        // Tilted striped ring around planet center
        let denom = dot3(rd, R_NRM);
        if denom.abs() > 1e-4 {
            let t_ring = PC_DOT_RNRM / denom;
            if t_ring > 0.0 && (!hit_sphere || t_ring < t_sphere) {
                let rp = sub3(scale3(rd, t_ring), PC);
                let rr2 = dot3(rp, rp);
                if rr2 > (P_RAD * 1.38) * (P_RAD * 1.38) && rr2 < (P_RAD * 2.35) * (P_RAD * 2.35) {
                    let rr = rr2.sqrt();
                    let u = (rr - P_RAD * 1.38) * (1.0 / (P_RAD * 0.97));
                    let stripe = ((u * 26.0).sin() * 0.5 + 0.5).sqrt();
                    let gap = smoothstep(0.02, 0.08, (u - 0.58).abs());
                    let rcol = mix3([0.16, 0.48, 0.72], [0.55, 0.90, 1.0], stripe);
                    let alpha = (0.35 + 0.45 * stripe)
                        * gap
                        * smoothstep(0.0, 0.08, u)
                        * smoothstep(1.0, 0.92, u);
                    col = mix3(col, rcol, alpha.clamp(0.0, 0.85));
                }
            }
        }
    }

    col
}

/// Analytical water height and normal `(h, normal)` for `water_vs` / `water_fs`.
#[inline]
pub fn water_height_and_normal(
    x: f32,
    z: f32,
    t: f32,
    water: [f32; 4],
    bore: f32,
) -> (f32, [f32; 3], f32) {
    let dx = x - water[0];
    let dz = z - water[1];
    let r = len2(dx, dz).max(1e-5);
    let front = water[2] - r;
    if water[3] <= 0.0 || front <= 0.0 {
        return (-10.0, [0.0, 1.0, 0.0], 0.0);
    }

    let e10 = fast_exp_neg(front * 0.1);
    let e4 = fast_exp_neg(front * 4.0);
    let e3 = fast_exp_neg(front * (1.0 / 3.0));
    let base_h = water[3] * (1.0 - e10) + bore * 0.45 * (1.0 - e4) * e3;
    // d(base_h)/d(front)
    let db_df =
        (water[3] * 0.1) * e10 + bore * 0.45 * (4.0 * e4 * e3 - (1.0 - e4) * e3 * (1.0 / 3.0));
    let inv_r = r.recip();
    let df_dx = -dx * inv_r;
    let df_dz = -dz * inv_r;

    let amp = 1.0 + 2.5 * bore * fast_exp_neg(front.max(0.0) * 0.25);
    let ax = x * 1.3 + t * 1.7;
    let az = z * 1.1 - t * 1.3;
    let b = (x + z) * 2.3 + t * 2.9;

    let (sax, cax) = ax.sin_cos();
    let (saz, caz) = az.sin_cos();
    let (sb, cb) = b.sin_cos();

    let wv = (0.05 * sax * saz + 0.03 * sb) * amp;
    let dw_dx = (0.05 * 1.3 * cax * saz + 0.03 * 2.3 * cb) * amp;
    let dw_dz = (0.05 * 1.1 * sax * caz + 0.03 * 2.3 * cb) * amp;

    let dh_dx = db_df * df_dx + dw_dx;
    let dh_dz = db_df * df_dz + dw_dz;
    let nrm = norm3([-dh_dx, 1.0, -dh_dz]);
    let crest = (wv / (0.08 * amp).max(1e-4)).clamp(0.0, 1.0);
    (base_h + wv, nrm, crest)
}

/// `water_fs`: Analytical normal water shading with 3x3 ceiling light glow &
/// specular, Fresnel, foam crest, 9-level quantization, fog, `water_tint`.
/// Returns `[r, g, b, alpha]`.
pub fn shade_water(
    ctx: &SceneCtx,
    sx: i32,
    sy: i32,
    p: [f32; 3],
    nrm: [f32; 3],
    crest: f32,
) -> [f32; 4] {
    const OFFSETS: [(i32, i32); 9] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (0, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];

    let bay = bay4(sx, sy);
    let to_eye = sub3(ctx.eye, p);
    let dist = dot3(to_eye, to_eye).sqrt().max(1e-5);
    let v_dir = scale3(to_eye, dist.recip());
    let mut n = norm3(nrm);
    if dot3(n, v_dir) < 0.0 {
        n = scale3(n, -1.0);
    }

    let ci = (p[0] * 0.25).floor() as i32;
    let cj = (p[2] * 0.25).floor() as i32;
    let mut glow = [0.015, 0.055, 0.072];
    let mut spec = [0.0_f32; 3];

    let mut wm = ctx.light_grid.cell(ci, cj).water_ceil_mask;
    while wm != 0 {
        let bit = wm.trailing_zeros() as usize;
        wm &= wm - 1;
        let (di, dj) = OFFSETS[bit];
        let li = ci + di;
        let lj = cj + dj;
        let l_cell = ctx.light_grid.cell(li, lj);
        let lp = [
            (li as f32 + 0.5) * CS,
            l_cell.ceil_y,
            (lj as f32 + 0.5) * CS,
        ];
        let lvec = sub3(lp, p);
        let d2 = dot3(lvec, lvec);
        if d2 < 42.0 {
            let ln = scale3(lvec, d2.sqrt().max(1e-4).recip());
            let t_att = 1.0 - d2 * (1.0 / 42.0);
            let att = (t_att * t_att) / (1.0 + 0.32 * d2);
            let lcol = l_cell.ceil_lcol;
            let w = att * l_cell.ceil_bright_ls;
            glow[0] += lcol[0] * w * 0.14;
            glow[1] += lcol[1] * w * 0.24;
            glow[2] += lcol[2] * w * 0.28;
            let hdir = norm3(add3(ln, v_dir));
            let ndoth = dot3(n, hdir);
            if ndoth > 0.0 {
                let sp = pow_u8(ndoth, 48) * w * 1.15;
                spec[0] += lcol[0] * sp;
                spec[1] += lcol[1] * sp;
                spec[2] += lcol[2] * sp;
            }
        }
    }

    let ndotv = dot3(n, v_dir).clamp(0.0, 1.0);
    let om = 1.0 - ndotv;
    let om2 = om * om;
    let fres = 0.06 + 0.94 * (om2 * om2);

    // Foam crest near bore front and high wave peaks
    let front = ctx.water[2] - len2(p[0] - ctx.water[0], p[2] - ctx.water[1]);
    let bore_foam = ctx.bore * smoothstep(2.6, 0.0, front.max(0.0)) * 0.85;
    let foam_n = vnoise(p[0] * 3.8 + ctx.wtime * 0.9, p[2] * 3.8 - ctx.wtime * 0.7);
    let foam = ((crest * 0.65 + bore_foam) * smoothstep(0.32, 0.78, foam_n)).clamp(0.0, 1.0);

    let mut col = add3(scale3(glow, 0.75 + 0.65 * fres), spec);
    col = mix3(col, [0.76, 0.90, 0.95], foam * 0.82);

    // 9-level quantization
    const INV_9: f32 = 1.0 / 9.0;
    col = [
        quant_sqrt_inv(col[0], 9.0, INV_9, bay),
        quant_sqrt_inv(col[1], 9.0, INV_9, bay),
        quant_sqrt_inv(col[2], 9.0, INV_9, bay),
    ];

    // Fog + water_tint
    let wpth = water_path(ctx.eye, p, dist, ctx.water, ctx.bore);
    let air_d = (dist - wpth).max(0.0);
    let fog_f = (((1.0 - fast_exp_neg(air_d * 0.04)) * 10.0 + bay) as u32 as f32 * 0.1).min(1.0);
    col = mix3(col, ctx.fog, fog_f);
    col = water_tint(col, wpth, bay, [0.01, 0.02, 0.03]);

    let alpha = (0.42 + 0.48 * fres + foam * 0.35).clamp(0.0, 0.94);
    [col[0], col[1], col[2], alpha]
}

/// `part_fs`: Point sprite shader for bubbles (`kind == 0`), spray droplets
/// (`kind == 1`), and rain streaks (`kind == 2`). Returns `Some([r, g, b, a])`.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn shade_particle(
    ctx: &SceneCtx,
    sx: i32,
    sy: i32,
    pos: [f32; 3],
    base_col: [f32; 3],
    kind: i32,
    qx: f32,
    qy: f32,
) -> Option<[f32; 4]> {
    let mut col = base_col;
    let alpha = match kind {
        // 0: Bubble (square pixel ring with bright top-left corner, a = 0.75)
        0 => {
            let m = qx.abs().max(qy.abs());
            if m > 0.95 || m < 0.52 {
                return None;
            }
            if qx < -0.25 && qy > 0.25 {
                col = [
                    (col[0] + 0.55).min(1.6),
                    (col[1] + 0.55).min(1.6),
                    (col[2] + 0.55).min(1.6),
                ];
            }
            0.75
        }
        // 2: Rain streak (`|qx| <= 0.12`, a = 0.55)
        2 => {
            if qx.abs() > 0.12 {
                return None;
            }
            0.55 * (1.0 - qy.abs()).clamp(0.2, 1.0)
        }
        // 1: Spray droplet (`a = 1.0`)
        _ => {
            if qx * qx + qy * qy > 0.92 {
                return None;
            }
            1.0
        }
    };

    let bay = bay4(sx, sy);
    let to_eye = sub3(ctx.eye, pos);
    let dist = dot3(to_eye, to_eye).sqrt();
    let wpth = if ctx.water[3] > 0.0 {
        water_path(ctx.eye, pos, dist, ctx.water, ctx.bore)
    } else {
        0.0
    };
    let air_d = (dist - wpth).max(0.0);
    let fog_f = (((1.0 - fast_exp_neg(air_d * 0.04)) * 10.0 + bay) as u32 as f32 * 0.1).min(1.0);
    col = mix3(col, ctx.fog, fog_f);
    if wpth > 1e-5 {
        col = water_tint(col, wpth, bay, [0.0, 0.0, 0.0]);
    }
    Some([col[0], col[1], col[2], alpha])
}
