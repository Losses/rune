//! Software fragment shaders for Endless Subway (`common`, `scene_fs`,
//! `sky_fs`, `water_fs`, and `part_fs`), ported 1:1 from `subway-loop-v12.html`.

use fearless_simd::{Simd, prelude::*};

use super::atlas::Atlas;
use super::covers::CoverBank;
use super::math::{WIN, mat};
use super::world::World;

pub const TX: f32 = 24.0;
pub const LS: f32 = 3.1;

/// 4x4 ordered Bayer dither matrix.
pub const BM: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// Display-space sRGB palette matching `PAL_HEX` / `hex2lin` in `subway-loop-v12.html`.
/// `eval_material` applies `o.alb *= o.alb` at the end to convert display space to linear space.
const PAL_SRGB: [[f32; 3]; 16] = [
    [
        0xe9 as f32 / 255.0,
        0xe9 as f32 / 255.0,
        0xe4 as f32 / 255.0,
    ], // 0  WHITE  #e9e9e4
    [
        0x2b as f32 / 255.0,
        0x2d as f32 / 255.0,
        0x31 as f32 / 255.0,
    ], // 1  FRAME  #2b2d31
    [
        0xa7 as f32 / 255.0,
        0xab as f32 / 255.0,
        0xae as f32 / 255.0,
    ], // 2  STEEL  #a7abae
    [
        0xc9 as f32 / 255.0,
        0xb9 as f32 / 255.0,
        0x8f as f32 / 255.0,
    ], // 3  LOCKER #c9b98f
    [
        0x7f as f32 / 255.0,
        0x8f as f32 / 255.0,
        0xa0 as f32 / 255.0,
    ], // 4  DOOR   #7f8fa0
    [
        0xc8 as f32 / 255.0,
        0x30 as f32 / 255.0,
        0x2c as f32 / 255.0,
    ], // 5  RED    #c8302c
    [
        0xe3 as f32 / 255.0,
        0xb2 as f32 / 255.0,
        0x1c as f32 / 255.0,
    ], // 6  NOSE   #e3b21c
    [
        0xc4 as f32 / 255.0,
        0x26 as f32 / 255.0,
        0x2e as f32 / 255.0,
    ], // 7  VRED   #c4262e
    [
        0x2d as f32 / 255.0,
        0x5f as f32 / 255.0,
        0xa8 as f32 / 255.0,
    ], // 8  VBLUE  #2d5fa8
    [
        0xdc as f32 / 255.0,
        0xdc as f32 / 255.0,
        0xd6 as f32 / 255.0,
    ], // 9  VWHITE #dcdcd6
    [
        0x2a as f32 / 255.0,
        0xa3 as f32 / 255.0,
        0x9a as f32 / 255.0,
    ], // 10 TEAL   #2aa39a
    [
        0xe8 as f32 / 255.0,
        0x82 as f32 / 255.0,
        0x3a as f32 / 255.0,
    ], // 11 ORANGE #e8823a
    [
        0x4f as f32 / 255.0,
        0x9a as f32 / 255.0,
        0x3d as f32 / 255.0,
    ], // 12 GREEN  #4f9a3d
    [
        0x8a as f32 / 255.0,
        0x5b as f32 / 255.0,
        0xb5 as f32 / 255.0,
    ], // 13 PURPLE #8a5bb5
    [
        0x2f as f32 / 255.0,
        0x4f as f32 / 255.0,
        0x8f as f32 / 255.0,
    ], // 14 NAVY   #2f4f8f
    [
        0x9a as f32 / 255.0,
        0x6a as f32 / 255.0,
        0x3c as f32 / 255.0,
    ], // 15 WOOD   #9a6a3c
];

#[inline(always)]
fn pal_srgb(idx: u8) -> [f32; 3] {
    PAL_SRGB[(idx as usize) & 15]
}

const CEIL_D2_MAX: f32 = 42.0;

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

/// Fast accurate `atan2(y, x)` (max error < 5e-5 rad).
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

/// Fast accurate `asin(x)` for `x in [-1, 1]`.
#[inline(always)]
fn fast_asin(x: f32) -> f32 {
    use std::f32::consts::FRAC_PI_2;
    let ax = x.abs().min(1.0);
    let r = FRAC_PI_2
        - (1.0 - ax).sqrt()
            * (1.570_728_8 + ax * (-0.212_114_4 + ax * (0.074_261_0 - ax * 0.018_729_3)));
    if x < 0.0 { -r } else { r }
}

/// Fast periodic `sin(x)` (parabolic + refinement).
#[inline(always)]
fn fast_sin(x: f32) -> f32 {
    use std::f32::consts::{FRAC_1_PI, PI};
    let k = (x * (0.5 * FRAC_1_PI) + 0.5).floor();
    let y = x - k * (2.0 * PI);
    let s = y * (4.0 * FRAC_1_PI) - y * y.abs() * (4.0 * FRAC_1_PI * FRAC_1_PI);
    0.225 * (s * s.abs() - s) + s
}

#[inline(always)]
pub fn bay4(x: i32, y: i32) -> f32 {
    (BM[((x & 3) + ((y & 3) << 2)) as usize] as f32 + 0.5) / 16.0
}

#[inline(always)]
pub fn hu(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline(always)]
pub fn hi2(x: i32, y: i32) -> f32 {
    let h = hu((x as u32)
        .wrapping_mul(1973)
        .wrapping_add(hu((y as u32).wrapping_mul(9277).wrapping_add(26699))));
    (h & 0x00ff_ffff) as f32 / 16_777_216.0
}

#[inline(always)]
fn h3(qx: i32, qy: i32, qz: i32) -> f32 {
    let a = (qx.wrapping_add(4096) as u32).wrapping_mul(73_856_093);
    let b = (qy.wrapping_add(4096) as u32).wrapping_mul(19_349_663);
    let c = (qz.wrapping_add(4096) as u32).wrapping_mul(83_492_791);
    (hu(a ^ b ^ c) & 0x00ff_ffff) as f32 / 16_777_216.0
}

#[inline(always)]
fn step(edge: f32, x: f32) -> f32 {
    if x < edge { 0.0 } else { 1.0 }
}

#[inline(always)]
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline(always)]
pub fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline(always)]
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Branchless inline `floor(x) as i32`.
#[inline(always)]
pub fn fast_floor_i(x: f32) -> i32 {
    let i = x as i32;
    i - (x < i as f32) as i32
}

#[inline(always)]
pub fn fract(x: f32) -> f32 {
    x - fast_floor_i(x) as f32
}

#[inline(always)]
pub fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline(always)]
pub fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline(always)]
pub fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline(always)]
pub fn mul3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

#[inline(always)]
pub fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline(always)]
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
    const INV_24: f32 = 1.0 / 16_777_216.0;
    let ix = fast_floor_i(x);
    let iy = fast_floor_i(y);
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let x0 = (ix as u32).wrapping_mul(1973);
    let x1 = x0.wrapping_add(1973);
    let hy0 = hu((iy as u32).wrapping_mul(9277).wrapping_add(26699));
    let hy1 = hu(((iy + 1) as u32).wrapping_mul(9277).wrapping_add(26699));
    let a = (hu(x0.wrapping_add(hy0)) & 0x00ff_ffff) as f32 * INV_24;
    let b = (hu(x1.wrapping_add(hy0)) & 0x00ff_ffff) as f32 * INV_24;
    let c = (hu(x0.wrapping_add(hy1)) & 0x00ff_ffff) as f32 * INV_24;
    let d = (hu(x1.wrapping_add(hy1)) & 0x00ff_ffff) as f32 * INV_24;
    mix(mix(a, b, ux), mix(c, d, ux), uy)
}

/// Fast 1D slice of `vnoise(x, iy as f32)` when `y` is an integer constant (`fy == 0`).
#[inline(always)]
fn vnoise_const_y(x: f32, iy: i32) -> f32 {
    const INV_24: f32 = 1.0 / 16_777_216.0;
    let ix = fast_floor_i(x);
    let fx = x - ix as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let x0 = (ix as u32).wrapping_mul(1973);
    let x1 = x0.wrapping_add(1973);
    let hy = hu((iy as u32).wrapping_mul(9277).wrapping_add(26699));
    let a = (hu(x0.wrapping_add(hy)) & 0x00ff_ffff) as f32 * INV_24;
    let b = (hu(x1.wrapping_add(hy)) & 0x00ff_ffff) as f32 * INV_24;
    mix(a, b, ux)
}

#[inline(always)]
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

/// Exact `waterPath` from `common` in `subway-loop-v12.html`.
#[inline(always)]
pub fn water_path(cam: [f32; 3], p: [f32; 3], dist: f32, water: [f32; 4], bore: f32) -> f32 {
    if water[3] <= 0.0 {
        return 0.0;
    }
    let lc = water_h(cam[0], cam[2], water, bore);
    let lp = water_h(p[0], p[2], water, bore);
    if lc < -5.0 && lp < -5.0 {
        return 0.0;
    }
    let cu = cam[1] < lc;
    let pu = p[1] < lp;
    if cu && pu {
        return dist;
    }
    if cu {
        return dist * ((lc - cam[1]) / (p[1] - cam[1]).max(1e-3)).clamp(0.0, 1.0);
    }
    if pu {
        return dist * ((lp - p[1]) / (cam[1] - p[1]).max(1e-3)).clamp(0.0, 1.0);
    }
    0.0
}

#[inline(always)]
pub fn water_tint(col: [f32; 3], path: f32, bay: f32, glow: [f32; 3]) -> [f32; 3] {
    if path <= 0.0 {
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

#[inline(always)]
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

/// Pre-unpacked per-cell lighting, edge, door, and occlusion record matching `uStat` + `uDyn`
/// in `subway-loop-v12.html` verbatim.
#[derive(Clone, Copy, Default)]
pub struct CellLightData {
    /// Cell flag bitmask: bit 0 = exists, bit 1 = ceiling light, bit 2 = Z-axis fixture, bit 3 = secondary light.
    pub fl: u8,
    /// Edge codes: bits 0..2 = +X edge (`0` solid, `1` open, `2` doorway), bits 2..4 = +Z edge.
    pub edges: u8,
    /// Occluder box height `st(i, j, 0).b` (`<= 0.0` means no occluder).
    pub occ_top: f32,
    /// Ceiling height `st(i, j, 0).a`.
    pub ceil: f32,
    /// Occluder XZ AABB `[min_x, min_z, max_x, max_z]` (`st(i, j, 1)`).
    pub occ_b: [f32; 4],
    /// Doorway bounds `[dx_center, dx_half_w, dz_center, dz_half_w]` (`st(i, j, 3)`).
    pub doors: [f32; 4],
    /// Dynamic main light `dyn.rgb = c.lcol * I`.
    pub dyn_rgb: [f32; 3],
    /// `max(dyn_rgb.r, dyn_rgb.g, dyn_rgb.b)`.
    pub dyn_max: f32,
    /// Pre-summed 3x3 indirect bounce `amb` (`sum(dyn.rgb)` over 3x3 neighbors with `(fl & 3) == 3`).
    pub amb_3x3: [f32; 3],
    /// Secondary light world position `st(i, j, 2).xyz`.
    pub sec_pos: [f32; 3],
    /// Secondary light pre-multiplied color `kc * dyn.a * mult`.
    pub sec_col: [f32; 3],
    /// Secondary light squared radius (`20.0` for kind 4, `10.0` otherwise).
    pub sec_rr: f32,
    /// Precomputed reciprocal `1.0 / sec_rr` (`0.0` when inactive).
    pub sec_rr_inv: f32,
    /// 9-bit mask (bit = (dj+1)*3 + (di+1)): neighbor has active ceiling light (`(fl&3)==3 && I>=0.002`)
    /// and is not guaranteed blocked by solid walls.
    pub ceil_mask: u16,
    /// 9-bit mask (bit = (dj+1)*3 + (di+1)): neighbor has active secondary light (`(fl&9)==9 && dyn.a>0.001`).
    pub sec_mask: u16,
    /// 9-bit mask (bit = (dj+1)*3 + (di+1)): neighbor has `(fl&3)==3` (for `water_fs`).
    pub water_ceil_mask: u16,
    /// 4-bit open-edge mask for AO: bit 0 = -X open, bit 1 = +X open, bit 2 = -Z open, bit 3 = +Z open.
    pub ao_open_mask: u8,
    /// Number of pre-culled active ceiling lights in `LightGrid::ceil_lights[idx]`.
    pub ceil_count: u8,
    /// Number of pre-culled active secondary lights in `LightGrid::sec_lights[idx]`.
    pub sec_count: u8,
}

/// Portal visibility mode between a cell `(ci, cj)` and a neighbor ceiling light `(ci+di, cj+dj)`.
pub const PORTAL_ALWAYS_OPEN: u8 = 0;
pub const PORTAL_DOOR_X: u8 = 1;
pub const PORTAL_DOOR_Z: u8 = 2;
pub const PORTAL_DIAG: u8 = 3;

/// Compact pre-culled active ceiling light entry in a cell's 3x3 neighborhood.
#[derive(Clone, Copy, Default)]
pub struct CellCeilLight {
    /// Ceiling light Y coordinate (`l_cell.ceil - 0.09`).
    pub cy: f32,
    /// Dynamic main light color `dyn.rgb = c.lcol * I`.
    pub dyn_rgb: [f32; 3],
    /// `max(dyn_rgb.r, dyn_rgb.g, dyn_rgb.b)`.
    pub dyn_max: f32,
    /// Relative cell offset `di in {-1, 0, 1}`.
    pub di: i8,
    /// Relative cell offset `dj in {-1, 0, 1}`.
    pub dj: i8,
    /// Bit 0: `axis_z` (`(l_cell.fl & 4) != 0`),
    /// Bits 1..3: `portal_mode` (`PORTAL_ALWAYS_OPEN`, `PORTAL_DOOR_X`, `PORTAL_DOOR_Z`, `PORTAL_DIAG`),
    /// Bit 3: `has_occ` (any cell along the path has `occ_top > 0.0`).
    pub flags: u8,
}

impl CellCeilLight {
    #[inline(always)]
    pub fn axis_z(self) -> bool {
        (self.flags & 1) != 0
    }

    #[inline(always)]
    pub fn portal_mode(self) -> u8 {
        (self.flags >> 1) & 3
    }

    #[inline(always)]
    pub fn has_occ(self) -> bool {
        (self.flags & 8) != 0
    }
}

/// Compact pre-culled active secondary light entry in a cell's 3x3 neighborhood.
#[derive(Clone, Copy, Default)]
pub struct CellSecLight {
    pub pos: [f32; 3],
    pub col: [f32; 3],
    pub rr: f32,
    pub rr_inv: f32,
}

/// Precomputed `WIN * WIN` lighting/portal lookup grid rebuilt once per frame (< 0.02 ms).
pub struct LightGrid {
    pub cells: Vec<CellLightData>,
    pub ceil_lights: Vec<[CellCeilLight; 9]>,
    pub sec_lights: Vec<[CellSecLight; 9]>,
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
            ceil_lights: vec![[CellCeilLight::default(); 9]; WIN * WIN],
            sec_lights: vec![[CellSecLight::default(); 9]; WIN * WIN],
        }
    }

    #[inline(always)]
    pub fn cell_idx(i: i32, j: i32) -> usize {
        ((j & 31) as usize) * WIN + ((i & 31) as usize)
    }

    #[inline(always)]
    pub fn cell(&self, i: i32, j: i32) -> &CellLightData {
        &self.cells[Self::cell_idx(i, j)]
    }

    #[inline(always)]
    pub fn ceil_lights_for(&self, cidx: usize) -> &[CellCeilLight] {
        let n = self.cells[cidx].ceil_count as usize;
        &self.ceil_lights[cidx][..n]
    }

    #[inline(always)]
    pub fn sec_lights_for(&self, cidx: usize) -> &[CellSecLight] {
        let n = self.cells[cidx].sec_count as usize;
        &self.sec_lights[cidx][..n]
    }

    #[inline(always)]
    pub fn edge_code(&self, i: i32, j: i32, sh: u32) -> u8 {
        (self.cell(i, j).edges >> sh) & 3
    }

    /// Exact `passX(i, j, zc)` from `scene_fs`: crossing `x = (i+1)*4` in row `j`.
    /// `e == 1` => open (true), `e == 0` => solid wall (false), `e == 2` => doorway bounds check.
    #[inline(always)]
    pub fn pass_x(&self, i: i32, j: i32, zc: f32) -> bool {
        let c = self.cell(i, j);
        let e = c.edges & 3;
        if e == 1 {
            return true;
        }
        if e == 0 {
            return false;
        }
        (zc - c.doors[0]).abs() < c.doors[1]
    }

    /// Exact `passZ(i, j, xc)` from `scene_fs`: crossing `z = (j+1)*4` in column `i`.
    /// `e == 1` => open (true), `e == 0` => solid wall (false), `e == 2` => doorway bounds check.
    #[inline(always)]
    pub fn pass_z(&self, i: i32, j: i32, xc: f32) -> bool {
        let c = self.cell(i, j);
        let e = (c.edges >> 2) & 3;
        if e == 1 {
            return true;
        }
        if e == 0 {
            return false;
        }
        (xc - c.doors[2]).abs() < c.doors[3]
    }

    /// Unpack `world.stat` (`4 * 32 * 32` blocks) and `dyn_lights` (`[r*I, g*I, b*I, sec_I]`)
    /// verbatim from `subway-loop-v12.html`.
    pub fn build(&mut self, world: &World, dyn_lights: &[[f32; 4]], _emer: f32, _time: f32) {
        let stat = &world.stat;
        let stride = WIN * WIN;

        for j in 0..WIN {
            let row = j * WIN;
            for i in 0..WIN {
                let idx = row + i;
                let s0 = stat.get(idx).copied().unwrap_or([0.0; 4]);
                let s1 = stat.get(stride + idx).copied().unwrap_or([0.0; 4]);
                let s2 = stat.get(2 * stride + idx).copied().unwrap_or([0.0; 4]);
                let s3 = stat.get(3 * stride + idx).copied().unwrap_or([0.0; 4]);
                let d0 = dyn_lights.get(idx).copied().unwrap_or([0.0; 4]);

                let fl = (s0[0] + 0.5).floor().clamp(0.0, 255.0) as u8;
                let edges = (s0[1] + 0.5).floor().clamp(0.0, 255.0) as u8;
                let occ_top = s0[2];
                let ceil = s0[3];

                let dyn_rgb = [d0[0], d0[1], d0[2]];
                let dyn_max = d0[0].max(d0[1]).max(d0[2]);
                let dyn_a = d0[3];

                let (sec_col, sec_rr) = if (fl & 9) == 9 && dyn_a > 0.001 {
                    let k = (s2[3] + 0.5).floor() as i32;
                    let rr = if k == 4 { 20.0 } else { 10.0 };
                    let (kc, mult) = match k {
                        1 => ([0.55, 0.85, 1.0], 1.6),
                        2 => ([0.2, 1.0, 0.45], 1.6),
                        3 => ([1.0, 0.12, 0.08], 0.9),
                        4 => ([1.0, 0.16, 0.08], 1.3),
                        5 => ([0.25, 1.0, 0.75], 1.2),
                        _ => ([1.0, 0.8, 0.5], 1.6),
                    };
                    (scale3(kc, dyn_a * mult), rr)
                } else {
                    ([0.0; 3], 0.0)
                };

                self.cells[idx] = CellLightData {
                    fl,
                    edges,
                    occ_top,
                    ceil,
                    occ_b: s1,
                    doors: s3,
                    dyn_rgb,
                    dyn_max,
                    amb_3x3: [0.0; 3],
                    sec_pos: [s2[0], s2[1], s2[2]],
                    sec_col,
                    sec_rr,
                    sec_rr_inv: if sec_rr > 0.0 { sec_rr.recip() } else { 0.0 },
                    ceil_mask: 0,
                    sec_mask: 0,
                    water_ceil_mask: 0,
                    ao_open_mask: 0,
                    ceil_count: 0,
                    sec_count: 0,
                };
            }
        }

        // Precompute 3x3 ambient bounce sum, active neighbor bitmasks, AO open-edge mask,
        // and compact per-cell pre-culled visible light lists with portal/occluder flags.
        let mut amb_arr = [[0.0f32; 3]; WIN * WIN];
        let mut cm_arr = [0u16; WIN * WIN];
        let mut sm_arr = [0u16; WIN * WIN];
        let mut wm_arr = [0u16; WIN * WIN];
        let mut ao_arr = [0u8; WIN * WIN];
        let mut cl_cnt_arr = [0u8; WIN * WIN];
        let mut sl_cnt_arr = [0u8; WIN * WIN];

        for j in 0..WIN as i32 {
            for i in 0..WIN as i32 {
                let idx = (j as usize) * WIN + (i as usize);
                let c_self = self.cells[idx];
                let self_occ = c_self.occ_top > 0.0;

                // Precompute 4-bit AO open-edge mask for this cell
                let mut ao_open = 0u8;
                if self.edge_code(i - 1, j, 0) == 1 {
                    ao_open |= 1;
                }
                if (c_self.edges & 3) == 1 {
                    ao_open |= 2;
                }
                if self.edge_code(i, j - 1, 2) == 1 {
                    ao_open |= 4;
                }
                if ((c_self.edges >> 2) & 3) == 1 {
                    ao_open |= 8;
                }
                ao_arr[idx] = ao_open;

                let mut amb = [0.0f32; 3];
                let mut cm = 0u16;
                let mut sm = 0u16;
                let mut wm = 0u16;
                let mut cl_cnt = 0usize;
                let mut sl_cnt = 0usize;

                for dj in -1..=1 {
                    for di in -1..=1 {
                        let bit = ((dj + 1) * 3 + (di + 1)) as u32;
                        let li = i + di;
                        let lj = j + dj;
                        let nc = *self.cell(li, lj);
                        if (nc.fl & 1) == 0 {
                            continue;
                        }
                        if nc.sec_rr > 0.0 {
                            sm |= 1u16 << bit;
                            self.sec_lights[idx][sl_cnt] = CellSecLight {
                                pos: nc.sec_pos,
                                col: nc.sec_col,
                                rr: nc.sec_rr,
                                rr_inv: nc.sec_rr_inv,
                            };
                            sl_cnt += 1;
                        }
                        if (nc.fl & 2) == 0 {
                            continue;
                        }
                        amb[0] += nc.dyn_rgb[0];
                        amb[1] += nc.dyn_rgb[1];
                        amb[2] += nc.dyn_rgb[2];
                        wm |= 1u16 << bit;

                        if nc.dyn_max < 0.002 {
                            continue;
                        }

                        let low_i = i.min(li);
                        let low_j = j.min(lj);
                        let (may_pass, portal_mode, has_occ) = if di != 0 && dj == 0 {
                            let e = self.edge_code(low_i, j, 0);
                            if e == 0 {
                                (false, PORTAL_ALWAYS_OPEN, false)
                            } else {
                                let pm = if e == 1 {
                                    PORTAL_ALWAYS_OPEN
                                } else {
                                    PORTAL_DOOR_X
                                };
                                (true, pm, self_occ || nc.occ_top > 0.0)
                            }
                        } else if dj != 0 && di == 0 {
                            let e = self.edge_code(i, low_j, 2);
                            if e == 0 {
                                (false, PORTAL_ALWAYS_OPEN, false)
                            } else {
                                let pm = if e == 1 {
                                    PORTAL_ALWAYS_OPEN
                                } else {
                                    PORTAL_DOOR_Z
                                };
                                (true, pm, self_occ || nc.occ_top > 0.0)
                            }
                        } else if di != 0 && dj != 0 {
                            let ex_a = self.edge_code(low_i, j, 0);
                            let ez_a = self.edge_code(li, low_j, 2);
                            let ez_b = self.edge_code(i, low_j, 2);
                            let ex_b = self.edge_code(low_i, lj, 0);
                            let path_xz = ex_a != 0 && ez_a != 0;
                            let path_zx = ez_b != 0 && ex_b != 0;
                            if !path_xz && !path_zx {
                                (false, PORTAL_ALWAYS_OPEN, false)
                            } else {
                                let pm = if ex_a == 1 && ez_a == 1 && ez_b == 1 && ex_b == 1 {
                                    PORTAL_ALWAYS_OPEN
                                } else {
                                    PORTAL_DIAG
                                };
                                let occ = self_occ
                                    || nc.occ_top > 0.0
                                    || self.cell(li, j).occ_top > 0.0
                                    || self.cell(i, lj).occ_top > 0.0;
                                (true, pm, occ)
                            }
                        } else {
                            (true, PORTAL_ALWAYS_OPEN, self_occ)
                        };
                        if may_pass {
                            cm |= 1u16 << bit;
                            let flags =
                                ((nc.fl & 4) >> 2) | (portal_mode << 1) | ((has_occ as u8) << 3);
                            self.ceil_lights[idx][cl_cnt] = CellCeilLight {
                                cy: nc.ceil - 0.09,
                                dyn_rgb: nc.dyn_rgb,
                                dyn_max: nc.dyn_max,
                                di: di as i8,
                                dj: dj as i8,
                                flags,
                            };
                            cl_cnt += 1;
                        }
                    }
                }

                amb_arr[idx] = amb;
                cm_arr[idx] = cm;
                sm_arr[idx] = sm;
                wm_arr[idx] = wm;
                cl_cnt_arr[idx] = cl_cnt as u8;
                sl_cnt_arr[idx] = sl_cnt as u8;
            }
        }

        for idx in 0..(WIN * WIN) {
            self.cells[idx].amb_3x3 = amb_arr[idx];
            self.cells[idx].ceil_mask = cm_arr[idx];
            self.cells[idx].sec_mask = sm_arr[idx];
            self.cells[idx].water_ceil_mask = wm_arr[idx];
            self.cells[idx].ao_open_mask = ao_arr[idx];
            self.cells[idx].ceil_count = cl_cnt_arr[idx];
            self.cells[idx].sec_count = sl_cnt_arr[idx];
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
    /// Exact `occ(i, j, P, L)` from `scene_fs`: slab test against `[b.r, 0, b.g]..[b.b, top, b.a]`
    /// using `occ_top` (`st(i, j, 0).b`), NOT `ceil`.
    #[inline(always)]
    fn occ_cell(cell: &CellLightData, p: [f32; 3], l: [f32; 3]) -> bool {
        let top = cell.occ_top;
        if top <= 0.0 {
            return false;
        }
        let b = cell.occ_b;
        // Fast 2D bounding-box trivial reject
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
        let ddx = if dx.abs() < 1e-5 { 1e-5 } else { dx };
        let ddy = if dy.abs() < 1e-5 { 1e-5 } else { dy };
        let ddz = if dz.abs() < 1e-5 { 1e-5 } else { dz };

        let inv_x = 1.0 / ddx;
        let inv_y = 1.0 / ddy;
        let inv_z = 1.0 / ddz;

        let t0x = (b[0] - p[0]) * inv_x;
        let t1x = (b[2] - p[0]) * inv_x;
        let t0y = -p[1] * inv_y;
        let t1y = (top - p[1]) * inv_y;
        let t0z = (b[1] - p[2]) * inv_z;
        let t1z = (b[3] - p[2]) * inv_z;

        let a = t0x.min(t1x).max(t0y.min(t1y)).max(t0z.min(t1z));
        let c = t0x.max(t1x).min(t0y.max(t1y)).min(t0z.max(t1z));
        c > a.max(0.0) && a < 1.0
    }

    /// Exact `shadow(ci, cj, li, lj, P, L)` fast-pathed using precomputed `portal_mode` & `has_occ`.
    #[inline(always)]
    fn shadow_vis_fast(
        &self,
        ci: i32,
        cj: i32,
        cl: CellCeilLight,
        p: [f32; 3],
        l: [f32; 3],
    ) -> bool {
        let pm = cl.portal_mode();
        let has_occ = cl.has_occ();
        if pm == PORTAL_ALWAYS_OPEN && !has_occ {
            return true;
        }
        let g = self.light_grid;
        let di = cl.di as i32;
        let dj = cl.dj as i32;
        let li = ci + di;
        let lj = cj + dj;
        if has_occ && Self::occ_cell(g.cell(ci, cj), p, l) {
            return false;
        }
        if di == 0 && dj == 0 {
            return true;
        }
        if has_occ && Self::occ_cell(g.cell(li, lj), p, l) {
            return false;
        }
        if pm == PORTAL_ALWAYS_OPEN {
            // Only diagonal intermediate occluder remains possible when `has_occ` is true.
            if di != 0 && dj != 0 {
                let mut dx = l[0] - p[0];
                let mut dz = l[2] - p[2];
                if dx.abs() < 1e-4 {
                    dx = 1e-4;
                }
                if dz.abs() < 1e-4 {
                    dz = 1e-4;
                }
                let x_edge = (if di > 0 { ci + 1 } else { ci }) as f32 * 4.0;
                let z_edge = (if dj > 0 { cj + 1 } else { cj }) as f32 * 4.0;
                let tx = (x_edge - p[0]) / dx;
                let tz = (z_edge - p[2]) / dz;
                if tx < tz {
                    if Self::occ_cell(g.cell(li, cj), p, l) {
                        return false;
                    }
                } else if Self::occ_cell(g.cell(ci, lj), p, l) {
                    return false;
                }
            }
            return true;
        }
        let low_i = ci.min(li);
        let low_j = cj.min(lj);
        if pm == PORTAL_DOOR_X {
            let mut dx = l[0] - p[0];
            if dx.abs() < 1e-4 {
                dx = 1e-4;
            }
            let x_edge = (if di > 0 { ci + 1 } else { ci }) as f32 * 4.0;
            let tx = (x_edge - p[0]) / dx;
            let c = g.cell(low_i, cj);
            return (p[2] + (l[2] - p[2]) * tx - c.doors[0]).abs() < c.doors[1];
        }
        if pm == PORTAL_DOOR_Z {
            let mut dz = l[2] - p[2];
            if dz.abs() < 1e-4 {
                dz = 1e-4;
            }
            let z_edge = (if dj > 0 { cj + 1 } else { cj }) as f32 * 4.0;
            let tz = (z_edge - p[2]) / dz;
            let c = g.cell(ci, low_j);
            return (p[0] + (l[0] - p[0]) * tz - c.doors[2]).abs() < c.doors[3];
        }
        // PORTAL_DIAG
        let mut dx = l[0] - p[0];
        let mut dz = l[2] - p[2];
        if dx.abs() < 1e-4 {
            dx = 1e-4;
        }
        if dz.abs() < 1e-4 {
            dz = 1e-4;
        }
        let x_edge = (if di > 0 { ci + 1 } else { ci }) as f32 * 4.0;
        let z_edge = (if dj > 0 { cj + 1 } else { cj }) as f32 * 4.0;
        let tx = (x_edge - p[0]) / dx;
        let tz = (z_edge - p[2]) / dz;
        if tx < tz {
            if !g.pass_x(low_i, cj, p[2] + dz * tx) || !g.pass_z(li, low_j, p[0] + dx * tz) {
                return false;
            }
            if has_occ && Self::occ_cell(g.cell(li, cj), p, l) {
                return false;
            }
        } else {
            if !g.pass_z(ci, low_j, p[0] + dx * tz) || !g.pass_x(low_i, lj, p[2] + dz * tx) {
                return false;
            }
            if has_occ && Self::occ_cell(g.cell(ci, lj), p, l) {
                return false;
            }
        }
        true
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
    #[allow(dead_code)]
    pub duv_dx: [f32; 2],
    #[allow(dead_code)]
    pub duv_dy: [f32; 2],
    /// Screen-space face-UV derivatives (populated only for `void` skin triangles).
    pub dfu_dx: [f32; 2],
    pub dfu_dy: [f32; 2],
}

const LIGHT_CACHE_SIZE: usize = 64;
const LIGHT_CACHE_MASK: usize = LIGHT_CACHE_SIZE - 1;

/// Compact L1-resident cache key: exact snapped/fine world position `(qx, qy, qz)`
/// plus packed unit normal + `is_plant` + `shin`/`has_spec` flags.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct LightCacheKey {
    qx: i32,
    qy: i32,
    qz: i32,
    n_flags: u32,
}

#[derive(Clone, Copy)]
struct LightCacheEntry {
    key: LightCacheKey,
    gen_id: u32,
    raw_ao: f32,
    diff: [f32; 3],
    spec: [f32; 3],
    sec: [f32; 3],
    /// `0` means specular was not yet computed for this key; otherwise the cached `shin` exponent.
    spec_shin: u8,
    /// Bitmask of `ceil_lights_for(cidx)` indices that passed visibility & range checks.
    lit_mask: u16,
}

impl Default for LightCacheEntry {
    fn default() -> Self {
        Self {
            key: LightCacheKey::default(),
            gen_id: 0,
            raw_ao: 1.0,
            diff: [0.0; 3],
            spec: [0.0; 3],
            sec: [0.0; 3],
            spec_shin: 0,
            lit_mask: 0,
        }
    }
}

/// Per-thread L1-resident generation-stamped direct-mapped cache for
/// 24 texel/m world-snapped lighting with O(1) per-pass invalidation.
pub struct LightCache {
    gen_id: u32,
    /// 1-entry last-texel noise cache for `apply_weather` (Rusted / Abandoned), bit-exact.
    last_w_gen: u32,
    last_w_key: (i32, i32, u32),
    last_w_n1: f32,
    last_w_n2: f32,
    /// 1-entry last-column height cache for `otherworld` walls, bit-exact.
    last_ow_gen: u32,
    last_ow_col: i32,
    last_ow_fl_h: f32,
    last_ow_fh_h: f32,
    entries: [LightCacheEntry; LIGHT_CACHE_SIZE],
}

impl LightCache {
    pub fn new() -> Self {
        Self {
            gen_id: 1,
            last_w_gen: 0,
            last_w_key: (0, 0, 0),
            last_w_n1: 0.0,
            last_w_n2: 0.0,
            last_ow_gen: 0,
            last_ow_col: 0,
            last_ow_fl_h: 0.0,
            last_ow_fh_h: 0.0,
            entries: [LightCacheEntry::default(); LIGHT_CACHE_SIZE],
        }
    }

    #[inline]
    pub fn next_gen(&mut self) {
        self.gen_id = self.gen_id.wrapping_add(1);
        if self.gen_id == 0 {
            self.gen_id = 1;
            self.last_w_gen = 0;
            self.last_ow_gen = 0;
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
    emi: [f32; 3],
    spec: f32,
    shin: u8,
    refl: f32,
    cut: bool,
}

impl Default for MatOut {
    fn default() -> Self {
        Self {
            alb: [0.5, 0.5, 0.5],
            emi: [0.0, 0.0, 0.0],
            spec: 0.0,
            shin: 24,
            refl: 0.0,
            cut: false,
        }
    }
}

#[inline(always)]
fn decode_skin(nrm_w: f32) -> (i32, f32) {
    let sw = (nrm_w.clamp(0.0, 1.0) * 127.0 + 0.5).floor();
    let id = (sw / 18.0).floor() as i32;
    let amt = (sw % 18.0) / 17.0;
    (id, amt)
}

/// Analytic Nyquist contrast retention in `[0.0, 1.0]` for high-frequency procedural lines.
/// Keeps close-up / front-facing pixel art at `1.0` and fades smoothly to `0.0` toward the
/// spatial mean only when foreshortening (`d / max(|dot(n, v)|, 0.05)`) drops below Nyquist.
#[inline(always)]
fn nyquist_fade(aa_metric: f32, start: f32, inv_span: f32) -> f32 {
    1.0 - ((aa_metric - start) * inv_span).clamp(0.0, 1.0)
}

/// Exact `wallTile(fu, tc, band, variant, out spec)` from `scene_fs`, with analytic Nyquist AA
/// on tile grout / bevel contrast at grazing angles and distance.
#[inline(always)]
fn wall_tile(fu: [f32; 2], tc: [i32; 2], band: u8, variant: u8, aa_metric: f32) -> ([f32; 3], f32) {
    let mut spec = 0.55;
    let y = fu[1];
    let base = if variant == 3 {
        [0.80, 0.86, 0.80]
    } else {
        [0.86, 0.87, 0.83]
    };
    if variant == 2 {
        let h = 0.96 + 0.04 * hi2(tc[0] >> 2, tc[1] >> 2);
        return ([0.70 * h, 0.71 * h, 0.68 * h], 0.12);
    }
    if y < 0.125 {
        let s = if tc[1] == 2 { 1.25 } else { 1.0 };
        return ([0.22 * s, 0.23 * s, 0.24 * s], 0.25);
    }
    let (ux, uy, tile_x, tile_y, tw_m1) = if variant == 3 {
        (tc[0] & 3, tc[1] & 3, tc[0] >> 2, tc[1] / 4, 3)
    } else {
        (
            tc[0].rem_euclid(6),
            tc[1].rem_euclid(6),
            tc[0].div_euclid(6),
            tc[1] / 6,
            5,
        )
    };
    let in_band = (1.0..1.25).contains(&y);
    let mut c = if in_band { pal_srgb(band) } else { base };
    c = scale3(c, 0.95 + 0.07 * hi2(tile_x, tile_y));
    let mut mult = 1.0f32;
    if ux == 0 || uy == 0 {
        mult = if in_band { 0.62 } else { 0.70 };
        spec = 0.05;
    } else if ux == 1 || uy == tw_m1 {
        mult = 1.06;
    } else if ux == tw_m1 || uy == 1 {
        mult = 0.93;
    }
    let (aa, mean_mult, mean_spec) = if variant == 3 {
        (
            nyquist_fade(aa_metric, 10.0, 1.0 / 18.0),
            if in_band { 0.8394 } else { 0.8744 },
            0.33125,
        )
    } else {
        (
            nyquist_fade(aa_metric, 15.0, 1.0 / 25.0),
            if in_band { 0.8853 } else { 0.9097 },
            0.3972,
        )
    };
    c = scale3(c, mix(mean_mult, mult, aa));
    spec = mix(mean_spec, spec, aa);
    // Grime gathers near the floor and under the band
    let g = (1.0 - smoothstep(0.12, 0.55, y)) * (0.12 + 0.12 * hi2(tc[0] >> 1, 7));
    c = scale3(c, 1.0 - g);
    if (y - 2.48).abs() < 0.03 {
        c = [0.45, 0.46, 0.45];
        spec = 0.2;
    }
    (c, spec)
}

/// Evaluate all 11 procedural and textured materials verbatim from `scene_fs::material`.
fn eval_material(
    ctx: &SceneCtx,
    f: &FragIn,
    fu: [f32; 2],
    tc: [i32; 2],
    skin_id: i32,
    skin_mix: f32,
    aa_metric: f32,
) -> MatOut {
    let mut o = MatOut::default();
    let m = f.mat[0];
    let p1 = f.mat[1];
    let p2 = f.mat[2];
    let p3 = f.mat[3];

    match m {
        // 1: WALL ceramic subway tile / concrete / mint tile
        mat::WALL => {
            let (alb, sp) = wall_tile(fu, tc, p1, p2, aa_metric);
            o.alb = alb;
            o.spec = sp;
            o.shin = 40;
        }

        // 2: FLOOR (0 terrazzo, 1 checker, 2 ribbed stair rubber)
        mat::FLOOR => {
            if p1 == 2 {
                let s_raw = if ((tc[0] + tc[1]) & 1) == 0 {
                    1.0
                } else {
                    0.86
                };
                let aa = nyquist_fade(aa_metric, 8.0, 1.0 / 12.0);
                o.alb = scale3([0.30, 0.31, 0.32], mix(0.93, s_raw, aa));
                o.spec = 0.1;
            } else if p1 == 1 {
                let tx = tc[0] >> 2;
                let ty = tc[1] >> 2;
                o.alb = if ((tx + ty) & 1) == 0 {
                    [0.62, 0.63, 0.60]
                } else {
                    [0.34, 0.37, 0.38]
                };
                let gr_m = if (tc[0] & 3) == 0 || (tc[1] & 3) == 0 {
                    0.75
                } else {
                    1.0
                };
                let aa = nyquist_fade(aa_metric, 10.0, 1.0 / 18.0);
                o.alb = scale3(o.alb, mix(0.8906, gr_m, aa));
                o.spec = 0.35;
                o.refl = 0.5;
            } else {
                let tx = tc[0].div_euclid(12);
                let ty = tc[1].div_euclid(12);
                let ux = tc[0] - tx * 12;
                let uy = tc[1] - ty * 12;
                let h = hi2(tx, ty);
                o.alb = mix3([0.46, 0.46, 0.44], [0.56, 0.55, 0.52], h);
                let sp = hi2(tc[0], tc[1]);
                let sp_mul = if sp > 0.93 {
                    0.72
                } else if sp < 0.05 {
                    1.15
                } else {
                    1.0
                };
                let base_refl = 0.6 + 0.25 * h;
                let seam = ux == 0 || uy == 0;
                let aa = nyquist_fade(aa_metric, 22.0, 1.0 / 36.0);
                let seam_alb = if seam { 0.62 } else { 1.0 };
                let seam_refl = if seam { 0.15 } else { base_refl };
                let seam_spec = if seam { 0.05 } else { 0.35 };
                o.alb = scale3(o.alb, mix(0.9879, sp_mul, aa) * mix(0.9393, seam_alb, aa));
                o.refl = mix(0.1597 * 0.15 + 0.8403 * base_refl, seam_refl, aa);
                o.spec = mix(0.3021, seam_spec, aa);
            }
            o.shin = 60;
        }

        // 3: TACT (0 horizontal grooves, 1 vertical grooves, 2 warning dots)
        mat::TACT => {
            o.alb = [0.86, 0.66, 0.08];
            let groove = match p1 {
                0 => (tc[1] & 3) == 0,
                1 => (tc[0] & 3) == 0,
                _ => (tc[0] & 3) == 0 || (tc[1] & 3) == 0,
            };
            let mut mult = 1.0f32;
            if p1 == 2 && !groove && (tc[0] & 3) == 2 && (tc[1] & 3) == 2 {
                mult = 1.2;
            }
            if groove {
                mult = 0.7;
            }
            let aa = nyquist_fade(aa_metric, 10.0, 1.0 / 18.0);
            let mean_mult = if p1 == 2 { 0.88125 } else { 0.925 };
            o.alb = scale3(o.alb, mix(mean_mult, mult, aa));
            o.spec = 0.25;
            o.shin = 30;
            o.refl = 0.2;
        }

        // 4: CEIL (p2 == 1 acoustic panels, else metallic slats along axis p1)
        mat::CEIL => {
            if p2 == 1 {
                let seam = (tc[0] % 14) == 0 || (tc[1] % 14) == 0;
                let aa = nyquist_fade(aa_metric, 24.0, 1.0 / 40.0);
                let mult = mix(0.9587, if seam { 0.7 } else { 1.0 }, aa);
                o.alb = scale3([0.80, 0.80, 0.77], mult);
            } else {
                let t = if p1 == 0 { tc[1] } else { tc[0] };
                let k = t & 3;
                let raw = if k == 0 {
                    [0.10, 0.11, 0.12]
                } else {
                    scale3([0.52, 0.53, 0.52], if k == 1 { 1.08 } else { 1.0 })
                };
                let aa = nyquist_fade(aa_metric, 10.0, 1.0 / 18.0);
                o.alb = mix3([0.4254, 0.4356, 0.4304], raw, aa);
            }
            o.spec = 0.08;
        }

        // 5: FIXT (handled by early-out in shade_scene; base alb used by void_surface)
        mat::FIXT => {
            o.alb = [0.9, 0.9, 0.9];
        }

        // 6: METAL (palette + brushed steel + wood + mirror p2==1 + old green pipe p2==3)
        mat::METAL => {
            o.alb = pal_srgb(p1);
            o.spec = 0.6;
            o.shin = 50;
            if p1 == 2 {
                o.alb = scale3(o.alb, 0.92 + 0.12 * hi2(tc[0], tc[1] >> 3));
                o.spec = 0.9;
            }
            if p1 == 15 {
                if ((tc[0] + tc[1] * 3) & 7) == 0 {
                    o.alb = scale3(o.alb, 0.8);
                }
                o.spec = 0.2;
            }
            if p2 == 1 {
                o.alb = [0.18, 0.2, 0.21];
                o.spec = 1.4;
                o.shin = 120;
            }
            if p2 == 3 {
                o.alb = [0.30, 0.33, 0.27];
                o.spec = 0.3;
                o.shin = 20;
            }
        }

        // 7: ATLAS (signs, decals, props, clock) with otherworld row-tearing
        mat::ATLAS => {
            let mut auv_x = f.uv[0];
            let auv_y = f.uv[1];
            if skin_id == 3 && skin_mix > 0.3 {
                let asz_x = ctx.atlas.width as f32;
                let asz_y = ctx.atlas.height as f32;
                let row = fast_floor_i(f.uv[1] * asz_y * 0.5);
                let hh = hi2(row, (ctx.time * 0.5) as i32);
                if hh > 0.62 {
                    auv_x += ((hh * 9.0).floor() - 6.0) / asz_x;
                }
            }
            let a = ctx.atlas.sample_nearest(auv_x, auv_y);
            if a[3] < 0.5 {
                o.cut = true;
                return o;
            }
            o.alb = [a[0], a[1], a[2]];
            let lv = p1 as f32;
            let pw = if p2 == 1 { ctx.emer } else { ctx.sign };
            let em_s = lv * 0.45 * pw;
            o.emi = [a[0] * a[0] * em_s, a[1] * a[1] * em_s, a[2] * a[2] * em_s];
            o.spec = if lv > 0.5 { 0.04 } else { 0.16 };
            o.shin = 24;
        }

        // 8: POSTER (64x64 album cover + Bayer/hash dissolve + caption + adblank)
        mat::POSTER => {
            let mut slot = p1 as usize;
            let kind = p3;
            if skin_id == 3 && skin_mix > 0.3 {
                slot = 0;
            }
            let sl = ctx.poster_slots[slot.min(63)];
            let uv_x = f.uv[0];
            let uv_y = f.uv[1];
            let (pw_x, pw_y) = if kind == 1 {
                (46.0_f32, 66.0_f32)
            } else {
                (48.0_f32, 48.0_f32)
            };
            let ppx = fast_floor_i(uv_x * pw_x);
            let ppy = fast_floor_i(uv_y * pw_y);
            let bpp = bay4(ppx, ppy);
            let rv = ((ctx.time - sl[2]) / 0.42).clamp(0.0, 1.0);
            let d_val = bpp * 0.7 + hi2(ppx >> 1, ppy >> 1) * 0.3;
            let show_new = d_val < rv;
            let layer = if show_new { sl[1] } else { sl[0] };

            let mut c = [0.92_f32, 0.91, 0.87];
            let mut cuv_x = -1.0_f32;
            let mut cuv_y = -1.0_f32;
            if kind == 1 {
                if uv_y > 0.315 && uv_y < 0.965 && uv_x > 0.04 && uv_x < 0.96 {
                    cuv_x = (uv_x - 0.04) / 0.92;
                    cuv_y = (uv_y - 0.315) / 0.65;
                }
            } else if uv_x > 0.05 && uv_x < 0.95 && uv_y > 0.05 && uv_y < 0.95 {
                cuv_x = (uv_x - 0.05) / 0.9;
                cuv_y = (uv_y - 0.05) / 0.9;
            }

            if layer < 0.0 {
                let ab = ctx.atlas.adblank_uv;
                let t = ctx
                    .atlas
                    .sample_nearest(ab[0] + uv_x * ab[2], ab[1] + (1.0 - uv_y) * ab[3]);
                c = [t[0], t[1], t[2]];
            } else {
                let l_idx = layer as usize;
                let avg = ctx.covers.avg_color(l_idx);
                if kind == 1 {
                    c = [
                        avg[0] * 0.45 + 0.04,
                        avg[1] * 0.45 + 0.04,
                        avg[2] * 0.45 + 0.04,
                    ];
                }
                if cuv_x >= 0.0 {
                    let qx = ((cuv_x * 64.0) as i32).clamp(0, 63) as usize;
                    let qy = (((1.0 - cuv_y) * 64.0) as i32).clamp(0, 63) as usize;
                    let raw = ctx.covers.fetch_texel(l_idx, qx, qy);
                    c = [
                        (raw[0] * 6.0 + bpp).floor() / 6.0,
                        (raw[1] * 6.0 + bpp).floor() / 6.0,
                        (raw[2] * 6.0 + bpp).floor() / 6.0,
                    ];
                } else if kind == 1 && uv_y < 0.29 && uv_y > 0.04 && uv_x > 0.04 && uv_x < 0.96 {
                    let r = ctx.atlas.cap_uv[(p2 as usize) & 3];
                    let cu_x = (uv_x - 0.04) / 0.92;
                    let cu_y = 1.0 - (uv_y - 0.04) / 0.25;
                    let t = ctx
                        .atlas
                        .sample_nearest(r[0] + cu_x * r[2], r[1] + cu_y * r[3]);
                    c = mix3(c, [0.95, 0.95, 0.95], t[3]);
                }
            }

            let edge = if rv > 0.0 && rv < 1.0 && (d_val - rv).abs() < 0.06 {
                1.0
            } else {
                0.0
            };
            o.alb = scale3(c, 0.8);
            o.emi = [
                c[0] * c[0] * ctx.poster_glow + 1.2 * edge,
                c[1] * c[1] * ctx.poster_glow + 1.15 * edge,
                c[2] * c[2] * ctx.poster_glow + 1.0 * edge,
            ];
            o.spec = 0.7;
            o.shin = 90;
        }

        // 9: LAMP (emergency indicator / signal lamp)
        mat::LAMP => {
            o.alb = pal_srgb(p1);
            o.emi = scale3(o.alb, (1.6 + 1.2 * ctx.sign) * ctx.emer);
        }

        // 10: BALLAST (crushed track bed gravel)
        mat::BALLAST => {
            let h = hi2(tc[0], tc[1]);
            let h2 = hi2(tc[0] >> 1, tc[1] >> 1);
            o.alb = mix3([0.27, 0.25, 0.23], [0.42, 0.40, 0.37], h * 0.7 + h2 * 0.3);
            if h > 0.9 {
                o.alb = scale3(o.alb, 0.6);
            }
            o.spec = 0.03;
        }

        // 11: PLANT (foliage / bioluminescent mushrooms with alpha cutout)
        mat::PLANT => {
            let a = ctx.atlas.sample_nearest(f.uv[0], f.uv[1]);
            if a[3] < 0.5 {
                o.cut = true;
                return o;
            }
            o.alb = [a[0], a[1], a[2]];
            o.spec = 0.03;
            o.shin = 8;
            if p1 == 1 {
                let cap = step(a[0] + 0.12, a[1].max(a[2]));
                let pulse = 1.8 + 0.5 * (ctx.time * 1.3 + tc[0] as f32 * 0.1).sin();
                let em_s = cap * pulse;
                o.emi = [a[0] * a[0] * em_s, a[1] * a[1] * em_s, a[2] * a[2] * em_s];
            }
        }

        _ => {
            o.alb = pal_srgb(p1);
        }
    }

    // Authored in display space, lit in linear space
    o.alb = [
        o.alb[0] * o.alb[0],
        o.alb[1] * o.alb[1],
        o.alb[2] * o.alb[2],
    ];
    o
}

// -----------------------------------------------------------------------------
//  Skins & Weather: otherworld, oldDays, rainy, weather, voidSurface
// -----------------------------------------------------------------------------

#[inline(always)]
fn veins(qx: f32, qy: f32) -> f32 {
    let a = (vnoise(qx, qy) - 0.5).abs();
    let b = (vnoise(qx * 2.3 + 17.0, qy * 2.3 + 17.0) - 0.5).abs();
    a.min(b * 1.4)
}

#[inline(always)]
fn crawl(x: f32) -> f32 {
    let f = fract(x);
    let t = if f < 0.75 {
        f * (1.0 / 0.75)
    } else {
        1.0 - (f - 0.75) * 4.0
    };
    t * t * (3.0 - 2.0 * t)
}

/// Exact `otherworld(o, m, fu, tc, Ps, bay)` from `scene_fs`.
#[allow(clippy::too_many_arguments)]
fn otherworld(
    ctx: &SceneCtx,
    o: &mut MatOut,
    m: u8,
    fu: [f32; 2],
    tc: [i32; 2],
    ps: [f32; 3],
    n: [f32; 3],
    bay: f32,
    cache: Option<&mut LightCache>,
) {
    let pqx = (tc[0] as f32 + 0.5) * (1.0 / TX);
    let pqy = (tc[1] as f32 + 0.5) * (1.0 / TX);
    let luma = dot3(o.alb, [0.3, 0.5, 0.2]);
    let grey = [luma * 0.75; 3];
    let hue2 = mul3(ctx.hue, ctx.hue);
    let beat = 0.05 + 0.45 * ctx.flash;

    if m == mat::POSTER {
        let l = smoothstep(0.002, 0.36, luma);
        let q = ((l * 4.0 + bay).floor() * 0.25).clamp(0.0, 1.0);
        o.alb = mix3([0.004; 3], scale3(hue2, 0.5), q);
        o.emi = scale3(o.alb, 0.6);
        return;
    }

    if m == mat::ATLAS {
        o.alb = mix3(o.alb, grey, 0.55);
    } else {
        o.alb = grey;
    }
    let em_luma = dot3(o.emi, [0.3, 0.5, 0.2]) * 0.8;
    o.emi = [em_luma, em_luma * 0.92, em_luma * 0.9];

    const INK: [f32; 3] = [0.0035, 0.002, 0.0025];

    if m == mat::WALL || m == mat::ATLAS || m == mat::METAL {
        let ceil_h = ctx
            .light_grid
            .cell(
                fast_floor_i((ps[0] + n[0] * 0.03) * 0.25),
                fast_floor_i((ps[2] + n[2] * 0.03) * 0.25),
            )
            .ceil;
        let (fl_h, fh_h) = if let Some(c) = cache {
            if c.last_ow_gen == c.gen_id && c.last_ow_col == tc[0] {
                (c.last_ow_fl_h, c.last_ow_fh_h)
            } else {
                let ph = 2.0 * vnoise_const_y(pqx * 0.6, 3);
                let wob = 0.04 * fast_sin(ctx.time * 0.9 + pqx * 7.0);
                let fl = 0.12 + 2.0 * crawl(ctx.time * (1.0 / 40.0) + ph) + wob;
                let fh = 0.08 + 1.3 * crawl(ctx.time * (1.0 / 34.0) + ph * 1.3 + 0.4) - wob;
                c.last_ow_gen = c.gen_id;
                c.last_ow_col = tc[0];
                c.last_ow_fl_h = fl;
                c.last_ow_fh_h = fh;
                (fl, fh)
            }
        } else {
            let ph = 2.0 * vnoise_const_y(pqx * 0.6, 3);
            let wob = 0.04 * fast_sin(ctx.time * 0.9 + pqx * 7.0);
            (
                0.12 + 2.0 * crawl(ctx.time * (1.0 / 40.0) + ph) + wob,
                0.08 + 1.3 * crawl(ctx.time * (1.0 / 34.0) + ph * 1.3 + 0.4) - wob,
            )
        };
        // Since `vnoise >= 0`, `fu[1] > fl_h` guarantees `b_l < 0` and `ceil_h - fu[1] > fh_h` guarantees `b_h < 0`.
        let b_l = if fu[1] <= fl_h {
            fl_h - (fu[1] + 0.3 * vnoise(pqx * 1.7, pqy * 1.7))
        } else {
            -1.0
        };
        let b_h = if ceil_h - fu[1] <= fh_h {
            fh_h - (ceil_h - fu[1] + 0.25 * vnoise(pqx * 1.7 + 23.0, pqy * 1.7 + 23.0))
        } else {
            -1.0
        };
        let behind = b_l.max(b_h);
        if behind >= 0.0 {
            let n1 = vnoise(pqx * 0.8 + 5.0, pqy * 0.8 + 5.0);
            let reach = (b_l / fl_h)
                .clamp(0.0, 1.0)
                .max((b_h / fh_h).clamp(0.0, 1.0));
            let v = veins(pqx * 2.2, fu[1] * 1.4 + n1 * 2.0);
            let wdt = 0.007 + 0.05 * smoothstep(0.0, 0.7, behind) * (0.4 + 0.6 * reach);
            let mut k = step(v, wdt);
            k = k.max(step(0.9, reach + 0.2 * (bay - 0.5)));
            if k > 0.0 {
                o.alb = mix3(o.alb, INK, k);
                o.spec = mix(o.spec, 0.35, k);
                o.shin = mix(o.shin as f32, 30.0, k).round() as u8;
                o.emi = scale3(o.emi, 1.0 - k);

                let tip = k * step(behind, 0.07) * step(v, wdt * 0.7);
                let tip_s = (0.25 + 0.5 * ctx.flash) * tip;
                let main_s = beat * step(v, wdt * 0.2) * step(0.5, reach) * step(0.6, n1);
                let tot = tip_s + main_s;
                o.emi[0] += hue2[0] * tot;
                o.emi[1] += hue2[1] * tot;
                o.emi[2] += hue2[2] * tot;
            }
        }
    } else if m == mat::CEIL {
        o.alb = scale3(o.alb, 0.6);
        let cfx = fract(ps[0] * 0.25);
        let cfz = fract(ps[2] * 0.25);
        let cdx = cfx.min(1.0 - cfx) * 4.0;
        let cdz = cfz.min(1.0 - cfz) * 4.0;
        let d_min = cdx.min(cdz);
        // `fc <= 1.85` and `vnoise >= 0`, so `d_min > 1.85` guarantees `bc < 0`
        if d_min <= 1.85 {
            let fc = 0.15
                + 1.7
                    * crawl(ctx.time * 0.02 + 2.0 * vnoise(ps[0] * 0.15 + 5.0, ps[2] * 0.15 + 5.0));
            if d_min <= fc {
                let dceil = d_min + 0.4 * vnoise(pqx * 1.3 + 9.0, pqy * 1.3 + 9.0);
                let bc = fc - dceil;
                if bc >= 0.0 {
                    let rc = (bc / fc).clamp(0.0, 1.0);
                    let v = veins(pqx * 1.6, pqy * 1.6);
                    let wc = 0.006 + 0.045 * smoothstep(0.0, 0.6, bc) * (0.4 + 0.6 * rc);
                    let mut k = step(v, wc);
                    k = k.max(step(0.92, rc + 0.15 * (bay - 0.5)));
                    if k > 0.0 {
                        o.alb = mix3(o.alb, INK, k);
                        o.spec = mix(o.spec, 0.3, k);
                        let tip = (0.25 + 0.5 * ctx.flash) * k * step(bc, 0.07) * step(v, wc * 0.7);
                        o.emi[0] += hue2[0] * tip;
                        o.emi[1] += hue2[1] * tip;
                        o.emi[2] += hue2[2] * tip;
                    }
                }
            }
        }
    } else if m == mat::FLOOR || m == mat::TACT {
        o.alb = scale3(o.alb, 0.55);
        // `sp = n_a * 0.7 + n_b * 0.3 >= 0.7` requires `n_a >= 4/7` since `n_b <= 1.0`.
        let n_a = vnoise(pqx * 1.7 + 41.0, pqy * 1.7 + 41.0);
        let sp_hit = if n_a >= (4.0 / 7.0) {
            let sp = n_a * 0.7 + vnoise(pqx * 6.0, pqy * 6.0) * 0.3;
            step(0.7, sp)
        } else {
            0.0
        };
        let drops = if sp_hit < 1.0 && hi2(tc[0] >> 1, tc[1] >> 1) >= 0.985 {
            step(0.5, vnoise(pqx * 0.5 + 9.0, pqy * 0.5 + 9.0))
        } else {
            0.0
        };
        let mut k = sp_hit.max(drops);
        if k < 1.0 {
            let n1 = vnoise(pqx * 0.8 + 5.0, pqy * 0.8 + 5.0);
            if n1 >= 0.55 {
                let v = veins(pqx * 1.3 + 3.0, pqy * 1.3 + 3.0);
                k = k.max(step(v, 0.012));
            }
        }
        o.alb = mix3(o.alb, [0.006, 0.0035, 0.004], k);
        o.refl = mix(o.refl * 0.6, 0.7, k);
        o.spec = mix(o.spec, 0.8, k);
        o.shin = mix(o.shin as f32, 60.0, k).round() as u8;
    } else if m == mat::BALLAST {
        o.alb = scale3(o.alb, 0.5);
    }

    if m == mat::METAL && ps[1] < -0.7 {
        let s = 0.12 + beat;
        o.emi[0] += hue2[0] * s;
        o.emi[1] += hue2[1] * s;
        o.emi[2] += hue2[2] * s;
    }
}

/// Exact `oldDays(o, m, mt, fu, tc, Ps, bay)` from `scene_fs`.
fn old_days(o: &mut MatOut, m: u8, fu: [f32; 2], tc: [i32; 2], bay: f32) {
    let pqx = (tc[0] as f32 + 0.5) * (1.0 / TX);
    let pqy = (tc[1] as f32 + 0.5) * (1.0 / TX);

    match m {
        mat::WALL => {
            const MINT: [f32; 3] = [0.36, 0.58, 0.45];
            const CREAM: [f32; 3] = [0.80, 0.73, 0.55];
            const BAND: [f32; 3] = [0.09, 0.17, 0.12];
            let n1 = vnoise(pqx * 0.6 + 31.0, pqy * 0.6 + 31.0);
            let mut c = if fu[1] < 1.22 {
                let gtx = fract(fu[0] * (1.0 / 0.15));
                let gty = fract(fu[1] * (1.0 / 0.15));
                if gtx.min(gty) < 0.08 {
                    scale3(MINT, 0.88)
                } else {
                    MINT
                }
            } else {
                CREAM
            };
            if (fu[1] - 1.25).abs() < 0.035 {
                c = BAND;
            }
            let fade = ((smoothstep(0.55, 0.75, n1) * 2.0 + bay).floor() * 0.5).clamp(0.0, 1.0);
            c = mix3(
                c,
                [c[0] * 1.12 + 0.03, c[1] * 1.12 + 0.03, c[2] * 1.12 + 0.03],
                fade,
            );
            if fu[1] < 0.12 {
                c = [0.12, 0.1, 0.08];
            }
            o.alb = c;
            o.spec = 0.14;
            o.shin = 30;
        }
        mat::FLOOR => {
            let n1 = vnoise(pqx * 0.6 + 31.0, pqy * 0.6 + 31.0);
            let s = 0.92 + 0.12 * n1;
            let mut c = [0.30 * s, 0.26 * s, 0.20 * s];
            let h = hi2(tc[0], tc[1]);
            if h > 0.86 {
                c = if h > 0.95 {
                    [0.55, 0.45, 0.32]
                } else {
                    [0.12, 0.1, 0.08]
                };
            }
            o.alb = c;
            o.refl = 0.32;
            o.spec = 0.5;
            o.shin = 50;
        }
        mat::TACT => {
            let luma = dot3(o.alb, [0.3, 0.5, 0.2]);
            o.alb = mix3(o.alb, [luma * 1.05, luma * 0.95, luma * 0.7], 0.45);
        }
        mat::CEIL => {
            let n2 = vnoise(pqx * 2.7 + 5.0, pqy * 2.7 + 5.0);
            let s = 0.9 + 0.1 * n2;
            o.alb = [0.66 * s, 0.6 * s, 0.45 * s];
        }
        mat::METAL | mat::LAMP => {
            let n1 = vnoise(pqx * 0.6 + 31.0, pqy * 0.6 + 31.0);
            let n2 = vnoise(pqx * 2.7 + 5.0, pqy * 2.7 + 5.0);
            let r = step(0.7, n1 * 0.6 + n2 * 0.4 + 0.05 * (bay - 0.5));
            o.alb = mix3(o.alb, [0.2, 0.07, 0.02], r * 0.7);
        }
        mat::POSTER => {
            let luma = dot3(o.alb, [0.3, 0.5, 0.2]);
            let base = mix3([luma * 1.08, luma * 0.96, luma * 0.76], o.alb, 0.35);
            o.alb = [
                base[0] * 0.85 + 0.035,
                base[1] * 0.85 + 0.028,
                base[2] * 0.85 + 0.016,
            ];
            o.emi = scale3(o.emi, 0.5);
        }
        mat::ATLAS => {
            let luma = dot3(o.alb, [0.3, 0.5, 0.2]);
            o.alb = mix3(o.alb, [luma * 1.06, luma * 0.97, luma * 0.8], 0.3);
        }
        _ => {}
    }
}

/// Exact `rainy(o, m, mt, fu, tc, Ps, bay)` from `scene_fs`.
fn rainy(ctx: &SceneCtx, o: &mut MatOut, m: u8, fu: [f32; 2], tc: [i32; 2]) {
    match m {
        mat::WALL => {
            o.alb = scale3(o.alb, 0.8);
            o.spec = o.spec.max(0.3);
            o.shin = 40;
            let col = tc[0] >> 1;
            let hc = hi2(col, 731);
            if hc > 1.0 - 0.28 * ctx.rain[0] {
                let sp = 0.35 + 0.5 * hi2(col, 77);
                o.alb = scale3(o.alb, 0.75);
                o.spec = 0.7;
                o.shin = 70;
                let ph = fract(fu[1] * 0.35 + ctx.time * sp + hc * 7.0);
                if ph < 0.025 {
                    o.emi[0] += 0.05;
                    o.emi[1] += 0.06;
                    o.emi[2] += 0.07;
                }
            }
        }
        mat::FLOOR | mat::TACT => {
            o.alb = scale3(o.alb, 0.5);
            o.refl = 0.78;
            o.spec = 0.85;
            o.shin = 80;
            let gx = fast_floor_i(fu[0] * (1.0 / 0.8));
            let gy = fast_floor_i(fu[1] * (1.0 / 0.8));
            if hi2(gx + (ctx.time * 0.7) as i32, gy + 5) <= ctx.rain[1] {
                let ccx = (gx as f32 + hi2(gx + 3, gy + 3) * 0.6 + 0.2) * 0.8;
                let ccy = (gy as f32 + hi2(gx + 57, gy + 57) * 0.6 + 0.2) * 0.8;
                let ph = fract(ctx.time * 0.7 + hi2(gx + 19, gy + 19));
                let rr = len2(fu[0] - ccx, fu[1] - ccy);
                let rip = step((rr - ph * 0.35).abs(), 0.012) * (1.0 - ph);
                o.emi[0] += 0.035 * rip;
                o.emi[1] += 0.04 * rip;
                o.emi[2] += 0.05 * rip;
            }
        }
        mat::CEIL => {
            let pqx = (tc[0] as f32 + 0.5) * (1.0 / TX);
            let pqy = (tc[1] as f32 + 0.5) * (1.0 / TX);
            let blot = vnoise(pqx * 0.9 + 17.0, pqy * 0.9 + 17.0) * 0.7
                + vnoise(pqx * 3.1, pqy * 3.1) * 0.3;
            let wet = smoothstep(0.55, 0.62, blot);
            o.alb = mix3(o.alb, scale3(o.alb, 0.6), wet);
            o.spec = mix(o.spec, 0.6, wet);
        }
        mat::METAL => {
            o.spec = o.spec.max(0.6);
        }
        mat::BALLAST => {
            o.alb = scale3(o.alb, 0.6);
        }
        _ => {}
    }
}

/// Exact `weather(o, m, mt, fu, tc, Ps, bay, kind)` from `scene_fs`.
#[allow(clippy::too_many_arguments)]
fn apply_weather(
    ctx: &SceneCtx,
    o: &mut MatOut,
    mat_v: [u8; 4],
    fu: [f32; 2],
    tc: [i32; 2],
    ps: [f32; 3],
    n: [f32; 3],
    bay: f32,
    kind: i32,
    cache: Option<&mut LightCache>,
) {
    let m = mat_v[0];
    let p2 = mat_v[2];

    if kind >= 6 {
        rainy(ctx, o, m, fu, tc);
        return;
    }
    if kind == 5 {
        old_days(o, m, fu, tc, bay);
        return;
    }
    if kind >= 3 {
        otherworld(ctx, o, m, fu, tc, ps, n, bay, cache);
        return;
    }

    let green = kind >= 2;
    let rusty = !green;
    let pqx = (tc[0] as f32 + 0.5) * (1.0 / TX);
    let pqy = (tc[1] as f32 + 0.5) * (1.0 / TX);
    let w_key = (tc[0], tc[1], ps[1].to_bits());
    let (n1, n2) = if let Some(c) = cache {
        if c.last_w_gen == c.gen_id && c.last_w_key == w_key {
            (c.last_w_n1, c.last_w_n2)
        } else {
            let a = vnoise(
                pqx * 1.1 + 13.7 + ps[1] * 0.37,
                pqy * 1.1 + 4.1 + ps[1] * 0.37,
            );
            let b = vnoise(pqx * 3.7 - 2.3, pqy * 3.7 - 9.9);
            c.last_w_gen = c.gen_id;
            c.last_w_key = w_key;
            c.last_w_n1 = a;
            c.last_w_n2 = b;
            (a, b)
        }
    } else {
        (
            vnoise(
                pqx * 1.1 + 13.7 + ps[1] * 0.37,
                pqy * 1.1 + 4.1 + ps[1] * 0.37,
            ),
            vnoise(pqx * 3.7 - 2.3, pqy * 3.7 - 9.9),
        )
    };
    let blot = n1 * 0.65 + n2 * 0.35;

    const RUST: [f32; 3] = [0.13, 0.035, 0.008];
    const RUST2: [f32; 3] = [0.30, 0.09, 0.02];
    const MOSS: [f32; 3] = [0.045, 0.11, 0.02];
    const MOSS2: [f32; 3] = [0.09, 0.17, 0.035];
    let th = if green { 0.5 } else { 0.56 };

    match m {
        mat::METAL | mat::LAMP | mat::ATLAS | mat::POSTER => {
            let mut r = smoothstep(
                th,
                th + 0.08,
                blot + 0.06 * (bay - 0.5)
                    + if p2 == 3 { 0.25 } else { 0.0 }
                    + if rusty { 0.05 } else { 0.0 },
            );
            r = ((r * 3.0 + bay).floor() * (1.0 / 3.0)).clamp(0.0, 1.0);
            o.alb = mix3(scale3(o.alb, 0.78), mix3(RUST, RUST2, n2), r);
            o.spec *= 1.0 - 0.85 * r;
            o.shin = mix(o.shin as f32, 8.0, r).round() as u8;
            o.emi = scale3(o.emi, (1.0 - r) * 0.6);
            if m == mat::METAL && p2 == 1 {
                o.alb = mix3(o.alb, [0.06, 0.05, 0.035], 0.5);
                o.spec *= 0.3;
            }
        }
        mat::WALL => {
            let col = tc[0] >> 1;
            let hc = hi2(col, 4513);
            let hl = hi2(col, 911);
            let top = 2.75;
            let len = 0.4 + 2.2 * hl * hl;
            let mut s = if hc > (if rusty { 0.82 } else { 0.62 }) && fu[1] < top {
                (1.0 - (top - fu[1]) / len).clamp(0.0, 1.0)
            } else {
                0.0
            };
            s = ((s * 4.0 + bay).floor() * 0.25).clamp(0.0, 1.0);
            o.alb = mix3(
                o.alb,
                mul3(o.alb, [0.62, 0.36, 0.18]),
                s * if rusty { 0.5 } else { 0.8 },
            );

            // Tiles that came away: bare concrete behind
            let tile_x = tc[0].div_euclid(6);
            let tile_y = tc[1].div_euclid(6);
            if p2 != 2
                && fu[1] > 0.13
                && hi2(tile_x + 311, tile_y + 77) > (if green { 0.85 } else { 0.975 })
            {
                let b = 0.025 * (0.8 + 0.4 * n2);
                o.alb = [b, b, b];
                o.spec = 0.02;
            }
            o.alb = scale3(
                o.alb,
                if rusty {
                    0.93 - 0.08 * blot
                } else {
                    0.8 - 0.16 * blot
                },
            );
            o.spec *= if rusty { 0.75 } else { 0.55 };

            if rusty {
                let fl = vnoise(pqx * 0.75 + 4.0, pqy * 0.75 + 1.7) * 0.75 + n2 * 0.25;
                let mut rim = smoothstep(0.55, 0.57, fl) - smoothstep(0.585, 0.6, fl);
                let bare = step(0.68, fl + 0.03 * (bay - 0.5));
                rim *= step(0.62, fl + 0.06);
                if rim > 0.0 {
                    o.alb = mix3(o.alb, [0.62, 0.56, 0.42], rim * 0.8);
                }
                if bare > 0.0 {
                    let mut prim = mix3(
                        [0.24, 0.05, 0.012],
                        [0.42, 0.13, 0.03],
                        hi2(tc[0] >> 1, tc[1] >> 1) * 0.6 + n1 * 0.4,
                    );
                    if hi2(tc[0], tc[1]) > 0.93 {
                        prim = scale3(prim, 0.4);
                    }
                    o.alb = prim;
                    o.spec = 0.05;
                }
                if hc > 0.8 && fu[1] < 3.2 {
                    let lk = (1.0 - (fu[1] - (top - len * 0.5)).abs() / len).clamp(0.0, 1.0);
                    let lkq = ((lk * 3.0 + bay).floor() * (1.0 / 3.0)).clamp(0.0, 1.0);
                    o.alb = mix3(o.alb, [0.30, 0.10, 0.025], lkq * 0.35);
                }
            }
            if green {
                let mut mm = (1.0 - smoothstep(0.0, 0.25 + 1.1 * n1, fu[1])) * step(0.35, n2);
                mm = mm.max(step(0.8, blot) * step(fu[1], 2.4));
                mm = ((mm * 3.0 + bay).floor() * (1.0 / 3.0)).clamp(0.0, 1.0);
                o.alb = mix3(o.alb, mix3(MOSS, MOSS2, n2), mm);
                o.spec *= 1.0 - mm;
            }
        }
        mat::FLOOR | mat::TACT => {
            let pud_n = vnoise(pqx * 0.33 + 3.0, pqy * 0.33 + 3.0);
            o.alb = scale3(o.alb, 0.6 - 0.15 * blot);
            o.refl *= 0.35;
            o.spec *= 0.5;
            let cr = (vnoise(pqx * 0.9 + 7.0, pqy * 0.9 + 7.0) - 0.5).abs();
            if cr < 0.018 {
                o.alb = if green { MOSS } else { scale3(o.alb, 0.3) };
                o.refl = 0.0;
                o.spec = 0.0;
            }
            if green {
                let mm = ((smoothstep(0.58, 0.64, blot) * 3.0 + bay).floor() * (1.0 / 3.0))
                    .clamp(0.0, 1.0);
                o.alb = mix3(o.alb, mix3(MOSS, MOSS2, n2), mm);
                o.refl *= 1.0 - mm;
                o.spec *= 1.0 - mm;
            }
            if rusty {
                let pud = smoothstep(0.55, 0.59, pud_n);
                if pud > 0.0 {
                    let gx = fast_floor_i(fu[0] * (1.0 / 1.4));
                    let gy = fast_floor_i(fu[1] * (1.0 / 1.4));
                    let ccx = (gx as f32 + hi2(gx + 7, gy + 7) * 0.6 + 0.2) * 1.4;
                    let ccy = (gy as f32 + hi2(gx + 91, gy + 91) * 0.6 + 0.2) * 1.4;
                    let ph = fract(ctx.time * 0.55 + hi2(gx + 33, gy + 33));
                    let rr = len2(fu[0] - ccx, fu[1] - ccy);
                    let rip = step((rr - ph * 0.6).abs(), 0.02) * (1.0 - ph) * pud;
                    o.alb = mix3(o.alb, [0.09, 0.03, 0.008], pud * 0.85);
                    o.refl = mix(o.refl, 0.8, pud);
                    o.spec = mix(o.spec, 0.7, pud);
                    o.emi[0] += 0.05 * rip;
                    o.emi[1] += 0.035 * rip;
                    o.emi[2] += 0.02 * rip;
                }
            } else {
                let pud = smoothstep(0.66, 0.7, pud_n);
                if pud > 0.0 {
                    o.alb = mix3(o.alb, scale3(o.alb, 0.4), pud);
                    o.refl = mix(o.refl, 0.95, pud);
                    o.spec = mix(o.spec, 0.6, pud);
                }
            }
        }
        mat::CEIL => {
            let s = smoothstep(0.55, 0.62, blot);
            o.alb = mix3(o.alb, mul3(o.alb, [0.4, 0.26, 0.12]), s);
            if rusty {
                let ring = (fract(blot * 9.0) - 0.5).abs();
                let wet = smoothstep(0.42, 0.5, blot);
                o.alb = mix3(o.alb, mul3(o.alb, [0.5, 0.3, 0.14]), wet * step(ring, 0.08));
            }
            let px = tc[0].div_euclid(12);
            let py = tc[1].div_euclid(24);
            if hi2(px + 53, py + 19) > (if green { 0.84 } else { 0.9 }) {
                o.alb = [0.002; 3];
            }
        }
        mat::BALLAST if green => {
            o.alb = mix3(o.alb, MOSS2, step(0.5, blot) * 0.7);
        }
        _ => {}
    }
}

/// Exact `voidSurface(m, mt, fu, tc, Ps, bay)` from `scene_fs`.
fn void_surface(
    ctx: &SceneCtx,
    f: &FragIn,
    mt: &MatOut,
    fu: [f32; 2],
    tc: [i32; 2],
    ps: [f32; 3],
    n: [f32; 3],
) -> Option<[f32; 3]> {
    let m = f.mat[0];
    let to_cam = sub3(ps, ctx.eye);
    let d = dot3(to_cam, to_cam).sqrt();
    let ci = fast_floor_i((ps[0] + n[0] * 0.03) * 0.25);
    let cj = fast_floor_i((ps[2] + n[2] * 0.03) * 0.25);
    let lamp = ctx.light_grid.cell(ci, cj).dyn_rgb;
    let l_max = lamp[0].max(lamp[1]).max(lamp[2]);
    let ph = fract(ctx.time * 0.32);
    let w_arg = (d - ph * 24.0) * 0.8;
    let wave = fast_exp_neg(w_arg * w_arg) * (1.0 - ph);
    let mut b = (0.55 + 1.3 * l_max) * (1.0 + 0.6 * ctx.sign + 2.0 * ctx.flash) + 3.0 * wave;
    b /= 1.0 + d * 0.05;

    // Perspective world-space footprint per pixel (~2 * tan(fovy/2) / H)
    let gw_est = (d * ctx.inv_h * 1.2).max(1e-5);

    if m == mat::ATLAS || m == mat::POSTER || m == mat::PLANT {
        if m != mat::POSTER && ctx.atlas.sample_nearest(f.uv[0], f.uv[1])[3] < 0.5 {
            return None;
        }
        let rpp = gw_est * TX;
        let rows = 1.0 - smoothstep(0.35, 0.7, rpp);
        let shade = mix(0.6, if (tc[1] & 1) == 1 { 0.2 } else { 1.0 }, rows);
        let pic = [
            mt.alb[0].max(0.0).sqrt() + mt.emi[0],
            mt.alb[1].max(0.0).sqrt() + mt.emi[1],
            mt.alb[2].max(0.0).sqrt() + mt.emi[2],
        ];
        let scan = 1.0 - smoothstep(0.0, 0.05, fract(fu[1] * 0.6 - ctx.time * 0.25));
        let avg = (pic[0] + pic[1] + pic[2]) * 0.33;
        let tinted = mix3(pic, [0.3 * avg, 0.9 * avg, 1.0 * avg], 0.35);
        let gain = (0.9 + 0.8 * wave + ctx.flash + 0.5 * scan) * shade;
        return Some(scale3(tinted, gain));
    }

    // Soft 1-pixel edge coverage using quad face-UV derivatives
    let wx = len2(f.dfu_dx[0], f.dfu_dy[0]).max(1e-5);
    let wy = len2(f.dfu_dx[1], f.dfu_dy[1]).max(1e-5);
    let ex = f.fuv[0].min(1.0 - f.fuv[0]) / wx;
    let ey = f.fuv[1].min(1.0 - f.fuv[1]) / wy;
    let e_cov = (1.2 - ex.min(ey)).clamp(0.0, 1.0);

    // 3-scale distance-faded world-space grid lines
    let g_line = |u: f32, mult: f32, e0: f32, e1: f32| -> f32 {
        let cov = (1.0 - (fract(u * mult + 0.5) - 0.5).abs() / (gw_est * mult)).max(0.0);
        cov * (1.0 - smoothstep(e0, e1, gw_est))
    };
    let c1x = g_line(fu[0], 1.0, 0.14, 0.24);
    let c1y = g_line(fu[1], 1.0, 0.14, 0.24);
    let c2x = g_line(fu[0], 0.5, 0.28, 0.48);
    let c2y = g_line(fu[1], 0.5, 0.28, 0.48);
    let c4x = g_line(fu[0], 0.25, 0.6, 0.95);
    let c4y = g_line(fu[1], 0.25, 0.6, 0.95);
    let cgx = c1x.max(c2x).max(c4x);
    let cgy = c1y.max(c2y).max(c4y);
    let big = matches!(m, mat::WALL | mat::FLOOR | mat::TACT | mat::CEIL);
    let g_cov = if big { cgx.max(cgy) } else { 0.0 };

    // Foot ring around the player
    let f_cov = if m == mat::FLOOR || m == mat::TACT {
        let r = len2(fu[0] - ctx.eye[0], fu[1] - ctx.eye[2]);
        (1.0 - (r - (0.7 + 0.15 * ctx.sign)).abs() / gw_est).max(0.0) * step(r, 2.0)
    } else {
        0.0
    };

    let k = e_cov.max(f_cov * 1.4).max(g_cov * 0.32);
    if k < 0.01 {
        return None;
    }

    let base_col = if m == mat::FLOOR || m == mat::TACT {
        [0.55, 0.38, 1.0]
    } else if m == mat::WALL || m == mat::CEIL {
        [0.3, 0.78, 1.0]
    } else if m == mat::FIXT || m == mat::LAMP {
        [1.0, 0.95, 0.85]
    } else {
        [0.85, 0.92, 1.0]
    };
    Some(scale3(base_col, b * k))
}

/// Fast alpha-only discard predicate for non-Void `mat::ATLAS` and `mat::PLANT` cutout triangles.
/// Matches `eval_material` verbatim (including Otherworld row-tearing on `ATLAS`).
#[inline(always)]
pub fn is_atlas_plant_discarded(
    ctx: &SceneCtx,
    m: u8,
    uv: [f32; 2],
    skin_id: i32,
    skin_mix: f32,
) -> bool {
    if m == mat::ATLAS {
        let mut auv_x = uv[0];
        if skin_id == 3 && skin_mix > 0.3 {
            let asz_x = ctx.atlas.width as f32;
            let asz_y = ctx.atlas.height as f32;
            let row = fast_floor_i(uv[1] * asz_y * 0.5);
            let hh = hi2(row, (ctx.time * 0.5) as i32);
            if hh > 0.62 {
                auv_x += ((hh * 9.0).floor() - 6.0) / asz_x;
            }
        }
        return ctx.atlas.sample_nearest(auv_x, uv[1])[3] < 0.5;
    }
    if m == mat::PLANT {
        return ctx.atlas.sample_nearest(uv[0], uv[1])[3] < 0.5;
    }
    false
}

/// Fast deferred-cutout discard predicate for Pass C visibility rasterization.
/// Returns `true` if `shade_scene` would discard this fragment (alpha cutout, mirror clip,
/// or Void wireframe hole), without evaluating lighting, materials, or fog.
#[inline(always)]
pub fn is_cutout_discarded(ctx: &SceneCtx, f: &FragIn, is_void_tri: bool) -> bool {
    let m = f.mat[0];
    if ctx.mirror_pass {
        if (m == mat::FLOOR || m == mat::TACT) && f.pos[1] < 0.05 {
            return true;
        }
        if f.pos[1] < -0.02 {
            return true;
        }
    }

    let (skin_id, skin_mix) = if f.flat_skin_id >= 0 {
        (f.flat_skin_id as i32, f.flat_skin_mix)
    } else {
        decode_skin(f.nrm_w)
    };

    if m == mat::ATLAS || m == mat::PLANT {
        if is_atlas_plant_discarded(ctx, m, f.uv, skin_id, skin_mix) {
            return true;
        }
        // In Void mode, ATLAS/PLANT that passed alpha never discard in `void_surface`.
        return false;
    }

    if !is_void_tri || skin_id != 4 || skin_mix <= 0.01 {
        return false;
    }

    // POSTER never discards in `void_surface`
    if m == mat::POSTER {
        return false;
    }

    // Check quad edge coverage first: if on an edge, fragment is guaranteed visible
    let wx = len2(f.dfu_dx[0], f.dfu_dy[0]).max(1e-5);
    let wy = len2(f.dfu_dx[1], f.dfu_dy[1]).max(1e-5);
    let ex = f.fuv[0].min(1.0 - f.fuv[0]) / wx;
    let ey = f.fuv[1].min(1.0 - f.fuv[1]) / wy;
    let e_cov = (1.2 - ex.min(ey)).clamp(0.0, 1.0);
    if e_cov >= 0.01 {
        return false;
    }

    let n = if f.nrm_unit { f.nrm } else { norm3(f.nrm) };
    let an = [n[0].abs(), n[1].abs(), n[2].abs()];
    let mut ps = f.pos;
    let fu: [f32; 2];
    const INV_TX: f32 = 1.0 / TX;
    if an[0] > 0.5 {
        fu = [f.pos[2], f.pos[1]];
        ps[1] = (fast_floor_i(f.pos[1] * TX) as f32 + 0.5) * INV_TX;
        ps[2] = (fast_floor_i(f.pos[2] * TX) as f32 + 0.5) * INV_TX;
    } else if an[1] > 0.5 {
        fu = [f.pos[0], f.pos[2]];
        ps[0] = (fast_floor_i(f.pos[0] * TX) as f32 + 0.5) * INV_TX;
        ps[2] = (fast_floor_i(f.pos[2] * TX) as f32 + 0.5) * INV_TX;
    } else {
        fu = [f.pos[0], f.pos[1]];
        ps[0] = (fast_floor_i(f.pos[0] * TX) as f32 + 0.5) * INV_TX;
        ps[1] = (fast_floor_i(f.pos[1] * TX) as f32 + 0.5) * INV_TX;
    }

    // If partial transition into Void, check whether this texel is outside the Void gate
    if skin_mix * 1.08 < 1.0 {
        let tc = [fast_floor_i(fu[0] * TX), fast_floor_i(fu[1] * TX)];
        let bay = bay4(tc[0], tc[1]);
        let gv = vnoise(
            (tc[0] as f32 + 0.5) * INV_TX * 0.55 + 23.0,
            (tc[1] as f32 + 0.5) * INV_TX * 0.55 + 23.0,
        ) * 0.85
            + bay * 0.15;
        if gv >= skin_mix * 1.08 {
            return false;
        }
    }

    let to_cam = sub3(ps, ctx.eye);
    let d = dot3(to_cam, to_cam).sqrt();
    let gw_est = (d * ctx.inv_h * 1.2).max(1e-5);

    if m == mat::FLOOR || m == mat::TACT {
        let r = len2(fu[0] - ctx.eye[0], fu[1] - ctx.eye[2]);
        if r <= 2.0 {
            let f_cov = (1.0 - (r - (0.7 + 0.15 * ctx.sign)).abs() / gw_est).max(0.0);
            if f_cov * 1.4 >= 0.01 {
                return false;
            }
        }
    }

    if matches!(m, mat::WALL | mat::FLOOR | mat::TACT | mat::CEIL) {
        let g_hit = |u: f32, mult: f32, e0: f32, e1: f32| -> bool {
            if gw_est >= e1 {
                return false;
            }
            let gw_m = gw_est * mult;
            let dist = (fract(u * mult + 0.5) - 0.5).abs();
            if dist >= gw_m {
                return false;
            }
            let cov = 1.0 - dist / gw_m;
            cov * (1.0 - smoothstep(e0, e1, gw_est)) * 0.32 >= 0.01
        };
        if g_hit(fu[0], 1.0, 0.14, 0.24)
            || g_hit(fu[0], 0.5, 0.28, 0.48)
            || g_hit(fu[0], 0.25, 0.6, 0.95)
            || g_hit(fu[1], 1.0, 0.14, 0.24)
            || g_hit(fu[1], 0.5, 0.28, 0.48)
            || g_hit(fu[1], 0.25, 0.6, 0.95)
        {
            return false;
        }
    }

    true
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
        let denom = (LEN2 - r_dot_ld * r_dot_ld).max(1e-4);
        let t = ((r_dot_l0 * r_dot_ld - l0_dot_ld) / denom).clamp(0.0, 1.0);
        [seg_a[0], seg_a[1], seg_a[2] + LEN * t]
    } else {
        let r_dot_ld = r[0] * LEN;
        let l0_dot_ld = l0[0] * LEN;
        let denom = (LEN2 - r_dot_ld * r_dot_ld).max(1e-4);
        let t = ((r_dot_l0 * r_dot_ld - l0_dot_ld) / denom).clamp(0.0, 1.0);
        [seg_a[0] + LEN * t, seg_a[1], seg_a[2]]
    }
}

/// Main `scene_fs` fragment shader. Returns `None` on alpha cutout / mirror / void discard.
#[inline(always)]
pub fn shade_scene(
    ctx: &SceneCtx,
    f: &FragIn,
    mut light_cache: Option<&mut LightCache>,
) -> Option<[f32; 3]> {
    let m = f.mat[0];

    // Mirror clip-plane discards (exact `#ifdef MIRROR` from `scene_fs`)
    if ctx.mirror_pass {
        if (m == mat::FLOOR || m == mat::TACT) && f.pos[1] < 0.05 {
            return None;
        }
        if f.pos[1] < -0.02 {
            return None;
        }
    }

    let n = if f.nrm_unit { f.nrm } else { norm3(f.nrm) };
    let an = [n[0].abs(), n[1].abs(), n[2].abs()];

    // World-space planar UV (`fu`), snapped shading position (`ps`), texel coords (`tc`),
    // and world-space Bayer dither (`bay4(tc)` - NEVER screen-space!).
    let mut ps = f.pos;
    let fu: [f32; 2];
    let (qx, qy, qz): (i32, i32, i32);
    const INV_TX: f32 = 1.0 / TX;
    if an[0] > 0.5 {
        fu = [f.pos[2], f.pos[1]];
        let iy = fast_floor_i(f.pos[1] * TX);
        let iz = fast_floor_i(f.pos[2] * TX);
        ps[1] = (iy as f32 + 0.5) * INV_TX;
        ps[2] = (iz as f32 + 0.5) * INV_TX;
        qx = (f.pos[0] * 128.0).round() as i32;
        qy = iy;
        qz = iz;
    } else if an[1] > 0.5 {
        fu = [f.pos[0], f.pos[2]];
        let ix = fast_floor_i(f.pos[0] * TX);
        let iz = fast_floor_i(f.pos[2] * TX);
        ps[0] = (ix as f32 + 0.5) * INV_TX;
        ps[2] = (iz as f32 + 0.5) * INV_TX;
        qx = ix;
        qy = (f.pos[1] * 128.0).round() as i32;
        qz = iz;
    } else {
        fu = [f.pos[0], f.pos[1]];
        let ix = fast_floor_i(f.pos[0] * TX);
        let iy = fast_floor_i(f.pos[1] * TX);
        ps[0] = (ix as f32 + 0.5) * INV_TX;
        ps[1] = (iy as f32 + 0.5) * INV_TX;
        qx = ix;
        qy = iy;
        qz = (f.pos[2] * 128.0).round() as i32;
    }
    let tc = [fast_floor_i(fu[0] * TX), fast_floor_i(fu[1] * TX)];
    let bay = bay4(tc[0], tc[1]);

    let (skin_id, skin_mix) = if f.flat_skin_id >= 0 {
        (f.flat_skin_id as i32, f.flat_skin_mix)
    } else {
        decode_skin(f.nrm_w)
    };

    let to_eye = sub3(ctx.eye, ps);
    let dist = dot3(to_eye, to_eye).sqrt().max(1e-5);
    let v_dir = scale3(to_eye, dist.recip());
    let aa_metric = dist / dot3(n, v_dir).abs().max(0.05);

    // Void skin gate (kind == 4) - evaluate before `eval_material` for non-textured Void surfaces
    if skin_id == 4 && skin_mix > 0.01 {
        let in_void = skin_mix * 1.08 >= 1.0
            || (vnoise(
                (tc[0] as f32 + 0.5) * INV_TX * 0.55 + 23.0,
                (tc[1] as f32 + 0.5) * INV_TX * 0.55 + 23.0,
            ) * 0.85
                + bay * 0.15)
                < skin_mix * 1.08;
        if in_void {
            let mt = if m == mat::ATLAS || m == mat::POSTER || m == mat::PLANT {
                let mt = eval_material(ctx, f, fu, tc, skin_id, skin_mix, aa_metric);
                if mt.cut {
                    return None;
                }
                mt
            } else {
                MatOut::default()
            };
            return void_surface(ctx, f, &mt, fu, tc, ps, n);
        }
    }

    // Weather / theme skin gate (kinds 1, 2, 3, 5, 6)
    let in_weather = if skin_id > 0 && skin_id != 4 && skin_mix > 0.01 {
        skin_mix * 1.08 >= 1.0
            || (vnoise(
                (tc[0] as f32 + 0.5) * INV_TX * 0.55 + 23.0,
                (tc[1] as f32 + 0.5) * INV_TX * 0.55 + 23.0,
            ) * 0.85
                + bay * 0.15)
                < skin_mix * 1.08
    } else {
        false
    };

    // Base material evaluation (handles PLANT & ATLAS alpha cutout).
    // Old Days completely overwrites WALL, FLOOR, and CEIL albedo/spec/refl, so skip `eval_material` for those.
    let mut mt = if in_weather && skin_id == 5 && matches!(m, mat::WALL | mat::FLOOR | mat::CEIL) {
        let mut o = MatOut::default();
        if m == mat::CEIL {
            o.spec = 0.08;
        }
        o
    } else {
        let mt = eval_material(ctx, f, fu, tc, skin_id, skin_mix, aa_metric);
        if mt.cut {
            return None;
        }
        mt
    };

    if in_weather {
        apply_weather(
            ctx,
            &mut mt,
            f.mat,
            fu,
            tc,
            ps,
            n,
            bay,
            skin_id,
            light_cache.as_deref_mut(),
        );
    }

    // Rain overlay over any scene (`uRain.x > 0.01 && m != 8 && m != 9`)
    if ctx.rain[0] > 0.01 && m != mat::POSTER && m != mat::LAMP {
        let in_rain = ctx.rain[0] * 1.1 >= 1.0
            || (vnoise(
                (tc[0] as f32 + 0.5) * INV_TX * 0.4 + 61.0,
                (tc[1] as f32 + 0.5) * INV_TX * 0.4 + 61.0,
            ) * 0.85
                + bay * 0.15)
                < ctx.rain[0] * 1.1;
        if in_rain {
            rainy(ctx, &mut mt, m, fu, tc);
        }
    }

    let p = [
        ps[0] + n[0] * 0.03,
        ps[1] + n[1] * 0.03,
        ps[2] + n[2] * 0.03,
    ];
    let ci = fast_floor_i(p[0] * 0.25);
    let cj = fast_floor_i(p[2] * 0.25);

    // Early-out ceiling light diffuser (`M.FIXT` == 5), exact verbatim from `scene_fs`
    if m == mat::FIXT {
        let c_cell = ctx.light_grid.cell(ci, cj);
        let ax = (c_cell.fl & 4) != 0;
        let ccx = ci as f32 * 4.0 + 2.0;
        let ccz = cj as f32 * 4.0 + 2.0;
        let (lcx, lcy) = if ax {
            (ps[2] - ccz, ps[0] - ccx)
        } else {
            (ps[0] - ccx, ps[2] - ccz)
        };
        let dl = c_cell.dyn_rgb;
        let frame = if lcy.abs() > 0.095 || lcx.abs() > 0.62 {
            1.0
        } else {
            0.0
        };
        let tube = 0.85 + 0.15 * (lcy * 60.0).cos();
        let e = scale3(dl, 2.4 * tube);
        let mut col = mix3(
            [e[0] + 0.04, e[1] + 0.04, e[2] + 0.04],
            [
                0.6 * (0.2 + 0.5 * dl[0]),
                0.6 * (0.2 + 0.5 * dl[1]),
                0.6 * (0.2 + 0.5 * dl[2]),
            ],
            frame,
        );
        let fog = (((1.0 - fast_exp_neg(dist * 0.04)) * 10.0 + bay).floor() * 0.1).min(1.0);
        col = mix3(col, ctx.fog, fog * 0.85);
        return Some(col);
    }

    let g = ctx.light_grid;
    let cidx = LightGrid::cell_idx(ci, cj);
    let c_cell = &g.cells[cidx];
    let amb = c_cell.amb_3x3;

    let has_spec = mt.spec > 0.0;
    let is_plant = m == mat::PLANT;
    let nx_k = ((n[0] * 63.0 + 63.5) as i32).clamp(0, 127) as u32;
    let ny_k = ((n[1] * 63.0 + 63.5) as i32).clamp(0, 127) as u32;
    let nz_k = ((n[2] * 63.0 + 63.5) as i32).clamp(0, 127) as u32;
    // Decoupled diffuse cache key: omits `shin`/`has_spec` so neighboring pixels on the same
    // surface texel share diffuse + secondary + AO cache hits even across spec/shin boundaries.
    let cache_key = LightCacheKey {
        qx,
        qy,
        qz,
        n_flags: nx_k | (ny_k << 7) | (nz_k << 14) | ((is_plant as u32) << 21),
    };
    let cache_slot = ((qx.wrapping_mul(73) ^ qy.wrapping_mul(31) ^ qz.wrapping_mul(131)) as usize)
        & LIGHT_CACHE_MASK;

    let ceil_list = g.ceil_lights_for(cidx);
    let sec_list = g.sec_lights_for(cidx);

    let (diff, spec, sec, raw_ao) = if let Some(ref mut cache) = light_cache
        && cache.entries[cache_slot].gen_id == cache.gen_id
        && cache.entries[cache_slot].key == cache_key
        && (!has_spec || cache.entries[cache_slot].spec_shin != 0)
    {
        let e = &mut cache.entries[cache_slot];
        if !has_spec {
            (e.diff, [0.0; 3], e.sec, e.raw_ao)
        } else if e.spec_shin == mt.shin {
            (e.diff, e.spec, e.sec, e.raw_ao)
        } else {
            // Diffuse + sec + AO hit; compute specular only over already-verified visible lights.
            let ndotv_s = dot3(n, v_dir);
            let r_dir = sub3(scale3(n, 2.0 * ndotv_s), v_dir);
            let mut spec_acc = [0.0f32; 3];
            let mut lm = e.lit_mask;
            if lm != 0 {
                let spec_norm = (mt.shin as f32 + 8.0) * (1.0 / 25.0);
                while lm != 0 {
                    let idx = lm.trailing_zeros() as usize;
                    lm &= lm - 1;
                    let cl = ceil_list[idx];
                    let cx = (ci + cl.di as i32) as f32 * 4.0 + 2.0;
                    let cy = cl.cy;
                    let cz = (cj + cl.dj as i32) as f32 * 4.0 + 2.0;
                    let axis_z = cl.axis_z();
                    let (seg_a, lp) = if axis_z {
                        (
                            [cx, cy, cz - 0.62],
                            [cx, cy, p[2].clamp(cz - 0.62, cz + 0.62)],
                        )
                    } else {
                        (
                            [cx - 0.62, cy, cz],
                            [p[0].clamp(cx - 0.62, cx + 0.62), cy, cz],
                        )
                    };
                    let lvec = sub3(lp, p);
                    let d2 = dot3(lvec, lvec);
                    let inv_dl = d2.sqrt().max(1e-4).recip();
                    let win = 1.0 - d2 * (1.0 / CEIL_D2_MAX);
                    let att = (win * win) / (1.0 + 0.32 * d2);
                    let em = 0.3 + 0.7 * (lvec[1] * inv_dl * 1.2).clamp(0.0, 1.0);
                    let k = att * em;
                    let sp_pt = spec_rep_on_ceil_seg(p, r_dir, seg_a, axis_z);
                    let lr = norm3(sub3(sp_pt, p));
                    if dot3(n, lr) >= 0.0 {
                        let rdotlr = dot3(r_dir, lr).max(0.0);
                        if rdotlr > 0.0 {
                            let s = pow_u8(rdotlr, mt.shin) * spec_norm * k;
                            spec_acc[0] += cl.dyn_rgb[0] * s;
                            spec_acc[1] += cl.dyn_rgb[1] * s;
                            spec_acc[2] += cl.dyn_rgb[2] * s;
                        }
                    }
                }
            }
            e.spec = spec_acc;
            e.spec_shin = mt.shin;
            (e.diff, spec_acc, e.sec, e.raw_ao)
        }
    } else {
        let ndotv_s = dot3(n, v_dir);
        let r_dir = if has_spec {
            sub3(scale3(n, 2.0 * ndotv_s), v_dir)
        } else {
            [0.0; 3]
        };

        let mut diff = [0.0f32; 3];
        let mut spec = [0.0f32; 3];
        let mut sec = [0.0f32; 3];
        let mut lit_mask = 0u16;

        // 1. Secondary lights in 3x3 neighborhood (pre-culled list, zero shadow)
        for sl in sec_list {
            let lvec = sub3(sl.pos, p);
            let d2 = dot3(lvec, lvec);
            if d2 < sl.rr {
                let n_dot_l = dot3(n, lvec);
                if n_dot_l > 0.0 {
                    let inv_d = d2.sqrt().max(1e-5).recip();
                    let w = 1.0 - d2 * sl.rr_inv;
                    let gain = w * w * (n_dot_l * inv_d);
                    sec[0] += sl.col[0] * gain;
                    sec[1] += sl.col[1] * gain;
                    sec[2] += sl.col[2] * gain;
                }
            }
        }

        // 2. Ceiling tube area lights in 3x3 neighborhood (pre-culled list + portal/occ fast path)
        if !ceil_list.is_empty() {
            let spec_norm = (mt.shin as f32 + 8.0) * (1.0 / 25.0);
            let spec_bound = if has_spec { 1.4 } else { 0.0 };
            for (idx, &cl) in ceil_list.iter().enumerate() {
                let cx = (ci + cl.di as i32) as f32 * 4.0 + 2.0;
                let cy = cl.cy;
                let cz = (cj + cl.dj as i32) as f32 * 4.0 + 2.0;
                let axis_z = cl.axis_z();
                let (seg_a, lp) = if axis_z {
                    (
                        [cx, cy, cz - 0.62],
                        [cx, cy, p[2].clamp(cz - 0.62, cz + 0.62)],
                    )
                } else {
                    (
                        [cx - 0.62, cy, cz],
                        [p[0].clamp(cx - 0.62, cx + 0.62), cy, cz],
                    )
                };

                let lvec = sub3(lp, p);
                let d2 = dot3(lvec, lvec);
                if d2 > CEIL_D2_MAX {
                    continue;
                }
                let ndl_raw = dot3(n, lvec);
                // Entire 1.24m tube lies behind the surface plane -> zero diffuse & zero specular
                if !is_plant && ndl_raw + 0.62 * (if axis_z { an[2] } else { an[0] }) <= 0.0 {
                    continue;
                }
                let inv_dl = d2.sqrt().max(1e-4).recip();
                let win = 1.0 - d2 * (1.0 / CEIL_D2_MAX);
                let att = (win * win) / (1.0 + 0.32 * d2);
                let em = 0.3 + 0.7 * (lvec[1] * inv_dl * 1.2).clamp(0.0, 1.0);
                let ndl = if is_plant {
                    0.35 + 0.4 * (ndl_raw * inv_dl).abs()
                } else {
                    (ndl_raw * inv_dl).max(0.0)
                };
                let k = att * em;
                if k * cl.dyn_max * (ndl + spec_bound) < 0.0015 {
                    continue;
                }
                if !ctx.shadow_vis_fast(ci, cj, cl, p, [cx, cy, cz]) {
                    continue;
                }
                lit_mask |= 1u16 << idx;

                let dyn_rgb = cl.dyn_rgb;
                let dw = ndl * k;
                diff[0] += dyn_rgb[0] * dw;
                diff[1] += dyn_rgb[1] * dw;
                diff[2] += dyn_rgb[2] * dw;

                if has_spec {
                    let sp_pt = spec_rep_on_ceil_seg(p, r_dir, seg_a, axis_z);
                    let lr = norm3(sub3(sp_pt, p));
                    if dot3(n, lr) >= 0.0 {
                        let rdotlr = dot3(r_dir, lr).max(0.0);
                        if rdotlr > 0.0 {
                            let s = pow_u8(rdotlr, mt.shin) * spec_norm * k;
                            spec[0] += dyn_rgb[0] * s;
                            spec[1] += dyn_rgb[1] * s;
                            spec[2] += dyn_rgb[2] * s;
                        }
                    }
                }
            }
        }

        // 3. Exact edge-aware AO & occluder AO from `scene_fs` using precomputed `ao_open_mask`
        let loc_x = p[0] - ci as f32 * 4.0;
        let loc_z = p[2] - cj as f32 * 4.0;
        let big = 9.0;
        let ao_m = c_cell.ao_open_mask;
        let wx0 = if (ao_m & 1) != 0 { big } else { loc_x };
        let wx1 = if (ao_m & 2) != 0 { big } else { 4.0 - loc_x };
        let wz0 = if (ao_m & 4) != 0 { big } else { loc_z };
        let wz1 = if (ao_m & 8) != 0 { big } else { 4.0 - loc_z };
        let dx_ao = wx0.min(wx1);
        let dz_ao = wz0.min(wz1);
        let ceil_h = c_cell.ceil;
        let mut raw_ao = if an[1] > 0.5 {
            let d = dx_ao.min(dz_ao);
            let mut a = 0.5 + 0.5 * smoothstep(0.0, 0.6, d);
            if n[1] > 0.0 && c_cell.occ_top > 0.0 {
                let b = c_cell.occ_b;
                let qx_o = (b[0] - p[0]).max(p[0] - b[2]).max(0.0);
                let qz_o = (b[1] - p[2]).max(p[2] - b[3]).max(0.0);
                a *= 0.45 + 0.55 * smoothstep(0.0, 0.45, len2(qx_o, qz_o));
            }
            a
        } else {
            let d = if an[0] > 0.5 { dz_ao } else { dx_ao };
            (0.62 + 0.38 * smoothstep(0.0, 0.45, d))
                * (0.55 + 0.45 * smoothstep(0.0, 0.5, ps[1]))
                * (0.7 + 0.3 * smoothstep(0.0, 0.35, ceil_h - ps[1]))
        };
        raw_ao = raw_ao.clamp(0.0, 1.0);

        if let Some(ref mut cache) = light_cache {
            cache.entries[cache_slot] = LightCacheEntry {
                key: cache_key,
                gen_id: cache.gen_id,
                raw_ao,
                diff,
                spec,
                sec,
                spec_shin: if has_spec { mt.shin } else { 0 },
                lit_mask,
            };
        }
        (diff, spec, sec, raw_ao)
    };

    let ao = ((raw_ao * 6.0 + bay).floor() * (1.0 / 6.0)).clamp(0.0, 1.0);
    let ao_mul = mix(1.0, ao, 0.6);
    let amb_s = 0.03 * ao;
    let mut light = [
        (diff[0] * LS + amb[0] * amb_s + sec[0] + 0.010) * ao_mul,
        (diff[1] * LS + amb[1] * amb_s + sec[1] + 0.012) * ao_mul,
        (diff[2] * LS + amb[2] * amb_s + sec[2] + 0.013) * ao_mul,
    ];

    // Scalar max-channel quantization (9 sqrt levels for light, 6 sqrt levels for spec)
    let im = light[0].max(light[1]).max(light[2]);
    let q = (im.max(0.0).sqrt() * 9.0 + bay).floor() * (1.0 / 9.0);
    let l_scale = (q * q) / im.max(1e-4);
    light = scale3(light, l_scale);

    let mut sp = scale3(spec, LS * mt.spec);
    let is_max = sp[0].max(sp[1]).max(sp[2]);
    if is_max > 0.0 {
        let qs = (is_max.sqrt() * 6.0 + bay).floor() * (1.0 / 6.0);
        let s_scale = (qs * qs) / is_max.max(1e-4);
        sp = scale3(sp, s_scale);
    }

    // Underwater caustics & waterline rim
    let has_water = ctx.water[3] > 0.0;
    let lvl = if has_water {
        water_h(ps[0], ps[2], ctx.water, ctx.bore)
    } else {
        -10.0
    };
    if ps[1] < lvl {
        let dep = lvl - ps[1];
        let cs =
            caustic(ps[0] + ps[1] * 0.3, ps[2] + ps[1] * 0.3, ctx.time) * fast_exp_neg(dep * 0.45);
        let c_mul = 0.8 + 1.4 * ((cs * 4.0 + bay).floor() * 0.25);
        light = scale3(light, c_mul);
        sp = scale3(sp, 0.4);
    }

    let mut col = add3(add3(mul3(mt.alb, light), sp), mt.emi);
    if lvl > -5.0 && (ps[1] - lvl).abs() < 0.035 && an[1] < 0.5 {
        let rim_s = 0.15 + 0.4 * (light[0] + light[1] + light[2]) * 0.33;
        col = [
            col[0] * 0.5 + 0.5 * rim_s,
            col[1] * 0.5 + 0.62 * rim_s,
            col[2] * 0.5 + 0.62 * rim_s,
        ];
    }

    // Mirror floor reflection lookup with per-tile jitter `0.008` and Fresnel
    if !ctx.mirror_pass
        && ctx.refl_on
        && mt.refl > 0.0
        && n[1] > 0.5
        && f.pos[1] < 0.05
        && let Some(mbuf) = ctx.mirror_buf
    {
        let tx = fast_floor_i(f.pos[0] * 2.0);
        let tz = fast_floor_i(f.pos[2] * 2.0);
        let jx = (hi2(tx, tz) - 0.5) * 0.008;
        let jy = (hi2(tx + 17, tz + 17) - 0.5) * 0.008;
        let su = ((f.sx as f32 + 0.5) * ctx.inv_w + jx).clamp(0.0, 0.9999);
        let sv = ((f.sy as f32 + 0.5) * ctx.inv_h + jy).clamp(0.0, 0.9999);
        let mx = ((su * ctx.mirror_w as f32) as usize).min(ctx.mirror_w - 1);
        let my = ((sv * ctx.mirror_h as f32) as usize).min(ctx.mirror_h - 1);
        let rc = mbuf[my * ctx.mirror_w + mx];
        let om = 1.0 - dot3(n, v_dir).clamp(0.0, 1.0);
        let om2 = om * om;
        let fr = mix(0.07, 0.32, om2 * om2) * mt.refl;
        let base_w = 1.0 - fr * 0.45;
        col = [
            col[0] * base_w + rc[0] * fr,
            col[1] * base_w + rc[1] * fr,
            col[2] * base_w + rc[2] * fr,
        ];
    }

    // Accent flash
    if ctx.flash > 0.0001 {
        let fl_s = ctx.flash * 0.9;
        col[0] += mt.alb[0] * fl_s;
        col[1] += mt.alb[1] * fl_s;
        col[2] += mt.alb[2] * fl_s;
    }

    // 10-step quantized fog (`fog * 0.92`) + underwater tint (`amb * 0.012`)
    let wpth = if has_water {
        water_path(ctx.eye, ps, dist, ctx.water, ctx.bore)
    } else {
        0.0
    };
    let air_d = (dist - wpth).max(0.0);
    let fog = (((1.0 - fast_exp_neg(air_d * 0.04)) * 10.0 + bay).floor() * 0.1).min(1.0);
    col = mix3(col, ctx.fog, fog * 0.92);
    if wpth > 0.0 {
        col = water_tint(col, wpth, bay, scale3(amb, 0.012));
    }

    Some(col)
}

// -----------------------------------------------------------------------------
//  SIMD Span Shading (`shade_span_simd`) & SIMD Void Cutout (`void_cutout_keep_mask_simd`)
// -----------------------------------------------------------------------------

#[inline(always)]
fn mask_any<S: Simd>(_simd: S, m: S::mask32s) -> bool {
    m.to_bitmask() != 0
}

#[inline(always)]
fn mask_all<S: Simd>(_simd: S, m: S::mask32s) -> bool {
    let full = (1u64 << S::f32s::LEN) - 1;
    m.to_bitmask() == full
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn lane_offsets_simd<S: Simd>(simd: S) -> S::f32s {
    let n = S::f32s::LEN;
    let mut arr = [0.0f32; 16];
    for (i, slot) in arr.iter_mut().take(n).enumerate() {
        *slot = i as f32;
    }
    S::f32s::from_slice(simd, &arr[..n])
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn hu_simd<S: Simd>(simd: S, mut x: S::u32s) -> S::u32s {
    x ^= x >> 16;
    x *= S::u32s::splat(simd, 0x7feb_352d);
    x ^= x >> 15;
    x *= S::u32s::splat(simd, 0x846c_a68b);
    x ^= x >> 16;
    x
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn hi2_simd<S: Simd>(simd: S, x: S::i32s, y: S::i32s) -> S::f32s {
    let xu = x.bitcast::<S::u32s>();
    let yu = y.bitcast::<S::u32s>();
    let hy = hu_simd(
        simd,
        yu * S::u32s::splat(simd, 9277) + S::u32s::splat(simd, 26699),
    );
    let h = hu_simd(simd, xu * S::u32s::splat(simd, 1973) + hy);
    let masked: S::i32s = (h & S::u32s::splat(simd, 0x00ff_ffff)).bitcast();
    masked.to_float::<S::f32s>() * S::f32s::splat(simd, 1.0 / 16_777_216.0)
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn vnoise_simd<S: Simd>(simd: S, x: S::f32s, y: S::f32s) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let ix_f = x.floor();
    let iy_f = y.floor();
    let fx = x - ix_f;
    let fy = y - iy_f;
    let ux = fx * fx * (v(3.0) - v(2.0) * fx);
    let uy = fy * fy * (v(3.0) - v(2.0) * fy);
    let ix = ix_f.to_int::<S::i32s>().bitcast::<S::u32s>();
    let iy = iy_f.to_int::<S::i32s>().bitcast::<S::u32s>();
    let c1973 = S::u32s::splat(simd, 1973);
    let c9277 = S::u32s::splat(simd, 9277);
    let c26699 = S::u32s::splat(simd, 26699);
    let mask24 = S::u32s::splat(simd, 0x00ff_ffff);
    let inv24 = v(1.0 / 16_777_216.0);

    let x0 = ix * c1973;
    let x1 = x0 + c1973;
    let hy0 = hu_simd(simd, iy * c9277 + c26699);
    let hy1 = hu_simd(simd, (iy + S::u32s::splat(simd, 1)) * c9277 + c26699);

    let a = (hu_simd(simd, x0 + hy0) & mask24)
        .bitcast::<S::i32s>()
        .to_float::<S::f32s>()
        * inv24;
    let b = (hu_simd(simd, x1 + hy0) & mask24)
        .bitcast::<S::i32s>()
        .to_float::<S::f32s>()
        * inv24;
    let c = (hu_simd(simd, x0 + hy1) & mask24)
        .bitcast::<S::i32s>()
        .to_float::<S::f32s>()
        * inv24;
    let d = (hu_simd(simd, x1 + hy1) & mask24)
        .bitcast::<S::i32s>()
        .to_float::<S::f32s>()
        * inv24;

    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uy
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn vnoise_const_y_simd<S: Simd>(simd: S, x: S::f32s, iy: i32) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let ix_f = x.floor();
    let fx = x - ix_f;
    let ux = fx * fx * (v(3.0) - v(2.0) * fx);
    let ix = ix_f.to_int::<S::i32s>().bitcast::<S::u32s>();
    let c1973 = S::u32s::splat(simd, 1973);
    let mask24 = S::u32s::splat(simd, 0x00ff_ffff);
    let inv24 = v(1.0 / 16_777_216.0);
    let hy = S::u32s::splat(simd, hu((iy as u32).wrapping_mul(9277).wrapping_add(26699)));
    let x0 = ix * c1973;
    let x1 = x0 + c1973;
    let a = (hu_simd(simd, x0 + hy) & mask24)
        .bitcast::<S::i32s>()
        .to_float::<S::f32s>()
        * inv24;
    let b = (hu_simd(simd, x1 + hy) & mask24)
        .bitcast::<S::i32s>()
        .to_float::<S::f32s>()
        * inv24;
    a + (b - a) * ux
}

/// Bit-exact 4x4 Bayer matrix in SIMD using pure bit manipulation (zero memory gather).
#[cfg_attr(not(debug_assertions), inline(always))]
fn bay4_simd<S: Simd>(simd: S, tc0: S::i32s, tc1: S::i32s) -> S::f32s {
    let i1 = S::i32s::splat(simd, 1);
    let i2 = S::i32s::splat(simd, 2);
    let z = tc0 ^ tc1;
    let b3 = (z & i1) << 3;
    let b2 = (tc1 & i1) << 2;
    let b1 = z & i2;
    let b0 = (tc1 >> 1) & i1;
    let bm = b3 | b2 | b1 | b0;
    (bm.to_float::<S::f32s>() + S::f32s::splat(simd, 0.5)) * S::f32s::splat(simd, 1.0 / 16.0)
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn fast_exp_neg_simd<S: Simd>(simd: S, x: S::f32s) -> S::f32s {
    use std::f32::consts::{LN_2, LOG2_E};
    let v = |c: f32| S::f32s::splat(simd, c);
    let zero = v(0.0);
    let xc = x.max(zero).min(v(87.0));
    let t = xc * v(LOG2_E);
    let n_f = t.floor();
    let f = t - n_f;
    let p =
        v(1.0) + f * (v(-LN_2) + f * (v(0.240_226_5) + f * (v(-0.055_504_1) + f * v(0.008_556_9))));
    let n_i = n_f.to_int::<S::i32s>();
    let pow2_neg_n: S::f32s =
        ((S::i32s::splat(simd, 127) - n_i).bitcast::<S::u32s>() << 23).bitcast();
    let res = p * pow2_neg_n;
    x.simd_ge(v(87.0)).select(zero, res)
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn smoothstep_simd<S: Simd>(simd: S, e0: S::f32s, e1: S::f32s, x: S::f32s) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let t = ((x - e0) / (e1 - e0)).max(v(0.0)).min(v(1.0));
    t * t * (v(3.0) - v(2.0) * t)
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn fract_simd<S: Simd>(x: S::f32s) -> S::f32s {
    x - x.floor()
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn step_simd<S: Simd>(simd: S, edge: S::f32s, x: S::f32s) -> S::f32s {
    x.simd_lt(edge)
        .select(S::f32s::splat(simd, 0.0), S::f32s::splat(simd, 1.0))
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn mix_simd<S: Simd>(a: S::f32s, b: S::f32s, t: S::f32s) -> S::f32s {
    a + (b - a) * t
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn mix3_simd<S: Simd>(a: [S::f32s; 3], b: [S::f32s; 3], t: S::f32s) -> [S::f32s; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn scale3_simd<S: Simd>(a: [S::f32s; 3], s: S::f32s) -> [S::f32s; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn splat3_simd<S: Simd>(simd: S, c: [f32; 3]) -> [S::f32s; 3] {
    [
        S::f32s::splat(simd, c[0]),
        S::f32s::splat(simd, c[1]),
        S::f32s::splat(simd, c[2]),
    ]
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn select3_simd<S: Simd>(m: S::mask32s, a: [S::f32s; 3], b: [S::f32s; 3]) -> [S::f32s; 3] {
    [
        m.select(a[0], b[0]),
        m.select(a[1], b[1]),
        m.select(a[2], b[2]),
    ]
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn div_rem_euclid_const_simd<S: Simd>(
    simd: S,
    x: S::i32s,
    d: i32,
    inv_d: f32,
) -> (S::i32s, S::i32s) {
    let vd = S::i32s::splat(simd, d);
    let i0 = S::i32s::splat(simd, 0);
    let i1 = S::i32s::splat(simd, 1);
    let mut q = (x.to_float::<S::f32s>() * S::f32s::splat(simd, inv_d))
        .floor()
        .to_int::<S::i32s>();
    let mut r = x - q * vd;
    let too_high = r.simd_ge(vd);
    q = too_high.select(q + i1, q);
    r = too_high.select(r - vd, r);
    let too_low = r.simd_lt(i0);
    q = too_low.select(q - i1, q);
    r = too_low.select(r + vd, r);
    (q, r)
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn pow_u8_simd<S: Simd>(simd: S, mut base: S::f32s, mut exp: u8) -> S::f32s {
    let mut acc = S::f32s::splat(simd, 1.0);
    while exp != 0 {
        if (exp & 1) != 0 {
            acc *= base;
        }
        base *= base;
        exp >>= 1;
    }
    acc
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn veins_simd<S: Simd>(simd: S, qx: S::f32s, qy: S::f32s) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let a = (vnoise_simd(simd, qx, qy) - v(0.5)).abs();
    let b = (vnoise_simd(simd, qx * v(2.3) + v(17.0), qy * v(2.3) + v(17.0)) - v(0.5)).abs();
    a.min(b * v(1.4))
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn crawl_simd<S: Simd>(simd: S, x: S::f32s) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let f = fract_simd::<S>(x);
    let t = f
        .simd_lt(v(0.75))
        .select(f * v(1.0 / 0.75), v(1.0) - (f - v(0.75)) * v(4.0));
    t * t * (v(3.0) - v(2.0) * t)
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn water_h_simd<S: Simd>(simd: S, px: S::f32s, pz: S::f32s, water: [f32; 4], bore: f32) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    if water[3] <= 0.0 {
        return v(-10.0);
    }
    let dx = px - v(water[0]);
    let dz = pz - v(water[1]);
    let x = v(water[2]) - (dx * dx + dz * dz).sqrt();
    let h = v(water[3]) * (v(1.0) - fast_exp_neg_simd(simd, x * v(0.1)))
        + v(bore * 0.45)
            * (v(1.0) - fast_exp_neg_simd(simd, x * v(4.0)))
            * fast_exp_neg_simd(simd, x * v(1.0 / 3.0));
    x.simd_le(v(0.0)).select(v(-10.0), h)
}

#[cfg_attr(not(debug_assertions), inline(always))]
#[allow(clippy::too_many_arguments)]
fn occ_cell_simd<S: Simd>(
    simd: S,
    cell: &CellLightData,
    p0: S::f32s,
    p1: S::f32s,
    p2: S::f32s,
    lx: f32,
    ly: f32,
    lz: f32,
) -> S::mask32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let top = cell.occ_top;
    if top <= 0.0 {
        return v(0.0).simd_gt(v(1.0));
    }
    let b = cell.occ_b;
    let dx = v(lx) - p0;
    let dy = v(ly) - p1;
    let dz = v(lz) - p2;
    let eps = v(1e-5);
    let ddx = dx.abs().simd_lt(eps).select(eps, dx);
    let ddy = dy.abs().simd_lt(eps).select(eps, dy);
    let ddz = dz.abs().simd_lt(eps).select(eps, dz);

    let inv_x = v(1.0) / ddx;
    let inv_y = v(1.0) / ddy;
    let inv_z = v(1.0) / ddz;

    let t0x = (v(b[0]) - p0) * inv_x;
    let t1x = (v(b[2]) - p0) * inv_x;
    let t0y = (v(0.0) - p1) * inv_y;
    let t1y = (v(top) - p1) * inv_y;
    let t0z = (v(b[1]) - p2) * inv_z;
    let t1z = (v(b[3]) - p2) * inv_z;

    let a = t0x.min(t1x).max(t0y.min(t1y)).max(t0z.min(t1z));
    let c = t0x.max(t1x).min(t0y.max(t1y)).min(t0z.max(t1z));
    c.simd_gt(a.max(v(0.0))) & a.simd_lt(v(1.0))
}

#[cfg_attr(not(debug_assertions), inline(always))]
#[allow(clippy::too_many_arguments)]
fn shadow_vis_simd<S: Simd>(
    simd: S,
    g: &LightGrid,
    ci: i32,
    cj: i32,
    cl: CellCeilLight,
    p0: S::f32s,
    p1: S::f32s,
    p2: S::f32s,
    lx: f32,
    ly: f32,
    lz: f32,
) -> S::mask32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let all_true = v(1.0).simd_gt(v(0.0));
    let pm = cl.portal_mode();
    let has_occ = cl.has_occ();
    if pm == PORTAL_ALWAYS_OPEN && !has_occ {
        return all_true;
    }
    let di = cl.di as i32;
    let dj = cl.dj as i32;
    let li = ci + di;
    let lj = cj + dj;

    let mut vis = all_true;
    if has_occ {
        vis &= !occ_cell_simd(simd, g.cell(ci, cj), p0, p1, p2, lx, ly, lz);
    }
    if di == 0 && dj == 0 {
        return vis;
    }
    if has_occ {
        vis &= !occ_cell_simd(simd, g.cell(li, lj), p0, p1, p2, lx, ly, lz);
    }

    let eps = v(1e-4);
    let low_i = ci.min(li);
    let low_j = cj.min(lj);

    if pm == PORTAL_ALWAYS_OPEN {
        if di != 0 && dj != 0 {
            let dx_raw = v(lx) - p0;
            let dz_raw = v(lz) - p2;
            let dx = dx_raw.abs().simd_lt(eps).select(eps, dx_raw);
            let dz = dz_raw.abs().simd_lt(eps).select(eps, dz_raw);
            let x_edge = v((if di > 0 { ci + 1 } else { ci }) as f32 * 4.0);
            let z_edge = v((if dj > 0 { cj + 1 } else { cj }) as f32 * 4.0);
            let tx = (x_edge - p0) / dx;
            let tz = (z_edge - p2) / dz;
            let go_x = tx.simd_lt(tz);
            let occ_x = occ_cell_simd(simd, g.cell(li, cj), p0, p1, p2, lx, ly, lz);
            let occ_z = occ_cell_simd(simd, g.cell(ci, lj), p0, p1, p2, lx, ly, lz);
            let occ_mid = (go_x & occ_x) | (!go_x & occ_z);
            vis &= !occ_mid;
        }
        return vis;
    }
    if pm == PORTAL_DOOR_X {
        let dx_raw = v(lx) - p0;
        let dx = dx_raw.abs().simd_lt(eps).select(eps, dx_raw);
        let x_edge = v((if di > 0 { ci + 1 } else { ci }) as f32 * 4.0);
        let tx = (x_edge - p0) / dx;
        let c = g.cell(low_i, cj);
        let zc = p2 + (v(lz) - p2) * tx;
        return vis & (zc - v(c.doors[0])).abs().simd_lt(v(c.doors[1]));
    }
    if pm == PORTAL_DOOR_Z {
        let dz_raw = v(lz) - p2;
        let dz = dz_raw.abs().simd_lt(eps).select(eps, dz_raw);
        let z_edge = v((if dj > 0 { cj + 1 } else { cj }) as f32 * 4.0);
        let tz = (z_edge - p2) / dz;
        let c = g.cell(ci, low_j);
        let xc = p0 + (v(lx) - p0) * tz;
        return vis & (xc - v(c.doors[2])).abs().simd_lt(v(c.doors[3]));
    }
    // PORTAL_DIAG
    let dx_raw = v(lx) - p0;
    let dz_raw = v(lz) - p2;
    let dx = dx_raw.abs().simd_lt(eps).select(eps, dx_raw);
    let dz = dz_raw.abs().simd_lt(eps).select(eps, dz_raw);
    let x_edge = v((if di > 0 { ci + 1 } else { ci }) as f32 * 4.0);
    let z_edge = v((if dj > 0 { cj + 1 } else { cj }) as f32 * 4.0);
    let tx = (x_edge - p0) / dx;
    let tz = (z_edge - p2) / dz;
    let go_x = tx.simd_lt(tz);
    let zc = p2 + dz * tx;
    let xc = p0 + dx * tz;

    let pass_x_simd = |ii: i32, jj: i32, z_val: S::f32s| -> S::mask32s {
        let c = g.cell(ii, jj);
        let e = c.edges & 3;
        if e == 1 {
            all_true
        } else if e == 0 {
            !all_true
        } else {
            (z_val - v(c.doors[0])).abs().simd_lt(v(c.doors[1]))
        }
    };
    let pass_z_simd = |ii: i32, jj: i32, x_val: S::f32s| -> S::mask32s {
        let c = g.cell(ii, jj);
        let e = (c.edges >> 2) & 3;
        if e == 1 {
            all_true
        } else if e == 0 {
            !all_true
        } else {
            (x_val - v(c.doors[2])).abs().simd_lt(v(c.doors[3]))
        }
    };

    let mut path_x = pass_x_simd(low_i, cj, zc) & pass_z_simd(li, low_j, xc);
    let mut path_z = pass_z_simd(ci, low_j, xc) & pass_x_simd(low_i, lj, zc);
    if has_occ {
        path_x &= !occ_cell_simd(simd, g.cell(li, cj), p0, p1, p2, lx, ly, lz);
        path_z &= !occ_cell_simd(simd, g.cell(ci, lj), p0, p1, p2, lx, ly, lz);
    }
    vis & ((go_x & path_x) | (!go_x & path_z))
}

struct MatOutSimd<S: Simd> {
    alb: [S::f32s; 3],
    emi: [S::f32s; 3],
    spec: S::f32s,
    shin_u: u8,
    shin_v: S::i32s,
    shin_uniform: bool,
    refl: S::f32s,
}

#[inline(always)]
fn nyquist_fade_simd<S: Simd>(simd: S, aa_metric: S::f32s, start: f32, inv_span: f32) -> S::f32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    v(1.0)
        - ((aa_metric - v(start)) * v(inv_span))
            .max(v(0.0))
            .min(v(1.0))
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
fn eval_material_simd<S: Simd>(
    simd: S,
    mat_v: [u8; 4],
    fu: [S::f32s; 2],
    tc: [S::i32s; 2],
    aa_metric: S::f32s,
) -> MatOutSimd<S> {
    let v = |c: f32| S::f32s::splat(simd, c);
    let i0 = S::i32s::splat(simd, 0);
    let i1 = S::i32s::splat(simd, 1);
    let i2 = S::i32s::splat(simd, 2);
    let i3 = S::i32s::splat(simd, 3);
    let zero = v(0.0);

    let m = mat_v[0];
    let p1 = mat_v[1];
    let p2 = mat_v[2];

    let mut alb;
    let emi = [zero; 3];
    let mut spec = zero;
    let mut shin_u: u8 = 24;
    let mut refl = zero;

    match m {
        mat::WALL => {
            let y = fu[1];
            let base = if p2 == 3 {
                splat3_simd(simd, [0.80, 0.86, 0.80])
            } else {
                splat3_simd(simd, [0.86, 0.87, 0.83])
            };
            if p2 == 2 {
                let h = v(0.96) + v(0.04) * hi2_simd(simd, tc[0] >> 2, tc[1] >> 2);
                alb = [v(0.70) * h, v(0.71) * h, v(0.68) * h];
                spec = v(0.12);
            } else {
                let (ux, uy, tile_x, tile_y, tw_m1) = if p2 == 3 {
                    (tc[0] & i3, tc[1] & i3, tc[0] >> 2, tc[1] >> 2, i3)
                } else {
                    let (qx, rx) = div_rem_euclid_const_simd(simd, tc[0], 6, 1.0 / 6.0);
                    let (qy, ry) = div_rem_euclid_const_simd(simd, tc[1], 6, 1.0 / 6.0);
                    (rx, ry, qx, qy, S::i32s::splat(simd, 5))
                };
                let in_band = y.simd_ge(v(1.0)) & y.simd_lt(v(1.25));
                let band_c = splat3_simd(simd, pal_srgb(p1));
                let mut c = select3_simd::<S>(in_band, band_c, base);
                let th = v(0.95) + v(0.07) * hi2_simd(simd, tile_x, tile_y);
                c = scale3_simd::<S>(c, th);

                let grout = ux.simd_eq(i0) | uy.simd_eq(i0);
                let hi_bevel = !grout & (ux.simd_eq(i1) | uy.simd_eq(tw_m1));
                let lo_bevel = !grout & !hi_bevel & (ux.simd_eq(tw_m1) | uy.simd_eq(i1));

                let grout_s = in_band.select(v(0.62), v(0.70));
                let mut mult = v(1.0);
                mult = grout.select(grout_s, mult);
                mult = hi_bevel.select(v(1.06), mult);
                mult = lo_bevel.select(v(0.93), mult);
                let mut sp = grout.select(v(0.05), v(0.55));
                let (aa, mean_mult, mean_spec) = if p2 == 3 {
                    (
                        nyquist_fade_simd(simd, aa_metric, 10.0, 1.0 / 18.0),
                        in_band.select(v(0.8394), v(0.8744)),
                        v(0.33125),
                    )
                } else {
                    (
                        nyquist_fade_simd(simd, aa_metric, 15.0, 1.0 / 25.0),
                        in_band.select(v(0.8853), v(0.9097)),
                        v(0.3972),
                    )
                };
                c = scale3_simd::<S>(c, mix_simd::<S>(mean_mult, mult, aa));
                sp = mix_simd::<S>(mean_spec, sp, aa);

                // Grime near floor
                let g = (v(1.0) - smoothstep_simd(simd, v(0.12), v(0.55), y))
                    * (v(0.12) + v(0.12) * hi2_simd(simd, tc[0] >> 1, S::i32s::splat(simd, 7)));
                c = scale3_simd::<S>(c, v(1.0) - g);

                // Trim rail at y == 2.48
                let on_trim = (y - v(2.48)).abs().simd_lt(v(0.03));
                c = select3_simd::<S>(on_trim, splat3_simd(simd, [0.45, 0.46, 0.45]), c);
                sp = on_trim.select(v(0.2), sp);

                // Baseboard (y < 0.125)
                let base_m = y.simd_lt(v(0.125));
                let bs = tc[1].simd_eq(i2).select(v(1.25), v(1.0));
                let base_col = [v(0.22) * bs, v(0.23) * bs, v(0.24) * bs];
                alb = select3_simd::<S>(base_m, base_col, c);
                spec = base_m.select(v(0.25), sp);
            }
            shin_u = 40;
        }
        mat::FLOOR => {
            if p1 == 2 {
                let s_raw = ((tc[0] + tc[1]) & i1).simd_eq(i0).select(v(1.0), v(0.86));
                let aa = nyquist_fade_simd(simd, aa_metric, 8.0, 1.0 / 12.0);
                let s = mix_simd::<S>(v(0.93), s_raw, aa);
                alb = [v(0.30) * s, v(0.31) * s, v(0.32) * s];
                spec = v(0.1);
            } else if p1 == 1 {
                let tx = tc[0] >> 2;
                let ty = tc[1] >> 2;
                let even = ((tx + ty) & i1).simd_eq(i0);
                let mut c = select3_simd::<S>(
                    even,
                    splat3_simd(simd, [0.62, 0.63, 0.60]),
                    splat3_simd(simd, [0.34, 0.37, 0.38]),
                );
                let gr = (tc[0] & i3).simd_eq(i0) | (tc[1] & i3).simd_eq(i0);
                let aa = nyquist_fade_simd(simd, aa_metric, 10.0, 1.0 / 18.0);
                let gr_m = mix_simd::<S>(v(0.8906), gr.select(v(0.75), v(1.0)), aa);
                c = scale3_simd::<S>(c, gr_m);
                alb = c;
                spec = v(0.35);
                refl = v(0.5);
            } else {
                let (tx, ux) = div_rem_euclid_const_simd(simd, tc[0], 12, 1.0 / 12.0);
                let (ty, uy) = div_rem_euclid_const_simd(simd, tc[1], 12, 1.0 / 12.0);
                let h = hi2_simd(simd, tx, ty);
                let c = mix3_simd::<S>(
                    splat3_simd(simd, [0.46, 0.46, 0.44]),
                    splat3_simd(simd, [0.56, 0.55, 0.52]),
                    h,
                );
                let sp = hi2_simd(simd, tc[0], tc[1]);
                let sp_mul = sp
                    .simd_gt(v(0.93))
                    .select(v(0.72), sp.simd_lt(v(0.05)).select(v(1.15), v(1.0)));
                let base_refl = v(0.6) + v(0.25) * h;
                let seam = ux.simd_eq(i0) | uy.simd_eq(i0);
                let aa = nyquist_fade_simd(simd, aa_metric, 22.0, 1.0 / 36.0);
                let sp_aa = mix_simd::<S>(v(0.9879), sp_mul, aa);
                let seam_alb = mix_simd::<S>(v(0.9393), seam.select(v(0.62), v(1.0)), aa);
                let seam_refl = mix_simd::<S>(
                    v(0.1597 * 0.15) + v(0.8403) * base_refl,
                    seam.select(v(0.15), base_refl),
                    aa,
                );
                let seam_spec = mix_simd::<S>(v(0.3021), seam.select(v(0.05), v(0.35)), aa);
                alb = scale3_simd::<S>(c, sp_aa * seam_alb);
                refl = seam_refl;
                spec = seam_spec;
            }
            shin_u = 60;
        }
        mat::TACT => {
            let mut c = splat3_simd(simd, [0.86, 0.66, 0.08]);
            let gx = (tc[0] & i3).simd_eq(i0);
            let gy = (tc[1] & i3).simd_eq(i0);
            let groove = match p1 {
                0 => gy,
                1 => gx,
                _ => gx | gy,
            };
            let mut mult = v(1.0);
            if p1 == 2 {
                let dot = !groove & (tc[0] & i3).simd_eq(i2) & (tc[1] & i3).simd_eq(i2);
                mult = dot.select(v(1.2), mult);
            }
            mult = groove.select(v(0.7), mult);
            let aa = nyquist_fade_simd(simd, aa_metric, 10.0, 1.0 / 18.0);
            let mean_mult = v(if p1 == 2 { 0.88125 } else { 0.925 });
            c = scale3_simd::<S>(c, mix_simd::<S>(mean_mult, mult, aa));
            alb = c;
            spec = v(0.25);
            shin_u = 30;
            refl = v(0.2);
        }
        mat::CEIL => {
            if p2 == 1 {
                let (_, rx) = div_rem_euclid_const_simd(simd, tc[0], 14, 1.0 / 14.0);
                let (_, ry) = div_rem_euclid_const_simd(simd, tc[1], 14, 1.0 / 14.0);
                let seam = rx.simd_eq(i0) | ry.simd_eq(i0);
                let aa = nyquist_fade_simd(simd, aa_metric, 24.0, 1.0 / 40.0);
                let mult = mix_simd::<S>(v(0.9587), seam.select(v(0.7), v(1.0)), aa);
                alb = scale3_simd::<S>(splat3_simd(simd, [0.80, 0.80, 0.77]), mult);
            } else {
                let t = if p1 == 0 { tc[1] } else { tc[0] };
                let k = t & i3;
                let dark = k.simd_eq(i0);
                let hi = k.simd_eq(i1);
                let slat = scale3_simd::<S>(
                    splat3_simd(simd, [0.52, 0.53, 0.52]),
                    hi.select(v(1.08), v(1.0)),
                );
                let raw = select3_simd::<S>(dark, splat3_simd(simd, [0.10, 0.11, 0.12]), slat);
                let aa = nyquist_fade_simd(simd, aa_metric, 10.0, 1.0 / 18.0);
                alb = mix3_simd::<S>(splat3_simd(simd, [0.4254, 0.4356, 0.4304]), raw, aa);
            }
            spec = v(0.08);
        }
        mat::METAL => {
            let mut c = splat3_simd(simd, pal_srgb(p1));
            spec = v(0.6);
            shin_u = 50;
            if p1 == 2 {
                let h = v(0.92) + v(0.12) * hi2_simd(simd, tc[0], tc[1] >> 3);
                c = scale3_simd::<S>(c, h);
                spec = v(0.9);
            }
            if p1 == 15 {
                let g = ((tc[0] + tc[1] * i3) & S::i32s::splat(simd, 7)).simd_eq(i0);
                c = scale3_simd::<S>(c, g.select(v(0.8), v(1.0)));
                spec = v(0.2);
            }
            if p2 == 1 {
                c = splat3_simd(simd, [0.18, 0.2, 0.21]);
                spec = v(1.4);
                shin_u = 120;
            }
            if p2 == 3 {
                c = splat3_simd(simd, [0.30, 0.33, 0.27]);
                spec = v(0.3);
                shin_u = 20;
            }
            alb = c;
        }
        mat::BALLAST => {
            let h = hi2_simd(simd, tc[0], tc[1]);
            let h2 = hi2_simd(simd, tc[0] >> 1, tc[1] >> 1);
            let mut c = mix3_simd::<S>(
                splat3_simd(simd, [0.27, 0.25, 0.23]),
                splat3_simd(simd, [0.42, 0.40, 0.37]),
                h * v(0.7) + h2 * v(0.3),
            );
            c = scale3_simd::<S>(c, h.simd_gt(v(0.9)).select(v(0.6), v(1.0)));
            alb = c;
            spec = v(0.03);
        }
        _ => {
            alb = splat3_simd(simd, pal_srgb(p1));
        }
    }

    alb = [alb[0] * alb[0], alb[1] * alb[1], alb[2] * alb[2]];
    MatOutSimd {
        alb,
        emi,
        spec,
        shin_u,
        shin_v: S::i32s::splat(simd, shin_u as i32),
        shin_uniform: true,
        refl,
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
#[allow(clippy::too_many_arguments)]
fn otherworld_simd<S: Simd>(
    simd: S,
    ctx: &SceneCtx,
    o: &mut MatOutSimd<S>,
    m: u8,
    fu: [S::f32s; 2],
    tc: [S::i32s; 2],
    ps: [S::f32s; 3],
    bay: S::f32s,
    ceil_h: f32,
) {
    let v = |c: f32| S::f32s::splat(simd, c);
    let zero = v(0.0);
    let one = v(1.0);
    let pqx = (tc[0].to_float::<S::f32s>() + v(0.5)) * v(1.0 / TX);
    let pqy = (tc[1].to_float::<S::f32s>() + v(0.5)) * v(1.0 / TX);

    let luma = o.alb[0] * v(0.3) + o.alb[1] * v(0.5) + o.alb[2] * v(0.2);
    let grey = luma * v(0.75);
    o.alb = [grey, grey, grey];
    let em_luma = (o.emi[0] * v(0.3) + o.emi[1] * v(0.5) + o.emi[2] * v(0.2)) * v(0.8);
    o.emi = [em_luma, em_luma * v(0.92), em_luma * v(0.9)];

    let hue2 = mul3(ctx.hue, ctx.hue);
    let beat = 0.05 + 0.45 * ctx.flash;
    let ink = splat3_simd(simd, [0.0035, 0.002, 0.0025]);

    if m == mat::WALL || m == mat::METAL {
        let ph = v(2.0) * vnoise_const_y_simd(simd, pqx * v(0.6), 3);
        let wob = v(0.04) * fast_sin_simd(simd, v(ctx.time * 0.9) + pqx * v(7.0));
        let fl_h = v(0.12) + v(2.0) * crawl_simd(simd, v(ctx.time * (1.0 / 40.0)) + ph) + wob;
        let fh_h = v(0.08)
            + v(1.3) * crawl_simd(simd, v(ctx.time * (1.0 / 34.0) + 0.4) + ph * v(1.3))
            - wob;

        let bl_cand = fu[1].simd_le(fl_h);
        let b_l = if mask_any(simd, bl_cand) {
            bl_cand.select(
                fl_h - (fu[1] + v(0.3) * vnoise_simd(simd, pqx * v(1.7), pqy * v(1.7))),
                v(-1.0),
            )
        } else {
            v(-1.0)
        };
        let top_d = v(ceil_h) - fu[1];
        let bh_cand = top_d.simd_le(fh_h);
        let b_h = if mask_any(simd, bh_cand) {
            bh_cand.select(
                fh_h - (top_d
                    + v(0.25) * vnoise_simd(simd, pqx * v(1.7) + v(23.0), pqy * v(1.7) + v(23.0))),
                v(-1.0),
            )
        } else {
            v(-1.0)
        };
        let behind = b_l.max(b_h);
        let hit_m = behind.simd_ge(zero);
        if mask_any(simd, hit_m) {
            let n1 = vnoise_simd(simd, pqx * v(0.8) + v(5.0), pqy * v(0.8) + v(5.0));
            let reach = (b_l / fl_h)
                .max(zero)
                .min(one)
                .max((b_h / fh_h).max(zero).min(one));
            let vv = veins_simd(simd, pqx * v(2.2), fu[1] * v(1.4) + n1 * v(2.0));
            let wdt = v(0.007)
                + v(0.05) * smoothstep_simd(simd, zero, v(0.7), behind) * (v(0.4) + v(0.6) * reach);
            let k_raw = step_simd(simd, vv, wdt).max(step_simd(
                simd,
                v(0.9),
                reach + v(0.2) * (bay - v(0.5)),
            ));
            let k = hit_m.select(k_raw, zero);
            let k_m = k.simd_gt(zero);
            if mask_any(simd, k_m) {
                o.alb = mix3_simd::<S>(o.alb, ink, k);
                o.spec = mix_simd::<S>(o.spec, v(0.35), k);
                let new_shin = (mix_simd::<S>(o.shin_v.to_float::<S::f32s>(), v(30.0), k) + v(0.5))
                    .floor()
                    .to_int::<S::i32s>();
                o.shin_v = k_m.select(new_shin, o.shin_v);
                if o.shin_u != 30 {
                    o.shin_uniform = false;
                }
                o.emi = scale3_simd::<S>(o.emi, one - k);

                let tip = k * step_simd(simd, behind, v(0.07)) * step_simd(simd, vv, wdt * v(0.7));
                let tip_s = v(0.25 + 0.5 * ctx.flash) * tip;
                let main_s = v(beat)
                    * step_simd(simd, vv, wdt * v(0.2))
                    * step_simd(simd, v(0.5), reach)
                    * step_simd(simd, v(0.6), n1);
                let tot = k_m.select(tip_s + main_s, zero);
                o.emi[0] += v(hue2[0]) * tot;
                o.emi[1] += v(hue2[1]) * tot;
                o.emi[2] += v(hue2[2]) * tot;
            }
        }
    } else if m == mat::CEIL {
        o.alb = scale3_simd::<S>(o.alb, v(0.6));
        let cfx = fract_simd::<S>(ps[0] * v(0.25));
        let cfz = fract_simd::<S>(ps[2] * v(0.25));
        let cdx = cfx.min(one - cfx) * v(4.0);
        let cdz = cfz.min(one - cfz) * v(4.0);
        let d_min = cdx.min(cdz);
        if mask_any(simd, d_min.simd_le(v(1.85))) {
            let fc = v(0.15)
                + v(1.7)
                    * crawl_simd(
                        simd,
                        v(ctx.time * 0.02)
                            + v(2.0)
                                * vnoise_simd(
                                    simd,
                                    ps[0] * v(0.15) + v(5.0),
                                    ps[2] * v(0.15) + v(5.0),
                                ),
                    );
            let cand = d_min.simd_le(fc);
            if mask_any(simd, cand) {
                let dceil = d_min
                    + v(0.4) * vnoise_simd(simd, pqx * v(1.3) + v(9.0), pqy * v(1.3) + v(9.0));
                let bc = fc - dceil;
                let hit_m = cand & bc.simd_ge(zero);
                if mask_any(simd, hit_m) {
                    let rc = (bc / fc).max(zero).min(one);
                    let vv = veins_simd(simd, pqx * v(1.6), pqy * v(1.6));
                    let wc = v(0.006)
                        + v(0.045)
                            * smoothstep_simd(simd, zero, v(0.6), bc)
                            * (v(0.4) + v(0.6) * rc);
                    let k_raw = step_simd(simd, vv, wc).max(step_simd(
                        simd,
                        v(0.92),
                        rc + v(0.15) * (bay - v(0.5)),
                    ));
                    let k = hit_m.select(k_raw, zero);
                    let k_m = k.simd_gt(zero);
                    if mask_any(simd, k_m) {
                        o.alb = mix3_simd::<S>(o.alb, ink, k);
                        o.spec = mix_simd::<S>(o.spec, v(0.3), k);
                        let tip = v(0.25 + 0.5 * ctx.flash)
                            * k
                            * step_simd(simd, bc, v(0.07))
                            * step_simd(simd, vv, wc * v(0.7));
                        o.emi[0] += v(hue2[0]) * tip;
                        o.emi[1] += v(hue2[1]) * tip;
                        o.emi[2] += v(hue2[2]) * tip;
                    }
                }
            }
        }
    } else if m == mat::FLOOR || m == mat::TACT {
        o.alb = scale3_simd::<S>(o.alb, v(0.55));
        let n_a = vnoise_simd(simd, pqx * v(1.7) + v(41.0), pqy * v(1.7) + v(41.0));
        let sp_cand = n_a.simd_ge(v(4.0 / 7.0));
        let sp_hit = if mask_any(simd, sp_cand) {
            let sp = n_a * v(0.7) + vnoise_simd(simd, pqx * v(6.0), pqy * v(6.0)) * v(0.3);
            sp_cand.select(step_simd(simd, v(0.7), sp), zero)
        } else {
            zero
        };
        let drop_cand =
            sp_hit.simd_lt(one) & hi2_simd(simd, tc[0] >> 1, tc[1] >> 1).simd_ge(v(0.985));
        let drops = if mask_any(simd, drop_cand) {
            drop_cand.select(
                step_simd(
                    simd,
                    v(0.5),
                    vnoise_simd(simd, pqx * v(0.5) + v(9.0), pqy * v(0.5) + v(9.0)),
                ),
                zero,
            )
        } else {
            zero
        };
        let mut k = sp_hit.max(drops);
        let need_v = k.simd_lt(one);
        if mask_any(simd, need_v) {
            let n1 = vnoise_simd(simd, pqx * v(0.8) + v(5.0), pqy * v(0.8) + v(5.0));
            let v_cand = need_v & n1.simd_ge(v(0.55));
            if mask_any(simd, v_cand) {
                let vv = veins_simd(simd, pqx * v(1.3) + v(3.0), pqy * v(1.3) + v(3.0));
                k = k.max(v_cand.select(step_simd(simd, vv, v(0.012)), zero));
            }
        }
        o.alb = mix3_simd::<S>(o.alb, splat3_simd(simd, [0.006, 0.0035, 0.004]), k);
        o.refl = mix_simd::<S>(o.refl * v(0.6), v(0.7), k);
        o.spec = mix_simd::<S>(o.spec, v(0.8), k);
        let k_m = k.simd_gt(zero);
        if mask_any(simd, k_m) && o.shin_u != 60 {
            let new_shin = (mix_simd::<S>(o.shin_v.to_float::<S::f32s>(), v(60.0), k) + v(0.5))
                .floor()
                .to_int::<S::i32s>();
            o.shin_v = k_m.select(new_shin, o.shin_v);
            o.shin_uniform = false;
        }
    } else if m == mat::BALLAST {
        o.alb = scale3_simd::<S>(o.alb, v(0.5));
    }

    if m == mat::METAL {
        let low_m = ps[1].simd_lt(v(-0.7));
        if mask_any(simd, low_m) {
            let s = low_m.select(v(0.12 + beat), zero);
            o.emi[0] += v(hue2[0]) * s;
            o.emi[1] += v(hue2[1]) * s;
            o.emi[2] += v(hue2[2]) * s;
        }
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
fn old_days_simd<S: Simd>(
    simd: S,
    o: &mut MatOutSimd<S>,
    m: u8,
    fu: [S::f32s; 2],
    tc: [S::i32s; 2],
    bay: S::f32s,
) {
    let v = |c: f32| S::f32s::splat(simd, c);
    let zero = v(0.0);
    let one = v(1.0);
    let pqx = (tc[0].to_float::<S::f32s>() + v(0.5)) * v(1.0 / TX);
    let pqy = (tc[1].to_float::<S::f32s>() + v(0.5)) * v(1.0 / TX);

    match m {
        mat::WALL => {
            let mint = splat3_simd(simd, [0.36, 0.58, 0.45]);
            let cream = splat3_simd(simd, [0.80, 0.73, 0.55]);
            let band = splat3_simd(simd, [0.09, 0.17, 0.12]);
            let n1 = vnoise_simd(simd, pqx * v(0.6) + v(31.0), pqy * v(0.6) + v(31.0));
            let lo_m = fu[1].simd_lt(v(1.22));
            let mut c = select3_simd::<S>(lo_m, mint, cream);
            if mask_any(simd, lo_m) {
                let gtx = fract_simd::<S>(fu[0] * v(1.0 / 0.15));
                let gty = fract_simd::<S>(fu[1] * v(1.0 / 0.15));
                let gr = lo_m & gtx.min(gty).simd_lt(v(0.08));
                c = scale3_simd::<S>(c, gr.select(v(0.88), one));
            }
            let on_band = (fu[1] - v(1.25)).abs().simd_lt(v(0.035));
            c = select3_simd::<S>(on_band, band, c);
            let fade = ((smoothstep_simd(simd, v(0.55), v(0.75), n1) * v(2.0) + bay).floor()
                * v(0.5))
            .max(zero)
            .min(one);
            c = mix3_simd::<S>(
                c,
                [
                    c[0] * v(1.12) + v(0.03),
                    c[1] * v(1.12) + v(0.03),
                    c[2] * v(1.12) + v(0.03),
                ],
                fade,
            );
            let base_m = fu[1].simd_lt(v(0.12));
            o.alb = select3_simd::<S>(base_m, splat3_simd(simd, [0.12, 0.1, 0.08]), c);
            o.spec = v(0.14);
            o.shin_u = 30;
            o.shin_v = S::i32s::splat(simd, 30);
            o.shin_uniform = true;
        }
        mat::FLOOR => {
            let n1 = vnoise_simd(simd, pqx * v(0.6) + v(31.0), pqy * v(0.6) + v(31.0));
            let s = v(0.92) + v(0.12) * n1;
            let mut c = [v(0.30) * s, v(0.26) * s, v(0.20) * s];
            let h = hi2_simd(simd, tc[0], tc[1]);
            let sp_m = h.simd_gt(v(0.86));
            let sp_c = select3_simd::<S>(
                h.simd_gt(v(0.95)),
                splat3_simd(simd, [0.55, 0.45, 0.32]),
                splat3_simd(simd, [0.12, 0.1, 0.08]),
            );
            c = select3_simd::<S>(sp_m, sp_c, c);
            o.alb = c;
            o.refl = v(0.32);
            o.spec = v(0.5);
            o.shin_u = 50;
            o.shin_v = S::i32s::splat(simd, 50);
            o.shin_uniform = true;
        }
        mat::TACT => {
            let luma = o.alb[0] * v(0.3) + o.alb[1] * v(0.5) + o.alb[2] * v(0.2);
            o.alb = mix3_simd::<S>(
                o.alb,
                [luma * v(1.05), luma * v(0.95), luma * v(0.7)],
                v(0.45),
            );
        }
        mat::CEIL => {
            let n2 = vnoise_simd(simd, pqx * v(2.7) + v(5.0), pqy * v(2.7) + v(5.0));
            let s = v(0.9) + v(0.1) * n2;
            o.alb = [v(0.66) * s, v(0.6) * s, v(0.45) * s];
        }
        mat::METAL => {
            let n1 = vnoise_simd(simd, pqx * v(0.6) + v(31.0), pqy * v(0.6) + v(31.0));
            let n2 = vnoise_simd(simd, pqx * v(2.7) + v(5.0), pqy * v(2.7) + v(5.0));
            let r = step_simd(
                simd,
                v(0.7),
                n1 * v(0.6) + n2 * v(0.4) + v(0.05) * (bay - v(0.5)),
            );
            o.alb = mix3_simd::<S>(o.alb, splat3_simd(simd, [0.2, 0.07, 0.02]), r * v(0.7));
        }
        _ => {}
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
fn rainy_simd<S: Simd>(
    simd: S,
    ctx: &SceneCtx,
    o: &mut MatOutSimd<S>,
    m: u8,
    fu: [S::f32s; 2],
    tc: [S::i32s; 2],
) {
    let v = |c: f32| S::f32s::splat(simd, c);
    let zero = v(0.0);
    match m {
        mat::WALL => {
            o.alb = scale3_simd::<S>(o.alb, v(0.8));
            o.spec = o.spec.max(v(0.3));
            o.shin_u = 40;
            o.shin_v = S::i32s::splat(simd, 40);
            o.shin_uniform = true;
            let col = tc[0] >> 1;
            let hc = hi2_simd(simd, col, S::i32s::splat(simd, 731));
            let wet_m = hc.simd_gt(v(1.0 - 0.28 * ctx.rain[0]));
            if mask_any(simd, wet_m) {
                let sp = v(0.35) + v(0.5) * hi2_simd(simd, col, S::i32s::splat(simd, 77));
                o.alb = scale3_simd::<S>(o.alb, wet_m.select(v(0.75), v(1.0)));
                o.spec = wet_m.select(v(0.7), o.spec);
                o.shin_v = wet_m.select(S::i32s::splat(simd, 70), o.shin_v);
                o.shin_uniform = false;
                let ph = fract_simd::<S>(fu[1] * v(0.35) + v(ctx.time) * sp + hc * v(7.0));
                let streak = wet_m & ph.simd_lt(v(0.025));
                o.emi[0] += streak.select(v(0.05), zero);
                o.emi[1] += streak.select(v(0.06), zero);
                o.emi[2] += streak.select(v(0.07), zero);
            }
        }
        mat::FLOOR | mat::TACT => {
            o.alb = scale3_simd::<S>(o.alb, v(0.5));
            o.refl = v(0.78);
            o.spec = v(0.85);
            o.shin_u = 80;
            o.shin_v = S::i32s::splat(simd, 80);
            o.shin_uniform = true;
            let gx_f = (fu[0] * v(1.0 / 0.8)).floor();
            let gy_f = (fu[1] * v(1.0 / 0.8)).floor();
            let gx = gx_f.to_int::<S::i32s>();
            let gy = gy_f.to_int::<S::i32s>();
            let t_i = S::i32s::splat(simd, (ctx.time * 0.7) as i32);
            let hit =
                hi2_simd(simd, gx + t_i, gy + S::i32s::splat(simd, 5)).simd_le(v(ctx.rain[1]));
            if mask_any(simd, hit) {
                let ccx = (gx_f
                    + hi2_simd(
                        simd,
                        gx + S::i32s::splat(simd, 3),
                        gy + S::i32s::splat(simd, 3),
                    ) * v(0.6)
                    + v(0.2))
                    * v(0.8);
                let ccy = (gy_f
                    + hi2_simd(
                        simd,
                        gx + S::i32s::splat(simd, 57),
                        gy + S::i32s::splat(simd, 57),
                    ) * v(0.6)
                    + v(0.2))
                    * v(0.8);
                let ph = fract_simd::<S>(
                    v(ctx.time * 0.7)
                        + hi2_simd(
                            simd,
                            gx + S::i32s::splat(simd, 19),
                            gy + S::i32s::splat(simd, 19),
                        ),
                );
                let dx = fu[0] - ccx;
                let dy = fu[1] - ccy;
                let rr = (dx * dx + dy * dy).sqrt();
                let rip = hit.select(
                    step_simd(simd, (rr - ph * v(0.35)).abs(), v(0.012)) * (v(1.0) - ph),
                    zero,
                );
                o.emi[0] += v(0.035) * rip;
                o.emi[1] += v(0.04) * rip;
                o.emi[2] += v(0.05) * rip;
            }
        }
        mat::CEIL => {
            let pqx = (tc[0].to_float::<S::f32s>() + v(0.5)) * v(1.0 / TX);
            let pqy = (tc[1].to_float::<S::f32s>() + v(0.5)) * v(1.0 / TX);
            let blot = vnoise_simd(simd, pqx * v(0.9) + v(17.0), pqy * v(0.9) + v(17.0)) * v(0.7)
                + vnoise_simd(simd, pqx * v(3.1), pqy * v(3.1)) * v(0.3);
            let wet = smoothstep_simd(simd, v(0.55), v(0.62), blot);
            o.alb = mix3_simd::<S>(o.alb, scale3_simd::<S>(o.alb, v(0.6)), wet);
            o.spec = mix_simd::<S>(o.spec, v(0.6), wet);
        }
        mat::METAL => {
            o.spec = o.spec.max(v(0.6));
        }
        mat::BALLAST => {
            o.alb = scale3_simd::<S>(o.alb, v(0.6));
        }
        _ => {}
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
#[allow(clippy::too_many_arguments)]
fn apply_weather_simd<S: Simd>(
    simd: S,
    ctx: &SceneCtx,
    o: &mut MatOutSimd<S>,
    mat_v: [u8; 4],
    fu: [S::f32s; 2],
    tc: [S::i32s; 2],
    ps: [S::f32s; 3],
    bay: S::f32s,
    kind: i32,
    ceil_h: f32,
) {
    let m = mat_v[0];
    let p2 = mat_v[2];
    if kind >= 6 {
        rainy_simd(simd, ctx, o, m, fu, tc);
        return;
    }
    if kind == 5 {
        old_days_simd(simd, o, m, fu, tc, bay);
        return;
    }
    if kind >= 3 {
        otherworld_simd(simd, ctx, o, m, fu, tc, ps, bay, ceil_h);
        return;
    }

    let v = |c: f32| S::f32s::splat(simd, c);
    let zero = v(0.0);
    let one = v(1.0);
    let green = kind >= 2;
    let rusty = !green;
    let pqx = (tc[0].to_float::<S::f32s>() + v(0.5)) * v(1.0 / TX);
    let pqy = (tc[1].to_float::<S::f32s>() + v(0.5)) * v(1.0 / TX);
    let n1 = vnoise_simd(
        simd,
        pqx * v(1.1) + v(13.7) + ps[1] * v(0.37),
        pqy * v(1.1) + v(4.1) + ps[1] * v(0.37),
    );
    let n2 = vnoise_simd(simd, pqx * v(3.7) - v(2.3), pqy * v(3.7) - v(9.9));
    let blot = n1 * v(0.65) + n2 * v(0.35);

    let rust = splat3_simd(simd, [0.13, 0.035, 0.008]);
    let rust2 = splat3_simd(simd, [0.30, 0.09, 0.02]);
    let moss = splat3_simd(simd, [0.045, 0.11, 0.02]);
    let moss2 = splat3_simd(simd, [0.09, 0.17, 0.035]);
    let th = if green { 0.5 } else { 0.56 };

    match m {
        mat::METAL => {
            let mut r = smoothstep_simd(
                simd,
                v(th),
                v(th + 0.08),
                blot + v(0.06) * (bay - v(0.5))
                    + v(if p2 == 3 { 0.25 } else { 0.0 } + if rusty { 0.05 } else { 0.0 }),
            );
            r = ((r * v(3.0) + bay).floor() * v(1.0 / 3.0))
                .max(zero)
                .min(one);
            o.alb = mix3_simd::<S>(
                scale3_simd::<S>(o.alb, v(0.78)),
                mix3_simd::<S>(rust, rust2, n2),
                r,
            );
            o.spec *= one - v(0.85) * r;
            if mask_any(simd, r.simd_gt(zero)) {
                o.shin_v = (mix_simd::<S>(o.shin_v.to_float::<S::f32s>(), v(8.0), r) + v(0.5))
                    .floor()
                    .to_int::<S::i32s>();
                o.shin_uniform = false;
            }
            o.emi = scale3_simd::<S>(o.emi, (one - r) * v(0.6));
            if p2 == 1 {
                o.alb = mix3_simd::<S>(o.alb, splat3_simd(simd, [0.06, 0.05, 0.035]), v(0.5));
                o.spec *= v(0.3);
            }
        }
        mat::WALL => {
            let col = tc[0] >> 1;
            let hc = hi2_simd(simd, col, S::i32s::splat(simd, 4513));
            let hl = hi2_simd(simd, col, S::i32s::splat(simd, 911));
            let top = v(2.75);
            let len = v(0.4) + v(2.2) * hl * hl;
            let s_m = hc.simd_gt(v(if rusty { 0.82 } else { 0.62 })) & fu[1].simd_lt(top);
            let mut s = s_m.select((one - (top - fu[1]) / len).max(zero).min(one), zero);
            s = ((s * v(4.0) + bay).floor() * v(0.25)).max(zero).min(one);
            o.alb = mix3_simd::<S>(
                o.alb,
                [o.alb[0] * v(0.62), o.alb[1] * v(0.36), o.alb[2] * v(0.18)],
                s * v(if rusty { 0.5 } else { 0.8 }),
            );

            if p2 != 2 {
                let (tile_x, _) = div_rem_euclid_const_simd(simd, tc[0], 6, 1.0 / 6.0);
                let (tile_y, _) = div_rem_euclid_const_simd(simd, tc[1], 6, 1.0 / 6.0);
                let miss_m = fu[1].simd_gt(v(0.13))
                    & hi2_simd(
                        simd,
                        tile_x + S::i32s::splat(simd, 311),
                        tile_y + S::i32s::splat(simd, 77),
                    )
                    .simd_gt(v(if green { 0.85 } else { 0.975 }));
                let b = v(0.025) * (v(0.8) + v(0.4) * n2);
                o.alb = select3_simd::<S>(miss_m, [b, b, b], o.alb);
                o.spec = miss_m.select(v(0.02), o.spec);
            }

            o.alb = scale3_simd::<S>(
                o.alb,
                if rusty {
                    v(0.93) - v(0.08) * blot
                } else {
                    v(0.8) - v(0.16) * blot
                },
            );
            o.spec *= v(if rusty { 0.75 } else { 0.55 });

            if rusty {
                let fl = vnoise_simd(simd, pqx * v(0.75) + v(4.0), pqy * v(0.75) + v(1.7))
                    * v(0.75)
                    + n2 * v(0.25);
                let mut rim = smoothstep_simd(simd, v(0.55), v(0.57), fl)
                    - smoothstep_simd(simd, v(0.585), v(0.6), fl);
                let bare = step_simd(simd, v(0.68), fl + v(0.03) * (bay - v(0.5)));
                rim *= step_simd(simd, v(0.62), fl + v(0.06));
                let rim_m = rim.simd_gt(zero);
                if mask_any(simd, rim_m) {
                    o.alb = mix3_simd::<S>(
                        o.alb,
                        splat3_simd(simd, [0.62, 0.56, 0.42]),
                        rim_m.select(rim * v(0.8), zero),
                    );
                }
                let bare_m = bare.simd_gt(zero);
                if mask_any(simd, bare_m) {
                    let mut prim = mix3_simd::<S>(
                        splat3_simd(simd, [0.24, 0.05, 0.012]),
                        splat3_simd(simd, [0.42, 0.13, 0.03]),
                        hi2_simd(simd, tc[0] >> 1, tc[1] >> 1) * v(0.6) + n1 * v(0.4),
                    );
                    let dark_p = hi2_simd(simd, tc[0], tc[1]).simd_gt(v(0.93));
                    prim = scale3_simd::<S>(prim, dark_p.select(v(0.4), one));
                    o.alb = select3_simd::<S>(bare_m, prim, o.alb);
                    o.spec = bare_m.select(v(0.05), o.spec);
                }
                let lk_m = hc.simd_gt(v(0.8)) & fu[1].simd_lt(v(3.2));
                if mask_any(simd, lk_m) {
                    let lk = (one - (fu[1] - (top - len * v(0.5))).abs() / len)
                        .max(zero)
                        .min(one);
                    let lkq = ((lk * v(3.0) + bay).floor() * v(1.0 / 3.0))
                        .max(zero)
                        .min(one);
                    o.alb = mix3_simd::<S>(
                        o.alb,
                        splat3_simd(simd, [0.30, 0.10, 0.025]),
                        lk_m.select(lkq * v(0.35), zero),
                    );
                }
            }
            if green {
                let mut mm = (one - smoothstep_simd(simd, zero, v(0.25) + v(1.1) * n1, fu[1]))
                    * step_simd(simd, v(0.35), n2);
                mm = mm.max(step_simd(simd, v(0.8), blot) * step_simd(simd, fu[1], v(2.4)));
                mm = ((mm * v(3.0) + bay).floor() * v(1.0 / 3.0))
                    .max(zero)
                    .min(one);
                o.alb = mix3_simd::<S>(o.alb, mix3_simd::<S>(moss, moss2, n2), mm);
                o.spec *= one - mm;
            }
        }
        mat::FLOOR | mat::TACT => {
            let pud_n = vnoise_simd(simd, pqx * v(0.33) + v(3.0), pqy * v(0.33) + v(3.0));
            o.alb = scale3_simd::<S>(o.alb, v(0.6) - v(0.15) * blot);
            o.refl *= v(0.35);
            o.spec *= v(0.5);
            let cr =
                (vnoise_simd(simd, pqx * v(0.9) + v(7.0), pqy * v(0.9) + v(7.0)) - v(0.5)).abs();
            let cr_m = cr.simd_lt(v(0.018));
            o.alb = select3_simd::<S>(
                cr_m,
                if green {
                    moss
                } else {
                    scale3_simd::<S>(o.alb, v(0.3))
                },
                o.alb,
            );
            o.refl = cr_m.select(zero, o.refl);
            o.spec = cr_m.select(zero, o.spec);

            if green {
                let mm = ((smoothstep_simd(simd, v(0.58), v(0.64), blot) * v(3.0) + bay).floor()
                    * v(1.0 / 3.0))
                .max(zero)
                .min(one);
                o.alb = mix3_simd::<S>(o.alb, mix3_simd::<S>(moss, moss2, n2), mm);
                o.refl *= one - mm;
                o.spec *= one - mm;
            }
            if rusty {
                let pud = smoothstep_simd(simd, v(0.55), v(0.59), pud_n);
                let pud_m = pud.simd_gt(zero);
                if mask_any(simd, pud_m) {
                    let gx_f = (fu[0] * v(1.0 / 1.4)).floor();
                    let gy_f = (fu[1] * v(1.0 / 1.4)).floor();
                    let gx = gx_f.to_int::<S::i32s>();
                    let gy = gy_f.to_int::<S::i32s>();
                    let ccx = (gx_f
                        + hi2_simd(
                            simd,
                            gx + S::i32s::splat(simd, 7),
                            gy + S::i32s::splat(simd, 7),
                        ) * v(0.6)
                        + v(0.2))
                        * v(1.4);
                    let ccy = (gy_f
                        + hi2_simd(
                            simd,
                            gx + S::i32s::splat(simd, 91),
                            gy + S::i32s::splat(simd, 91),
                        ) * v(0.6)
                        + v(0.2))
                        * v(1.4);
                    let ph = fract_simd::<S>(
                        v(ctx.time * 0.55)
                            + hi2_simd(
                                simd,
                                gx + S::i32s::splat(simd, 33),
                                gy + S::i32s::splat(simd, 33),
                            ),
                    );
                    let dx = fu[0] - ccx;
                    let dy = fu[1] - ccy;
                    let rr = (dx * dx + dy * dy).sqrt();
                    let rip = step_simd(simd, (rr - ph * v(0.6)).abs(), v(0.02)) * (one - ph) * pud;
                    o.alb = mix3_simd::<S>(
                        o.alb,
                        splat3_simd(simd, [0.09, 0.03, 0.008]),
                        pud * v(0.85),
                    );
                    o.refl = mix_simd::<S>(o.refl, v(0.8), pud);
                    o.spec = mix_simd::<S>(o.spec, v(0.7), pud);
                    o.emi[0] += v(0.05) * rip;
                    o.emi[1] += v(0.035) * rip;
                    o.emi[2] += v(0.02) * rip;
                }
            } else {
                let pud = smoothstep_simd(simd, v(0.66), v(0.7), pud_n);
                if mask_any(simd, pud.simd_gt(zero)) {
                    o.alb = mix3_simd::<S>(o.alb, scale3_simd::<S>(o.alb, v(0.4)), pud);
                    o.refl = mix_simd::<S>(o.refl, v(0.95), pud);
                    o.spec = mix_simd::<S>(o.spec, v(0.6), pud);
                }
            }
        }
        mat::CEIL => {
            let s = smoothstep_simd(simd, v(0.55), v(0.62), blot);
            o.alb = mix3_simd::<S>(
                o.alb,
                [o.alb[0] * v(0.4), o.alb[1] * v(0.26), o.alb[2] * v(0.12)],
                s,
            );
            if rusty {
                let ring = (fract_simd::<S>(blot * v(9.0)) - v(0.5)).abs();
                let wet = smoothstep_simd(simd, v(0.42), v(0.5), blot);
                o.alb = mix3_simd::<S>(
                    o.alb,
                    [o.alb[0] * v(0.5), o.alb[1] * v(0.3), o.alb[2] * v(0.14)],
                    wet * step_simd(simd, ring, v(0.08)),
                );
            }
            let (px_t, _) = div_rem_euclid_const_simd(simd, tc[0], 12, 1.0 / 12.0);
            let (py_t, _) = div_rem_euclid_const_simd(simd, tc[1], 24, 1.0 / 24.0);
            let hole = hi2_simd(
                simd,
                px_t + S::i32s::splat(simd, 53),
                py_t + S::i32s::splat(simd, 19),
            )
            .simd_gt(v(if green { 0.84 } else { 0.9 }));
            o.alb = select3_simd::<S>(hole, splat3_simd(simd, [0.002; 3]), o.alb);
        }
        mat::BALLAST if green => {
            o.alb = mix3_simd::<S>(o.alb, moss2, step_simd(simd, v(0.5), blot) * v(0.7));
        }
        _ => {}
    }
}

/// SIMD-vectorized scanline span shader for `S::f32s::LEN` contiguous horizontal pixels
/// belonging to the same flat-shaded, constant-skin, non-Void procedural triangle
/// (`WALL`, `FLOOR`, `TACT`, `CEIL`, `METAL`, `BALLAST`).
///
/// Returns `true` if all `S::f32s::LEN` pixels were shaded and written to `out`,
/// or `false` if the caller should fall back to scalar `shade_scene` (e.g., cell boundary straddle).
#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub fn shade_span_simd<S: Simd>(
    simd: S,
    ctx: &SceneCtx,
    sx0: i32,
    sy: i32,
    inv_w0: f32,
    d_inv_w: f32,
    pos_w0: [f32; 3],
    d_pos_w: [f32; 3],
    nrm: [f32; 3],
    mat_v: [u8; 4],
    skin_id: i32,
    skin_mix: f32,
    out: &mut [[f32; 3]],
) -> bool {
    let lanes = S::f32s::LEN;
    // Fast scalar endpoint check: bail out in ~4 ns before any SIMD work if the span
    // straddles a 4m LightGrid cell boundary (perspective-projected pos is monotonic).
    let pw_first = inv_w0.recip();
    let last_k = (lanes - 1) as f32;
    let pw_last = (inv_w0 + last_k * d_inv_w).recip();
    let x0_est = pos_w0[0] * pw_first + nrm[0] * 0.03;
    let z0_est = pos_w0[2] * pw_first + nrm[2] * 0.03;
    let x1_est = (pos_w0[0] + last_k * d_pos_w[0]) * pw_last + nrm[0] * 0.03;
    let z1_est = (pos_w0[2] + last_k * d_pos_w[2]) * pw_last + nrm[2] * 0.03;
    let ci_est = fast_floor_i(x0_est * 0.25);
    let cj_est = fast_floor_i(z0_est * 0.25);
    if fast_floor_i(x1_est * 0.25) != ci_est || fast_floor_i(z1_est * 0.25) != cj_est {
        return false;
    }

    let v = |c: f32| S::f32s::splat(simd, c);
    let zero = v(0.0);
    let one = v(1.0);
    let lane_off = lane_offsets_simd(simd);

    let inv_w = v(inv_w0) + lane_off * v(d_inv_w);
    let pw = one / inv_w;
    let px = (v(pos_w0[0]) + lane_off * v(d_pos_w[0])) * pw;
    let py = (v(pos_w0[1]) + lane_off * v(d_pos_w[1])) * pw;
    let pz = (v(pos_w0[2]) + lane_off * v(d_pos_w[2])) * pw;

    let m = mat_v[0];
    if ctx.mirror_pass {
        let y_cut = if m == mat::FLOOR || m == mat::TACT {
            0.05
        } else {
            -0.02
        };
        if mask_any(simd, py.simd_lt(v(y_cut))) {
            return false;
        }
    }

    let an = [nrm[0].abs(), nrm[1].abs(), nrm[2].abs()];
    const INV_TX: f32 = 1.0 / TX;
    let vtx = v(TX);
    let vinv_tx = v(INV_TX);
    let (fu, ps, tc) = if an[0] > 0.5 {
        let iy_f = (py * vtx).floor();
        let iz_f = (pz * vtx).floor();
        let ps1 = (iy_f + v(0.5)) * vinv_tx;
        let ps2 = (iz_f + v(0.5)) * vinv_tx;
        (
            [pz, py],
            [px, ps1, ps2],
            [iz_f.to_int::<S::i32s>(), iy_f.to_int::<S::i32s>()],
        )
    } else if an[1] > 0.5 {
        let ix_f = (px * vtx).floor();
        let iz_f = (pz * vtx).floor();
        let ps0 = (ix_f + v(0.5)) * vinv_tx;
        let ps2 = (iz_f + v(0.5)) * vinv_tx;
        (
            [px, pz],
            [ps0, py, ps2],
            [ix_f.to_int::<S::i32s>(), iz_f.to_int::<S::i32s>()],
        )
    } else {
        let ix_f = (px * vtx).floor();
        let iy_f = (py * vtx).floor();
        let ps0 = (ix_f + v(0.5)) * vinv_tx;
        let ps1 = (iy_f + v(0.5)) * vinv_tx;
        (
            [px, py],
            [ps0, ps1, pz],
            [ix_f.to_int::<S::i32s>(), iy_f.to_int::<S::i32s>()],
        )
    };

    let p0 = ps[0] + v(nrm[0] * 0.03);
    let p1 = ps[1] + v(nrm[1] * 0.03);
    let p2 = ps[2] + v(nrm[2] * 0.03);

    // Check uniform grid cell `(ci, cj)` across all lanes (monotonic along scanline)
    let mut p0_a = [0.0f32; 16];
    let mut p2_a = [0.0f32; 16];
    p0.store_slice(&mut p0_a[..lanes]);
    p2.store_slice(&mut p2_a[..lanes]);
    let ci = fast_floor_i(p0_a[0] * 0.25);
    let cj = fast_floor_i(p2_a[0] * 0.25);
    if fast_floor_i(p0_a[lanes - 1] * 0.25) != ci || fast_floor_i(p2_a[lanes - 1] * 0.25) != cj {
        return false;
    }

    let g = ctx.light_grid;
    let cidx = LightGrid::cell_idx(ci, cj);
    let c_cell = &g.cells[cidx];
    let bay = bay4_simd(simd, tc[0], tc[1]);

    // Weather / theme skin gate
    let (all_weather, any_weather, weather_mask) = if skin_id > 0 && skin_id != 4 && skin_mix > 0.01
    {
        let thr = skin_mix * 1.08;
        if thr >= 1.0 {
            (true, true, one.simd_gt(zero))
        } else {
            let wm = (vnoise_simd(
                simd,
                (tc[0].to_float::<S::f32s>() + v(0.5)) * v(INV_TX * 0.55) + v(23.0),
                (tc[1].to_float::<S::f32s>() + v(0.5)) * v(INV_TX * 0.55) + v(23.0),
            ) * v(0.85)
                + bay * v(0.15))
            .simd_lt(v(thr));
            let any = mask_any(simd, wm);
            let all = any && mask_all(simd, wm);
            (all, any, wm)
        }
    } else {
        (false, false, zero.simd_gt(one))
    };

    // View vector (hoisted before material evaluation so Nyquist AA reuses dist & ndotv at zero cost)
    let te0 = v(ctx.eye[0]) - ps[0];
    let te1 = v(ctx.eye[1]) - ps[1];
    let te2 = v(ctx.eye[2]) - ps[2];
    let dist = (te0 * te0 + te1 * te1 + te2 * te2).sqrt().max(v(1e-5));
    let inv_dist = one / dist;
    let vd0 = te0 * inv_dist;
    let vd1 = te1 * inv_dist;
    let vd2 = te2 * inv_dist;

    let vn0 = v(nrm[0]);
    let vn1 = v(nrm[1]);
    let vn2 = v(nrm[2]);
    let ndotv = vn0 * vd0 + vn1 * vd1 + vn2 * vd2;
    let aa_metric = dist / ndotv.abs().max(v(0.05));

    let mut mt = if all_weather && skin_id == 5 && matches!(m, mat::WALL | mat::FLOOR | mat::CEIL) {
        MatOutSimd {
            alb: splat3_simd(simd, [0.5, 0.5, 0.5]),
            emi: [zero; 3],
            spec: if m == mat::CEIL { v(0.08) } else { zero },
            shin_u: 24,
            shin_v: S::i32s::splat(simd, 24),
            shin_uniform: true,
            refl: zero,
        }
    } else {
        eval_material_simd(simd, mat_v, fu, tc, aa_metric)
    };

    if any_weather {
        if all_weather {
            apply_weather_simd(
                simd,
                ctx,
                &mut mt,
                mat_v,
                fu,
                tc,
                ps,
                bay,
                skin_id,
                c_cell.ceil,
            );
        } else {
            let mut wmt = MatOutSimd {
                alb: mt.alb,
                emi: mt.emi,
                spec: mt.spec,
                shin_u: mt.shin_u,
                shin_v: mt.shin_v,
                shin_uniform: mt.shin_uniform,
                refl: mt.refl,
            };
            apply_weather_simd(
                simd,
                ctx,
                &mut wmt,
                mat_v,
                fu,
                tc,
                ps,
                bay,
                skin_id,
                c_cell.ceil,
            );
            mt.alb = select3_simd::<S>(weather_mask, wmt.alb, mt.alb);
            mt.emi = select3_simd::<S>(weather_mask, wmt.emi, mt.emi);
            mt.spec = weather_mask.select(wmt.spec, mt.spec);
            mt.refl = weather_mask.select(wmt.refl, mt.refl);
            mt.shin_v = weather_mask.select(wmt.shin_v, mt.shin_v);
            if !wmt.shin_uniform || wmt.shin_u != mt.shin_u {
                mt.shin_uniform = false;
            }
        }
    }

    // Rain overlay over any scene
    if ctx.rain[0] > 0.01 {
        let thr = ctx.rain[0] * 1.1;
        if thr >= 1.0 {
            rainy_simd(simd, ctx, &mut mt, m, fu, tc);
        } else {
            let rm = (vnoise_simd(
                simd,
                (tc[0].to_float::<S::f32s>() + v(0.5)) * v(INV_TX * 0.4) + v(61.0),
                (tc[1].to_float::<S::f32s>() + v(0.5)) * v(INV_TX * 0.4) + v(61.0),
            ) * v(0.85)
                + bay * v(0.15))
            .simd_lt(v(thr));
            if mask_any(simd, rm) {
                let mut rmt = MatOutSimd {
                    alb: mt.alb,
                    emi: mt.emi,
                    spec: mt.spec,
                    shin_u: mt.shin_u,
                    shin_v: mt.shin_v,
                    shin_uniform: mt.shin_uniform,
                    refl: mt.refl,
                };
                rainy_simd(simd, ctx, &mut rmt, m, fu, tc);
                mt.alb = select3_simd::<S>(rm, rmt.alb, mt.alb);
                mt.emi = select3_simd::<S>(rm, rmt.emi, mt.emi);
                mt.spec = rm.select(rmt.spec, mt.spec);
                mt.refl = rm.select(rmt.refl, mt.refl);
                mt.shin_v = rm.select(rmt.shin_v, mt.shin_v);
                if !rmt.shin_uniform || rmt.shin_u != mt.shin_u {
                    mt.shin_uniform = false;
                }
            }
        }
    }

    let has_spec_m = mt.spec.simd_gt(zero);
    let any_spec = mask_any(simd, has_spec_m);
    let r0 = vn0 * (v(2.0) * ndotv) - vd0;
    let r1 = vn1 * (v(2.0) * ndotv) - vd1;
    let r2 = vn2 * (v(2.0) * ndotv) - vd2;

    let mut diff0 = zero;
    let mut diff1 = zero;
    let mut diff2 = zero;
    let mut spec0 = zero;
    let mut spec1 = zero;
    let mut spec2 = zero;
    let mut sec0 = zero;
    let mut sec1 = zero;
    let mut sec2 = zero;

    // 1. Secondary lights (pre-culled list)
    for sl in g.sec_lights_for(cidx) {
        let lv0 = v(sl.pos[0]) - p0;
        let lv1 = v(sl.pos[1]) - p1;
        let lv2 = v(sl.pos[2]) - p2;
        let d2 = lv0 * lv0 + lv1 * lv1 + lv2 * lv2;
        let ndl = vn0 * lv0 + vn1 * lv1 + vn2 * lv2;
        let active = d2.simd_lt(v(sl.rr)) & ndl.simd_gt(zero);
        if mask_any(simd, active) {
            let inv_d = one / d2.sqrt().max(v(1e-5));
            let w = one - d2 * v(sl.rr_inv);
            let gain = active.select(w * w * (ndl * inv_d), zero);
            sec0 += v(sl.col[0]) * gain;
            sec1 += v(sl.col[1]) * gain;
            sec2 += v(sl.col[2]) * gain;
        }
    }

    // 2. Ceiling tube area lights (pre-culled list + portal/occ fast path)
    let ceil_list = g.ceil_lights_for(cidx);
    if !ceil_list.is_empty() {
        let spec_bound = has_spec_m.select(v(1.4), zero);
        let mut shin_arr = [0i32; 16];
        if any_spec && !mt.shin_uniform {
            mt.shin_v.store_slice(&mut shin_arr[..lanes]);
        }
        let spec_norm_u = (mt.shin_u as f32 + 8.0) * (1.0 / 25.0);

        for &cl in ceil_list {
            let cx = (ci + cl.di as i32) as f32 * 4.0 + 2.0;
            let cy = cl.cy;
            let cz = (cj + cl.dj as i32) as f32 * 4.0 + 2.0;
            let axis_z = cl.axis_z();

            let (lp0, lp1, lp2) = if axis_z {
                (v(cx), v(cy), p2.max(v(cz - 0.62)).min(v(cz + 0.62)))
            } else {
                (p0.max(v(cx - 0.62)).min(v(cx + 0.62)), v(cy), v(cz))
            };
            let lv0 = lp0 - p0;
            let lv1 = lp1 - p1;
            let lv2 = lp2 - p2;
            let d2 = lv0 * lv0 + lv1 * lv1 + lv2 * lv2;
            let ndl_raw = vn0 * lv0 + vn1 * lv1 + vn2 * lv2;
            let axis_an = if axis_z { an[2] } else { an[0] };
            let mut active =
                d2.simd_le(v(CEIL_D2_MAX)) & (ndl_raw + v(0.62 * axis_an)).simd_gt(zero);
            if !mask_any(simd, active) {
                continue;
            }

            let inv_dl = one / d2.sqrt().max(v(1e-4));
            let win = one - d2 * v(1.0 / CEIL_D2_MAX);
            let att = (win * win) / (one + v(0.32) * d2);
            let em = v(0.3) + v(0.7) * (lv1 * inv_dl * v(1.2)).max(zero).min(one);
            let ndl = (ndl_raw * inv_dl).max(zero);
            let k = att * em;
            active &= (k * v(cl.dyn_max) * (ndl + spec_bound)).simd_ge(v(0.0015));
            if !mask_any(simd, active) {
                continue;
            }

            let vis = if cl.portal_mode() == PORTAL_ALWAYS_OPEN && !cl.has_occ() {
                active
            } else {
                let v_m = active & shadow_vis_simd(simd, g, ci, cj, cl, p0, p1, p2, cx, cy, cz);
                if !mask_any(simd, v_m) {
                    continue;
                }
                v_m
            };

            let dw = vis.select(ndl * k, zero);
            diff0 += v(cl.dyn_rgb[0]) * dw;
            diff1 += v(cl.dyn_rgb[1]) * dw;
            diff2 += v(cl.dyn_rgb[2]) * dw;

            if any_spec {
                const LEN: f32 = 1.24;
                const LEN2: f32 = LEN * LEN;
                let (sa0, sa1, sa2) = if axis_z {
                    (v(cx), v(cy), v(cz - 0.62))
                } else {
                    (v(cx - 0.62), v(cy), v(cz))
                };
                let l0x = sa0 - p0;
                let l0y = sa1 - p1;
                let l0z = sa2 - p2;
                let r_dot_l0 = r0 * l0x + r1 * l0y + r2 * l0z;
                let (sp0, sp1, sp2) = if axis_z {
                    let r_dot_ld = r2 * v(LEN);
                    let l0_dot_ld = l0z * v(LEN);
                    let denom = (v(LEN2) - r_dot_ld * r_dot_ld).max(v(1e-4));
                    let t = ((r_dot_l0 * r_dot_ld - l0_dot_ld) / denom)
                        .max(zero)
                        .min(one);
                    (sa0, sa1, sa2 + v(LEN) * t)
                } else {
                    let r_dot_ld = r0 * v(LEN);
                    let l0_dot_ld = l0x * v(LEN);
                    let denom = (v(LEN2) - r_dot_ld * r_dot_ld).max(v(1e-4));
                    let t = ((r_dot_l0 * r_dot_ld - l0_dot_ld) / denom)
                        .max(zero)
                        .min(one);
                    (sa0 + v(LEN) * t, sa1, sa2)
                };
                let sx_v = sp0 - p0;
                let sy_v = sp1 - p1;
                let sz_v = sp2 - p2;
                let sl2 = sx_v * sx_v + sy_v * sy_v + sz_v * sz_v;
                let inv_sl = sl2
                    .simd_gt(v(1e-12))
                    .select(one / sl2.sqrt().max(v(1e-6)), zero);
                let lr0 = sx_v * inv_sl;
                let lr1 = sl2.simd_gt(v(1e-12)).select(sy_v * inv_sl, one);
                let lr2 = sz_v * inv_sl;

                let ndotlr = vn0 * lr0 + vn1 * lr1 + vn2 * lr2;
                let rdotlr = (r0 * lr0 + r1 * lr1 + r2 * lr2).max(zero);
                let sp_ok = vis & has_spec_m & ndotlr.simd_ge(zero) & rdotlr.simd_gt(zero);
                if mask_any(simd, sp_ok) {
                    let s = if mt.shin_uniform {
                        sp_ok.select(
                            pow_u8_simd(simd, rdotlr, mt.shin_u) * v(spec_norm_u) * k,
                            zero,
                        )
                    } else {
                        let mut r_a = [0.0f32; 16];
                        let mut k_a = [0.0f32; 16];
                        let mut ok_a = [0i32; 16];
                        let mut s_a = [0.0f32; 16];
                        rdotlr.store_slice(&mut r_a[..lanes]);
                        k.store_slice(&mut k_a[..lanes]);
                        sp_ok
                            .select(S::i32s::splat(simd, 1), S::i32s::splat(simd, 0))
                            .store_slice(&mut ok_a[..lanes]);
                        for i in 0..lanes {
                            if ok_a[i] != 0 {
                                let sh = shin_arr[i].clamp(1, 255) as u8;
                                s_a[i] = pow_u8(r_a[i], sh)
                                    * ((sh as f32 + 8.0) * (1.0 / 25.0))
                                    * k_a[i];
                            }
                        }
                        S::f32s::from_slice(simd, &s_a[..lanes])
                    };
                    spec0 += v(cl.dyn_rgb[0]) * s;
                    spec1 += v(cl.dyn_rgb[1]) * s;
                    spec2 += v(cl.dyn_rgb[2]) * s;
                }
            }
        }
    }

    // 3. Edge-aware AO & occluder AO using precomputed `ao_open_mask`
    let loc_x = p0 - v(ci as f32 * 4.0);
    let loc_z = p2 - v(cj as f32 * 4.0);
    let big = v(9.0);
    let ao_m = c_cell.ao_open_mask;
    let wx0 = if (ao_m & 1) != 0 { big } else { loc_x };
    let wx1 = if (ao_m & 2) != 0 { big } else { v(4.0) - loc_x };
    let wz0 = if (ao_m & 4) != 0 { big } else { loc_z };
    let wz1 = if (ao_m & 8) != 0 { big } else { v(4.0) - loc_z };
    let dx_ao = wx0.min(wx1);
    let dz_ao = wz0.min(wz1);
    let raw_ao = if an[1] > 0.5 {
        let d = dx_ao.min(dz_ao);
        let mut a = v(0.5) + v(0.5) * smoothstep_simd(simd, zero, v(0.6), d);
        if nrm[1] > 0.0 && c_cell.occ_top > 0.0 {
            let b = c_cell.occ_b;
            let qx_o = (v(b[0]) - p0).max(p0 - v(b[2])).max(zero);
            let qz_o = (v(b[1]) - p2).max(p2 - v(b[3])).max(zero);
            a *= v(0.45)
                + v(0.55)
                    * smoothstep_simd(simd, zero, v(0.45), (qx_o * qx_o + qz_o * qz_o).sqrt());
        }
        a
    } else {
        let d = if an[0] > 0.5 { dz_ao } else { dx_ao };
        (v(0.62) + v(0.38) * smoothstep_simd(simd, zero, v(0.45), d))
            * (v(0.55) + v(0.45) * smoothstep_simd(simd, zero, v(0.5), ps[1]))
            * (v(0.7) + v(0.3) * smoothstep_simd(simd, zero, v(0.35), v(c_cell.ceil) - ps[1]))
    }
    .max(zero)
    .min(one);

    let ao = ((raw_ao * v(6.0) + bay).floor() * v(1.0 / 6.0))
        .max(zero)
        .min(one);
    let ao_mul = mix_simd::<S>(one, ao, v(0.6));
    let amb_s = v(0.03) * ao;
    let amb = c_cell.amb_3x3;
    let mut light0 = (diff0 * v(LS) + v(amb[0]) * amb_s + sec0 + v(0.010)) * ao_mul;
    let mut light1 = (diff1 * v(LS) + v(amb[1]) * amb_s + sec1 + v(0.012)) * ao_mul;
    let mut light2 = (diff2 * v(LS) + v(amb[2]) * amb_s + sec2 + v(0.013)) * ao_mul;

    // Scalar max-channel 9-level sqrt quantization for light
    let im = light0.max(light1).max(light2);
    let q = (im.max(zero).sqrt() * v(9.0) + bay).floor() * v(1.0 / 9.0);
    let l_scale = (q * q) / im.max(v(1e-4));
    light0 *= l_scale;
    light1 *= l_scale;
    light2 *= l_scale;

    // 6-level sqrt quantization for spec
    let sp_s = v(LS) * mt.spec;
    let mut sp0 = spec0 * sp_s;
    let mut sp1 = spec1 * sp_s;
    let mut sp2 = spec2 * sp_s;
    let is_max = sp0.max(sp1).max(sp2);
    if mask_any(simd, is_max.simd_gt(zero)) {
        let qs = (is_max.max(zero).sqrt() * v(6.0) + bay).floor() * v(1.0 / 6.0);
        let s_scale = is_max
            .simd_gt(zero)
            .select((qs * qs) / is_max.max(v(1e-4)), one);
        sp0 *= s_scale;
        sp1 *= s_scale;
        sp2 *= s_scale;
    }

    // Underwater caustics & waterline rim (only when flood water is active)
    let has_water = ctx.water[3] > 0.0;
    let lvl = if has_water {
        water_h_simd(simd, ps[0], ps[2], ctx.water, ctx.bore)
    } else {
        v(-10.0)
    };
    if has_water {
        let under_m = ps[1].simd_lt(lvl);
        if mask_any(simd, under_m) {
            let mut ps0_a = [0.0f32; 16];
            let mut ps1_a = [0.0f32; 16];
            let mut ps2_a = [0.0f32; 16];
            let mut lvl_a = [0.0f32; 16];
            let mut bay_a = [0.0f32; 16];
            let mut cmul_a = [1.0f32; 16];
            ps[0].store_slice(&mut ps0_a[..lanes]);
            ps[1].store_slice(&mut ps1_a[..lanes]);
            ps[2].store_slice(&mut ps2_a[..lanes]);
            lvl.store_slice(&mut lvl_a[..lanes]);
            bay.store_slice(&mut bay_a[..lanes]);
            for i in 0..lanes {
                if ps1_a[i] < lvl_a[i] {
                    let dep = lvl_a[i] - ps1_a[i];
                    let cs = caustic(
                        ps0_a[i] + ps1_a[i] * 0.3,
                        ps2_a[i] + ps1_a[i] * 0.3,
                        ctx.time,
                    ) * fast_exp_neg(dep * 0.45);
                    cmul_a[i] = 0.8 + 1.4 * ((cs * 4.0 + bay_a[i]).floor() * 0.25);
                }
            }
            let c_mul = S::f32s::from_slice(simd, &cmul_a[..lanes]);
            light0 *= c_mul;
            light1 *= c_mul;
            light2 *= c_mul;
            let sp_m = under_m.select(v(0.4), one);
            sp0 *= sp_m;
            sp1 *= sp_m;
            sp2 *= sp_m;
        }
    }

    let mut col0 = mt.alb[0] * light0 + sp0 + mt.emi[0];
    let mut col1 = mt.alb[1] * light1 + sp1 + mt.emi[1];
    let mut col2 = mt.alb[2] * light2 + sp2 + mt.emi[2];

    if has_water && an[1] < 0.5 {
        let rim_m = lvl.simd_gt(v(-5.0)) & (ps[1] - lvl).abs().simd_lt(v(0.035));
        if mask_any(simd, rim_m) {
            let rim_s = v(0.15) + v(0.4 * 0.33) * (light0 + light1 + light2);
            col0 = rim_m.select(col0 * v(0.5) + v(0.5) * rim_s, col0);
            col1 = rim_m.select(col1 * v(0.5) + v(0.62) * rim_s, col1);
            col2 = rim_m.select(col2 * v(0.5) + v(0.62) * rim_s, col2);
        }
    }

    // Mirror floor reflection lookup
    if !ctx.mirror_pass
        && ctx.refl_on
        && nrm[1] > 0.5
        && let Some(mbuf) = ctx.mirror_buf
    {
        let refl_m = mt.refl.simd_gt(zero) & py.simd_lt(v(0.05));
        if mask_any(simd, refl_m) {
            let tx = (px * v(2.0)).floor().to_int::<S::i32s>();
            let tz = (pz * v(2.0)).floor().to_int::<S::i32s>();
            let jx = (hi2_simd(simd, tx, tz) - v(0.5)) * v(0.008);
            let jy = (hi2_simd(
                simd,
                tx + S::i32s::splat(simd, 17),
                tz + S::i32s::splat(simd, 17),
            ) - v(0.5))
                * v(0.008);
            let su = ((v(sx0 as f32 + 0.5) + lane_off) * v(ctx.inv_w) + jx)
                .max(zero)
                .min(v(0.9999));
            let sv = (v((sy as f32 + 0.5) * ctx.inv_h) + jy)
                .max(zero)
                .min(v(0.9999));
            let mut su_a = [0.0f32; 16];
            let mut sv_a = [0.0f32; 16];
            su.store_slice(&mut su_a[..lanes]);
            sv.store_slice(&mut sv_a[..lanes]);
            let mut rcr = [0.0f32; 16];
            let mut rcg = [0.0f32; 16];
            let mut rcb = [0.0f32; 16];
            let mw_f = ctx.mirror_w as f32;
            let mh_f = ctx.mirror_h as f32;
            let mw_m1 = ctx.mirror_w - 1;
            let mh_m1 = ctx.mirror_h - 1;
            for i in 0..lanes {
                let mx = ((su_a[i] * mw_f) as usize).min(mw_m1);
                let my = ((sv_a[i] * mh_f) as usize).min(mh_m1);
                let rc = mbuf[my * ctx.mirror_w + mx];
                rcr[i] = rc[0];
                rcg[i] = rc[1];
                rcb[i] = rc[2];
            }
            let om = one - ndotv.max(zero).min(one);
            let om2 = om * om;
            let fr = refl_m.select(mix_simd::<S>(v(0.07), v(0.32), om2 * om2) * mt.refl, zero);
            let base_w = one - fr * v(0.45);
            col0 = col0 * base_w + S::f32s::from_slice(simd, &rcr[..lanes]) * fr;
            col1 = col1 * base_w + S::f32s::from_slice(simd, &rcg[..lanes]) * fr;
            col2 = col2 * base_w + S::f32s::from_slice(simd, &rcb[..lanes]) * fr;
        }
    }

    // Accent flash
    if ctx.flash > 0.0001 {
        let fl_s = v(ctx.flash * 0.9);
        col0 += mt.alb[0] * fl_s;
        col1 += mt.alb[1] * fl_s;
        col2 += mt.alb[2] * fl_s;
    }

    // 10-step quantized fog + underwater tint
    let wpth = if has_water {
        let lc = water_h(ctx.eye[0], ctx.eye[2], ctx.water, ctx.bore);
        let cu = ctx.eye[1] < lc;
        let lp = lvl;
        let pu = ps[1].simd_lt(lp);
        let both_dry = if lc < -5.0 {
            lp.simd_lt(v(-5.0))
        } else {
            zero.simd_gt(one)
        };
        let t_cu = ((v(lc - ctx.eye[1])) / (ps[1] - v(ctx.eye[1])).max(v(1e-3)))
            .max(zero)
            .min(one);
        let t_pu = ((lp - ps[1]) / (v(ctx.eye[1]) - ps[1]).max(v(1e-3)))
            .max(zero)
            .min(one);
        let wp = if cu {
            pu.select(dist, dist * t_cu)
        } else {
            pu.select(dist * t_pu, zero)
        };
        both_dry.select(zero, wp)
    } else {
        zero
    };

    let air_d = (dist - wpth).max(zero);
    let fog = (((one - fast_exp_neg_simd(simd, air_d * v(0.04))) * v(10.0) + bay).floor() * v(0.1))
        .min(one);
    let fog_w = fog * v(0.92);
    col0 = mix_simd::<S>(col0, v(ctx.fog[0]), fog_w);
    col1 = mix_simd::<S>(col1, v(ctx.fog[1]), fog_w);
    col2 = mix_simd::<S>(col2, v(ctx.fog[2]), fog_w);

    if has_water && mask_any(simd, wpth.simd_gt(zero)) {
        let wt_m = wpth.simd_gt(zero);
        let ab0 = fast_exp_neg_simd(simd, wpth * v(0.34));
        let ab1 = fast_exp_neg_simd(simd, wpth * v(0.10));
        let ab2 = fast_exp_neg_simd(simd, wpth * v(0.08));
        let wf = (((one - fast_exp_neg_simd(simd, wpth * v(0.2))) * v(9.0) + bay).floor()
            * v(1.0 / 9.0))
        .max(zero)
        .min(one);
        let wc0 = v(0.010 + amb[0] * 0.012);
        let wc1 = v(0.040 + amb[1] * 0.012);
        let wc2 = v(0.050 + amb[2] * 0.012);
        col0 = wt_m.select(mix_simd::<S>(col0 * ab0, wc0, wf), col0);
        col1 = wt_m.select(mix_simd::<S>(col1 * ab1, wc1, wf), col1);
        col2 = wt_m.select(mix_simd::<S>(col2 * ab2, wc2, wf), col2);
    }

    let mut r_a = [0.0f32; 16];
    let mut g_a = [0.0f32; 16];
    let mut b_a = [0.0f32; 16];
    col0.store_slice(&mut r_a[..lanes]);
    col1.store_slice(&mut g_a[..lanes]);
    col2.store_slice(&mut b_a[..lanes]);
    for i in 0..lanes {
        out[i] = [r_a[i], g_a[i], b_a[i]];
    }
    true
}

/// SIMD Void wireframe keep-mask for `S::f32s::LEN` horizontal pixels inside a flat-normal,
/// full-Void (`skin_id == 4 && skin_mix * 1.08 >= 1.0`), non-textured (`!ATLAS && !PLANT && !POSTER`)
/// triangle. Returns a mask where `true` means the pixel is KEPT (not discarded).
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(debug_assertions), inline(always))]
pub fn void_cutout_keep_mask_simd<S: Simd>(
    simd: S,
    ctx: &SceneCtx,
    mat_id: u8,
    nrm: [f32; 3],
    inv_w: S::f32s,
    d_inv_w_dx: f32,
    d_inv_w_dy: f32,
    pos_w: [S::f32s; 3],
    fuv_w: [S::f32s; 2],
    d_fuv_w_dx: [f32; 2],
    d_fuv_w_dy: [f32; 2],
) -> S::mask32s {
    let v = |c: f32| S::f32s::splat(simd, c);
    let zero = v(0.0);
    let one = v(1.0);
    let pw = one / inv_w;

    // Mirror clip plane check
    let py = pos_w[1] * pw;
    let clip_discard = if ctx.mirror_pass {
        let y_cut = if mat_id == mat::FLOOR || mat_id == mat::TACT {
            0.05
        } else {
            -0.02
        };
        py.simd_lt(v(y_cut))
    } else {
        zero.simd_gt(one)
    };

    // Soft 1-pixel quad edge coverage via exact finite-difference derivatives.
    // `(1.2 - min(ex, ey)).clamp(0, 1) >= 0.01` <=> `min(ex, ey) <= 1.19`
    // <=> `fuv_min^2 <= 1.19^2 * max(wx^2, 1e-10)` (eliminates 2 sqrts and 2 divisions).
    let fuv0 = fuv_w[0] * pw;
    let fuv1 = fuv_w[1] * pw;
    let pwx = one / (inv_w + v(d_inv_w_dx));
    let pwy = one / (inv_w + v(d_inv_w_dy));
    let dfu_dx0 = (fuv_w[0] + v(d_fuv_w_dx[0])) * pwx - fuv0;
    let dfu_dx1 = (fuv_w[1] + v(d_fuv_w_dx[1])) * pwx - fuv1;
    let dfu_dy0 = (fuv_w[0] + v(d_fuv_w_dy[0])) * pwy - fuv0;
    let dfu_dy1 = (fuv_w[1] + v(d_fuv_w_dy[1])) * pwy - fuv1;

    let wx2 = (dfu_dx0 * dfu_dx0 + dfu_dy0 * dfu_dy0).max(v(1e-10));
    let wy2 = (dfu_dx1 * dfu_dx1 + dfu_dy1 * dfu_dy1).max(v(1e-10));
    let fx_m = fuv0.min(one - fuv0);
    let fy_m = fuv1.min(one - fuv1);
    const E_THR2: f32 = 1.19 * 1.19;
    let mut keep = fx_m.simd_le(zero)
        | fy_m.simd_le(zero)
        | (fx_m * fx_m).simd_le(wx2 * v(E_THR2))
        | (fy_m * fy_m).simd_le(wy2 * v(E_THR2));
    if mask_all(simd, keep) {
        return !clip_discard;
    }

    // World-space planar UV & snapped position
    let px = pos_w[0] * pw;
    let pz = pos_w[2] * pw;
    let an = [nrm[0].abs(), nrm[1].abs(), nrm[2].abs()];
    const INV_TX: f32 = 1.0 / TX;
    let vtx = v(TX);
    let vinv_tx = v(INV_TX);
    let (fu0, fu1, ps0, ps1, ps2) = if an[0] > 0.5 {
        (
            pz,
            py,
            px,
            ((py * vtx).floor() + v(0.5)) * vinv_tx,
            ((pz * vtx).floor() + v(0.5)) * vinv_tx,
        )
    } else if an[1] > 0.5 {
        (
            px,
            pz,
            ((px * vtx).floor() + v(0.5)) * vinv_tx,
            py,
            ((pz * vtx).floor() + v(0.5)) * vinv_tx,
        )
    } else {
        (
            px,
            py,
            ((px * vtx).floor() + v(0.5)) * vinv_tx,
            ((py * vtx).floor() + v(0.5)) * vinv_tx,
            pz,
        )
    };

    let tc0 = ps0 - v(ctx.eye[0]);
    let tc1 = ps1 - v(ctx.eye[1]);
    let tc2 = ps2 - v(ctx.eye[2]);
    let d = (tc0 * tc0 + tc1 * tc1 + tc2 * tc2).sqrt();
    let gw_est = (d * v(ctx.inv_h * 1.2)).max(v(1e-5));

    if mat_id == mat::FLOOR || mat_id == mat::TACT {
        let rx = fu0 - v(ctx.eye[0]);
        let ry = fu1 - v(ctx.eye[2]);
        let r = (rx * rx + ry * ry).sqrt();
        const RING_K: f32 = 1.0 - 0.01 / 1.4;
        keep |= r.simd_le(v(2.0))
            & (r - v(0.7 + 0.15 * ctx.sign))
                .abs()
                .simd_le(gw_est * v(RING_K));
    }

    if matches!(mat_id, mat::WALL | mat::FLOOR | mat::TACT | mat::CEIL) {
        let g_hit_if = |keep: &mut S::mask32s, u: S::f32s, mult: f32, e0: f32, e1: f32| {
            let cand = !*keep & gw_est.simd_lt(v(e1));
            if !mask_any(simd, cand) {
                return;
            }
            let gw_m = gw_est * v(mult);
            let dist_u = (fract_simd::<S>(u * v(mult) + v(0.5)) - v(0.5)).abs();
            let near = cand & dist_u.simd_lt(gw_m);
            if !mask_any(simd, near) {
                return;
            }
            // `(1 - dist_u / gw_m) * fade * 0.32 >= 0.01`
            // <=> `dist_u * (fade * 0.32) <= gw_m * (fade * 0.32 - 0.01)` (zero division).
            let fade_s = (one - smoothstep_simd(simd, v(e0), v(e1), gw_est)) * v(0.32);
            *keep |= near & (dist_u * fade_s).simd_le(gw_m * (fade_s - v(0.01)));
        };
        if mask_any(simd, !keep & gw_est.simd_lt(v(0.95))) {
            g_hit_if(&mut keep, fu0, 1.0, 0.14, 0.24);
            g_hit_if(&mut keep, fu0, 0.5, 0.28, 0.48);
            g_hit_if(&mut keep, fu0, 0.25, 0.6, 0.95);
            g_hit_if(&mut keep, fu1, 1.0, 0.14, 0.24);
            g_hit_if(&mut keep, fu1, 0.5, 0.28, 0.48);
            g_hit_if(&mut keep, fu1, 0.25, 0.6, 0.95);
        }
    }

    keep & !clip_discard
}

/// Exact `sky_fs` from `subway-loop-v12.html`: nebula gas bands, 3-scale quantized
/// direction stars with twinkle & tint, and wireframe ringed planet at `normalize(0.62, 0.24, -0.74)`.
pub fn shade_sky(rd_in: [f32; 3], time: f32, _hue: [f32; 3]) -> [f32; 3] {
    const P0: [f32; 3] = [0.623_359_3, 0.241_300_4, -0.744_009_5];
    const T1: [f32; 3] = [0.766_520_5, 0.0, 0.642_219_8];
    const T2: [f32; 3] = [-0.154_967_9, 0.970_632_2, 0.184_961_7];
    let d = norm3(rd_in);
    let mut col = [0.0015_f32, 0.001, 0.004];

    // Faint bands of gas
    let n = fast_sin(dot3(d, [3.1, 1.7, 2.3]) + 2.0 * fast_sin(dot3(d, [-1.3, 4.1, 0.7])));
    let n2 = fast_sin(dot3(d, [5.3, -2.2, 1.1]) + 1.5 * fast_sin(dot3(d, [2.7, 0.4, -3.9])));
    let g1 = 0.5 + 0.5 * n;
    let g1_2 = g1 * g1;
    let g1_4 = g1_2 * g1_2;
    let g2 = 0.5 + 0.5 * n2;
    let g2_2 = g2 * g2;
    let g2_5 = g2_2 * g2_2 * g2;
    col[0] += 0.02 * g1_4;
    col[1] += 0.006 * g1_4 + 0.016 * g2_5;
    col[2] += 0.035 * g1_4 + 0.025 * g2_5;

    // Stars on three scales, each one pixel of a quantized direction
    for k in 0..3 {
        let s = 90.0 + k as f32 * 70.0;
        let off = k * 311;
        let qx = fast_floor_i(d[0] * s) + off;
        let qy = fast_floor_i(d[1] * s) + off;
        let qz = fast_floor_i(d[2] * s) + off;
        let h = h3(qx, qy, qz);
        let th = if k == 0 { 0.9965 } else { 0.993 };
        if h > th {
            let tw = 0.6 + 0.4 * fast_sin(time * (1.5 + h * 6.0) + h * 40.0);
            let sc = mix3([0.7, 0.8, 1.0], [1.0, 0.85, 0.6], fract(h * 97.0));
            let gain = tw * if k == 0 { 2.2 } else { 0.8 };
            col[0] += sc[0] * gain;
            col[1] += sc[1] * gain;
            col[2] += sc[2] * gain;
        }
    }

    // Far planet drawn in wire, with a tilted ring (subtends < 0.30 rad, i.e. fr > 0.955)
    let fr = dot3(d, P0);
    if fr > 0.94 {
        const INV_R: f32 = 1.0 / 0.16;
        let plx = dot3(d, T1) * INV_R;
        let ply = dot3(d, T2) * INV_R;
        let rr2 = plx * plx + ply * ply;
        let rx = plx * 0.94 + ply * 0.34;
        let ry = ply * 0.94 - plx * 0.34;
        let ring = len2(rx, ry * 3.6);
        let front = ry < 0.0;
        let on_ring = (1.45..=1.85).contains(&ring) && fract(ring * 6.0) >= 0.5;

        if rr2 < 1.0 {
            let rr = rr2.sqrt();
            let z = (1.0 - rr2).sqrt();
            let lat = fast_asin(ply.clamp(-1.0, 1.0));
            let lon = fast_atan2(plx, z) + time * 0.04;
            let gx = lon * 3.0;
            let gy = lat * 3.0;
            let fw = 0.06_f32;
            let wx = (fract(gx) - 0.5).abs() / fw;
            let wy = (fract(gy) - 0.5).abs() / fw;
            let wire = if wx.min(wy) <= 1.0 { 1.0 } else { 0.0 };
            let rim = step(0.95, rr);
            let ws = wire * (0.35 + 0.65 * z);
            col = [
                0.004 + 0.25 * ws + 0.4 * rim,
                0.003 + 0.7 * ws + 0.8 * rim,
                0.01 + 1.0 * ws + 1.0 * rim,
            ];
            if front && on_ring {
                col = [0.72, 0.54, 0.9];
            }
        } else if on_ring {
            col = [0.72, 0.54, 0.9];
        }
    }

    col
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn fast_sin_simd<S: Simd>(simd: S, x: S::f32s) -> S::f32s {
    use std::f32::consts::{FRAC_1_PI, PI};
    let v = |c: f32| S::f32s::splat(simd, c);
    let k = (x * v(0.5 * FRAC_1_PI) + v(0.5)).floor();
    let y = x - k * v(2.0 * PI);
    let s = y * v(4.0 * FRAC_1_PI) - y * y.abs() * v(4.0 * FRAC_1_PI * FRAC_1_PI);
    v(0.225) * (s * s.abs() - s) + s
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn h3_simd<S: Simd>(simd: S, qx: S::i32s, qy: S::i32s, qz: S::i32s) -> S::f32s {
    let c4096 = S::i32s::splat(simd, 4096);
    let a = (qx + c4096).bitcast::<S::u32s>() * S::u32s::splat(simd, 73_856_093);
    let b = (qy + c4096).bitcast::<S::u32s>() * S::u32s::splat(simd, 19_349_663);
    let c = (qz + c4096).bitcast::<S::u32s>() * S::u32s::splat(simd, 83_492_791);
    let mut h = a ^ b ^ c;
    h ^= h >> 16;
    h *= S::u32s::splat(simd, 0x7feb_352d);
    h ^= h >> 15;
    h *= S::u32s::splat(simd, 0x846c_a68b);
    h ^= h >> 16;
    let masked: S::i32s = (h & S::u32s::splat(simd, 0x00ff_ffff)).bitcast();
    masked.to_float::<S::f32s>() * S::f32s::splat(simd, 1.0 / 16_777_216.0)
}

/// SIMD-vectorized scanline sky fill on empty visibility-buffer pixels (`vis_row[x] == u32::MAX`).
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(debug_assertions), inline(always))]
pub fn shade_sky_row<S: Simd>(
    simd: S,
    base_rd: [f32; 3],
    right: [f32; 3],
    inv_w: f32,
    tan_x: f32,
    time: f32,
    hue: [f32; 3],
    vis_row: &[u32],
    out_row: &mut [[f32; 3]],
) {
    const P0: [f32; 3] = [0.623_359_3, 0.241_300_4, -0.744_009_5];
    let w = vis_row.len();
    let n = S::f32s::LEN;
    let v = |c: f32| S::f32s::splat(simd, c);

    // Precompute lane offsets [0, 1, ..., n-1]
    let mut lane_arr = [0.0f32; 16];
    for (i, slot) in lane_arr.iter_mut().take(n).enumerate() {
        *slot = i as f32;
    }
    let lane_off = S::f32s::from_slice(simd, &lane_arr[..n]);
    let step_nx = 2.0 * inv_w * tan_x;

    let mut x = 0usize;
    while x + n <= w {
        if !vis_row[x..x + n].contains(&u32::MAX) {
            x += n;
            continue;
        }

        // Full SIMD sky vector for all `n` pixels (even when partially occluded by wireframe lines)
        let nx0 = ((x as f32 + 0.5) * inv_w * 2.0 - 1.0) * tan_x;
        let nx = v(nx0) + lane_off * v(step_nx);
        let rx = v(base_rd[0]) + v(right[0]) * nx;
        let ry = v(base_rd[1]) + v(right[1]) * nx;
        let rz = v(base_rd[2]) + v(right[2]) * nx;
        let inv_len = v(1.0) / (rx * rx + ry * ry + rz * rz).sqrt();
        let dx = rx * inv_len;
        let dy = ry * inv_len;
        let dz = rz * inv_len;

        // If any lane is near the wireframe planet, handle sky lanes via scalar `shade_sky`
        let fr = dx * v(P0[0]) + dy * v(P0[1]) + dz * v(P0[2]);
        let mut fr_a = [0.0f32; 16];
        fr.store_slice(&mut fr_a[..n]);
        if fr_a[..n].iter().any(|&val| val > 0.94) {
            for (lx, slot) in out_row.iter_mut().enumerate().skip(x).take(n) {
                if vis_row[lx] == u32::MAX {
                    let nx_s = ((lx as f32 + 0.5) * inv_w * 2.0 - 1.0) * tan_x;
                    let rd = [
                        base_rd[0] + right[0] * nx_s,
                        base_rd[1] + right[1] * nx_s,
                        base_rd[2] + right[2] * nx_s,
                    ];
                    *slot = shade_sky(rd, time, hue);
                }
            }
            x += n;
            continue;
        }

        // Nebula gas bands
        let n1 = fast_sin_simd(
            simd,
            dx * v(3.1)
                + dy * v(1.7)
                + dz * v(2.3)
                + v(2.0) * fast_sin_simd(simd, dx * v(-1.3) + dy * v(4.1) + dz * v(0.7)),
        );
        let n2 = fast_sin_simd(
            simd,
            dx * v(5.3)
                + dy * v(-2.2)
                + dz * v(1.1)
                + v(1.5) * fast_sin_simd(simd, dx * v(2.7) + dy * v(0.4) + dz * v(-3.9)),
        );
        let g1 = v(0.5) + v(0.5) * n1;
        let g1_2 = g1 * g1;
        let g1_4 = g1_2 * g1_2;
        let g2 = v(0.5) + v(0.5) * n2;
        let g2_2 = g2 * g2;
        let g2_5 = g2_2 * g2_2 * g2;

        let cr = v(0.0015) + v(0.02) * g1_4;
        let cg = v(0.001) + v(0.006) * g1_4 + v(0.016) * g2_5;
        let cb = v(0.004) + v(0.035) * g1_4 + v(0.025) * g2_5;

        let mut cr_a = [0.0f32; 16];
        let mut cg_a = [0.0f32; 16];
        let mut cb_a = [0.0f32; 16];
        cr.store_slice(&mut cr_a[..n]);
        cg.store_slice(&mut cg_a[..n]);
        cb.store_slice(&mut cb_a[..n]);

        // 3-scale starfield in SIMD; only rare star hits (<5% of chunks) run scalar twinkle
        for k in 0..3 {
            let s = v(90.0 + k as f32 * 70.0);
            let off = S::i32s::splat(simd, k * 311);
            let qx = (dx * s).floor().to_int::<S::i32s>() + off;
            let qy = (dy * s).floor().to_int::<S::i32s>() + off;
            let qz = (dz * s).floor().to_int::<S::i32s>() + off;
            let h = h3_simd(simd, qx, qy, qz);
            let th_s = if k == 0 { 0.9965 } else { 0.993 };
            let mut h_a = [0.0f32; 16];
            h.store_slice(&mut h_a[..n]);
            if h_a[..n].iter().any(|&hi| hi > th_s) {
                let mult = if k == 0 { 2.2 } else { 0.8 };
                for i in 0..n {
                    let hi = h_a[i];
                    if hi > th_s {
                        let tw = 0.6 + 0.4 * fast_sin(time * (1.5 + hi * 6.0) + hi * 40.0);
                        let sc = mix3([0.7, 0.8, 1.0], [1.0, 0.85, 0.6], fract(hi * 97.0));
                        let gain = tw * mult;
                        cr_a[i] += sc[0] * gain;
                        cg_a[i] += sc[1] * gain;
                        cb_a[i] += sc[2] * gain;
                    }
                }
            }
        }

        for i in 0..n {
            if vis_row[x + i] == u32::MAX {
                out_row[x + i] = [cr_a[i], cg_a[i], cb_a[i]];
            }
        }
        x += n;
    }

    // Scalar tail
    while x < w {
        if vis_row[x] == u32::MAX {
            let nx = ((x as f32 + 0.5) * inv_w * 2.0 - 1.0) * tan_x;
            let rd = [
                base_rd[0] + right[0] * nx,
                base_rd[1] + right[1] * nx,
                base_rd[2] + right[2] * nx,
            ];
            out_row[x] = shade_sky(rd, time, hue);
        }
        x += 1;
    }
}

/// Analytical water height and normal `(h, normal, front)` matching `water_vs` in `subway-loop-v12.html`.
/// Preserves signed `front` (negative ahead of the surge circle) and places dry vertices at `y = -1.2`.
#[cfg_attr(not(debug_assertions), inline(always))]
pub fn water_height_and_normal(
    x: f32,
    z: f32,
    t: f32,
    water: [f32; 4],
    bore: f32,
) -> (f32, [f32; 3], f32) {
    let dx = x - water[0];
    let dz = z - water[1];
    let dist = len2(dx, dz);
    let front = water[2] - dist;
    if water[3] <= 0.0 {
        return (-1.2, [0.0, 1.0, 0.0], front.min(0.0));
    }
    if front <= 0.0 {
        return (-1.2, [0.0, 1.0, 0.0], front);
    }
    let r = dist.max(1e-5);

    let e10 = fast_exp_neg(front * 0.1);
    let e4 = fast_exp_neg(front * 4.0);
    let e3 = fast_exp_neg(front * (1.0 / 3.0));
    let base_h = water[3] * (1.0 - e10) + bore * 0.45 * (1.0 - e4) * e3;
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
    (base_h + wv, nrm, front)
}

/// Exact `water_fs` from `subway-loop-v12.html`.
/// Returns `None` when discarded (`v_front <= 0.0`), otherwise `Some([r, g, b, alpha])`.
pub fn shade_water(
    ctx: &SceneCtx,
    _sx: i32,
    _sy: i32,
    p: [f32; 3],
    nrm: [f32; 3],
    v_front: f32,
) -> Option<[f32; 4]> {
    if v_front <= 0.0 {
        return None;
    }
    let front = v_front;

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

    // World-space Bayer dither matching `water_fs`
    let tc_x = fast_floor_i(p[0] * 24.0);
    let tc_z = fast_floor_i(p[2] * 24.0);
    let bay = bay4(tc_x, tc_z);

    let mut n = norm3(nrm);
    if n[1] < 0.0 {
        n = scale3(n, -1.0);
    }
    let to_eye = sub3(ctx.eye, p);
    let dist = dot3(to_eye, to_eye).sqrt().max(1e-5);
    let v_dir = scale3(to_eye, dist.recip());
    let below = ctx.eye[1] < p[1];
    let nv = if below { scale3(n, -1.0) } else { n };
    let r_dir = sub3(scale3(nv, 2.0 * dot3(nv, v_dir)), v_dir);

    let ci = fast_floor_i(p[0] * 0.25);
    let cj = fast_floor_i(p[2] * 0.25);
    let mut glow = [0.0_f32; 3];
    let mut spec = [0.0_f32; 3];

    let mut wm = ctx.light_grid.cell(ci, cj).water_ceil_mask;
    while wm != 0 {
        let bit = wm.trailing_zeros() as usize;
        wm &= wm - 1;
        let (di, dj) = OFFSETS[bit];
        let li = ci + di;
        let lj = cj + dj;
        let l_cell = ctx.light_grid.cell(li, lj);
        let dyn_rgb = l_cell.dyn_rgb;
        let lp = [
            li as f32 * 4.0 + 2.0,
            l_cell.ceil - 0.1,
            lj as f32 * 4.0 + 2.0,
        ];
        let lvec = sub3(lp, p);
        let d2 = dot3(lvec, lvec);
        let gw = 1.0 / (1.0 + 0.25 * d2);
        glow[0] += dyn_rgb[0] * gw;
        glow[1] += dyn_rgb[1] * gw;
        glow[2] += dyn_rgb[2] * gw;

        let inv_d = d2.sqrt().max(1e-4).recip();
        let ln = scale3(lvec, inv_d);
        let rdotl = dot3(r_dir, ln).max(0.0);
        if rdotl > 0.0 {
            let sp = pow_u8(rdotl, 60) * 6.0 / (1.0 + 0.05 * d2);
            spec[0] += dyn_rgb[0] * sp;
            spec[1] += dyn_rgb[1] * sp;
            spec[2] += dyn_rgb[2] * sp;
        }
    }

    let om = 1.0 - dot3(nv, v_dir).clamp(0.0, 1.0);
    let fres = om * om * om;
    const DEEP: [f32; 3] = [0.02, 0.07, 0.08];
    let mut col = [
        DEEP[0] * (0.4 + 3.0 * glow[0]) + spec[0] * (0.4 + fres) + glow[0] * fres * 0.6,
        DEEP[1] * (0.4 + 3.0 * glow[1]) + spec[1] * (0.4 + fres) + glow[1] * fres * 0.6,
        DEEP[2] * (0.4 + 3.0 * glow[2]) + spec[2] * (0.4 + fres) + glow[2] * fres * 0.6,
    ];

    // Foam: churning crest of the surge and flecks on the waves
    let n1 = hi2(
        fast_floor_i(p[0] * 6.0 + ctx.wtime * 1.3),
        fast_floor_i(p[2] * 6.0 - ctx.wtime * 0.9),
    );
    let crest = fast_exp_neg(front * 1.2) * ctx.bore;
    let foam = step(1.0 - crest * 1.1 - 0.02, n1);
    let foam_col = [
        0.75 * (0.3 + 1.6 * glow[0]),
        0.85 * (0.3 + 1.6 * glow[1]),
        0.86 * (0.3 + 1.6 * glow[2]),
    ];
    col = mix3(col, foam_col, foam);

    let mut a = if below { 0.92 } else { mix(0.55, 0.9, fres) };
    a = a.max(foam * 0.95);

    // Scalar max-channel 9-level sqrt quantization
    let q = col[0].max(col[1]).max(col[2]);
    let qq = (q.max(0.0).sqrt() * 9.0 + bay).floor() * (1.0 / 9.0);
    col = scale3(col, (qq * qq) / q.max(1e-4));

    let wpth = if below { dist } else { 0.0 };
    let air_d = (dist - wpth).max(0.0);
    let fog = (((1.0 - fast_exp_neg(air_d * 0.04)) * 10.0 + bay).floor() * 0.1).min(1.0);
    col = mix3(col, ctx.fog, fog * 0.92);
    if wpth > 0.0 {
        col = water_tint(col, wpth, bay, scale3(glow, 0.012));
    }

    Some([col[0], col[1], col[2], a])
}

/// Exact `part_fs` from `subway-loop-v12.html`: bubbles (`kind == 0`),
/// spray droplets (`kind == 1`), and rain streaks (`kind == 2`).
#[cfg_attr(not(debug_assertions), inline(always))]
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
    // Rasterizer passes `qx, qy` in `[-1, 1]`; map to `gl_PointCoord - 0.5` in `[-0.5, 0.5]`.
    let px = qx * 0.5;
    let py = qy * 0.5;
    let d = px.abs().max(py.abs());
    let alpha = if kind == 0 {
        if d > 0.5 {
            return None;
        }
        if d < 0.28 && !(px < -0.05 && py > 0.05 && d < 0.2) {
            return None;
        }
        0.75
    } else if kind >= 2 {
        if px.abs() > 0.12 || d > 0.5 {
            return None;
        }
        0.55
    } else {
        if d > 0.5 {
            return None;
        }
        1.0
    };

    let to_eye = sub3(pos, ctx.eye);
    let dist = dot3(to_eye, to_eye).sqrt();
    let fog = 1.0 - fast_exp_neg(dist * 0.06);
    let mut col = mix3(base_col, ctx.fog, fog * 0.8);
    let wp = if ctx.water[3] > 0.0 {
        water_path(ctx.eye, pos, dist, ctx.water, ctx.bore)
    } else {
        0.0
    };
    if wp > 0.0 {
        col = water_tint(col, wp, bay4(sx, sy), [0.0; 3]);
    }
    Some([col[0], col[1], col[2], alpha])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stat_idx(i: i32, j: i32, b: usize) -> usize {
        (((j & 31) as usize) + b * WIN) * WIN + ((i & 31) as usize)
    }

    #[test]
    fn test_light_grid_contract_and_portal_polarity() {
        let atlas = Atlas::build();
        let mut world = World::new(42, &atlas, 0);
        world.stat.fill([0.0; 4]);

        // Cell (0,0): exists(1) | ceil_light(2) | z_axis(4) | sec(8) = 15
        // ex = 1 (open corridor), ez = 2 (doorway) -> edges = 1 | (2 << 2) = 9
        // occ_top = 1.8, ceil = 3.2
        world.stat[stat_idx(0, 0, 0)] = [15.0, 9.0, 1.8, 3.2];
        world.stat[stat_idx(0, 0, 1)] = [0.5, 0.5, 1.5, 1.5];
        world.stat[stat_idx(0, 0, 2)] = [2.0, 1.0, 2.0, 3.0]; // emergency red secondary
        world.stat[stat_idx(0, 0, 3)] = [0.0, 0.0, 2.0, 0.75]; // dz center=2.0, half_w=0.75

        // Cell (1,0): exists(1) | ceil_light(2) = 3, ex = 0 (solid wall), ez = 0 (solid wall)
        world.stat[stat_idx(1, 0, 0)] = [3.0, 0.0, 0.0, 3.2];

        let mut dyn_lights = vec![[0.0; 4]; WIN * WIN];
        dyn_lights[stat_idx(0, 0, 0)] = [0.9, 0.85, 0.8, 0.7]; // rgb*I and sec_I
        dyn_lights[stat_idx(1, 0, 0)] = [0.5, 0.6, 0.7, 0.0];

        let mut grid = LightGrid::new();
        grid.build(&world, &dyn_lights, 0.0, 0.0);

        let c0 = grid.cell(0, 0);
        assert_eq!(c0.fl, 15);
        assert!((c0.occ_top - 1.8).abs() < 1e-5);
        assert!((c0.ceil - 3.2).abs() < 1e-5);
        assert!((c0.dyn_rgb[0] - 0.9).abs() < 1e-5);
        assert!(c0.sec_rr > 9.0);
        // 3x3 ambient bounce sums (0,0) + (1,0)
        assert!((c0.amb_3x3[0] - 1.4).abs() < 1e-4);

        // Portal polarity: ex==1 open (passable), ex==0 solid (blocked), ez==2 doorway bounds
        assert!(grid.pass_x(0, 0, 2.0));
        assert!(!grid.pass_x(1, 0, 2.0));
        assert!(grid.pass_z(0, 0, 2.0));
        assert!(grid.pass_z(0, 0, 2.7));
        assert!(!grid.pass_z(0, 0, 3.2));
    }

    #[test]
    fn test_poster_blank_sentinel_and_atlas_flags() {
        let atlas = Atlas::build();
        let covers = CoverBank::new(7);
        let grid = LightGrid::new();
        let mut poster_slots = [[-1.0, -1.0, -99.0, 0.0]; 64];
        poster_slots[1] = [0.0, 0.0, -99.0, 0.0];

        let ctx = SceneCtx {
            light_grid: &grid,
            atlas: &atlas,
            covers: &covers,
            poster_slots: &poster_slots,
            mirror_buf: None,
            mirror_w: 1,
            mirror_h: 1,
            inv_w: 1.0 / 320.0,
            inv_h: 1.0 / 180.0,
            eye: [2.0, 1.55, 2.0],
            time: 10.0,
            wtime: 10.0,
            sign: 1.0,
            emer: 0.0,
            poster_glow: 0.6,
            flash: 0.0,
            fog: [0.012, 0.016, 0.018],
            hue: [1.0, 0.13, 0.1],
            water: [0.0; 4],
            bore: 0.0,
            rain: [0.0; 2],
            mirror_pass: false,
            refl_on: false,
        };

        let mut frag = FragIn {
            sx: 10,
            sy: 10,
            pos: [2.0, 1.5, 0.1],
            nrm: [0.0, 0.0, 1.0],
            nrm_unit: true,
            nrm_w: 0.0,
            flat_skin_id: 0,
            flat_skin_mix: 0.0,
            uv: [0.5, 0.5],
            fuv: [0.5, 0.5],
            mat: [mat::POSTER, 0, 0, 1],
            duv_dx: [0.0; 2],
            duv_dy: [0.0; 2],
            dfu_dx: [0.0; 2],
            dfu_dy: [0.0; 2],
        };

        // Slot 0 has -1.0 blank sentinel -> routes to adblank, no panic or NaN
        let blank_mat = eval_material(&ctx, &frag, [2.0, 1.5], [48, 36], 0, 0.0, 2.0);
        assert!(blank_mat.alb.iter().all(|v| v.is_finite()));

        // Slot 1 has valid cover 0, kind=1 -> distinct from blank
        frag.mat = [mat::POSTER, 1, 0, 1];
        let cover_mat = eval_material(&ctx, &frag, [2.0, 1.5], [48, 36], 0, 0.0, 2.0);
        assert!(cover_mat.alb.iter().all(|v| v.is_finite()));

        // ATLAS emergency flag p2==1 uses ctx.emer (0.0 here) vs p2==0 uses ctx.sign (1.0)
        let r = atlas.rect_uv("exit");
        frag.uv = [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5];
        frag.mat = [mat::ATLAS, 2, 1, 0];
        let emer_off = eval_material(&ctx, &frag, [2.0, 1.5], [48, 36], 0, 0.0, 2.0);
        assert!(emer_off.emi[0] == 0.0 && emer_off.emi[1] == 0.0 && emer_off.emi[2] == 0.0);
        frag.mat = [mat::ATLAS, 2, 0, 0];
        let sign_on = eval_material(&ctx, &frag, [2.0, 1.5], [48, 36], 0, 0.0, 2.0);
        assert!(sign_on.emi[0] + sign_on.emi[1] + sign_on.emi[2] > 0.0);

        // Clock transparent corner discards cleanly
        let cr = atlas.rect_uv("clock");
        frag.uv = [cr[0] + cr[2] * 0.02, cr[1] + cr[3] * 0.02];
        frag.mat = [mat::ATLAS, 0, 0, 0];
        let clock_corner = eval_material(&ctx, &frag, [2.0, 1.5], [48, 36], 0, 0.0, 2.0);
        assert!(clock_corner.cut);
    }

    #[test]
    fn test_simd_span_matches_scalar_across_all_skins_and_materials() {
        use fearless_simd::{Level, dispatch};

        let atlas = Atlas::build();
        let covers = CoverBank::new(11);
        let mut world = World::new(42, &atlas, 0);
        world.stat.fill([0.0; 4]);

        // Populate a 3x3 cluster of cells around (2, 2) with open portals, doorways,
        // occluders, ceiling lights, and secondary lights.
        for j in 1..=3 {
            for i in 1..=3 {
                let fl = if (i + j) % 2 == 0 { 15.0 } else { 7.0 };
                let ex = if i == 2 { 2 } else { 1 };
                let ez = if j == 2 { 1 } else { 2 };
                let edges = (ex | (ez << 2)) as f32;
                let occ_top = if i == 3 && j == 2 { 1.4 } else { 0.0 };
                world.stat[stat_idx(i, j, 0)] = [fl, edges, occ_top, 3.2];
                world.stat[stat_idx(i, j, 1)] = [0.6, 0.6, 1.4, 1.4];
                world.stat[stat_idx(i, j, 2)] = [2.0, 1.0, 2.0, 3.0];
                world.stat[stat_idx(i, j, 3)] = [2.0, 0.85, 2.0, 0.85];
            }
        }
        let mut dyn_lights = vec![[0.0; 4]; WIN * WIN];
        for j in 1..=3 {
            for i in 1..=3 {
                dyn_lights[stat_idx(i, j, 0)] = [0.85, 0.82, 0.78, 0.65];
            }
        }

        let mut grid = LightGrid::new();
        grid.build(&world, &dyn_lights, 0.0, 0.0);
        let poster_slots = [[-1.0, -1.0, -99.0, 0.0]; 64];

        let mut ctx = SceneCtx {
            light_grid: &grid,
            atlas: &atlas,
            covers: &covers,
            poster_slots: &poster_slots,
            mirror_buf: None,
            mirror_w: 1,
            mirror_h: 1,
            inv_w: 1.0 / 480.0,
            inv_h: 1.0 / 270.0,
            eye: [10.0, 1.55, 10.0],
            time: 12.34,
            wtime: 12.34,
            sign: 1.0,
            emer: 0.5,
            poster_glow: 0.6,
            flash: 0.4,
            fog: [0.012, 0.016, 0.018],
            hue: [1.0, 0.13, 0.1],
            water: [0.0; 4],
            bore: 0.0,
            rain: [0.0; 2],
            mirror_pass: false,
            refl_on: false,
        };

        type SkinCase<'a> = (&'a str, i32, f32, [f32; 2], [f32; 4], f32);
        let cases: &[SkinCase<'_>] = &[
            ("kept", 0, 0.0, [0.0, 0.0], [0.0; 4], 0.0),
            ("rusted_full", 1, 1.0, [0.0, 0.0], [0.0; 4], 0.0),
            ("rusted_half", 1, 0.5, [0.0, 0.0], [0.0; 4], 0.0),
            ("abandoned", 2, 1.0, [0.0, 0.0], [0.0; 4], 0.0),
            ("otherworld", 3, 1.0, [0.0, 0.0], [0.0; 4], 0.0),
            ("old_days", 5, 1.0, [0.0, 0.0], [0.0; 4], 0.0),
            ("rain", 0, 0.0, [1.0, 0.7], [0.0; 4], 0.0),
            ("flood", 0, 0.0, [0.0, 0.0], [10.0, 10.0, 20.0, 1.2], 0.4),
        ];

        type MatCase = ([u8; 4], [f32; 3], [f32; 3], [f32; 3]);
        let mats: &[MatCase] = &[
            (
                [mat::WALL, 1, 0, 0],
                [0.0, 0.0, 1.0],
                [8.4, 1.15, 8.15],
                [0.08, 0.01, 0.0],
            ),
            (
                [mat::WALL, 2, 3, 0],
                [1.0, 0.0, 0.0],
                [8.15, 0.65, 8.4],
                [0.0, 0.02, 0.08],
            ),
            (
                [mat::FLOOR, 0, 0, 0],
                [0.0, 1.0, 0.0],
                [8.5, 0.0, 8.5],
                [0.07, 0.0, 0.03],
            ),
            (
                [mat::TACT, 0, 0, 0],
                [0.0, 1.0, 0.0],
                [8.5, 0.01, 8.5],
                [0.06, 0.0, 0.02],
            ),
            (
                [mat::CEIL, 0, 0, 0],
                [0.0, -1.0, 0.0],
                [8.5, 3.2, 8.5],
                [0.07, 0.0, 0.02],
            ),
            (
                [mat::METAL, 1, 0, 0],
                [0.0, 0.0, 1.0],
                [8.5, 1.4, 8.2],
                [0.05, 0.01, 0.0],
            ),
            (
                [mat::BALLAST, 0, 0, 0],
                [0.0, 1.0, 0.0],
                [8.5, 0.05, 8.5],
                [0.06, 0.0, 0.02],
            ),
        ];

        let level = Level::new();
        for &(name, skin_id, skin_mix, rain, water, bore) in cases {
            ctx.rain = rain;
            ctx.water = water;
            ctx.bore = bore;

            for &(mat_v, nrm, p0, dp) in mats {
                let inv_w0 = 0.5_f32;
                let d_inv_w = 0.002_f32;
                let pos_w0 = [p0[0] * inv_w0, p0[1] * inv_w0, p0[2] * inv_w0];
                let d_pos_w = [
                    dp[0] * inv_w0 + p0[0] * d_inv_w,
                    dp[1] * inv_w0 + p0[1] * d_inv_w,
                    dp[2] * inv_w0 + p0[2] * d_inv_w,
                ];

                #[allow(clippy::too_many_arguments)]
                fn run_span<S: Simd>(
                    simd: S,
                    ctx: &SceneCtx,
                    inv_w0: f32,
                    d_inv_w: f32,
                    pos_w0: [f32; 3],
                    d_pos_w: [f32; 3],
                    nrm: [f32; 3],
                    mat_v: [u8; 4],
                    skin_id: i32,
                    skin_mix: f32,
                    out: &mut [[f32; 3]],
                ) -> (usize, bool) {
                    let n = S::f32s::LEN;
                    let ok = shade_span_simd(
                        simd,
                        ctx,
                        64,
                        80,
                        inv_w0,
                        d_inv_w,
                        pos_w0,
                        d_pos_w,
                        nrm,
                        mat_v,
                        skin_id,
                        skin_mix,
                        &mut out[..n],
                    );
                    (n, ok)
                }

                let mut simd_out = [[0.0f32; 3]; 16];
                let (lanes, ran) = dispatch!(level, simd => {
                    run_span(
                        simd,
                        &ctx,
                        inv_w0,
                        d_inv_w,
                        pos_w0,
                        d_pos_w,
                        nrm,
                        mat_v,
                        skin_id,
                        skin_mix,
                        &mut simd_out,
                    )
                });
                assert!(
                    ran,
                    "SIMD span unexpectedly fell back on case={name} mat={mat_v:?}"
                );

                let mut max_diff = 0.0f32;
                for (lane, simd_px) in simd_out.iter().enumerate().take(lanes) {
                    let iw = inv_w0 + lane as f32 * d_inv_w;
                    let pw = iw.recip();
                    let pos = [
                        (pos_w0[0] + lane as f32 * d_pos_w[0]) * pw,
                        (pos_w0[1] + lane as f32 * d_pos_w[1]) * pw,
                        (pos_w0[2] + lane as f32 * d_pos_w[2]) * pw,
                    ];
                    let frag = FragIn {
                        sx: 64 + lane as i32,
                        sy: 80,
                        pos,
                        nrm,
                        nrm_unit: true,
                        nrm_w: 0.0,
                        flat_skin_id: skin_id as i8,
                        flat_skin_mix: skin_mix,
                        uv: [0.0, 0.0],
                        fuv: [0.0, 0.0],
                        mat: mat_v,
                        duv_dx: [0.0; 2],
                        duv_dy: [0.0; 2],
                        dfu_dx: [0.0; 2],
                        dfu_dy: [0.0; 2],
                    };
                    let scalar = shade_scene(&ctx, &frag, None).expect("opaque scalar shade");
                    for c in 0..3 {
                        let d = (simd_px[c] - scalar[c]).abs();
                        if d > max_diff {
                            max_diff = d;
                        }
                    }
                }
                assert!(
                    max_diff <= 1e-3,
                    "SIMD/scalar mismatch on case={name} mat={mat_v:?}: max_diff={max_diff} simd={:?} scalar={:?}",
                    &simd_out[..lanes],
                    (0..lanes)
                        .map(|lane| {
                            let iw = inv_w0 + lane as f32 * d_inv_w;
                            let pw = iw.recip();
                            let pos = [
                                (pos_w0[0] + lane as f32 * d_pos_w[0]) * pw,
                                (pos_w0[1] + lane as f32 * d_pos_w[1]) * pw,
                                (pos_w0[2] + lane as f32 * d_pos_w[2]) * pw,
                            ];
                            let frag = FragIn {
                                sx: 64 + lane as i32,
                                sy: 80,
                                pos,
                                nrm,
                                nrm_unit: true,
                                nrm_w: 0.0,
                                flat_skin_id: skin_id as i8,
                                flat_skin_mix: skin_mix,
                                uv: [0.0, 0.0],
                                fuv: [0.0, 0.0],
                                mat: mat_v,
                                duv_dx: [0.0; 2],
                                duv_dy: [0.0; 2],
                                dfu_dx: [0.0; 2],
                                dfu_dy: [0.0; 2],
                            };
                            shade_scene(&ctx, &frag, None).unwrap()
                        })
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn test_void_cutout_simd_matches_scalar() {
        use fearless_simd::{Level, dispatch};

        let atlas = Atlas::build();
        let covers = CoverBank::new(5);
        let grid = LightGrid::new();
        let poster_slots = [[-1.0, -1.0, -99.0, 0.0]; 64];
        let ctx = SceneCtx {
            light_grid: &grid,
            atlas: &atlas,
            covers: &covers,
            poster_slots: &poster_slots,
            mirror_buf: None,
            mirror_w: 1,
            mirror_h: 1,
            inv_w: 1.0 / 480.0,
            inv_h: 1.0 / 270.0,
            eye: [2.0, 1.55, 2.0],
            time: 5.0,
            wtime: 5.0,
            sign: 1.0,
            emer: 0.0,
            poster_glow: 0.6,
            flash: 0.0,
            fog: [0.012, 0.016, 0.018],
            hue: [1.0, 0.13, 0.1],
            water: [0.0; 4],
            bore: 0.0,
            rain: [0.0; 2],
            mirror_pass: false,
            refl_on: false,
        };

        let level = Level::new();
        for &(m, nrm, p0, dp) in &[
            (
                mat::WALL,
                [0.0, 0.0, 1.0],
                [1.0, 1.0, 0.1],
                [0.09, 0.0, 0.0],
            ),
            (
                mat::FLOOR,
                [0.0, 1.0, 0.0],
                [1.5, 0.0, 1.8],
                [0.08, 0.0, 0.02],
            ),
            (
                mat::CEIL,
                [0.0, -1.0, 0.0],
                [1.0, 3.2, 1.0],
                [0.11, 0.0, 0.03],
            ),
            (
                mat::METAL,
                [1.0, 0.0, 0.0],
                [0.2, 1.1, 1.0],
                [0.0, 0.03, 0.07],
            ),
        ] {
            let inv_w0 = 0.4_f32;
            let d_inv_w_dx = 0.001_f32;
            let d_inv_w_dy = 0.0005_f32;
            let pos_w0 = [p0[0] * inv_w0, p0[1] * inv_w0, p0[2] * inv_w0];
            let d_pos_w_dx = [dp[0] * inv_w0, dp[1] * inv_w0, dp[2] * inv_w0];
            let fuv_w0 = [0.02 * inv_w0, 0.45 * inv_w0];
            let d_fuv_w_dx = [0.015 * inv_w0, 0.002 * inv_w0];
            let d_fuv_w_dy = [0.001 * inv_w0, 0.018 * inv_w0];

            #[allow(clippy::too_many_arguments)]
            fn run_void<S: Simd>(
                simd: S,
                ctx: &SceneCtx,
                m: u8,
                nrm: [f32; 3],
                inv_w0: f32,
                d_inv_w_dx: f32,
                d_inv_w_dy: f32,
                pos_w0: [f32; 3],
                d_pos_w_dx: [f32; 3],
                fuv_w0: [f32; 2],
                d_fuv_w_dx: [f32; 2],
                d_fuv_w_dy: [f32; 2],
                keep_arr: &mut [i32],
            ) -> usize {
                let n = S::f32s::LEN;
                let lane_off = lane_offsets_simd(simd);
                let v = |c: f32| S::f32s::splat(simd, c);
                let inv_w_v = v(inv_w0) + lane_off * v(d_inv_w_dx);
                let pos_w_v = [
                    v(pos_w0[0]) + lane_off * v(d_pos_w_dx[0]),
                    v(pos_w0[1]) + lane_off * v(d_pos_w_dx[1]),
                    v(pos_w0[2]) + lane_off * v(d_pos_w_dx[2]),
                ];
                let fuv_w_v = [
                    v(fuv_w0[0]) + lane_off * v(d_fuv_w_dx[0]),
                    v(fuv_w0[1]) + lane_off * v(d_fuv_w_dx[1]),
                ];
                let keep = void_cutout_keep_mask_simd(
                    simd, ctx, m, nrm, inv_w_v, d_inv_w_dx, d_inv_w_dy, pos_w_v, fuv_w_v,
                    d_fuv_w_dx, d_fuv_w_dy,
                );
                keep.select(S::i32s::splat(simd, 1), S::i32s::splat(simd, 0))
                    .store_slice(&mut keep_arr[..n]);
                n
            }

            let mut keep_arr = [0i32; 16];
            let lanes = dispatch!(level, simd => {
                run_void(
                    simd,
                    &ctx,
                    m,
                    nrm,
                    inv_w0,
                    d_inv_w_dx,
                    d_inv_w_dy,
                    pos_w0,
                    d_pos_w_dx,
                    fuv_w0,
                    d_fuv_w_dx,
                    d_fuv_w_dy,
                    &mut keep_arr,
                )
            });

            for (lane, &simd_keep_i) in keep_arr.iter().take(lanes).enumerate() {
                let iw = inv_w0 + lane as f32 * d_inv_w_dx;
                let pw = iw.recip();
                let pos = [
                    (pos_w0[0] + lane as f32 * d_pos_w_dx[0]) * pw,
                    (pos_w0[1] + lane as f32 * d_pos_w_dx[1]) * pw,
                    (pos_w0[2] + lane as f32 * d_pos_w_dx[2]) * pw,
                ];
                let fuv = [
                    (fuv_w0[0] + lane as f32 * d_fuv_w_dx[0]) * pw,
                    (fuv_w0[1] + lane as f32 * d_fuv_w_dx[1]) * pw,
                ];
                let pwx = (iw + d_inv_w_dx).recip();
                let pwy = (iw + d_inv_w_dy).recip();
                let dfu_dx = [
                    (fuv_w0[0] + (lane as f32 + 1.0) * d_fuv_w_dx[0]) * pwx - fuv[0],
                    (fuv_w0[1] + (lane as f32 + 1.0) * d_fuv_w_dx[1]) * pwx - fuv[1],
                ];
                let dfu_dy = [
                    (fuv_w0[0] + lane as f32 * d_fuv_w_dx[0] + d_fuv_w_dy[0]) * pwy - fuv[0],
                    (fuv_w0[1] + lane as f32 * d_fuv_w_dx[1] + d_fuv_w_dy[1]) * pwy - fuv[1],
                ];
                let frag = FragIn {
                    sx: 40 + lane as i32,
                    sy: 40,
                    pos,
                    nrm,
                    nrm_unit: true,
                    nrm_w: 0.0,
                    flat_skin_id: 4,
                    flat_skin_mix: 1.0,
                    uv: [0.0, 0.0],
                    fuv,
                    mat: [m, 0, 0, 0],
                    duv_dx: [0.0; 2],
                    duv_dy: [0.0; 2],
                    dfu_dx,
                    dfu_dy,
                };
                let scalar_keep = !is_cutout_discarded(&ctx, &frag, true);
                assert_eq!(
                    simd_keep_i != 0,
                    scalar_keep,
                    "Void cutout SIMD/scalar mismatch on mat={m} lane={lane}"
                );
            }
        }
    }

    #[test]
    fn test_floor_reflection_simd_matches_scalar() {
        use fearless_simd::{Level, dispatch};

        let atlas = Atlas::build();
        let covers = CoverBank::new(5);
        let grid = LightGrid::new();
        let poster_slots = [[-1.0, -1.0, -99.0, 0.0]; 64];
        let mirror_w = 16usize;
        let mirror_h = 16usize;
        let mirror_buf = vec![[0.8f32, 0.6, 0.9]; mirror_w * mirror_h];
        let ctx = SceneCtx {
            light_grid: &grid,
            atlas: &atlas,
            covers: &covers,
            poster_slots: &poster_slots,
            mirror_buf: Some(&mirror_buf),
            mirror_w,
            mirror_h,
            inv_w: 1.0 / 640.0,
            inv_h: 1.0 / 360.0,
            eye: [10.0, 1.55, 10.0],
            time: 12.34,
            wtime: 12.34,
            sign: 1.0,
            emer: 0.0,
            poster_glow: 0.0,
            flash: 0.0,
            fog: [0.004, 0.004, 0.004],
            hue: [1.0, 0.13, 0.1],
            water: [0.0; 4],
            bore: 0.0,
            rain: [0.0; 2],
            mirror_pass: false,
            refl_on: true,
        };

        let level = Level::new();
        let skin_cases: &[(&str, i32, f32)] =
            &[("kept", 0, 0.0), ("otherworld", 3, 1.0), ("rusted", 1, 1.0)];

        for &(name, skin_id, skin_mix) in skin_cases {
            // Grazing floor angle so Fresnel reflection weight is prominent.
            let p0 = [4.0f32, 0.0, 4.0];
            let dp = [0.07f32, 0.0, 0.03];
            let nrm = [0.0f32, 1.0, 0.0];
            let mat_v = [mat::FLOOR, 0, 0, 0];
            let inv_w0 = 0.5_f32;
            let d_inv_w = 0.002_f32;
            let pos_w0 = [p0[0] * inv_w0, p0[1] * inv_w0, p0[2] * inv_w0];
            let d_pos_w = [
                dp[0] * inv_w0 + p0[0] * d_inv_w,
                dp[1] * inv_w0 + p0[1] * d_inv_w,
                dp[2] * inv_w0 + p0[2] * d_inv_w,
            ];

            #[allow(clippy::too_many_arguments)]
            fn run_span<S: Simd>(
                simd: S,
                ctx: &SceneCtx,
                inv_w0: f32,
                d_inv_w: f32,
                pos_w0: [f32; 3],
                d_pos_w: [f32; 3],
                nrm: [f32; 3],
                mat_v: [u8; 4],
                skin_id: i32,
                skin_mix: f32,
                out: &mut [[f32; 3]],
            ) -> (usize, bool) {
                let n = S::f32s::LEN;
                let ok = shade_span_simd(
                    simd,
                    ctx,
                    64,
                    80,
                    inv_w0,
                    d_inv_w,
                    pos_w0,
                    d_pos_w,
                    nrm,
                    mat_v,
                    skin_id,
                    skin_mix,
                    &mut out[..n],
                );
                (n, ok)
            }

            let mut simd_out = [[0.0f32; 3]; 16];
            let (lanes, ran) = dispatch!(level, simd => {
                run_span(
                    simd,
                    &ctx,
                    inv_w0,
                    d_inv_w,
                    pos_w0,
                    d_pos_w,
                    nrm,
                    mat_v,
                    skin_id,
                    skin_mix,
                    &mut simd_out,
                )
            });
            assert!(
                ran,
                "SIMD floor reflection unexpectedly fell back on skin={name}"
            );

            let mut max_diff = 0.0f32;
            for (lane, simd_px) in simd_out.iter().enumerate().take(lanes) {
                let iw = inv_w0 + lane as f32 * d_inv_w;
                let pw = iw.recip();
                let pos = [
                    (pos_w0[0] + lane as f32 * d_pos_w[0]) * pw,
                    (pos_w0[1] + lane as f32 * d_pos_w[1]) * pw,
                    (pos_w0[2] + lane as f32 * d_pos_w[2]) * pw,
                ];
                let frag = FragIn {
                    sx: 64 + lane as i32,
                    sy: 80,
                    pos,
                    nrm,
                    nrm_unit: true,
                    nrm_w: 0.0,
                    flat_skin_id: skin_id as i8,
                    flat_skin_mix: skin_mix,
                    uv: [0.0, 0.0],
                    fuv: [0.0, 0.0],
                    mat: mat_v,
                    duv_dx: [0.0; 2],
                    duv_dy: [0.0; 2],
                    dfu_dx: [0.0; 2],
                    dfu_dy: [0.0; 2],
                };
                let scalar = shade_scene(&ctx, &frag, None).expect("opaque floor shade");
                assert!(
                    scalar[0] > 0.01 && scalar[2] > 0.01,
                    "expected bright mirror reflection contribution on dark floor ({name}), got {scalar:?}"
                );
                for c in 0..3 {
                    max_diff = max_diff.max((simd_px[c] - scalar[c]).abs());
                }
            }
            assert!(
                max_diff <= 1e-3,
                "Floor reflection SIMD/scalar mismatch on skin={name}: max_diff={max_diff}"
            );
        }
    }

    #[test]
    fn test_nyquist_moire_aa_fades_at_grazing_and_matches_simd() {
        use fearless_simd::{Level, dispatch};

        let atlas = Atlas::build();
        let covers = CoverBank::new(5);
        let grid = LightGrid::new();
        let poster_slots = [[-1.0, -1.0, -99.0, 0.0]; 64];
        let ctx = SceneCtx {
            light_grid: &grid,
            atlas: &atlas,
            covers: &covers,
            poster_slots: &poster_slots,
            mirror_buf: None,
            mirror_w: 1,
            mirror_h: 1,
            inv_w: 1.0 / 480.0,
            inv_h: 1.0 / 270.0,
            eye: [0.0, 1.55, 0.0],
            time: 5.0,
            wtime: 5.0,
            sign: 1.0,
            emer: 0.0,
            poster_glow: 0.0,
            flash: 0.0,
            fog: [0.012, 0.016, 0.018],
            hue: [1.0, 0.13, 0.1],
            water: [0.0; 4],
            bore: 0.0,
            rain: [0.0; 2],
            mirror_pass: false,
            refl_on: false,
        };

        // Verify close-up contrast is sharp (aa=1.0) and far/grazing contrast fades to mean (aa=0.0)
        // for CEIL slats, TACT grooves, WALL grout, and FLOOR seams.
        type LineCase<'a> = (&'a str, [u8; 4], [i32; 2], [i32; 2], [f32; 2]);
        let line_cases: &[LineCase<'_>] = &[
            (
                "ceil_slats",
                [mat::CEIL, 0, 0, 0],
                [10, 4],
                [10, 6],
                [0.5, 0.5],
            ),
            (
                "tact_grooves",
                [mat::TACT, 0, 0, 0],
                [10, 4],
                [10, 6],
                [0.5, 0.5],
            ),
            (
                "wall_grout",
                [mat::WALL, 1, 0, 0],
                [6, 14],
                [9, 14],
                [0.5, 0.6],
            ),
            (
                "floor_seams",
                [mat::FLOOR, 0, 0, 0],
                [12, 14],
                [16, 14],
                [0.5, 0.5],
            ),
        ];

        for &(name, mat_v, tc_line, tc_flat, fu) in line_cases {
            let frag = FragIn {
                sx: 40,
                sy: 40,
                pos: [0.0; 3],
                nrm: [0.0, 1.0, 0.0],
                nrm_unit: true,
                nrm_w: 0.0,
                flat_skin_id: 0,
                flat_skin_mix: 0.0,
                uv: [0.0; 2],
                fuv: [0.0; 2],
                mat: mat_v,
                duv_dx: [0.0; 2],
                duv_dy: [0.0; 2],
                dfu_dx: [0.0; 2],
                dfu_dy: [0.0; 2],
            };
            let close_line = eval_material(&ctx, &frag, fu, tc_line, 0, 0.0, 4.0);
            let close_flat = eval_material(&ctx, &frag, fu, tc_flat, 0, 0.0, 4.0);
            let close_contrast = (close_flat.alb[0] - close_line.alb[0]).abs();
            assert!(
                close_contrast > 0.05,
                "{name}: expected sharp close-up contrast, got {close_contrast}"
            );

            let far_line = eval_material(&ctx, &frag, fu, tc_line, 0, 0.0, 80.0);
            let far_flat = eval_material(&ctx, &frag, fu, tc_flat, 0, 0.0, 80.0);
            let far_contrast = (far_flat.alb[0] - far_line.alb[0]).abs();
            assert!(
                far_contrast < close_contrast * 0.25,
                "{name}: expected Nyquist AA contrast collapse at grazing, close={close_contrast} far={far_contrast}"
            );
        }

        // Verify SIMD vs scalar parity at steep grazing angle (dist ~ 18m on floor/ceiling/wall).
        let level = Level::new();
        type GrazingCase = ([u8; 4], [f32; 3], [f32; 3], [f32; 3]);
        let grazing_cases: &[GrazingCase] = &[
            (
                [mat::CEIL, 0, 0, 0],
                [0.0, -1.0, 0.0],
                [1.0, 3.2, 18.0],
                [0.08, 0.0, 0.04],
            ),
            (
                [mat::TACT, 0, 0, 0],
                [0.0, 1.0, 0.0],
                [1.0, 0.01, 18.0],
                [0.08, 0.0, 0.04],
            ),
            (
                [mat::WALL, 1, 0, 0],
                [1.0, 0.0, 0.0],
                [2.0, 1.15, 18.0],
                [0.0, 0.02, 0.08],
            ),
            (
                [mat::FLOOR, 0, 0, 0],
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 18.0],
                [0.08, 0.0, 0.04],
            ),
        ];

        for &(mat_v, nrm, p0, dp) in grazing_cases {
            let inv_w0 = 0.06_f32;
            let d_inv_w = 0.0004_f32;
            let pos_w0 = [p0[0] * inv_w0, p0[1] * inv_w0, p0[2] * inv_w0];
            let d_pos_w = [
                dp[0] * inv_w0 + p0[0] * d_inv_w,
                dp[1] * inv_w0 + p0[1] * d_inv_w,
                dp[2] * inv_w0 + p0[2] * d_inv_w,
            ];

            #[allow(clippy::too_many_arguments)]
            fn run_span<S: Simd>(
                simd: S,
                ctx: &SceneCtx,
                inv_w0: f32,
                d_inv_w: f32,
                pos_w0: [f32; 3],
                d_pos_w: [f32; 3],
                nrm: [f32; 3],
                mat_v: [u8; 4],
                out: &mut [[f32; 3]],
            ) -> (usize, bool) {
                let n = S::f32s::LEN;
                let ok = shade_span_simd(
                    simd,
                    ctx,
                    64,
                    80,
                    inv_w0,
                    d_inv_w,
                    pos_w0,
                    d_pos_w,
                    nrm,
                    mat_v,
                    0,
                    0.0,
                    &mut out[..n],
                );
                (n, ok)
            }

            let mut simd_out = [[0.0f32; 3]; 16];
            let (lanes, ran) = dispatch!(level, simd => {
                run_span(simd, &ctx, inv_w0, d_inv_w, pos_w0, d_pos_w, nrm, mat_v, &mut simd_out)
            });
            assert!(ran, "SIMD span fell back on grazing mat={mat_v:?}");
            let mut max_diff = 0.0f32;
            for (lane, simd_px) in simd_out.iter().enumerate().take(lanes) {
                let iw = inv_w0 + lane as f32 * d_inv_w;
                let pw = iw.recip();
                let pos = [
                    (pos_w0[0] + lane as f32 * d_pos_w[0]) * pw,
                    (pos_w0[1] + lane as f32 * d_pos_w[1]) * pw,
                    (pos_w0[2] + lane as f32 * d_pos_w[2]) * pw,
                ];
                let frag = FragIn {
                    sx: 64 + lane as i32,
                    sy: 80,
                    pos,
                    nrm,
                    nrm_unit: true,
                    nrm_w: 0.0,
                    flat_skin_id: 0,
                    flat_skin_mix: 0.0,
                    uv: [0.0; 2],
                    fuv: [0.0; 2],
                    mat: mat_v,
                    duv_dx: [0.0; 2],
                    duv_dy: [0.0; 2],
                    dfu_dx: [0.0; 2],
                    dfu_dy: [0.0; 2],
                };
                let scalar = shade_scene(&ctx, &frag, None).expect("opaque grazing shade");
                for c in 0..3 {
                    max_diff = max_diff.max((simd_px[c] - scalar[c]).abs());
                }
            }
            assert!(
                max_diff <= 1e-3,
                "Grazing Nyquist AA SIMD/scalar mismatch on mat={mat_v:?}: max_diff={max_diff}"
            );
        }
    }

    #[test]
    fn water_dry_vertex_is_minus_1_2_and_shade_discards_non_positive_front() {
        let water = [10.0, 20.0, 5.0, 1.8];
        let (dry_h, _dry_n, dry_front) = water_height_and_normal(18.0, 20.0, 1.0, water, 1.0);
        assert!(
            (dry_h - (-1.2)).abs() < 1e-6,
            "dry vertex height must be -1.2, got {dry_h}"
        );
        assert!(
            (dry_front - (-3.0)).abs() < 1e-5,
            "dry vertex must preserve signed negative front, got {dry_front}"
        );

        let (edge_h, _edge_n, edge_front) = water_height_and_normal(15.0, 20.0, 1.0, water, 1.0);
        assert!((edge_h - (-1.2)).abs() < 1e-6);
        assert!(edge_front <= 1e-6);

        let (wet_h, _wet_n, wet_front) = water_height_and_normal(12.0, 20.0, 1.0, water, 1.0);
        assert!(wet_h > 0.0, "wet vertex height should be positive: {wet_h}");
        assert!((wet_front - 3.0).abs() < 1e-5);

        let atlas = Atlas::build();
        let covers = CoverBank::new(11);
        let grid = LightGrid::new();
        let poster_slots = [[-1.0, -1.0, -99.0, 0.0]; 64];
        let ctx = SceneCtx {
            light_grid: &grid,
            atlas: &atlas,
            covers: &covers,
            poster_slots: &poster_slots,
            mirror_buf: None,
            mirror_w: 0,
            mirror_h: 0,
            inv_w: 1.0 / 320.0,
            inv_h: 1.0 / 180.0,
            eye: [12.0, 1.55, 20.0],
            time: 1.0,
            wtime: 1.0,
            sign: 1.0,
            emer: 1.0,
            poster_glow: 0.5,
            flash: 0.0,
            fog: [0.02, 0.03, 0.04],
            hue: [0.4, 0.7, 1.0],
            water,
            bore: 1.0,
            rain: [0.0, 0.0],
            mirror_pass: false,
            refl_on: false,
        };

        assert!(
            shade_water(&ctx, 10, 10, [18.0, -1.2, 20.0], [0.0, 1.0, 0.0], -3.0).is_none(),
            "negative v_front must be discarded"
        );
        assert!(
            shade_water(&ctx, 10, 10, [15.0, -1.2, 20.0], [0.0, 1.0, 0.0], 0.0).is_none(),
            "zero v_front must be discarded"
        );
        let wet_rgba = shade_water(&ctx, 10, 10, [12.0, wet_h, 20.0], [0.0, 1.0, 0.0], 3.0)
            .expect("positive v_front must shade");
        assert!(wet_rgba[3] > 0.0 && wet_rgba[3] <= 1.0);
    }

    #[test]
    fn otherworld_cell_boundary_wall_scalar_matches_simd() {
        use fearless_simd::{Level, dispatch};

        let atlas = Atlas::build();
        let covers = CoverBank::new(11);
        let mut world = World::new(42, &atlas, 0);
        world.stat.fill([0.0; 4]);

        // Carve only cell (2, 2) covering x in [8, 12), z in [8, 12).
        // Neighbor cells (3, 2) and (2, 3) remain uncarved with ceil == 0.0.
        world.stat[stat_idx(2, 2, 0)] = [15.0, 0.0, 0.0, 3.2];
        world.stat[stat_idx(2, 2, 1)] = [0.6, 0.6, 1.4, 1.4];
        world.stat[stat_idx(2, 2, 2)] = [2.0, 1.0, 2.0, 3.0];
        world.stat[stat_idx(2, 2, 3)] = [2.0, 0.85, 2.0, 0.85];

        let mut dyn_lights = vec![[0.0; 4]; WIN * WIN];
        dyn_lights[stat_idx(2, 2, 0)] = [0.85, 0.82, 0.78, 0.65];

        let mut grid = LightGrid::new();
        grid.build(&world, &dyn_lights, 0.0, 0.0);
        assert!((grid.cell(2, 2).ceil - 3.2).abs() < 1e-5);
        assert_eq!(grid.cell(3, 2).ceil, 0.0);
        assert_eq!(grid.cell(2, 3).ceil, 0.0);

        let poster_slots = [[-1.0, -1.0, -99.0, 0.0]; 64];
        let ctx = SceneCtx {
            light_grid: &grid,
            atlas: &atlas,
            covers: &covers,
            poster_slots: &poster_slots,
            mirror_buf: None,
            mirror_w: 1,
            mirror_h: 1,
            inv_w: 1.0 / 480.0,
            inv_h: 1.0 / 270.0,
            eye: [10.0, 1.6, 10.0],
            time: 0.0,
            wtime: 0.0,
            sign: 1.0,
            emer: 0.5,
            poster_glow: 0.6,
            flash: 0.2,
            fog: [0.012, 0.016, 0.018],
            hue: [1.0, 0.13, 0.1],
            water: [0.0; 4],
            bore: 0.0,
            rain: [0.0; 2],
            mirror_pass: false,
            refl_on: false,
        };

        let level = Level::new();
        let mat_v = [mat::WALL, 1, 0, 0];
        type FaceCase = (&'static str, [f32; 3], [f32; 3], [f32; 3]);
        let cases: &[FaceCase] = &[
            (
                "+X exact",
                [-1.0, 0.0, 0.0],
                [12.0, 1.6, 9.2],
                [0.0, 0.0, 0.05],
            ),
            (
                "+X +1e-6 ULP",
                [-1.0, 0.0, 0.0],
                [12.0 + 1e-6, 1.6, 9.2],
                [0.0, 0.0, 0.05],
            ),
            (
                "+Z exact",
                [0.0, 0.0, -1.0],
                [9.2, 1.6, 12.0],
                [0.05, 0.0, 0.0],
            ),
            (
                "+Z +1e-6 ULP",
                [0.0, 0.0, -1.0],
                [9.2, 1.6, 12.0 + 1e-6],
                [0.05, 0.0, 0.0],
            ),
        ];

        for &(label, nrm, p0, dp) in cases {
            let inv_w0 = 0.25_f32;
            let d_inv_w = 0.0_f32;
            let pos_w0 = [p0[0] * inv_w0, p0[1] * inv_w0, p0[2] * inv_w0];
            let d_pos_w = [dp[0] * inv_w0, dp[1] * inv_w0, dp[2] * inv_w0];

            #[allow(clippy::too_many_arguments)]
            fn run_span<S: Simd>(
                simd: S,
                ctx: &SceneCtx,
                inv_w0: f32,
                d_inv_w: f32,
                pos_w0: [f32; 3],
                d_pos_w: [f32; 3],
                nrm: [f32; 3],
                mat_v: [u8; 4],
                out: &mut [[f32; 3]],
            ) -> (usize, bool) {
                let n = S::f32s::LEN;
                let ok = shade_span_simd(
                    simd,
                    ctx,
                    64,
                    80,
                    inv_w0,
                    d_inv_w,
                    pos_w0,
                    d_pos_w,
                    nrm,
                    mat_v,
                    3,
                    1.0,
                    &mut out[..n],
                );
                (n, ok)
            }

            let mut simd_out = [[0.0f32; 3]; 16];
            let (lanes, ran) = dispatch!(level, simd => {
                run_span(simd, &ctx, inv_w0, d_inv_w, pos_w0, d_pos_w, nrm, mat_v, &mut simd_out)
            });
            assert!(
                ran,
                "SIMD span fell back on otherworld boundary wall {label}"
            );

            let mut max_diff = 0.0f32;
            let mut max_luma = 0.0f32;
            for (lane, simd_px) in simd_out.iter().enumerate().take(lanes) {
                let pos = [
                    p0[0] + lane as f32 * dp[0],
                    p0[1] + lane as f32 * dp[1],
                    p0[2] + lane as f32 * dp[2],
                ];
                let frag = FragIn {
                    sx: 64 + lane as i32,
                    sy: 80,
                    pos,
                    nrm,
                    nrm_unit: true,
                    nrm_w: 0.0,
                    flat_skin_id: 3,
                    flat_skin_mix: 1.0,
                    uv: [0.0; 2],
                    fuv: [0.0; 2],
                    mat: mat_v,
                    duv_dx: [0.0; 2],
                    duv_dy: [0.0; 2],
                    dfu_dx: [0.0; 2],
                    dfu_dy: [0.0; 2],
                };
                let scalar = shade_scene(&ctx, &frag, None).expect("opaque wall shade");
                for c in 0..3 {
                    max_diff = max_diff.max((simd_px[c] - scalar[c]).abs());
                }
                let luma = dot3(scalar, [0.3, 0.5, 0.2]);
                max_luma = max_luma.max(luma);
            }
            assert!(
                max_diff <= 1e-3,
                "Otherworld boundary wall {label} SIMD/scalar mismatch: max_diff={max_diff}"
            );
            assert!(
                max_luma > 0.02,
                "Otherworld boundary wall {label} collapsed to INK black: max_luma={max_luma}"
            );
        }
    }
}
