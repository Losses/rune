//! Meadow native OpenGL scene pipeline.

use std::collections::{HashMap, HashSet};
use std::f32::consts::{FRAC_1_SQRT_2, PI};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use anyhow::Result;
use visualizer::DeviceTier;
use visualizer::meadow::trees::{CHUNK, ChunkMesh, Forest};
use visualizer::meadow::world::{Terrain, WRAP, Zones};

use crate::meadow_gl::{
    COMMON_UBO_FLOATS, ChunkGpuBuffers, MeadowGl, PROG_BLOB_FAR, PROG_BLOB_FAR_T0, PROG_BLOB_NEAR,
    PROG_BLUR, PROG_BRIGHT, PROG_FLOWER_BAKE, PROG_FLOWER_FAR_T0, PROG_GRASS_CARD_BAKE,
    PROG_GRASS_CARD_T0, PROG_GRASS_NEAR_BAKE, PROG_GROUND, PROG_GROUND_T0, PROG_HM, PROG_PART,
    PROG_POST, PROG_RAYS, PROG_SHADOW, PROG_SKY, PROG_SKY_T0, PROG_TREE, PROG_TREE_FADE,
    PROG_TREE_PROP, PROG_TREE_T0, StaticMeshId, UniformSlot, tu,
};
use crate::renderer::{RenderDestination, ScenePassContext};

pub(crate) const FOVY_RAD: f32 = 62.0 * PI / 180.0;
pub(crate) const NEAR_PLANE: f32 = 0.08;
pub(crate) const FAR_PLANE: f32 = 700.0;
const WRAP_CHUNKS: i32 = (WRAP / CHUNK) as i32;
const SHADOW_SIZE: f32 = 160.0;
const LOD_NEAR: f32 = 28.0;
const LOD_FAR: f32 = 38.0;
const CARD_BLADES: f32 = 20.0;

type ChunkBatchKey = ((i32, i32), i8);
type FarChunkBatchKey = ((i32, i32), i8, bool);

#[derive(Clone, Copy, Debug)]
pub(crate) struct CamMatrices {
    pub vp: [f32; 16],
    pub r: [f32; 3],
    pub u: [f32; 3],
    pub f: [f32; 3],
    pub tan_fov: [f32; 2],
    pub px_ang: f32,
}

fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-8 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [0.0, 0.0, 1.0]
    }
}

#[inline]
fn smoothstep_f32(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn ih_cpu(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline]
fn hf_cpu(x: u32) -> f32 {
    (ih_cpu(x) >> 8) as f32 / 16_777_216.0
}

#[inline]
fn h2_cpu(px: f32, pz: f32) -> f32 {
    let ix = (px.floor() as i32).wrapping_add(1_048_576) as u32;
    let iz = (pz.floor() as i32).wrapping_add(1_048_576) as u32;
    hf_cpu(ix.wrapping_mul(73_856_093) ^ iz.wrapping_mul(19_349_663) ^ 40_503)
}

#[inline]
fn sn_cpu(table: &[u8], px: f32, pz: f32) -> f32 {
    let tx = px - 0.5;
    let tz = pz - 0.5;
    let fx0 = tx.floor();
    let fz0 = tz.floor();
    let ux = tx - fx0;
    let uz = tz - fz0;
    let x0 = (fx0 as i32).rem_euclid(256) as usize;
    let z0 = (fz0 as i32).rem_euclid(256) as usize;
    let x1 = (x0 + 1) & 255;
    let z1 = (z0 + 1) & 255;
    let v00 = f32::from(table[z0 * 256 + x0]);
    let v10 = f32::from(table[z0 * 256 + x1]);
    let v01 = f32::from(table[z1 * 256 + x0]);
    let v11 = f32::from(table[z1 * 256 + x1]);
    let a = v00 + (v10 - v00) * ux;
    let b = v01 + (v11 - v01) * ux;
    (a + (b - a) * uz) * (1.0 / 255.0)
}

#[inline]
fn zw_cpu(z: f32, zone: [f32; 3]) -> [f32; 3] {
    let t1 = smoothstep_f32(zone[0] - zone[2], zone[0] + zone[2], z);
    let t2 = smoothstep_f32(zone[1] - zone[2], zone[1] + zone[2], z);
    [1.0 - t1, t1 * (1.0 - t2), t1 * t2]
}

#[inline]
fn flower_field_dens_cpu(wx: f32, wz: f32, z3: [f32; 3], themes: &[f32], table: &[u8]) -> f32 {
    let fl_y = themes[27 * 4 + 1] * z3[0]
        + themes[(28 + 27) * 4 + 1] * z3[1]
        + themes[(56 + 27) * 4 + 1] * z3[2];
    let fl_z = themes[27 * 4 + 2] * z3[0]
        + themes[(28 + 27) * 4 + 2] * z3[1]
        + themes[(56 + 27) * 4 + 2] * z3[2];
    let jtx = sn_cpu(table, wx * 0.0625, wz * 0.0625) - 0.5;
    let jtz = sn_cpu(table, wx * 0.0625 + 50.0, wz * 0.0625 + 20.0) - 0.5;
    let cpx = wx / 64.0 + jtx * 0.9;
    let cpz = wz / 64.0 + jtz * 0.9;
    let cidx = cpx.floor();
    let cidz = cpz.floor();
    let fx = cpx - cidx - 0.5;
    let fz = cpz - cidz - 0.5;
    let r1 = h2_cpu(cidx, cidz);
    let r4 = h2_cpu(cidx + 19.0, cidz + 3.0);
    let size = 0.18 + 0.2 * r4;
    let sea = if r1 <= fl_y * 0.38 + 0.01 {
        let d = fx.hypot(fz) + (sn_cpu(table, wx * 0.25, wz * 0.25) - 0.5) * 0.22;
        1.0 - smoothstep_f32(size * 0.55, size, d)
    } else {
        0.0
    };
    let scat = fl_z
        * 0.45
        * smoothstep_f32(0.6, 0.85, sn_cpu(table, wx * 0.125 + 9.0, wz * 0.125 + 9.0))
        * smoothstep_f32(0.45, 0.8, sn_cpu(table, wx * 0.5 + 21.0, wz * 0.5 + 21.0));
    (sea * (0.55 + 0.45 * sn_cpu(table, wx * 0.5, wz * 0.5))).max(scat)
}

#[allow(clippy::too_many_arguments)]
fn compact_grass_bake_items(
    cells: &[[f32; 2]],
    runs: &[(usize, i32, usize)],
    out: &mut Vec<[f32; 3]>,
    cell: f32,
    per: f32,
    g_mask: i32,
    gid: u32,
    cam_mod: [f32; 2],
    cam_y: f32,
    fw: [f32; 2],
    g_r: f32,
    r_min: f32,
    r_max: f32,
    r_fade: f32,
    den_x: f32,
    den_y: f32,
    items_per_cell: usize,
    terrain: &Terrain,
    hm_cache: &[f32],
    field_orig: [f32; 2],
    planes: &[[f32; 4]; 5],
) -> (usize, i32) {
    let start = out.len();
    let gid_mul = gid.wrapping_mul(0x9e37_79b9);
    let per_c = (cell * cell) / per;
    let max_items_f = items_per_cell as f32;
    let g_r_lim = g_r + 1e-3;
    let g_r_sq = g_r_lim * g_r_lim;
    let r_lo = (r_min - r_fade).max(0.0);
    let r_hi = r_max + 1e-3;
    let r_hi_sq = r_hi * r_hi;
    let max_dist_sq = g_r_sq.min(r_hi_sq);
    let (hx, hy) = if gid == 0 {
        (0.75f32, 1.8f32)
    } else {
        (2.0f32, 2.2f32)
    };
    let plane_neg_r: [f32; 5] = std::array::from_fn(|i| {
        let p = planes[i];
        -((p[0].abs() + p[2].abs()) * hx + p[1].abs() * hy)
    });
    for &(offset, count, k) in runs {
        if count <= 0 || k == 0 {
            continue;
        }
        for &[kx, kz] in &cells[offset..offset + count as usize] {
            let kxi = (kx + 0.5).floor() as i32;
            let kzi = (kz + 0.5).floor() as i32;
            let s = ((kxi & g_mask) as u32) | (((kzi & g_mask) as u32) << 13);
            let s31 = s.wrapping_mul(31);
            let kxi_f = kxi as f32;
            let kzi_f = kzi as f32;
            for bi in 0..k {
                let sb = s31
                    .wrapping_add(bi as u32)
                    .wrapping_mul(8)
                    .wrapping_add(gid_mul);
                let h0 = hf_cpu(sb.wrapping_add(1));
                let h1 = hf_cpu(sb.wrapping_add(2));
                let wx = (kxi_f + h0) * cell;
                let wz = (kzi_f + h1) * cell;
                let rx = wx - cam_mod[0];
                let rz = wz - cam_mod[1];
                let dist_sq = rx * rx + rz * rz;
                if dist_sq > max_dist_sq {
                    continue;
                }
                let dist = dist_sq.sqrt();
                if dist < r_lo {
                    continue;
                }
                let dot_f = rx * fw[0] + rz * fw[1];
                let min_dot = if dist > 14.0 { 0.2 * dist } else { -2.0 };
                if dot_f < min_dot - 1e-3 {
                    continue;
                }
                let wr = smoothstep_f32(r_min - r_fade, r_min, dist)
                    * (1.0 - smoothstep_f32(r_max - r_fade, r_max, dist));
                let want_full = 88.0 / (1.0 + dist_sq * (1.0 / 115.0));
                let ed = 1.0 - smoothstep_f32(0.55, 0.9, dot_f / dist.max(0.01));
                let want =
                    want_full * den_x * (1.0 - den_y * ed * if dist >= 3.0 { 1.0 } else { 0.0 });
                let n_c = (wr * want * per_c).min(max_items_f);
                let h2 = hf_cpu(sb.wrapping_add(3));
                if n_c - (bi as f32) - h2 <= -1e-3 {
                    continue;
                }
                let ry = fast_height_bilinear(terrain, hm_cache, field_orig, wx, wz) + 0.4 - cam_y;
                let mut vis = true;
                for i in 0..5 {
                    let p = planes[i];
                    if p[0] * rx + p[1] * ry + p[2] * rz + p[3] < plane_neg_r[i] {
                        vis = false;
                        break;
                    }
                }
                if !vis {
                    continue;
                }
                out.push([bi as f32, kx, kz]);
            }
        }
    }
    (start, (out.len() - start) as i32)
}

#[allow(clippy::too_many_arguments)]
fn compact_flower_bake_items(
    cells: &[[f32; 2]],
    offset: usize,
    count: i32,
    out: &mut Vec<[f32; 3]>,
    fl_cell: f32,
    fl_mask: i32,
    fl_per: usize,
    fl_r: f32,
    near: bool,
    cam_mod: [f32; 2],
    cam_y: f32,
    fw: [f32; 2],
    zone: [f32; 3],
    wave_t: f32,
    themes: &[f32],
    terrain: &Terrain,
    hm_cache: &[f32],
    field_orig: [f32; 2],
    planes: &[[f32; 4]; 5],
) -> (usize, i32) {
    let start = out.len();
    if count <= 0 || fl_per == 0 {
        return (start, 0);
    }
    let fl_per_f = fl_per as f32;
    let cell_area_10 = 10.0 * fl_cell * fl_cell;
    let fl_r_lim = fl_r + 1e-3;
    let max_r = if near { fl_r_lim.min(9.502) } else { fl_r_lim };
    let max_r_sq = max_r * max_r;
    let min_r_sq = if near { 0.0f32 } else { 7.498 * 7.498 };
    let wave_env = if wave_t >= 0.0 {
        ((24.0 - wave_t) / 11.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let wave_r = wave_t * 11.0;
    let plane_neg_r: [f32; 5] = std::array::from_fn(|i| {
        let p = planes[i];
        -((p[0].abs() + p[2].abs()) * 1.1 + p[1].abs() * 2.0)
    });
    let table = &terrain.table[..];
    for &[kx, kz] in &cells[offset..offset + count as usize] {
        let kxi = (kx + 0.5).floor() as i32;
        let kzi = (kz + 0.5).floor() as i32;
        let s = ((kxi & fl_mask) as u32) | (((kzi & fl_mask) as u32) << 13);
        let s29 = s.wrapping_mul(29);
        let kxi_f = kxi as f32;
        let kzi_f = kzi as f32;
        for bi in 0..fl_per {
            let sb = s29
                .wrapping_add(bi as u32)
                .wrapping_mul(8)
                .wrapping_add(0x51_ed27);
            let h0 = hf_cpu(sb.wrapping_add(1));
            let h1 = hf_cpu(sb.wrapping_add(2));
            let wx = (kxi_f + h0) * fl_cell;
            let wz = (kzi_f + h1) * fl_cell;
            let rx = wx - cam_mod[0];
            let rz = wz - cam_mod[1];
            let dist_sq = rx * rx + rz * rz;
            if dist_sq > max_r_sq || dist_sq < min_r_sq {
                continue;
            }
            let dist = dist_sq.sqrt();
            let dot_f = rx * fw[0] + rz * fw[1];
            let min_dot = if dist > 14.0 { 0.2 * dist } else { -2.0 };
            if dot_f < min_dot - 1e-3 {
                continue;
            }
            let hby = hf_cpu(sb.wrapping_add(6));
            let swd = 7.5 + 2.0 * hby;
            if near {
                if dist > swd + 1e-3 {
                    continue;
                }
            } else if dist <= swd - 1e-3 {
                continue;
            }
            let dist_fade = 1.0 - smoothstep_f32(fl_r * 0.7, fl_r, dist);
            let h2 = hf_cpu(sb.wrapping_add(3));
            let need = h2 * fl_per_f;
            if need >= dist_fade * cell_area_10 + 0.15 {
                continue;
            }
            let z3 = zw_cpu(rz, zone);
            let ff_x = flower_field_dens_cpu(wx, wz, z3, themes, table);
            let wv = if wave_env > 0.0 {
                (1.0 - smoothstep_f32(wave_r - 3.0, wave_r + 3.0, dist)) * wave_env
            } else {
                0.0
            };
            let dens = (ff_x + wv * 0.6).clamp(0.0, 1.0) * dist_fade;
            let have = dens * cell_area_10;
            if need >= have + 0.15 {
                continue;
            }
            let ry = fast_height_bilinear(terrain, hm_cache, field_orig, wx, wz) + 0.5 - cam_y;
            let mut vis = true;
            for i in 0..5 {
                let p = planes[i];
                if p[0] * rx + p[1] * ry + p[2] * rz + p[3] < plane_neg_r[i] {
                    vis = false;
                    break;
                }
            }
            if !vis {
                continue;
            }
            out.push([bi as f32, kx, kz]);
        }
    }
    (start, (out.len() - start) as i32)
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn grass_cell_max_items(
    kx: f32,
    kz: f32,
    cell: f32,
    per: f32,
    cam_mod: [f32; 2],
    g_r: f32,
    r_min: f32,
    r_max: f32,
    r_fade: f32,
    den_x: f32,
    items_per_cell: usize,
) -> usize {
    let dx = (kx + 0.5) * cell - cam_mod[0];
    let dz = (kz + 0.5) * cell - cam_mod[1];
    let d_ctr = dx.hypot(dz);
    let half_diag = cell * FRAC_1_SQRT_2;
    let d_min = (d_ctr - half_diag).max(0.0);
    if d_min > g_r {
        return 0;
    }
    let d_max = d_ctr + half_diag;
    let wr_in = smoothstep_f32(r_min - r_fade, r_min, d_max);
    let wr_out = 1.0 - smoothstep_f32(r_max - r_fade, r_max, d_min);
    let wr_max = wr_in * wr_out;
    if wr_max <= 0.0 {
        return 0;
    }
    let want_full_max = 88.0 / (1.0 + (d_min * d_min) / 115.0);
    let per_c = (cell * cell) / per;
    let n_c_max = (wr_max * want_full_max * den_x * per_c).min(items_per_cell as f32);
    if n_c_max <= 0.0 {
        0
    } else {
        (n_c_max.ceil() as usize).min(items_per_cell)
    }
}

/// Buckets `cells[start..]` in-place by exact conservative max item count (`1..=max_items`),
/// dropping cells with 0 live items, reusing caller-owned `buckets` scratch, and returns
/// contiguous `(offset, count, k)` runs.
#[allow(clippy::too_many_arguments)]
fn bucket_grass_cells(
    cells: &mut Vec<[f32; 2]>,
    buckets: &mut [Vec<[f32; 2]>; 17],
    start: usize,
    cell: f32,
    per: f32,
    cam_mod: [f32; 2],
    g_r: f32,
    r_min: f32,
    r_max: f32,
    r_fade: f32,
    den_x: f32,
    items_per_cell: usize,
) -> Vec<(usize, i32, usize)> {
    let slice = &cells[start..];
    if slice.is_empty() || items_per_cell == 0 {
        return Vec::new();
    }
    let max_k = items_per_cell.min(16);
    for b in &mut buckets[1..=max_k] {
        b.clear();
    }
    for &[kx, kz] in slice {
        let k = grass_cell_max_items(
            kx,
            kz,
            cell,
            per,
            cam_mod,
            g_r,
            r_min,
            r_max,
            r_fade,
            den_x,
            items_per_cell,
        );
        if k > 0 {
            buckets[k.min(max_k)].push([kx, kz]);
        }
    }
    cells.truncate(start);
    let mut runs = Vec::with_capacity(max_k);
    // Emit high-k (nearest) buckets first for front-to-back Early-Z
    for k in (1..=max_k).rev() {
        let b = &buckets[k];
        if !b.is_empty() {
            let off = cells.len();
            cells.extend_from_slice(b);
            runs.push((off, b.len() as i32, k));
        }
    }
    runs
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn mul_mat4(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = a[row] * b[col * 4]
                + a[4 + row] * b[col * 4 + 1]
                + a[8 + row] * b[col * 4 + 2]
                + a[12 + row] * b[col * 4 + 3];
        }
    }
    out
}

pub(crate) fn matrices(cam_f: [f32; 3], aspect: f32, art_h: u32) -> CamMatrices {
    let f = norm3(cam_f);
    let r = norm3(cross3(f, [0.0, 1.0, 0.0]));
    let u = cross3(r, f);

    let view = [
        r[0], u[0], -f[0], 0.0, r[1], u[1], -f[1], 0.0, r[2], u[2], -f[2], 0.0, 0.0, 0.0, 0.0, 1.0,
    ];

    let half_tan = (FOVY_RAD * 0.5).tan();
    let fy = 1.0 / half_tan;
    let fx = fy / aspect.max(0.1);
    let nf = 1.0 / (NEAR_PLANE - FAR_PLANE);
    let proj = [
        fx,
        0.0,
        0.0,
        0.0,
        0.0,
        fy,
        0.0,
        0.0,
        0.0,
        0.0,
        (FAR_PLANE + NEAR_PLANE) * nf,
        -1.0,
        0.0,
        0.0,
        (2.0 * FAR_PLANE * NEAR_PLANE) * nf,
        0.0,
    ];

    let vp = mul_mat4(&proj, &view);
    let tan_fov = [half_tan * aspect.max(0.1), half_tan];
    let px_ang = (2.0 * half_tan) / art_h.max(1) as f32;

    CamMatrices {
        vp,
        r,
        u,
        f,
        tan_fov,
        px_ang,
    }
}

pub(crate) fn frustum_planes(vp: &[f32; 16]) -> [[f32; 4]; 5] {
    let raw = [
        [
            vp[3] + vp[0],
            vp[7] + vp[4],
            vp[11] + vp[8],
            vp[15] + vp[12],
        ],
        [
            vp[3] - vp[0],
            vp[7] - vp[4],
            vp[11] - vp[8],
            vp[15] - vp[12],
        ],
        [
            vp[3] + vp[1],
            vp[7] + vp[5],
            vp[11] + vp[9],
            vp[15] + vp[13],
        ],
        [
            vp[3] - vp[1],
            vp[7] - vp[5],
            vp[11] - vp[9],
            vp[15] - vp[13],
        ],
        [
            vp[3] + vp[2],
            vp[7] + vp[6],
            vp[11] + vp[10],
            vp[15] + vp[14],
        ],
    ];
    let mut out = [[0.0f32; 4]; 5];
    for (i, p) in raw.iter().enumerate() {
        let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        if len > 1e-12 {
            let inv = 1.0 / len;
            out[i] = [p[0] * inv, p[1] * inv, p[2] * inv, p[3] * inv];
        }
    }
    out
}

#[inline]
pub(crate) fn in_planes(planes: &[[f32; 4]; 5], x: f32, y: f32, z: f32, r: f32) -> bool {
    for p in planes {
        if p[0] * x + p[1] * y + p[2] * z + p[3] < -r {
            return false;
        }
    }
    true
}

const FIELD_DIM: usize = 32;
const FIELD_STEP: f32 = 8.0;

fn bake_height_cache(terrain: &Terrain, field_orig: [f32; 2], hm_out: &mut [f32]) {
    if hm_out.len() < FIELD_DIM * FIELD_DIM {
        return;
    }
    for iz in 0..FIELD_DIM {
        let wz = field_orig[1] + (iz as f32 + 0.5) * FIELD_STEP;
        let hm_row = &mut hm_out[iz * FIELD_DIM..(iz + 1) * FIELD_DIM];
        for (ix, dst_hm) in hm_row.iter_mut().enumerate() {
            let wx = field_orig[0] + (ix as f32 + 0.5) * FIELD_STEP;
            *dst_hm = terrain.height(wx, wz);
        }
    }
}

#[inline]
fn fast_height_bilinear(
    terrain: &Terrain,
    hm_cache: &[f32],
    field_orig: [f32; 2],
    wx: f32,
    wz: f32,
) -> f32 {
    if hm_cache.len() >= FIELD_DIM * FIELD_DIM {
        let fx = (wx - field_orig[0]) * (1.0 / FIELD_STEP) - 0.5;
        let fz = (wz - field_orig[1]) * (1.0 / FIELD_STEP) - 0.5;
        let ix = fx.floor() as i32;
        let iz = fz.floor() as i32;
        if ix >= 0 && ix < (FIELD_DIM as i32 - 1) && iz >= 0 && iz < (FIELD_DIM as i32 - 1) {
            let tx = fx - ix as f32;
            let tz = fz - iz as f32;
            let row0 = iz as usize * FIELD_DIM + ix as usize;
            let row1 = row0 + FIELD_DIM;
            let h00 = hm_cache[row0];
            let h10 = hm_cache[row0 + 1];
            let h01 = hm_cache[row1];
            let h11 = hm_cache[row1 + 1];
            let h0 = h00 + (h10 - h00) * tx;
            let h1 = h01 + (h11 - h01) * tx;
            return h0 + (h1 - h0) * tz;
        }
    }
    terrain.height(wx, wz)
}

#[inline]
fn fast_height(terrain: &Terrain, hm_cache: &[f32], field_orig: [f32; 2], wx: f32, wz: f32) -> f32 {
    if hm_cache.len() >= FIELD_DIM * FIELD_DIM {
        let fx = (wx - field_orig[0]) * (1.0 / FIELD_STEP) - 0.5;
        let fz = (wz - field_orig[1]) * (1.0 / FIELD_STEP) - 0.5;
        let ix = fx.round() as i32;
        let iz = fz.round() as i32;
        if (0..FIELD_DIM as i32).contains(&ix) && (0..FIELD_DIM as i32).contains(&iz) {
            return hm_cache[iz as usize * FIELD_DIM + ix as usize];
        }
    }
    terrain.height(wx, wz)
}

/// Collect compact visible `(kx, kz)` cells using an 8x8 tile fast-reject
/// followed by per-cell conservative ring + 5-plane 3D frustum culling.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_visible_cells(
    base_x: i32,
    base_z: i32,
    g: i32,
    cell: f32,
    cam_mod: [f32; 2],
    cam_y: f32,
    r_min: f32,
    r_max: f32,
    h_max: f32,
    terrain: &Terrain,
    hm_cache: &[f32],
    field_orig: [f32; 2],
    planes: &[[f32; 4]; 5],
    out: &mut Vec<[f32; 2]>,
) {
    out.clear();
    collect_visible_cells_append(
        base_x, base_z, g, cell, cam_mod, cam_y, r_min, r_max, h_max, terrain, hm_cache,
        field_orig, planes, out,
    );
}

#[allow(clippy::too_many_arguments)]
fn collect_visible_cells_append(
    base_x: i32,
    base_z: i32,
    g: i32,
    cell: f32,
    cam_mod: [f32; 2],
    cam_y: f32,
    r_min: f32,
    r_max: f32,
    h_max: f32,
    terrain: &Terrain,
    hm_cache: &[f32],
    field_orig: [f32; 2],
    planes: &[[f32; 4]; 5],
    out: &mut Vec<[f32; 2]>,
) {
    if g <= 0 {
        return;
    }
    const T: i32 = 8;
    let nt = (g + T - 1) / T;
    let tw = T as f32 * cell;
    let hw = tw * 0.5;
    let half_h = h_max * 0.5;
    let tile_r = (hw * 1.42).hypot(hw * 0.6 + half_h + 7.0);
    let hc = cell * 0.5;
    let cell_r = (cell * 0.71).hypot(half_h + 3.5);
    let neg_cell_r = -cell_r;
    let r_min_sq = r_min * r_min;
    let r_max_sq = r_max * r_max;
    let inv_step = 1.0 / FIELD_STEP;
    let step_x = cell * inv_step;
    let y_bias = half_h - cam_y;

    let hm_ok = hm_cache.len() >= FIELD_DIM * FIELD_DIM;
    let dim_i = FIELD_DIM as i32;

    out.reserve(((g as usize * g as usize) / 4).min(4096));

    let base_x_f = base_x as f32;
    let base_z_f = base_z as f32;
    let mut tcz = base_z_f * cell + hw - cam_mod[1];

    for tz in 0..nt {
        let z0 = tz * T;
        let z_end = (z0 + T).min(g);
        let tcz_abs = tcz.abs();
        let tcz_near = (tcz_abs - hw).max(0.0);
        let tcz_far = tcz_abs + hw;
        let tcz_near_sq = tcz_near * tcz_near;
        let tcz_far_sq = tcz_far * tcz_far;

        let mut tcx = base_x_f * cell + hw - cam_mod[0];
        for tx in 0..nt {
            let tcx_abs = tcx.abs();
            let tcx_near = (tcx_abs - hw).max(0.0);
            let tcx_far = tcx_abs + hw;
            let t_near_sq = tcx_near * tcx_near + tcz_near_sq;
            let t_far_sq = tcx_far * tcx_far + tcz_far_sq;
            if t_near_sq > r_max_sq || t_far_sq < r_min_sq {
                tcx += tw;
                continue;
            }

            let t_wx = tcx + cam_mod[0];
            let t_wz = tcz + cam_mod[1];
            let t_gy = if hm_ok {
                let ix = ((t_wx - field_orig[0]) * inv_step) as i32;
                let iz = ((t_wz - field_orig[1]) * inv_step) as i32;
                if ix >= 0 && ix < dim_i && iz >= 0 && iz < dim_i {
                    hm_cache[iz as usize * FIELD_DIM + ix as usize]
                } else {
                    terrain.height(t_wx, t_wz)
                }
            } else {
                terrain.height(t_wx, t_wz)
            };
            let t_cy = t_gy + y_bias;

            let mut plane_mask: u8 = 0;
            let mut outside = false;
            for (pi, p) in planes.iter().enumerate() {
                let d = p[0] * tcx + p[1] * t_cy + p[2] * tcz + p[3];
                if d < -tile_r {
                    outside = true;
                    break;
                }
                if d <= tile_r {
                    plane_mask |= 1u8 << pi;
                }
            }
            if outside {
                tcx += tw;
                continue;
            }

            let x0 = tx * T;
            let x_end = (x0 + T).min(g);
            let ring_inside = t_near_sq >= r_min_sq && t_far_sq <= r_max_sq;

            if plane_mask == 0 && ring_inside {
                for iz in z0..z_end {
                    let kz = (base_z + iz) as f32;
                    let mut kx_f = (base_x + x0) as f32;
                    for _ in x0..x_end {
                        out.push([kx_f, kz]);
                        kx_f += 1.0;
                    }
                }
                tcx += tw;
                continue;
            }

            if plane_mask == 0 {
                let mut cz = ((base_z + z0) as f32 + 0.5) * cell - cam_mod[1];
                let mut kz_f = (base_z + z0) as f32;
                let cx_start = ((base_x + x0) as f32 + 0.5) * cell - cam_mod[0];
                let kx_start = (base_x + x0) as f32;
                for _ in z0..z_end {
                    let cz_abs = cz.abs();
                    let cz_near = (cz_abs - hc).max(0.0);
                    let cz_far = cz_abs + hc;
                    let cz_near_sq = cz_near * cz_near;
                    let cz_far_sq = cz_far * cz_far;
                    let mut cx = cx_start;
                    let mut kx_f = kx_start;
                    for _ in x0..x_end {
                        let cx_abs = cx.abs();
                        let cx_near = (cx_abs - hc).max(0.0);
                        let cx_far = cx_abs + hc;
                        if cx_near * cx_near + cz_near_sq <= r_max_sq
                            && cx_far * cx_far + cz_far_sq >= r_min_sq
                        {
                            out.push([kx_f, kz_f]);
                        }
                        cx += cell;
                        kx_f += 1.0;
                    }
                    cz += cell;
                    kz_f += 1.0;
                }
                tcx += tw;
                continue;
            }

            // Collect only the active straddling planes for this boundary tile (typically 1-2).
            let mut active_planes = [[0.0f32; 4]; 5];
            let mut n_active = 0usize;
            for (pi, &p) in planes.iter().enumerate() {
                if (plane_mask & (1u8 << pi)) != 0 {
                    active_planes[n_active] = p;
                    n_active += 1;
                }
            }

            let wx_start = ((base_x + x0) as f32 + 0.5) * cell;
            let cx_start = wx_start - cam_mod[0];
            let fx_start = (wx_start - field_orig[0]) * inv_step;
            let fx_end = fx_start + (x_end - x0 - 1) as f32 * step_x;
            let tile_x_in_hm = hm_ok && fx_start >= 0.0 && (fx_end as i32) < dim_i;
            let kx_start = (base_x + x0) as f32;
            let mut wz = ((base_z + z0) as f32 + 0.5) * cell;
            let mut cz = wz - cam_mod[1];
            let mut kz_f = (base_z + z0) as f32;

            for _ in z0..z_end {
                let cz_abs = cz.abs();
                let cz_near = (cz_abs - hc).max(0.0);
                let cz_far = cz_abs + hc;
                let cz_near_sq = cz_near * cz_near;
                let cz_far_sq = cz_far * cz_far;
                let hm_row = if tile_x_in_hm {
                    let iz_hm = ((wz - field_orig[1]) * inv_step) as i32;
                    if iz_hm >= 0 && iz_hm < dim_i {
                        Some(
                            &hm_cache[iz_hm as usize * FIELD_DIM..(iz_hm as usize + 1) * FIELD_DIM],
                        )
                    } else {
                        None
                    }
                } else {
                    None
                };

                let mut p2_cz_p3 = [0.0f32; 5];
                for ai in 0..n_active {
                    let p = active_planes[ai];
                    p2_cz_p3[ai] = p[2] * cz + p[3];
                }

                let mut wx = wx_start;
                let mut cx = cx_start;
                let mut fx = fx_start;
                let mut kx_f = kx_start;
                for _ in x0..x_end {
                    if !ring_inside {
                        let cx_abs = cx.abs();
                        let cx_near = (cx_abs - hc).max(0.0);
                        let cx_far = cx_abs + hc;
                        if cx_near * cx_near + cz_near_sq > r_max_sq
                            || cx_far * cx_far + cz_far_sq < r_min_sq
                        {
                            wx += cell;
                            cx += cell;
                            fx += step_x;
                            kx_f += 1.0;
                            continue;
                        }
                    }
                    let gy = if let Some(row) = hm_row {
                        row[fx as usize]
                    } else {
                        fast_height(terrain, hm_cache, field_orig, wx, wz)
                    };
                    let cy = gy + y_bias;
                    let mut inside = true;
                    for ai in 0..n_active {
                        let p = active_planes[ai];
                        if p[0] * cx + p[1] * cy + p2_cz_p3[ai] < neg_cell_r {
                            inside = false;
                            break;
                        }
                    }
                    if inside {
                        out.push([kx_f, kz_f]);
                    }
                    wx += cell;
                    cx += cell;
                    fx += step_x;
                    kx_f += 1.0;
                }
                wz += cell;
                cz += cell;
                kz_f += 1.0;
            }
            tcx += tw;
        }
        tcz += tw;
    }
}

const MESH_STRIDE: usize = 15;
const BLOB_STRIDE: usize = 17;

struct ChunkGpu {
    #[allow(dead_code)]
    kx: i32,
    #[allow(dead_code)]
    kz: i32,
    ox: f32,
    oz: f32,
    ymin: f32,
    top: f32,
    born_t: f32,
    fade_out_t: Option<f32>,
    buffers: ChunkGpuBuffers,
    mv: Vec<f32>,
    mi: Vec<u32>,
    bv: Vec<f32>,
    bi: Vec<u32>,
    fv: Vec<f32>,
    fi: Vec<u32>,
}

#[inline]
fn chunk_wrap_sign(oz: f32, cam_z: f32) -> i8 {
    let dz = oz - cam_z;
    if dz > WRAP * 0.5 {
        -1
    } else if dz < -WRAP * 0.5 {
        1
    } else {
        0
    }
}

fn chunk_world_offset(ox: f32, oz: f32, cam_mod: [f32; 2], cam_y: f32) -> [f32; 3] {
    let mut dz = oz - cam_mod[1];
    if dz > WRAP * 0.5 {
        dz -= WRAP;
    } else if dz < -WRAP * 0.5 {
        dz += WRAP;
    }
    [ox - cam_mod[0], -cam_y, dz]
}

fn chunk_hide(c: &ChunkGpu, now: f32) -> Option<f32> {
    if let Some(out_t) = c.fade_out_t {
        let p = (now - out_t) / 1.8;
        if p >= 1.0 {
            None
        } else {
            Some(-p.clamp(0.0, 1.0))
        }
    } else {
        let p = (now - c.born_t) / 1.2;
        if p >= 1.0 {
            Some(0.0)
        } else {
            Some(1.0 - p.clamp(0.0, 1.0))
        }
    }
}

struct ChunkJob {
    generation: u64,
    kx: i32,
    kz: i32,
    now_ms: f64,
    lite: bool,
    forest: Arc<Forest>,
    terrain: Arc<Terrain>,
    zones: Arc<Zones>,
}

/// Per-frame draw counters recorded by `MeadowScene`.
#[derive(Clone, Copy, Debug, Default)]
pub struct MeadowDrawStats {
    pub total_chunks: usize,
    pub visible_chunks: usize,
    pub pending_chunks: usize,
    pub grass_tile_runs: usize,
    pub grass_instances: i64,
    pub grass_ring_instances: [i64; 3],
    pub flower_tile_runs: usize,
    pub flower_instances: i64,
    pub flower_pass_instances: [i64; 2],
    pub particle_passes: usize,
    pub shadow_rendered: bool,
}

pub(crate) struct MeadowScene {
    gl: MeadowGl,
    seed: u32,
    noise_uploaded: bool,
    hm_orig: [f32; 2],
    hm_dirty: bool,
    hm_cache_dirty: bool,
    field_hm: Vec<f32>,
    cell_scratch: Vec<[f32; 2]>,
    bake_items_scratch: Vec<[f32; 3]>,
    vis_chunks_scratch: Vec<(f32, (i32, i32), f32)>,
    sh_chunks_scratch: Vec<((i32, i32), f32)>,
    sh_chunk_keys_scratch: Vec<(i32, i32)>,
    last_sh_chunk_keys: Vec<(i32, i32)>,
    old_vis_scratch: Vec<(f32, usize, f32)>,
    grass_buckets_scratch: [Vec<[f32; 2]>; 17],
    tree_batch_keys: Vec<ChunkBatchKey>,
    tree_batch_gen: u64,
    tree_batch_wood_count: i32,
    tree_batch_prop_count: i32,
    blob_far_batch_keys: Vec<FarChunkBatchKey>,
    blob_far_batch_gen: u64,
    batch_keys_scratch: Vec<ChunkBatchKey>,
    batch_far_keys_scratch: Vec<FarChunkBatchKey>,
    batch_verts_scratch: Vec<f32>,
    batch_indices_scratch: Vec<u32>,
    batch_prop_indices_scratch: Vec<u32>,
    themes_uploaded: bool,
    last_themes: Vec<f32>,
    blended_themes: Vec<f32>,
    last_trans_g: f32,
    last_chunk_grid: Option<(i32, i32, i32)>,
    last_is_t0: Option<bool>,
    chunks_gen: u64,
    build_gen: u64,
    sh_dirty: bool,
    last_sh_origin: [f32; 2],
    last_sh_sun: [f32; 3],
    last_sh_strength: f32,
    last_sh_chunks_gen: u64,
    last_sh_size: u32,
    world_lock: i32,
    refresh_chunks_seq: f32,
    was_trans_active: bool,
    terrain: Arc<Terrain>,
    zones: Arc<Zones>,
    forest: Arc<Forest>,
    chunks: HashMap<(i32, i32), ChunkGpu>,
    old_chunks: Vec<ChunkGpu>,
    deferred_deletes: [Vec<ChunkGpuBuffers>; 3],
    delete_ring_idx: usize,
    pending_keys: HashSet<(i32, i32)>,
    rx: Receiver<(u64, ChunkMesh)>,
    tx_job: Option<Sender<ChunkJob>>,
    workers: Vec<JoinHandle<()>>,
    last_stats: MeadowDrawStats,
}

impl Drop for MeadowScene {
    fn drop(&mut self) {
        self.tx_job.take();
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

impl MeadowScene {
    pub(crate) fn new(ctx: &ScenePassContext<'_>, seed: u32) -> Result<Self> {
        let gl = MeadowGl::create(ctx.gl(), ctx.dialect(), ctx.program_cache().clone())?;
        let terrain = Arc::new(Terrain::new(seed));
        let zones = Arc::new(Zones::new(seed, 0.0));
        let forest = Arc::new(Forest::new(seed));

        let (tx_job, rx_job) = mpsc::channel::<ChunkJob>();
        let (tx_res, rx_res) = mpsc::channel::<(u64, ChunkMesh)>();
        let rx_job = Arc::new(std::sync::Mutex::new(rx_job));

        let mut workers = Vec::with_capacity(2);
        for _ in 0..2 {
            let rx_shared = Arc::clone(&rx_job);
            let tx_out = tx_res.clone();
            workers.push(thread::spawn(move || {
                loop {
                    let job = {
                        let Ok(guard) = rx_shared.lock() else {
                            break;
                        };
                        guard.recv()
                    };
                    let Ok(job) = job else {
                        break;
                    };
                    let mesh = job.forest.build_with_lod(
                        job.kx,
                        job.kz,
                        &job.terrain,
                        &job.zones,
                        job.now_ms,
                        job.lite,
                    );
                    if tx_out.send((job.generation, mesh)).is_err() {
                        break;
                    }
                }
            }));
        }

        Ok(Self {
            gl,
            seed,
            noise_uploaded: false,
            hm_orig: [0.0, 0.0],
            hm_dirty: true,
            hm_cache_dirty: true,
            field_hm: vec![0.0f32; FIELD_DIM * FIELD_DIM],
            cell_scratch: Vec::with_capacity(8192),
            bake_items_scratch: Vec::with_capacity(16384),
            vis_chunks_scratch: Vec::with_capacity(128),
            sh_chunks_scratch: Vec::with_capacity(64),
            sh_chunk_keys_scratch: Vec::with_capacity(64),
            last_sh_chunk_keys: Vec::with_capacity(64),
            old_vis_scratch: Vec::with_capacity(32),
            grass_buckets_scratch: std::array::from_fn(|_| Vec::new()),
            tree_batch_keys: Vec::new(),
            tree_batch_gen: 0,
            tree_batch_wood_count: 0,
            tree_batch_prop_count: 0,
            blob_far_batch_keys: Vec::new(),
            blob_far_batch_gen: 0,
            batch_keys_scratch: Vec::new(),
            batch_far_keys_scratch: Vec::new(),
            batch_verts_scratch: Vec::new(),
            batch_indices_scratch: Vec::new(),
            batch_prop_indices_scratch: Vec::new(),
            themes_uploaded: false,
            last_themes: vec![0.0f32; 672],
            blended_themes: vec![0.0f32; 672],
            last_trans_g: -1.0,
            last_chunk_grid: None,
            last_is_t0: None,
            chunks_gen: 1,
            build_gen: 1,
            sh_dirty: true,
            last_sh_origin: [f32::NAN, f32::NAN],
            last_sh_sun: [f32::NAN; 3],
            last_sh_strength: -1.0,
            last_sh_chunks_gen: 0,
            last_sh_size: 0,
            world_lock: -1,
            refresh_chunks_seq: 0.0,
            was_trans_active: false,
            terrain,
            zones,
            forest,
            chunks: HashMap::new(),
            old_chunks: Vec::new(),
            deferred_deletes: [Vec::new(), Vec::new(), Vec::new()],
            delete_ring_idx: 0,
            pending_keys: HashSet::new(),
            rx: rx_res,
            tx_job: Some(tx_job),
            workers,
            last_stats: MeadowDrawStats::default(),
        })
    }

    pub(crate) fn last_stats(&self) -> MeadowDrawStats {
        self.last_stats
    }

    fn queue_chunk_delete(&mut self, buffers: ChunkGpuBuffers) {
        self.deferred_deletes[self.delete_ring_idx].push(buffers);
    }

    fn flush_deferred_deletes(&mut self, gl: &glow::Context) {
        self.delete_ring_idx = (self.delete_ring_idx + 1) % self.deferred_deletes.len();
        for buf in self.deferred_deletes[self.delete_ring_idx].drain(..) {
            self.gl.destroy_chunk_safe(gl, &buf);
        }
    }

    pub(crate) fn destroy(&mut self, gl: &glow::Context) {
        for c in self.chunks.values() {
            self.gl.destroy_chunk_safe(gl, &c.buffers);
        }
        self.chunks.clear();
        for c in &self.old_chunks {
            self.gl.destroy_chunk_safe(gl, &c.buffers);
        }
        self.old_chunks.clear();
        for slot in &mut self.deferred_deletes {
            for buf in slot.drain(..) {
                self.gl.destroy_chunk_safe(gl, &buf);
            }
        }
        self.gl.destroy_safe(gl);
    }

    fn rebuild_for_seed(&mut self, new_seed: u32) {
        self.seed = new_seed;
        self.noise_uploaded = false;
        self.hm_dirty = true;
        self.hm_cache_dirty = true;
        self.sh_dirty = true;
        self.last_chunk_grid = None;
        self.chunks_gen = self.chunks_gen.wrapping_add(1);
        self.build_gen = self.build_gen.wrapping_add(1);
        let terrain = Arc::new(Terrain::new(new_seed));
        let mut zones = Zones::new(new_seed, 0.0);
        zones.set_lock(self.world_lock, 0.0, true, 0.0);
        let zones = Arc::new(zones);
        self.forest = Arc::new(Forest::new(new_seed));
        self.terrain = terrain;
        self.zones = zones;
        let idx = self.delete_ring_idx;
        for (_, c) in self.chunks.drain() {
            self.deferred_deletes[idx].push(c.buffers);
        }
        for c in self.old_chunks.drain(..) {
            self.deferred_deletes[idx].push(c.buffers);
        }
        self.pending_keys.clear();
        while self.rx.try_recv().is_ok() {}
    }

    fn refresh_chunks(&mut self, trans_active: bool, now: f32) {
        self.chunks_gen = self.chunks_gen.wrapping_add(1);
        self.build_gen = self.build_gen.wrapping_add(1);
        self.sh_dirty = true;
        self.last_chunk_grid = None;
        if trans_active {
            for (_, mut c) in self.chunks.drain() {
                c.fade_out_t = Some(now);
                self.old_chunks.push(c);
            }
        } else {
            let idx = self.delete_ring_idx;
            for (_, c) in self.chunks.drain() {
                self.deferred_deletes[idx].push(c.buffers);
            }
        }
        self.pending_keys.clear();
        while self.rx.try_recv().is_ok() {}
    }

    fn end_trans(&mut self, now: f32) {
        let mut i = 0;
        let mut removed = false;
        while i < self.old_chunks.len() {
            if chunk_hide(&self.old_chunks[i], now).is_none() {
                let c = self.old_chunks.swap_remove(i);
                self.queue_chunk_delete(c.buffers);
                removed = true;
            } else {
                i += 1;
            }
        }
        if removed {
            self.chunks_gen = self.chunks_gen.wrapping_add(1);
        }
    }

    fn update_chunks(
        &mut self,
        gl: &glow::Context,
        cam_mod: [f32; 2],
        view_d: f32,
        trans_active: bool,
        now: f32,
        tier_budget: usize,
    ) {
        let is_t0 = tier_budget <= 1;
        if self.last_is_t0 != Some(is_t0) {
            if self.last_is_t0.is_some() {
                self.refresh_chunks(false, now);
            }
            self.last_is_t0 = Some(is_t0);
            self.last_chunk_grid = None;
        }
        let ckx = (cam_mod[0] / CHUNK).floor() as i32;
        let ckz = (cam_mod[1] / CHUNK).floor() as i32;
        let rad = ((view_d / CHUNK).ceil() as i32).clamp(2, 10);
        if self.last_chunk_grid == Some((ckx, ckz, rad))
            && self.pending_keys.is_empty()
            && self.old_chunks.is_empty()
        {
            while self.rx.try_recv().is_ok() {}
            return;
        }
        let now_ms = f64::from(now) * 1000.0;

        // Evict distant active chunks into the 3-frame deferred GPU deletion ring
        let mut evict = Vec::new();
        for &(kx, kz) in self.chunks.keys() {
            let dx = (kx - ckx).abs();
            let mut dz = (kz - ckz).rem_euclid(WRAP_CHUNKS);
            if dz > WRAP_CHUNKS / 2 {
                dz -= WRAP_CHUNKS;
            }
            if dx > rad + 2 || dz.abs() > rad + 2 {
                evict.push((kx, kz));
            }
        }
        let mut changed = false;
        let in_sh_range = |ox: f32, oz: f32| -> bool {
            let sh_lim = SHADOW_SIZE * 0.5 + 32.0;
            let dx = (ox + 16.0 - cam_mod[0]).abs();
            let mut dz = oz + 16.0 - cam_mod[1];
            if dz > WRAP * 0.5 {
                dz -= WRAP;
            } else if dz < -WRAP * 0.5 {
                dz += WRAP;
            }
            dx <= sh_lim && dz.abs() <= sh_lim
        };
        for key in evict {
            if let Some(c) = self.chunks.remove(&key) {
                if in_sh_range(c.ox, c.oz) {
                    changed = true;
                }
                self.queue_chunk_delete(c.buffers);
            }
        }

        // Cap steady-state GPU chunk uploads to 1/frame; allow 2/frame only during initial startup
        let budget = if tier_budget <= 1 {
            1
        } else if self.chunks.len() < 16 {
            tier_budget + usize::from(trans_active)
        } else {
            1
        };
        let mut uploaded = 0;
        while uploaded < budget {
            let Ok((job_gen, mesh)) = self.rx.try_recv() else {
                break;
            };
            if job_gen != self.build_gen {
                continue;
            }
            let key = (mesh.kx, mesh.kz);
            self.pending_keys.remove(&key);
            if let Ok(buffers) = self.gl.upload_chunk_safe(
                gl, &mesh.mv, &mesh.mi, &mesh.bv, &mesh.bi, &mesh.fv, &mesh.fi,
            ) {
                changed = true;
                if let Some(old) = self.chunks.insert(
                    key,
                    ChunkGpu {
                        kx: mesh.kx,
                        kz: mesh.kz,
                        ox: mesh.ox,
                        oz: mesh.oz,
                        ymin: mesh.ymin,
                        top: mesh.top,
                        born_t: now,
                        fade_out_t: None,
                        buffers,
                        mv: mesh.mv,
                        mi: mesh.mi,
                        bv: mesh.bv,
                        bi: mesh.bi,
                        fv: mesh.fv,
                        fi: mesh.fi,
                    },
                ) {
                    self.queue_chunk_delete(old.buffers);
                }
                uploaded += 1;
            }
        }

        // Synchronous startup fallback so frame 1 already has trees
        if self.chunks.is_empty() {
            let kz_w = ckz.rem_euclid(WRAP_CHUNKS);
            let mesh =
                self.forest
                    .build_with_lod(ckx, kz_w, &self.terrain, &self.zones, now_ms, is_t0);
            if let Ok(buffers) = self.gl.upload_chunk_safe(
                gl, &mesh.mv, &mesh.mi, &mesh.bv, &mesh.bi, &mesh.fv, &mesh.fi,
            ) {
                self.chunks.insert(
                    (ckx, kz_w),
                    ChunkGpu {
                        kx: ckx,
                        kz: kz_w,
                        ox: mesh.ox,
                        oz: mesh.oz,
                        ymin: mesh.ymin,
                        top: mesh.top,
                        born_t: now - 2.0,
                        fade_out_t: None,
                        buffers,
                        mv: mesh.mv,
                        mi: mesh.mi,
                        bv: mesh.bv,
                        bi: mesh.bi,
                        fv: mesh.fv,
                        fi: mesh.fi,
                    },
                );
                changed = true;
            }
        }
        if changed {
            self.chunks_gen = self.chunks_gen.wrapping_add(1);
        }

        // Queue missing chunks in distance order (circular radius avoids corner chunks outside view_d)
        let is_t0 = tier_budget <= 1;
        if !(is_t0 && self.pending_keys.len() >= 4) {
            let max_d2 = if is_t0 {
                // For view_d = 108m (CHUNK = 32m), d2 <= 12 covers ~111m radius (~37 chunks)
                ((view_d / CHUNK).powi(2).ceil() as i32).max(4)
            } else {
                (rad + 1) * (rad + 1)
            };
            let mut needed = Vec::new();
            for dz in -rad..=rad {
                for dx in -rad..=rad {
                    let d2 = dx * dx + dz * dz;
                    if d2 > max_d2 {
                        continue;
                    }
                    let kx = ckx + dx;
                    let kz = (ckz + dz).rem_euclid(WRAP_CHUNKS);
                    let key = (kx, kz);
                    if !self.chunks.contains_key(&key) && !self.pending_keys.contains(&key) {
                        needed.push((d2, kx, kz));
                    }
                }
            }
            needed.sort_unstable_by_key(|&(d2, _, _)| d2);

            if let Some(tx) = &self.tx_job {
                for (_, kx, kz) in needed {
                    let key = (kx, kz);
                    self.pending_keys.insert(key);
                    let _ = tx.send(ChunkJob {
                        generation: self.build_gen,
                        kx,
                        kz,
                        now_ms,
                        lite: is_t0,
                        forest: Arc::clone(&self.forest),
                        terrain: Arc::clone(&self.terrain),
                        zones: Arc::clone(&self.zones),
                    });
                }
            }
        }
        self.last_chunk_grid = Some((ckx, ckz, rad));
    }

    fn wrapped_chunk_offset(&self, c: &ChunkGpu, cam_mod: [f32; 2], cam_y: f32) -> [f32; 3] {
        chunk_world_offset(c.ox, c.oz, cam_mod, cam_y)
    }

    fn wrapped_chunk_center_rel(
        &self,
        c: &ChunkGpu,
        cam_mod: [f32; 2],
        cam_y: f32,
    ) -> (f32, f32, f32, f32) {
        let x = c.ox + 16.0 - cam_mod[0];
        let mut z = c.oz + 16.0 - cam_mod[1];
        if z > WRAP * 0.5 {
            z -= WRAP;
        } else if z < -WRAP * 0.5 {
            z += WRAP;
        }
        let yc = (c.ymin + c.top) * 0.5 - cam_y;
        let r = (32.0f32 * 0.71).hypot((c.top - c.ymin) * 0.5 + 4.0);
        (x, yc, z, r)
    }

    fn pack_common_ubo(
        st: &[f32],
        cam_m: &CamMatrices,
        hm_orig: [f32; 2],
        sh_m: [f32; 4],
    ) -> [f32; COMMON_UBO_FLOATS] {
        let mut d = [0.0f32; COMMON_UBO_FLOATS];
        d[0..16].copy_from_slice(&cam_m.vp);
        d[16..20].copy_from_slice(&[st[70], st[71], st[72], st[73]]); // uTrans
        d[20..24].copy_from_slice(&[st[74], st[75], st[76], st[77]]); // uTransC
        d[24..28].copy_from_slice(&[st[66], st[67], st[68], st[69]]); // uZone
        d[28..32].copy_from_slice(&[st[37], st[38], st[39], st[40]]); // uFog
        d[32..36].copy_from_slice(&[st[41], st[42], st[43], st[44]]); // uWx
        d[36..40].copy_from_slice(&[st[45], st[46], st[47], st[48]]); // uWx2
        d[40..44].copy_from_slice(&[st[49], st[50], st[51], st[52]]); // uBeat
        d[44..48].copy_from_slice(&[st[53], st[54], st[55], st[56]]); // uBeatT
        d[48..52].copy_from_slice(&[st[57], st[58], st[59], st[60]]); // uGust
        d[52..56].copy_from_slice(&[st[61], st[62], st[63], st[64]]); // uWave
        d[56..60].copy_from_slice(&sh_m); // uShM
        d[60..64].copy_from_slice(&[st[22], st[23], st[24], st[20]]); // uSunDir, uTime
        d[64..68].copy_from_slice(&[st[25], st[26], st[27], st[21]]); // uSunCol, uWindT
        d[68..72].copy_from_slice(&[st[28], st[29], st[30], st[4]]); // uAmbSky, uCamY
        d[72..76].copy_from_slice(&[st[31], st[32], st[33], st[78]]); // uAmbGnd, uTransG
        d[76..80].copy_from_slice(&[st[34], st[35], st[36], 0.0]); // uFogCol, uSide
        d[80..84].copy_from_slice(&[cam_m.r[0], cam_m.r[1], cam_m.r[2], cam_m.px_ang]); // uCamR, uPxAng
        d[84..88].copy_from_slice(&[cam_m.u[0], cam_m.u[1], cam_m.u[2], st[65]]); // uCamU, uNight
        d[88..92].copy_from_slice(&[cam_m.f[0], cam_m.f[1], cam_m.f[2], 0.0]); // uCamF, _pad0
        d[92..96].copy_from_slice(&[hm_orig[0], hm_orig[1], st[14], st[15]]); // uHmOrigin, uCamMod
        d
    }

    pub(crate) fn render(
        &mut self,
        ctx: &mut ScenePassContext<'_>,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<u32> {
        let prep = ctx.prepare_scene_frame(width, height, "Meadow");
        let st = &prep.snapshot.state;
        if st.len() < 963 {
            let (out_fbo, out_tex) = ctx.ensure_target("meadow:fallback", width, height)?;
            return ctx.finish_sdr_post(
                &prep.snapshot,
                prep.profile,
                out_fbo,
                out_tex,
                width,
                height,
                width,
                height,
                true,
                destination,
            );
        }

        let gl = ctx.gl();
        self.gl.reset_state_cache();
        self.flush_deferred_deletes(gl);

        let low16 = st[0].round() as u32;
        let high16 = st[1].round() as u32;
        let state_seed = low16 | (high16 << 16);
        if state_seed != 0 && state_seed != self.seed {
            self.rebuild_for_seed(state_seed);
        }

        if !self.noise_uploaded {
            self.gl.upload_noise_safe(gl, &self.terrain.table[..]);
            self.noise_uploaded = true;
        }

        let px_scale = st[2].clamp(1.0, 6.0).round().max(1.0);
        let art_w = (width as f32 / px_scale).ceil().max(1.0) as u32;
        let art_h = (height as f32 / px_scale).ceil().max(1.0) as u32;
        let post_w = width;
        let post_h = height;

        self.gl
            .ensure_resize_targets_safe(gl, art_w, art_h, post_w, post_h)?;

        // Pre-blend Themes UBO bank A on CPU when theme parameters or transition progress change
        // so GPU shaders read `uTh[i]` directly with zero runtime branching or `uThB` loads.
        let themes_slice = &st[290..962];
        let trans_g = if st[71] >= 0.5 {
            st[78].clamp(0.0, 1.0)
        } else {
            0.0
        };
        if !self.themes_uploaded
            || self.last_themes.as_slice() != themes_slice
            || (trans_g - self.last_trans_g).abs() > 1e-4
        {
            self.last_themes.copy_from_slice(themes_slice);
            self.last_trans_g = trans_g;
            if trans_g <= 0.0 {
                self.blended_themes.copy_from_slice(themes_slice);
            } else if trans_g >= 1.0 {
                self.blended_themes[0..336].copy_from_slice(&themes_slice[336..672]);
                self.blended_themes[336..672].copy_from_slice(&themes_slice[336..672]);
            } else {
                for i in 0..84 {
                    let sl = i % 28;
                    let base = i * 4;
                    let a = &themes_slice[base..base + 4];
                    let b = &themes_slice[336 + base..336 + base + 4];
                    let dst = &mut self.blended_themes[base..base + 4];
                    if sl == 25 || sl == 26 {
                        if trans_g < 0.5 {
                            dst.copy_from_slice(a);
                        } else {
                            dst.copy_from_slice(b);
                        }
                    } else {
                        for c in 0..4 {
                            dst[c] = a[c] + (b[c] - a[c]) * trans_g;
                        }
                        if sl == 27 {
                            let h = if trans_g < 0.5 { a } else { b };
                            let k = (1.0 - 2.0 * trans_g).abs();
                            dst[1] = h[1] * k;
                            dst[2] = h[2] * k;
                        }
                    }
                }
                self.blended_themes[336..672].copy_from_slice(&themes_slice[336..672]);
            }
            self.gl.upload_themes_ubo_safe(gl, &self.blended_themes);
            self.themes_uploaded = true;
        }

        let is_t0 = matches!(prep.profile.tier, DeviceTier::T0);
        let is_t1 = matches!(prep.profile.tier, DeviceTier::T1);
        let is_low_tier = is_t0 || is_t1;
        let chunk_upload_budget = if is_low_tier { 1 } else { 2 };

        let cam_y = st[4];
        let cam_f = [st[8], st[9], st[10]];
        let cam_mod = [st[14], st[15]];
        let view_d = st[18];
        let shadow_strength = if is_t0 { 0.0 } else { st[19] };
        let now = st[20];
        let sun_dir_light = [st[22], st[23], st[24]];

        let world_lock = st[288].round() as i32;
        let trans_active = st[285] > 0.5;
        let refresh_seq = st[286];

        if world_lock != self.world_lock {
            self.world_lock = world_lock;
            let mut z = (*self.zones).clone();
            z.set_lock(world_lock, st[5], true, f64::from(now) * 1000.0);
            self.zones = Arc::new(z);
        }
        if (refresh_seq - self.refresh_chunks_seq).abs() > 0.5 {
            self.refresh_chunks_seq = refresh_seq;
            self.refresh_chunks(trans_active, now);
        }
        if self.was_trans_active && !trans_active {
            self.end_trans(now);
        }
        self.was_trans_active = trans_active;

        self.update_chunks(gl, cam_mod, view_d, trans_active, now, chunk_upload_budget);

        // Rebuild heightmap when snapped 16m origin changes
        let hx = ((cam_mod[0] - 256.0) / 16.0).floor() * 16.0;
        let hz = ((cam_mod[1] - 256.0) / 16.0).floor() * 16.0;
        if self.hm_dirty || hx != self.hm_orig[0] || hz != self.hm_orig[1] {
            self.hm_orig = [hx, hz];
            self.hm_dirty = false;
            self.hm_cache_dirty = true;

            self.gl.set_blend_dither(gl, false, false);
            self.gl.set_depth_test(gl, false, glow::LESS, true);
            self.gl.set_cull_face(gl, false);
            self.gl.bind_fbo(gl, Some(self.gl.hm_fbo), 256, 256);
            self.gl.invalidate_color_attachments(gl, 2);
            self.gl.use_program(gl, PROG_HM)?;
            self.gl.bind_textures_hm(gl);
            self.gl
                .set_vec2(gl, PROG_HM, UniformSlot::Orig, self.hm_orig);

            let wu = self.terrain.water_uniforms();
            self.gl
                .set_vec4_slice(gl, PROG_HM, UniformSlot::Lake, &wu.u_lake);
            self.gl
                .set_vec4_slice(gl, PROG_HM, UniformSlot::LakeLv, &wu.u_lake_lv);
            self.gl
                .set_f32_slice(gl, PROG_HM, UniformSlot::Strm, &wu.u_strm);
            self.gl.draw_tri(gl);
        }

        // Rebuild 32x32 CPU height cache for fast frustum culling when hm_orig snaps
        let field_orig = [self.hm_orig[0] + 128.0, self.hm_orig[1] + 128.0];
        if self.hm_cache_dirty {
            bake_height_cache(&self.terrain, field_orig, &mut self.field_hm);
            self.hm_cache_dirty = false;
        }

        let aspect = art_w as f32 / art_h.max(1) as f32;
        let cam_m = matrices(cam_f, aspect, art_h);
        let planes = frustum_planes(&cam_m.vp);

        // Snap shadow origin to 5.0m (exact texel multiple for 256/512) with 50m forward bias
        let sh_size: u32 = if is_t1 { 256 } else { 512 };
        if self.gl.ensure_shadow_size_safe(gl, sh_size) {
            self.sh_dirty = true;
        }
        let fw_len = cam_m.f[0].hypot(cam_m.f[2]).max(1e-4);
        let fw = [cam_m.f[0] / fw_len, cam_m.f[2] / fw_len];
        let sox = ((cam_mod[0] + fw[0] * 50.0 - SHADOW_SIZE * 0.5) / 5.0).floor() * 5.0;
        let soz = ((cam_mod[1] + fw[1] * 50.0 - SHADOW_SIZE * 0.5) / 5.0).floor() * 5.0;
        let sh_m = [sox, soz, SHADOW_SIZE, shadow_strength];

        // Upload shared per-frame Common UBO once per frame into next ring slot
        let common_ubo = Self::pack_common_ubo(st, &cam_m, self.hm_orig, sh_m);
        self.gl.upload_common_ubo_safe(gl, &common_ubo);

        // Collect visible active + fading chunks (reusing per-frame scratch buffers)
        let view_d_sq = (view_d + CHUNK).powi(2);
        let sh_half = SHADOW_SIZE * 0.5 + 16.0;
        let sh_cx = sox + SHADOW_SIZE * 0.5;
        let sh_cz = soz + SHADOW_SIZE * 0.5;
        let mut vis_chunks = std::mem::take(&mut self.vis_chunks_scratch);
        let mut sh_chunks = std::mem::take(&mut self.sh_chunks_scratch);
        let mut old_vis = std::mem::take(&mut self.old_vis_scratch);
        vis_chunks.clear();
        sh_chunks.clear();
        old_vis.clear();
        let mut any_sh_chunk_fading = false;
        for (&key, c) in &self.chunks {
            let (x, yc, z, r) = self.wrapped_chunk_center_rel(c, cam_mod, cam_y);
            let hide_opt = chunk_hide(c, now);
            if let Some(hide) = hide_opt {
                let d2 = x * x + z * z;
                if d2 <= view_d_sq && in_planes(&planes, x, yc, z, r) {
                    vis_chunks.push((d2, key, hide));
                }
                let sdx = (c.ox + 16.0 - sh_cx).abs();
                let mut sdz = c.oz + 16.0 - sh_cz;
                if sdz > WRAP * 0.5 {
                    sdz -= WRAP;
                } else if sdz < -WRAP * 0.5 {
                    sdz += WRAP;
                }
                if sdx <= sh_half && sdz.abs() <= sh_half {
                    if hide.abs() > 1e-4 {
                        any_sh_chunk_fading = true;
                    }
                    sh_chunks.push((key, hide));
                }
            }
        }
        for (idx, c) in self.old_chunks.iter().enumerate() {
            let (x, yc, z, r) = self.wrapped_chunk_center_rel(c, cam_mod, cam_y);
            let d2 = x * x + z * z;
            if d2 <= view_d_sq
                && in_planes(&planes, x, yc, z, r)
                && let Some(hide) = chunk_hide(c, now)
            {
                any_sh_chunk_fading = true;
                old_vis.push((d2, idx, hide));
            }
        }
        // Sort front-to-back to maximize Early-Z rejection for farther trunks, canopies, and ground
        vis_chunks.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        old_vis.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

        // Shadow pass (disabled on T0; dirty-skip on T1-T3 when shadow-box chunks & light unchanged)
        self.sh_chunk_keys_scratch.clear();
        for &(key, _) in &sh_chunks {
            self.sh_chunk_keys_scratch.push(key);
        }
        self.sh_chunk_keys_scratch.sort_unstable();
        let sh_chunks_changed = self.sh_chunk_keys_scratch != self.last_sh_chunk_keys;
        let sun_delta = (sun_dir_light[0] - self.last_sh_sun[0]).abs()
            + (sun_dir_light[1] - self.last_sh_sun[1]).abs()
            + (sun_dir_light[2] - self.last_sh_sun[2]).abs();
        let need_shadow = !is_t0
            && (self.sh_dirty
                || (!is_t1 && any_sh_chunk_fading)
                || sh_chunks_changed
                || sox != self.last_sh_origin[0]
                || soz != self.last_sh_origin[1]
                || sun_delta > if is_t1 { 0.005 } else { 0.002 }
                || (shadow_strength - self.last_sh_strength).abs() > 0.01
                || sh_size != self.last_sh_size);
        if need_shadow {
            self.gl.set_blend_dither(gl, false, false);
            self.gl.set_depth_test(gl, true, glow::LESS, true);
            self.gl.set_cull_face(gl, false);
            self.gl.bind_fbo(gl, Some(self.gl.sh_fbo), sh_size, sh_size);
            self.gl.clear_buffers(gl, 0.0, 0.0, 0.0, 1.0, true);
            self.gl.use_program(gl, PROG_SHADOW)?;
            self.gl.bind_textures_3d(gl, false);

            for &(key, hide) in &sh_chunks {
                if let Some(c) = self.chunks.get(&key) {
                    let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                    self.gl.set_vec3(gl, PROG_SHADOW, UniformSlot::Off, off);
                    self.gl.set_f32(gl, PROG_SHADOW, UniformSlot::Hide, hide);
                    let sh_use_far = is_t1 && c.buffers.far_vao.is_some();
                    self.gl.draw_chunk_blobs(gl, &c.buffers, sh_use_far);
                }
            }
            self.gl.invalidate_depth_attachment(gl, self.gl.sh_fbo);
            self.sh_dirty = false;
            self.last_sh_origin = [sox, soz];
            self.last_sh_sun = sun_dir_light;
            self.last_sh_strength = shadow_strength;
            self.last_sh_chunks_gen = self.chunks_gen;
            self.last_sh_size = sh_size;
            self.last_sh_chunk_keys.clear();
            self.last_sh_chunk_keys
                .extend_from_slice(&self.sh_chunk_keys_scratch);
        }

        // Collect all visible grass + flower cells into one contiguous VBO upload per frame
        self.cell_scratch.clear();
        let g_r = st[274];
        let mut grass_runs: [Vec<(usize, i32, usize)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        // (cell, u_g_per, mesh_id, max_items, per_item_indices)
        let (card_mesh, card_indices) = if is_low_tier {
            (StaticMeshId::GrassCardLite, 6usize)
        } else {
            (StaticMeshId::GrassCard, 12usize)
        };
        let grass_meta: [(f32, f32, StaticMeshId, usize, usize); 3] = [
            (0.5, 1.0, StaticMeshId::BladeNear, 16, 15),
            (1.0, CARD_BLADES, card_mesh, 10, card_indices),
            (2.0, CARD_BLADES, card_mesh, 10, card_indices),
        ];
        for (ri, &(cell, per, _, max_items, _)) in grass_meta.iter().enumerate() {
            if is_low_tier && ri == 0 {
                continue;
            }
            let base = 250 + ri * 8;
            let r_min = st[base + 2];
            let r_max = st[base + 3];
            let r_fade = st[base + 4];
            let items_per_cell = (st[base + 5].round() as usize).clamp(1, max_items);
            let den_x = st[base + 6];
            let r_min_eff = (r_min - r_fade - 1.0).max(0.0);
            let r_max_eff = r_max.min(g_r) + 1.0;
            let half_r = (r_max_eff / cell).ceil() as i32;
            let g = half_r * 2 + 1;
            let bx = (cam_mod[0] / cell).floor() as i32 - half_r;
            let bz = (cam_mod[1] / cell).floor() as i32 - half_r;
            let start = self.cell_scratch.len();
            collect_visible_cells_append(
                bx,
                bz,
                g,
                cell,
                cam_mod,
                cam_y,
                r_min_eff,
                r_max_eff,
                2.5,
                &self.terrain,
                &self.field_hm,
                field_orig,
                &planes,
                &mut self.cell_scratch,
            );
            grass_runs[ri] = bucket_grass_cells(
                &mut self.cell_scratch,
                &mut self.grass_buckets_scratch,
                start,
                cell,
                per,
                cam_mod,
                g_r,
                r_min,
                r_max,
                r_fade,
                den_x,
                items_per_cell,
            );
        }

        let fl_r = st[279];
        let fl_per = (st[280].round() as usize).clamp(1, 8);
        let fl_cell = 1.0f32;
        let fl_mask = ((4096.0 / fl_cell).round() as i32) - 1;
        // Near pass first, then far pass for front-to-back Early-Z
        // (u_f_mode, r_min, r_max, mesh_id, per_item_indices)
        let flower_passes: [(f32, f32, f32, StaticMeshId, usize); 2] = [
            (1.0, 0.0, 10.0, StaticMeshId::FlowerNear, 96),
            if is_low_tier {
                (0.0, 0.0, fl_r + 1.0, StaticMeshId::FlowerLite, 36)
            } else {
                (0.0, 7.0, fl_r + 1.0, StaticMeshId::Flower, 48)
            },
        ];
        let mut flower_ranges = [(0usize, 0i32); 2];
        for (fi, &(_, r_min, r_max, _, _)) in flower_passes.iter().enumerate() {
            if (is_low_tier && fi == 0) || r_max <= r_min.max(0.0) {
                continue;
            }
            let half_r = (r_max / fl_cell).ceil() as i32;
            let g = half_r * 2 + 1;
            let bx = (cam_mod[0] / fl_cell).floor() as i32 - half_r;
            let bz = (cam_mod[1] / fl_cell).floor() as i32 - half_r;
            let start = self.cell_scratch.len();
            collect_visible_cells_append(
                bx,
                bz,
                g,
                fl_cell,
                cam_mod,
                cam_y,
                r_min.max(0.0),
                r_max,
                2.0,
                &self.terrain,
                &self.field_hm,
                field_orig,
                &planes,
                &mut self.cell_scratch,
            );
            flower_ranges[fi] = (start, (self.cell_scratch.len() - start) as i32);
        }
        // Pre-Scene Transform Feedback Baking (T1-T3): compact surviving (bi, cx, cz) items
        // on CPU, upload once, and run all 5 TF bakes into dedicated buffers BEFORE scene_fbo.
        self.gl.bind_textures_3d(gl, !is_t0);
        let mut baked_grass_near = 0i32;
        let mut baked_grass_cards = [0i32; 2];
        let mut baked_flowers = [0i32; 2];
        if is_low_tier {
            self.gl.upload_cells_safe(gl, &self.cell_scratch);
        } else {
            let fwl = (cam_m.f[0] + 1e-5).hypot(cam_m.f[2]).max(1e-8);
            let bake_fw = [(cam_m.f[0] + 1e-5) / fwl, cam_m.f[2] / fwl];
            let zone = [common_ubo[24], common_ubo[25], common_ubo[26]];
            let wave_t = common_ubo[52];
            self.bake_items_scratch.clear();
            let mut grass_item_ranges = [(0usize, 0i32); 3];
            for (ri, &(cell, per, _, max_items, _)) in grass_meta.iter().enumerate() {
                if grass_runs[ri].is_empty() {
                    continue;
                }
                let base = 250 + ri * 8;
                let r_min = st[base + 2];
                let r_max = st[base + 3];
                let r_fade = st[base + 4];
                let items_per_cell = (st[base + 5].round() as usize).clamp(1, max_items);
                let den_x = st[base + 6];
                let den_y = st[base + 7];
                let g_mask = ((4096.0 / cell).round() as i32) - 1;
                grass_item_ranges[ri] = compact_grass_bake_items(
                    &self.cell_scratch,
                    &grass_runs[ri],
                    &mut self.bake_items_scratch,
                    cell,
                    per,
                    g_mask,
                    ri as u32,
                    cam_mod,
                    cam_y,
                    bake_fw,
                    g_r,
                    r_min,
                    r_max,
                    r_fade,
                    den_x,
                    den_y,
                    items_per_cell,
                    &self.terrain,
                    &self.field_hm,
                    field_orig,
                    &planes,
                );
            }
            let mut flower_item_ranges = [(0usize, 0i32); 2];
            for fi in 0..2 {
                let (offset, count) = flower_ranges[fi];
                if count <= 0 {
                    continue;
                }
                flower_item_ranges[fi] = compact_flower_bake_items(
                    &self.cell_scratch,
                    offset,
                    count,
                    &mut self.bake_items_scratch,
                    fl_cell,
                    fl_mask,
                    fl_per,
                    fl_r,
                    fi == 0,
                    cam_mod,
                    cam_y,
                    bake_fw,
                    zone,
                    wave_t,
                    &self.blended_themes,
                    &self.terrain,
                    &self.field_hm,
                    field_orig,
                    &planes,
                );
            }
            self.gl.upload_bake_items_safe(gl, &self.bake_items_scratch);

            if grass_item_ranges[0].1 > 0 {
                let (cell, per, _, max_items, _) = grass_meta[0];
                let base = 250;
                let r_min = st[base + 2];
                let r_max = st[base + 3];
                let r_fade = st[base + 4];
                let items_per_cell = (st[base + 5].round() as usize).clamp(1, max_items);
                let den_x = st[base + 6];
                let den_y = st[base + 7];
                let g_mask = ((4096.0 / cell).round() as i32) - 1;
                self.gl.use_program(gl, PROG_GRASS_NEAR_BAKE)?;
                self.gl
                    .set_f32(gl, PROG_GRASS_NEAR_BAKE, UniformSlot::GR, g_r);
                self.gl
                    .set_i32(gl, PROG_GRASS_NEAR_BAKE, UniformSlot::GMask, g_mask);
                self.gl
                    .set_f32(gl, PROG_GRASS_NEAR_BAKE, UniformSlot::GCell, cell);
                self.gl.set_vec4(
                    gl,
                    PROG_GRASS_NEAR_BAKE,
                    UniformSlot::GRing,
                    [r_min, r_max, r_fade, items_per_cell as f32],
                );
                self.gl
                    .set_vec2(gl, PROG_GRASS_NEAR_BAKE, UniformSlot::GDen, [den_x, den_y]);
                self.gl
                    .set_f32(gl, PROG_GRASS_NEAR_BAKE, UniformSlot::GId, 0.0);
                self.gl
                    .set_f32(gl, PROG_GRASS_NEAR_BAKE, UniformSlot::GPer, per);
                baked_grass_near =
                    self.gl
                        .bake_grass_near(gl, grass_item_ranges[0].0, grass_item_ranges[0].1);
            }
            for ri in 1..3 {
                if grass_item_ranges[ri].1 <= 0 {
                    continue;
                }
                let (cell, per, _, max_items, _) = grass_meta[ri];
                let base = 250 + ri * 8;
                let r_min = st[base + 2];
                let r_max = st[base + 3];
                let r_fade = st[base + 4];
                let items_per_cell = (st[base + 5].round() as usize).clamp(1, max_items);
                let den_x = st[base + 6];
                let den_y = st[base + 7];
                let g_mask = ((4096.0 / cell).round() as i32) - 1;
                self.gl.use_program(gl, PROG_GRASS_CARD_BAKE)?;
                self.gl
                    .set_f32(gl, PROG_GRASS_CARD_BAKE, UniformSlot::GR, g_r);
                self.gl
                    .set_i32(gl, PROG_GRASS_CARD_BAKE, UniformSlot::GMask, g_mask);
                self.gl
                    .set_f32(gl, PROG_GRASS_CARD_BAKE, UniformSlot::GCell, cell);
                self.gl.set_vec4(
                    gl,
                    PROG_GRASS_CARD_BAKE,
                    UniformSlot::GRing,
                    [r_min, r_max, r_fade, items_per_cell as f32],
                );
                self.gl
                    .set_vec2(gl, PROG_GRASS_CARD_BAKE, UniformSlot::GDen, [den_x, den_y]);
                self.gl
                    .set_f32(gl, PROG_GRASS_CARD_BAKE, UniformSlot::GId, ri as f32);
                self.gl
                    .set_f32(gl, PROG_GRASS_CARD_BAKE, UniformSlot::GPer, per);
                baked_grass_cards[ri - 1] = self.gl.bake_grass_card(
                    gl,
                    ri - 1,
                    grass_item_ranges[ri].0,
                    grass_item_ranges[ri].1,
                );
            }
            for fi in 0..2 {
                let (item_off, item_cnt) = flower_item_ranges[fi];
                if item_cnt <= 0 {
                    continue;
                }
                let near = fi == 0;
                self.gl.use_program(gl, PROG_FLOWER_BAKE)?;
                self.gl
                    .set_i32(gl, PROG_FLOWER_BAKE, UniformSlot::GMask, fl_mask);
                self.gl
                    .set_f32(gl, PROG_FLOWER_BAKE, UniformSlot::GCell, fl_cell);
                self.gl
                    .set_f32(gl, PROG_FLOWER_BAKE, UniformSlot::GPer, fl_per as f32);
                self.gl.set_f32(gl, PROG_FLOWER_BAKE, UniformSlot::GR, fl_r);
                self.gl.set_f32(
                    gl,
                    PROG_FLOWER_BAKE,
                    UniformSlot::GId,
                    if near { 1.0 } else { 0.0 },
                );
                baked_flowers[fi] = self.gl.bake_flowers(gl, item_off, item_cnt, near);
            }
        }

        // 3D Scene Pass
        let scene_target = self.gl.scene_target.as_ref().expect("scene_target");
        let scene_fbo = scene_target.fbo;
        let scene_tex = scene_target.color_texture;
        let depth_tex = scene_target.depth_texture;

        // Unbind DEPTH_TEX before rendering to scene_fbo
        self.gl.bind_tex(gl, tu::DEPTH, None);
        self.gl.bind_fbo(gl, Some(scene_fbo), art_w, art_h);
        self.gl.set_blend_dither(gl, false, false);
        self.gl.set_depth_test(gl, true, glow::LESS, true);
        self.gl.clear_buffers(gl, 0.0, 0.0, 0.0, 0.0, true);

        // === PHASE 1: PURE OPAQUE (ZERO discard, ZERO gl_FragDepth -> full PowerVR HSR & Mali Early-Z) ===

        // 1A. Steady Trees pass (Pure Opaque PROG_TREE / PROG_TREE_T0, ZERO discard, CULL_FACE BACK CCW)
        // Drawn before ground so trunks prime depth for Mali Early-Z rejection of ground.frag.
        // Batch all steady visible chunks into one cached draw call across all tiers.
        let tree_prog = if is_t0 { PROG_TREE_T0 } else { PROG_TREE };
        self.gl.set_cull_face(gl, true);
        self.gl.use_program(gl, tree_prog)?;
        let mut has_fading_trees = !is_t0 && !old_vis.is_empty();
        self.batch_keys_scratch.clear();
        for &(_, key, hide) in &vis_chunks {
            if !is_t0 && hide.abs() > 1e-4 {
                has_fading_trees = true;
                continue;
            }
            if let Some(c) = self.chunks.get(&key)
                && !c.mi.is_empty()
            {
                self.batch_keys_scratch
                    .push((key, chunk_wrap_sign(c.oz, cam_mod[1])));
            }
        }
        if !self.batch_keys_scratch.is_empty() {
            self.batch_keys_scratch.sort_unstable();
            if self.tree_batch_gen != self.chunks_gen
                || self.tree_batch_keys != self.batch_keys_scratch
            {
                self.batch_verts_scratch.clear();
                self.batch_indices_scratch.clear();
                self.batch_prop_indices_scratch.clear();
                for &(key, wrap) in &self.batch_keys_scratch {
                    if let Some(c) = self.chunks.get(&key) {
                        let base_v = (self.batch_verts_scratch.len() / MESH_STRIDE) as u32;
                        let ox = c.ox;
                        let oz = c.oz + (wrap as f32) * WRAP;
                        let start = self.batch_verts_scratch.len();
                        self.batch_verts_scratch.extend_from_slice(&c.mv);
                        let slice = &mut self.batch_verts_scratch[start..];
                        for v in slice.as_chunks_mut::<MESH_STRIDE>().0 {
                            v[0] += ox;
                            v[2] += oz;
                            v[11] += ox;
                            v[13] += oz;
                        }
                        for tri in c.mi.as_chunks::<3>().0 {
                            let kind = c.mv[tri[0] as usize * MESH_STRIDE + 9];
                            let dst = if kind <= 4.5 {
                                &mut self.batch_indices_scratch
                            } else {
                                &mut self.batch_prop_indices_scratch
                            };
                            dst.push(tri[0] + base_v);
                            dst.push(tri[1] + base_v);
                            dst.push(tri[2] + base_v);
                        }
                    }
                }
                self.tree_batch_wood_count = self.batch_indices_scratch.len() as i32;
                self.tree_batch_prop_count = self.batch_prop_indices_scratch.len() as i32;
                self.batch_indices_scratch
                    .extend_from_slice(&self.batch_prop_indices_scratch);
                self.gl.upload_tree_batch(
                    gl,
                    &self.batch_verts_scratch,
                    &self.batch_indices_scratch,
                );
                self.tree_batch_keys.clear();
                self.tree_batch_keys
                    .extend_from_slice(&self.batch_keys_scratch);
                self.tree_batch_gen = self.chunks_gen;
            }
            let batch_off = [-cam_mod[0], -cam_y, -cam_mod[1]];
            if is_t0 {
                self.gl.set_vec3(gl, tree_prog, UniformSlot::Off, batch_off);
                self.gl.draw_tree_batch(gl);
            } else {
                if self.tree_batch_wood_count > 0 {
                    self.gl.set_vec3(gl, PROG_TREE, UniformSlot::Off, batch_off);
                    self.gl
                        .draw_tree_batch_range(gl, 0, self.tree_batch_wood_count);
                }
                if self.tree_batch_prop_count > 0 {
                    self.gl.use_program(gl, PROG_TREE_PROP)?;
                    self.gl
                        .set_vec3(gl, PROG_TREE_PROP, UniformSlot::Off, batch_off);
                    self.gl.draw_tree_batch_range(
                        gl,
                        self.tree_batch_wood_count,
                        self.tree_batch_prop_count,
                    );
                }
            }
        }
        if is_t0 {
            for &(_, idx, _hide) in &old_vis {
                let c = &self.old_chunks[idx];
                let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                self.gl.set_vec3(gl, tree_prog, UniformSlot::Off, off);
                self.gl.draw_chunk_mesh(gl, &c.buffers);
            }
        }
        self.gl.set_cull_face(gl, false);

        // 1B. Grass near pass (Ring 0: Pure Opaque, pre-baked via TF -> drawn instanced)
        // Drawn before ground so near grass blades (2-cycle FS) prime depth for Mali Early-Z
        // rejection of ground.frag (81-cycle FS).
        let mut grass_tile_runs = 0usize;
        let mut grass_instances = 0i64;
        let mut grass_ring_instances = [0i64; 3];
        if baked_grass_near > 0 {
            self.gl.draw_grass_near(gl, baked_grass_near)?;
            let r0_cells: i64 = grass_runs[0].iter().map(|&(_, c, _)| i64::from(c)).sum();
            grass_tile_runs += grass_runs[0].len();
            grass_ring_instances[0] = r0_cells;
            grass_instances += r0_cells;
        }

        // 1C. Ground pass (Pure Opaque, CULL_FACE BACK CCW; Early-Z skips pixels occluded by trees & near grass)
        let ground_prog = if is_t0 { PROG_GROUND_T0 } else { PROG_GROUND };
        self.gl.set_cull_face(gl, true);
        self.gl.use_program(gl, ground_prog)?;
        let gx = (cam_mod[0] / 8.0).floor() * 8.0;
        let gz = (cam_mod[1] / 8.0).floor() * 8.0;
        self.gl.set_vec2(
            gl,
            ground_prog,
            UniformSlot::GridOff,
            [gx - cam_mod[0], gz - cam_mod[1]],
        );
        self.gl
            .set_vec2(gl, ground_prog, UniformSlot::GridMod, [gx, gz]);
        self.gl.draw_static(
            gl,
            if is_t0 {
                StaticMeshId::GroundLite
            } else {
                StaticMeshId::Ground
            },
            None,
        );
        self.gl.set_cull_face(gl, false);

        // 1D. T0-T1 Flower pass (12-gon contour mesh, ZERO discard -> Pure Opaque!)
        let mut flower_tile_runs = 0usize;
        let mut flower_instances = 0i64;
        let mut flower_pass_instances = [0i64; 2];
        if is_low_tier {
            let (offset, count) = flower_ranges[1];
            if count > 0 {
                let (_, _, _, mesh_id, per_item_indices) = flower_passes[1];
                self.gl.use_program(gl, PROG_FLOWER_FAR_T0)?;
                self.gl
                    .set_i32(gl, PROG_FLOWER_FAR_T0, UniformSlot::GMask, fl_mask);
                self.gl
                    .set_f32(gl, PROG_FLOWER_FAR_T0, UniformSlot::GCell, fl_cell);
                self.gl
                    .set_f32(gl, PROG_FLOWER_FAR_T0, UniformSlot::GPer, fl_per as f32);
                self.gl
                    .set_f32(gl, PROG_FLOWER_FAR_T0, UniformSlot::GR, fl_r);
                self.gl
                    .draw_static_cells(gl, mesh_id, offset, count, per_item_indices * fl_per);
                flower_tile_runs += 1;
                flower_pass_instances[1] = i64::from(count);
                flower_instances += i64::from(count);
            }
        }

        // === PHASE 2: PUNCH-THROUGH (discard / alpha-test passes) ===

        // 2A. Fading Trees pass (dithered fade-in/out chunks only; 0 draws in steady state)
        if has_fading_trees {
            self.gl.set_cull_face(gl, true);
            self.gl.use_program(gl, PROG_TREE_FADE)?;
            for &(_, key, hide) in &vis_chunks {
                if hide.abs() <= 1e-4 {
                    continue;
                }
                if let Some(c) = self.chunks.get(&key) {
                    let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                    self.gl.set_vec3(gl, PROG_TREE_FADE, UniformSlot::Off, off);
                    self.gl.set_f32(gl, PROG_TREE_FADE, UniformSlot::Hide, hide);
                    self.gl.draw_chunk_mesh(gl, &c.buffers);
                }
            }
            for &(_, idx, hide) in &old_vis {
                let c = &self.old_chunks[idx];
                let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                self.gl.set_vec3(gl, PROG_TREE_FADE, UniformSlot::Off, off);
                self.gl.set_f32(gl, PROG_TREE_FADE, UniformSlot::Hide, hide);
                self.gl.draw_chunk_mesh(gl, &c.buffers);
            }
            self.gl.set_cull_face(gl, false);
        }

        // 2B. Grass card pass (Ring 1 then Ring 2, front-to-back, distance-band bucketed)
        if !grass_runs[1].is_empty() || !grass_runs[2].is_empty() {
            for ri in 1..3 {
                if grass_runs[ri].is_empty() {
                    continue;
                }
                let (cell, per, mesh_id, max_items, per_item_indices) = grass_meta[ri];
                let base = 250 + ri * 8;
                let r_min = st[base + 2];
                let r_max = st[base + 3];
                let r_fade = st[base + 4];
                let items_per_cell = (st[base + 5].round() as usize).clamp(1, max_items);
                let den_x = st[base + 6];
                let den_y = st[base + 7];
                let g_mask = ((4096.0 / cell).round() as i32) - 1;
                if is_low_tier {
                    self.gl.use_program(gl, PROG_GRASS_CARD_T0)?;
                    self.gl
                        .set_f32(gl, PROG_GRASS_CARD_T0, UniformSlot::GR, g_r);
                    self.gl
                        .set_i32(gl, PROG_GRASS_CARD_T0, UniformSlot::GMask, g_mask);
                    self.gl
                        .set_f32(gl, PROG_GRASS_CARD_T0, UniformSlot::GCell, cell);
                    self.gl.set_vec4(
                        gl,
                        PROG_GRASS_CARD_T0,
                        UniformSlot::GRing,
                        [r_min, r_max, r_fade, items_per_cell as f32],
                    );
                    self.gl
                        .set_vec2(gl, PROG_GRASS_CARD_T0, UniformSlot::GDen, [den_x, den_y]);
                    self.gl
                        .set_f32(gl, PROG_GRASS_CARD_T0, UniformSlot::GId, ri as f32);
                    self.gl
                        .set_f32(gl, PROG_GRASS_CARD_T0, UniformSlot::GPer, per);
                    let mut ring_cells = 0i64;
                    for &(offset, count, k) in &grass_runs[ri] {
                        self.gl
                            .draw_static_cells(gl, mesh_id, offset, count, per_item_indices * k);
                        grass_tile_runs += 1;
                        ring_cells += i64::from(count);
                    }
                    grass_ring_instances[ri] = ring_cells;
                    grass_instances += ring_cells;
                } else {
                    self.gl
                        .draw_grass_card(gl, ri - 1, baked_grass_cards[ri - 1], per)?;
                    let ring_cells: i64 =
                        grass_runs[ri].iter().map(|&(_, c, _)| i64::from(c)).sum();
                    grass_tile_runs += grass_runs[ri].len();
                    grass_ring_instances[ri] = ring_cells;
                    grass_instances += ring_cells;
                }
            }
        }

        // 2C. T2-T3 Flowers pass (pre-baked via TF -> drawn instanced)
        if !is_low_tier {
            for fi in 0..2 {
                let (_, count) = flower_ranges[fi];
                if baked_flowers[fi] <= 0 {
                    continue;
                }
                self.gl.draw_flowers(gl, baked_flowers[fi], fi == 0)?;
                flower_tile_runs += 1;
                flower_pass_instances[fi] = i64::from(count);
                flower_instances += i64::from(count);
            }
        }

        // 6. Blobs pass: blob_near first, then blob_far (zero gl_FragDepth -> Hardware Early-Z!)
        let lod_half = CHUNK * 0.75;
        let lod_near_max_sq = (LOD_FAR + lod_half).powi(2);
        let lod_far_min_sq = if is_low_tier {
            -1.0
        } else {
            (LOD_NEAR - lod_half).max(0.0).powi(2)
        };

        if !is_low_tier {
            self.gl.use_program(gl, PROG_BLOB_NEAR)?;
            self.gl.set_vec3(
                gl,
                PROG_BLOB_NEAR,
                UniformSlot::Lod,
                [0.0, LOD_NEAR, LOD_FAR],
            );
            for &(d2, key, hide) in &vis_chunks {
                if let Some(c) = self.chunks.get(&key)
                    && (d2 < lod_near_max_sq || c.buffers.far_vao.is_none())
                {
                    let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                    self.gl.set_vec3(gl, PROG_BLOB_NEAR, UniformSlot::Off, off);
                    self.gl.set_f32(gl, PROG_BLOB_NEAR, UniformSlot::Hide, hide);
                    self.gl.draw_chunk_blobs(gl, &c.buffers, false);
                }
            }
            for &(d2, idx, hide) in &old_vis {
                let c = &self.old_chunks[idx];
                if d2 < lod_near_max_sq || c.buffers.far_vao.is_none() {
                    let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                    self.gl.set_vec3(gl, PROG_BLOB_NEAR, UniformSlot::Off, off);
                    self.gl.set_f32(gl, PROG_BLOB_NEAR, UniformSlot::Hide, hide);
                    self.gl.draw_chunk_blobs(gl, &c.buffers, false);
                }
            }
        }

        let blob_far_prog = if is_low_tier {
            PROG_BLOB_FAR_T0
        } else {
            PROG_BLOB_FAR
        };
        self.gl.use_program(gl, blob_far_prog)?;
        self.gl.set_vec3(
            gl,
            blob_far_prog,
            UniformSlot::Lod,
            if is_low_tier {
                [1.0, 0.0, 0.0]
            } else {
                [1.0, LOD_NEAR, LOD_FAR]
            },
        );
        self.batch_far_keys_scratch.clear();
        for &(d2, key, hide) in &vis_chunks {
            if !is_low_tier && hide.abs() > 1e-4 {
                continue;
            }
            if let Some(c) = self.chunks.get(&key)
                && d2 > lod_far_min_sq
                && (is_low_tier || c.buffers.far_vao.is_some())
            {
                let use_far = c.buffers.far_vao.is_some();
                let has_data = if use_far {
                    !c.fi.is_empty()
                } else {
                    !c.bi.is_empty()
                };
                if has_data {
                    self.batch_far_keys_scratch.push((
                        key,
                        chunk_wrap_sign(c.oz, cam_mod[1]),
                        use_far,
                    ));
                }
            }
        }
        if !self.batch_far_keys_scratch.is_empty() {
            self.batch_far_keys_scratch.sort_unstable();
            if self.blob_far_batch_gen != self.chunks_gen
                || self.blob_far_batch_keys != self.batch_far_keys_scratch
            {
                self.batch_verts_scratch.clear();
                self.batch_indices_scratch.clear();
                for &(key, wrap, use_far) in &self.batch_far_keys_scratch {
                    if let Some(c) = self.chunks.get(&key) {
                        let (src_v, src_i) = if use_far {
                            (&c.fv, &c.fi)
                        } else {
                            (&c.bv, &c.bi)
                        };
                        let base_v = (self.batch_verts_scratch.len() / BLOB_STRIDE) as u32;
                        let ox = c.ox;
                        let oz = c.oz + (wrap as f32) * WRAP;
                        let start = self.batch_verts_scratch.len();
                        self.batch_verts_scratch.extend_from_slice(src_v);
                        let slice = &mut self.batch_verts_scratch[start..];
                        for v in slice.as_chunks_mut::<BLOB_STRIDE>().0 {
                            v[0] += ox;
                            v[2] += oz;
                            v[9] += ox;
                            v[11] += oz;
                            v[13] += ox;
                            v[15] += oz;
                        }
                        self.batch_indices_scratch
                            .extend(src_i.iter().map(|&idx| idx + base_v));
                    }
                }
                self.gl.upload_blob_far_batch(
                    gl,
                    &self.batch_verts_scratch,
                    &self.batch_indices_scratch,
                );
                self.blob_far_batch_keys.clear();
                self.blob_far_batch_keys
                    .extend_from_slice(&self.batch_far_keys_scratch);
                self.blob_far_batch_gen = self.chunks_gen;
            }
            self.gl.set_vec3(
                gl,
                blob_far_prog,
                UniformSlot::Off,
                [-cam_mod[0], -cam_y, -cam_mod[1]],
            );
            self.gl.set_f32(gl, blob_far_prog, UniformSlot::Hide, 0.0);
            self.gl.draw_blob_far_batch(gl);
        }
        if !is_low_tier {
            for &(d2, key, hide) in &vis_chunks {
                if hide.abs() <= 1e-4 {
                    continue;
                }
                if let Some(c) = self.chunks.get(&key)
                    && c.buffers.far_vao.is_some()
                    && d2 > lod_far_min_sq
                {
                    let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                    self.gl.set_vec3(gl, blob_far_prog, UniformSlot::Off, off);
                    self.gl.set_f32(gl, blob_far_prog, UniformSlot::Hide, hide);
                    self.gl.draw_chunk_blobs(gl, &c.buffers, true);
                }
            }
        }
        for &(d2, idx, hide) in &old_vis {
            let c = &self.old_chunks[idx];
            if (is_low_tier || c.buffers.far_vao.is_some()) && d2 > lod_far_min_sq {
                let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                self.gl.set_vec3(gl, blob_far_prog, UniformSlot::Off, off);
                self.gl.set_f32(gl, blob_far_prog, UniformSlot::Hide, hide);
                let use_far = c.buffers.far_vao.is_some();
                self.gl.draw_chunk_blobs(gl, &c.buffers, use_far);
            }
        }

        // Particles pass
        let part_count = (st[962].round() as usize).min(12);
        let vis_chunk_count = vis_chunks.len();
        self.vis_chunks_scratch = vis_chunks;
        self.sh_chunks_scratch = sh_chunks;
        self.old_vis_scratch = old_vis;
        self.last_stats = MeadowDrawStats {
            total_chunks: self.chunks.len(),
            visible_chunks: vis_chunk_count,
            pending_chunks: self.pending_keys.len(),
            grass_tile_runs,
            grass_instances,
            grass_ring_instances,
            flower_tile_runs,
            flower_instances,
            flower_pass_instances,
            particle_passes: part_count,
            shadow_rendered: need_shadow,
        };
        if part_count > 0 && st.len() >= 963 + part_count * 23 {
            self.gl.use_program(gl, PROG_PART)?;
            self.gl
                .set_vec3(gl, PROG_PART, UniformSlot::PCam, [st[11], st[12], st[13]]);
            for pi in 0..part_count {
                let p = 963 + pi * 23;
                let pi_val = st[p + 21];
                let count = st[p + 22].round() as i32;
                if count <= 0 || pi_val <= 0.0 {
                    continue;
                }
                self.gl.set_vec4(
                    gl,
                    PROG_PART,
                    UniformSlot::PK,
                    [st[p], st[p + 1], st[p + 2], st[p + 3]],
                );
                self.gl.set_vec4(
                    gl,
                    PROG_PART,
                    UniformSlot::PK2,
                    [st[p + 4], st[p + 5], st[p + 6], st[p + 7]],
                );
                self.gl.set_vec4(
                    gl,
                    PROG_PART,
                    UniformSlot::PV,
                    [st[p + 8], st[p + 9], st[p + 10], st[p + 11]],
                );
                self.gl.set_vec3(
                    gl,
                    PROG_PART,
                    UniformSlot::POff,
                    [st[p + 12], st[p + 13], st[p + 14]],
                );
                self.gl.set_vec3(
                    gl,
                    PROG_PART,
                    UniformSlot::PC0,
                    [st[p + 15], st[p + 16], st[p + 17]],
                );
                self.gl.set_vec3(
                    gl,
                    PROG_PART,
                    UniformSlot::PC1,
                    [st[p + 18], st[p + 19], st[p + 20]],
                );
                self.gl.set_f32(gl, PROG_PART, UniformSlot::PI, pi_val);
                self.gl.draw_static(gl, StaticMeshId::Part, Some(count));
            }
        }

        // Sky pass (LEQUAL, depth_mask false, uZ = 0.99999)
        let sky_prog = if is_t0 { PROG_SKY_T0 } else { PROG_SKY };
        self.gl.set_depth_test(gl, true, glow::LEQUAL, false);
        self.gl.use_program(gl, sky_prog)?;
        self.gl.set_f32(gl, sky_prog, UniformSlot::Z, 0.99999);
        self.gl
            .set_vec3(gl, sky_prog, UniformSlot::Zen, [st[79], st[80], st[81]]);
        self.gl
            .set_vec3(gl, sky_prog, UniformSlot::Hor, [st[82], st[83], st[84]]);
        self.gl
            .set_vec2(gl, sky_prog, UniformSlot::TanFov, cam_m.tan_fov);
        let sun_dir = norm3([st[85], st[86], st[87]]);
        let moon_dir = norm3([st[88], st[89], st[90]]);
        self.gl.set_vec3(gl, sky_prog, UniformSlot::SunPos, sun_dir);
        self.gl
            .set_vec3(gl, sky_prog, UniformSlot::MoonPos, moon_dir);
        self.gl.set_vec4(
            gl,
            sky_prog,
            UniformSlot::Sky2,
            [st[91], st[92], st[93], st[94]],
        );
        self.gl.set_vec3(
            gl,
            sky_prog,
            UniformSlot::CloudCol,
            [st[115], st[116], st[117]],
        );
        self.gl.set_vec4(
            gl,
            sky_prog,
            UniformSlot::SkyWx,
            [st[103], st[104], st[105], st[106]],
        );
        if !is_t0 {
            self.gl.set_vec4(
                gl,
                sky_prog,
                UniformSlot::Realm,
                [st[95], st[96], st[97], st[98]],
            );
            self.gl
                .set_vec4_slice(gl, sky_prog, UniformSlot::Met, &st[130..178]);
            self.gl
                .set_vec3_slice(gl, sky_prog, UniformSlot::MetS, &st[178..214]);
            self.gl
                .set_vec3_slice(gl, sky_prog, UniformSlot::MetE, &st[214..250]);
            self.gl.set_vec4(
                gl,
                sky_prog,
                UniformSlot::Bolt,
                [st[99], st[100], st[101], st[102]],
            );
            self.gl.set_vec4(
                gl,
                sky_prog,
                UniformSlot::Bow,
                [st[111], st[112], st[113], st[114]],
            );
            self.gl.set_vec4(
                gl,
                sky_prog,
                UniformSlot::SkyWx2,
                [st[107], st[108], st[109], st[110]],
            );
        }
        self.gl.draw_tri(gl);
        self.gl.set_depth_test(gl, false, glow::LESS, true);

        let ray_strength = st[125];
        let has_rays = st[122] > 0.5 && ray_strength > 0.003;
        if !has_rays {
            self.gl.invalidate_depth_attachment(gl, scene_fbo);
        }

        let bw = (art_w >> 1).max(1);
        let bh = (art_h >> 1).max(1);
        let bloom_tex = if !is_t0 {
            let b0_fbo = self.gl.bloom_targets[0].as_ref().expect("b0").fbo;
            let b0_tex = self.gl.bloom_targets[0].as_ref().expect("b0").texture;
            let b1_fbo = self.gl.bloom_targets[1].as_ref().expect("b1").fbo;
            let b1_tex = self.gl.bloom_targets[1].as_ref().expect("b1").texture;

            // Bright pass -> b0
            self.gl.bind_fbo(gl, Some(b0_fbo), bw, bh);
            self.gl.invalidate_color_attachments(gl, 1);
            self.gl.use_program(gl, PROG_BRIGHT)?;
            self.gl.set_f32(gl, PROG_BRIGHT, UniformSlot::Z, 0.0);
            self.gl.set_vec2(
                gl,
                PROG_BRIGHT,
                UniformSlot::Texel,
                [1.0 / art_w as f32, 1.0 / art_h as f32],
            );
            self.gl.bind_tex(gl, tu::SCENE, Some(scene_tex));
            self.gl.draw_tri(gl);

            // Blur H: b0 -> b1, Blur V: b1 -> b0
            self.gl.use_program(gl, PROG_BLUR)?;
            self.gl.set_f32(gl, PROG_BLUR, UniformSlot::Z, 0.0);
            self.gl.bind_fbo(gl, Some(b1_fbo), bw, bh);
            self.gl.invalidate_color_attachments(gl, 1);
            self.gl
                .set_vec2(gl, PROG_BLUR, UniformSlot::Dir, [1.0 / bw as f32, 0.0]);
            self.gl.bind_tex(gl, tu::BLOOM, Some(b0_tex));
            self.gl.draw_tri(gl);

            self.gl.bind_fbo(gl, Some(b0_fbo), bw, bh);
            self.gl.invalidate_color_attachments(gl, 1);
            self.gl
                .set_vec2(gl, PROG_BLUR, UniformSlot::Dir, [0.0, 1.0 / bh as f32]);
            self.gl.bind_tex(gl, tu::BLOOM, Some(b1_tex));
            self.gl.draw_tri(gl);
            b0_tex
        } else {
            ctx.gl_handles().fallback_tex
        };

        // Rays pass (optional, only when enabled by tier and sun/moon ray is visible)
        let rays_tex = if has_rays {
            let rfbo = self.gl.rays_target.as_ref().expect("rays").fbo;
            let rtex = self.gl.rays_target.as_ref().expect("rays").texture;
            self.gl.bind_fbo(gl, Some(rfbo), bw, bh);
            self.gl.invalidate_color_attachments(gl, 1);
            self.gl.use_program(gl, PROG_RAYS)?;
            self.gl.set_f32(gl, PROG_RAYS, UniformSlot::Z, 0.0);
            self.gl.bind_tex(gl, tu::SCENE, Some(scene_tex));
            self.gl.bind_tex(gl, tu::DEPTH, Some(depth_tex));
            self.gl.set_vec4(
                gl,
                PROG_RAYS,
                UniformSlot::Ray,
                [st[123], st[124], ray_strength, st[126]],
            );
            self.gl.set_vec3(
                gl,
                PROG_RAYS,
                UniformSlot::RayCol,
                [st[127], st[128], st[129]],
            );
            self.gl.set_f32(gl, PROG_RAYS, UniformSlot::Asp, aspect);
            self.gl.set_i32(gl, PROG_RAYS, UniformSlot::RaySteps, 14);
            self.gl.draw_tri(gl);
            self.gl.invalidate_depth_attachment(gl, scene_fbo);
            rtex
        } else {
            ctx.gl_handles().fallback_tex
        };

        // Post pass -> post_fbo
        let post_fbo = self.gl.post_target.as_ref().expect("post").fbo;
        let post_tex = self.gl.post_target.as_ref().expect("post").texture;
        self.gl.bind_fbo(gl, Some(post_fbo), post_w, post_h);
        self.gl.invalidate_color_attachments(gl, 1);
        self.gl.use_program(gl, PROG_POST)?;
        self.gl.set_f32(gl, PROG_POST, UniformSlot::Z, 0.0);
        self.gl.bind_tex(gl, tu::SCENE, Some(scene_tex));
        self.gl.bind_tex(gl, tu::BLOOM, Some(bloom_tex));
        self.gl.bind_tex(gl, tu::RAYS, Some(rays_tex));
        self.gl.set_f32(
            gl,
            PROG_POST,
            UniformSlot::RayK,
            if has_rays { 1.0 } else { 0.0 },
        );
        self.gl.set_vec2(
            gl,
            PROG_POST,
            UniformSlot::Art,
            [art_w as f32, art_h as f32],
        );
        self.gl.set_vec2(
            gl,
            PROG_POST,
            UniformSlot::Screen,
            [post_w as f32, post_h as f32],
        );
        self.gl.set_f32(gl, PROG_POST, UniformSlot::Scale, px_scale);
        self.gl.set_vec2(
            gl,
            PROG_POST,
            UniformSlot::Off,
            [
                (art_w as f32 * px_scale - post_w as f32) * 0.5,
                (art_h as f32 * px_scale - post_h as f32) * 0.5,
            ],
        );
        self.gl.set_f32(gl, PROG_POST, UniformSlot::Flash, st[121]);
        self.gl.set_f32(
            gl,
            PROG_POST,
            UniformSlot::Bloom,
            if is_t0 { 0.0 } else { 1.0 },
        );
        self.gl.set_vec3(
            gl,
            PROG_POST,
            UniformSlot::FlashCol,
            [st[118], st[119], st[120]],
        );
        self.gl.draw_tri(gl);

        ctx.finish_sdr_post(
            &prep.snapshot,
            prep.profile,
            post_fbo,
            post_tex,
            post_w,
            post_h,
            width,
            height,
            true,
            destination,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrices_projection_and_basis_sanity() {
        let m = matrices([0.0, 0.0, 1.0], 16.0 / 9.0, 240);
        assert!(m.vp.iter().all(|v| v.is_finite()));
        assert!(m.px_ang > 0.0);
        assert!((m.tan_fov[0] / m.tan_fov[1] - 16.0 / 9.0).abs() < 1e-4);
        // Dot products of orthonormal basis vectors
        let dot_rf = m.r[0] * m.f[0] + m.r[1] * m.f[1] + m.r[2] * m.f[2];
        let dot_uf = m.u[0] * m.f[0] + m.u[1] * m.f[1] + m.u[2] * m.f[2];
        assert!(dot_rf.abs() < 1e-5);
        assert!(dot_uf.abs() < 1e-5);
    }

    #[test]
    fn frustum_planes_inside_edge_and_outside() {
        let m = matrices([0.0, 0.0, 1.0], 16.0 / 9.0, 240);
        let planes = frustum_planes(&m.vp);

        // Clearly inside in front of camera
        assert!(in_planes(&planes, 0.0, 0.0, 20.0, 0.5));
        // Clearly behind near plane (outside)
        assert!(!in_planes(&planes, 0.0, 0.0, -5.0, 0.5));
        // On right frustum edge at z = 20: half_w = 20 * tan_fov[0]; sphere with radius 2.0 overlaps
        let edge_x = 20.0 * m.tan_fov[0];
        assert!(in_planes(&planes, edge_x + 0.5, 0.0, 20.0, 2.0));
        // Far outside right edge
        assert!(!in_planes(&planes, edge_x + 20.0, 0.0, 20.0, 1.0));
    }

    #[test]
    fn compact_visible_cells_has_zero_false_culling() {
        let terrain = Terrain::new(42);
        let cam_mod = [12.3f32, -7.8f32];
        let cam_y = terrain.height(cam_mod[0], cam_mod[1]) + 1.65;
        let m = matrices([0.3, -0.05, 0.95], 16.0 / 9.0, 240);
        let planes = frustum_planes(&m.vp);

        for &(cell, r_min, r_max, h_max) in &[
            (0.5f32, 0.0f32, 15.0f32, 2.5f32),
            (1.0f32, 7.0f32, 41.0f32, 2.5f32),
            (2.0f32, 31.0f32, 73.0f32, 2.5f32),
        ] {
            let half_r = (r_max / cell).ceil() as i32;
            let g = half_r * 2 + 1;
            let bx = (cam_mod[0] / cell).floor() as i32 - half_r;
            let bz = (cam_mod[1] / cell).floor() as i32 - half_r;

            let mut hm_cache = vec![0.0f32; FIELD_DIM * FIELD_DIM];
            let field_orig = [
                ((cam_mod[0] - 256.0) / 16.0).floor() * 16.0 + 128.0,
                ((cam_mod[1] - 256.0) / 16.0).floor() * 16.0 + 128.0,
            ];
            bake_height_cache(&terrain, field_orig, &mut hm_cache);

            let mut cells = Vec::new();
            collect_visible_cells(
                bx, bz, g, cell, cam_mod, cam_y, r_min, r_max, h_max, &terrain, &hm_cache,
                field_orig, &planes, &mut cells,
            );
            assert!(!cells.is_empty());

            let set: HashSet<(i32, i32)> = cells
                .iter()
                .map(|c| (c[0].round() as i32, c[1].round() as i32))
                .collect();
            assert_eq!(set.len(), cells.len(), "Duplicate cell emitted");

            // Every cell whose center is inside the camera frustum and within [r_min, r_max]
            // MUST be included in the compact cell list (zero false culling).
            for iz in 0..g {
                for ix in 0..g {
                    let kx = bx + ix;
                    let kz = bz + iz;
                    let wx = (kx as f32 + 0.5) * cell;
                    let wz = (kz as f32 + 0.5) * cell;
                    let cx = wx - cam_mod[0];
                    let cz = wz - cam_mod[1];
                    let dist = cx.hypot(cz);
                    if dist >= r_min && dist <= r_max {
                        let gy = terrain.height(wx, wz) - cam_y;
                        if in_planes(&planes, cx, gy + h_max * 0.5, cz, 0.0) {
                            assert!(
                                set.contains(&(kx, kz)),
                                "False cull for cell ({kx}, {kz}) at dist={dist:.2} (cell={cell}, r=[{r_min}, {r_max}])"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn wrapped_chunk_offset_reconstructs_camera_relative_tree_coords() {
        let wrap_dz = |mut dz: f32| {
            if dz > WRAP * 0.5 {
                dz -= WRAP;
            } else if dz < -WRAP * 0.5 {
                dz += WRAP;
            }
            dz
        };

        let cases = [
            // Nonzero chunk (kx = -3, kz = 5)
            (
                -3i32,
                5i32,
                [14.2f32, 168.5f32],
                12.75f32,
                [9.4f32, 8.3f32, 21.6f32],
            ),
            // Wrap boundary: kz = 127 with cam_mod[1] = 2.0
            (2, 127, [-5.5, 2.0], 6.4, [18.25, 4.1, 15.75]),
            // Reverse wrap boundary: kz = 0 with cam_mod[1] = WRAP - 2.0
            (-1, 0, [3.0, WRAP - 2.0], 9.1, [4.5, 11.2, 12.0]),
        ];

        for (kx, kz, cam_mod, cam_y, local_tree) in cases {
            let ox = kx as f32 * CHUNK;
            let oz = kz as f32 * CHUNK;
            let tx = ox + local_tree[0];
            let ty = local_tree[1];
            let tz = oz + local_tree[2];

            let u_off = chunk_world_offset(ox, oz, cam_mod, cam_y);
            let rel_x = (tx - ox) + u_off[0];
            let rel_y = ty + u_off[1];
            let rel_z = (tz - oz) + u_off[2];

            let expected_x = tx - cam_mod[0];
            let expected_y = ty - cam_y;
            let expected_z = wrap_dz(tz - cam_mod[1]);

            assert!(
                (rel_x - expected_x).abs() < 1e-5,
                "X mismatch for chunk ({kx}, {kz}): got {rel_x}, expected {expected_x}"
            );
            assert!(
                (rel_y - expected_y).abs() < 1e-5,
                "Y mismatch for chunk ({kx}, {kz}): got {rel_y}, expected {expected_y}"
            );
            assert!(
                (rel_z - expected_z).abs() < 1e-5,
                "Z mismatch for chunk ({kx}, {kz}): got {rel_z}, expected {expected_z}"
            );
        }
    }
}
