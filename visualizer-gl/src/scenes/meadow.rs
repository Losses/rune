//! Meadow native OpenGL scene pipeline.

use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use anyhow::Result;
use visualizer::DeviceTier;
use visualizer::meadow::trees::{CHUNK, ChunkMesh, Forest};
use visualizer::meadow::world::{Terrain, WRAP, Zones};

use crate::meadow_gl::{
    ChunkGpuBuffers, MeadowGl, PROG_BLOB, PROG_BLUR, PROG_BRIGHT, PROG_FLOWER, PROG_GRASS,
    PROG_GROUND, PROG_HM, PROG_PART, PROG_POST, PROG_RAYS, PROG_SHADOW, PROG_SKY, PROG_TREE,
    StaticMeshId, tu,
};
use crate::renderer::{RenderDestination, ScenePassContext};

pub(crate) const FOVY_RAD: f32 = 62.0 * PI / 180.0;
pub(crate) const NEAR_PLANE: f32 = 0.08;
pub(crate) const FAR_PLANE: f32 = 700.0;
const WRAP_CHUNKS: i32 = (WRAP / CHUNK) as i32;
const SHADOW_SIZE: f32 = 160.0;
const LOD_NEAR: f32 = 58.0;
const LOD_FAR: f32 = 76.0;
const CARD_BLADES: f32 = 12.0;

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

const FIELD_DIM: usize = 128;
const FIELD_STEP: f32 = 2.0;

#[derive(Clone, Copy, Debug)]
struct MeadowTierBudget {
    grass_den_near_mid: f32,
    grass_den_far: f32,
    flower_per: f32,
    flower_near_r: f32,
    view_d_cap: f32,
    shadow_size: u32,
    enable_rays: bool,
    ray_steps: i32,
    chunk_upload_budget: usize,
}

impl MeadowTierBudget {
    const fn from_tier(tier: DeviceTier) -> Self {
        match tier {
            DeviceTier::T0 => Self {
                grass_den_near_mid: 0.55,
                grass_den_far: 0.50,
                flower_per: 4.0,
                flower_near_r: 0.0,
                view_d_cap: 150.0,
                shadow_size: 256,
                enable_rays: false,
                ray_steps: 0,
                chunk_upload_budget: 1,
            },
            DeviceTier::T1 => Self {
                grass_den_near_mid: 0.75,
                grass_den_far: 0.75,
                flower_per: 5.0,
                flower_near_r: 8.0,
                view_d_cap: 175.0,
                shadow_size: 384,
                enable_rays: true,
                ray_steps: 8,
                chunk_upload_budget: 2,
            },
            DeviceTier::T2 => Self {
                grass_den_near_mid: 0.90,
                grass_den_far: 0.90,
                flower_per: 6.0,
                flower_near_r: 12.0,
                view_d_cap: 200.0,
                shadow_size: 512,
                enable_rays: true,
                ray_steps: 10,
                chunk_upload_budget: 3,
            },
            DeviceTier::T3 => Self {
                grass_den_near_mid: 1.0,
                grass_den_far: 1.0,
                flower_per: 7.0,
                flower_near_r: 12.0,
                view_d_cap: f32::INFINITY,
                shadow_size: 512,
                enable_rays: true,
                ray_steps: 14,
                chunk_upload_budget: 3,
            },
        }
    }
}

/// Bilinearly sample the 256x256 `GL_LINEAR` + `GL_REPEAT` noise texture at
/// unnormalized texel-space coordinate `(px, py)` matching GLSL
/// `sn(p) = texture(uNoise, p * (1.0 / 256.0)).r`.
#[inline]
pub(crate) fn sample_noise_bilinear(noise: &[u8], px: f32, py: f32) -> f32 {
    let tx = px - 0.5;
    let ty = py - 0.5;
    let ix0 = tx.floor() as i32;
    let iy0 = ty.floor() as i32;
    let fx = tx - ix0 as f32;
    let fy = ty - iy0 as f32;

    let x0 = (ix0 & 255) as usize;
    let x1 = ((ix0 + 1) & 255) as usize;
    let y0 = ((iy0 & 255) as usize) << 8;
    let y1 = (((iy0 + 1) & 255) as usize) << 8;

    let v00 = noise[y0 | x0] as f32;
    let v10 = noise[y0 | x1] as f32;
    let v01 = noise[y1 | x0] as f32;
    let v11 = noise[y1 | x1] as f32;

    let top = v00 + (v10 - v00) * fx;
    let bot = v01 + (v11 - v01) * fx;
    (top + (bot - top) * fy) * (1.0 / 255.0)
}

fn bake_tall_and_height_cache(
    terrain: &Terrain,
    field_orig: [f32; 2],
    tall_out: &mut [u8],
    hm_out: &mut [f32],
) {
    let noise = &terrain.table[..];
    if noise.len() < 256 * 256
        || tall_out.len() < FIELD_DIM * FIELD_DIM
        || hm_out.len() < FIELD_DIM * FIELD_DIM
    {
        return;
    }
    for iz in 0..FIELD_DIM {
        let wz = field_orig[1] + (iz as f32 + 0.5) * FIELD_STEP;
        let tall_row = &mut tall_out[iz * FIELD_DIM..(iz + 1) * FIELD_DIM];
        let hm_row = &mut hm_out[iz * FIELD_DIM..(iz + 1) * FIELD_DIM];
        let wz125 = wz * 0.125;
        let wz5 = wz * 0.5;
        for (ix, (dst_tall, dst_hm)) in tall_row.iter_mut().zip(hm_row.iter_mut()).enumerate() {
            let wx = field_orig[0] + (ix as f32 + 0.5) * FIELD_STEP;
            let tall = 0.7
                + 0.45 * sample_noise_bilinear(noise, wx * 0.125, wz125)
                + 0.2 * sample_noise_bilinear(noise, wx * 0.5, wz5);
            let norm = (tall * (1.0 / 1.5)).clamp(0.0, 1.0);
            *dst_tall = (norm * 255.0 + 0.5) as u8;
            *dst_hm = terrain.height(wx, wz);
        }
    }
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

pub(crate) fn bake_field_texture(
    noise: &[u8],
    field_orig: [f32; 2],
    time: f32,
    wind_t: f32,
    gust_w: f32,
    tall_cache: &[u8],
    out_rgba: &mut [u8],
) {
    if noise.len() < 256 * 256
        || tall_cache.len() < FIELD_DIM * FIELD_DIM
        || out_rgba.len() < FIELD_DIM * FIELD_DIM * 4
    {
        return;
    }
    const DIR_X: f32 = 0.844;
    const DIR_Y: f32 = 0.537;
    let gust_scale = 0.6 + 0.4 * gust_w;
    let t_wind_shift = wind_t * 1.4;
    let sn_a_ox = wind_t * 0.02;
    let sn_b_ox = -DIR_X * wind_t * 0.9;
    let sn_b_oy = -DIR_Y * wind_t * 0.9;
    let t16 = time * 1.6;
    let t09 = time * 0.9;
    let (s_d1, c_d1) = (0.21 * FIELD_STEP).sin_cos();
    let (s_d2, c_d2) = (0.07 * FIELD_STEP).sin_cos();
    let wx0 = field_orig[0] + 0.5 * FIELD_STEP;

    for iz in 0..FIELD_DIM {
        let wz = field_orig[1] + (iz as f32 + 0.5) * FIELD_STEP;
        let wz0625 = wz * 0.0625;
        let wz_dot = wz * DIR_Y * 0.12 - t_wind_shift;
        let wz_sn_b = wz0625 + sn_b_oy;
        let (mut s1, mut c1) = (wx0 * 0.21 + wz * 0.13 + t16).sin_cos();
        let (mut s2, mut c2) = (wx0 * 0.07 - wz * 0.19 + t09).sin_cos();
        let tall_row = &tall_cache[iz * FIELD_DIM..(iz + 1) * FIELD_DIM];
        let rgba_row = &mut out_rgba[iz * FIELD_DIM * 4..(iz + 1) * FIELD_DIM * 4];

        for (ix, (&tall_byte, dst)) in tall_row
            .iter()
            .zip(rgba_row.as_chunks_mut::<4>().0)
            .enumerate()
        {
            let wx = field_orig[0] + (ix as f32 + 0.5) * FIELD_STEP;
            let wx0625 = wx * 0.0625;
            let sn_a = sample_noise_bilinear(noise, wx0625 + sn_a_ox, wz0625);
            let a = wx * (DIR_X * 0.12) + wz_dot + (sn_a - 0.5) * 7.0;
            let s = 0.5 + 0.5 * a.sin();
            let sn_b = sample_noise_bilinear(noise, wx0625 + sn_b_ox, wz_sn_b);
            let ww = (s * s * s * (0.3 + 1.4 * sn_b) * gust_scale).clamp(0.0, 1.0);

            let wn = s1 + 0.6 * s2;
            let mag = (0.1 + 0.06 * wn) * gust_scale + ww * 0.3;
            let gx = ((DIR_X * mag) * 0.5 + 0.5).clamp(0.0, 1.0);
            let gy = ((DIR_Y * mag) * 0.5 + 0.5).clamp(0.0, 1.0);

            dst[0] = (ww * 255.0 + 0.5) as u8;
            dst[1] = (gx * 255.0 + 0.5) as u8;
            dst[2] = (gy * 255.0 + 0.5) as u8;
            dst[3] = tall_byte;

            let ns1 = s1 * c_d1 + c1 * s_d1;
            let nc1 = c1 * c_d1 - s1 * s_d1;
            s1 = ns1;
            c1 = nc1;
            let ns2 = s2 * c_d2 + c2 * s_d2;
            let nc2 = c2 * c_d2 - s2 * s_d2;
            s2 = ns2;
            c2 = nc2;
        }
    }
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
    const T: i32 = 8;
    let nt = (g + T - 1) / T;
    let tw = T as f32 * cell;
    let hw = tw * 0.5;
    let tile_r = (hw * 1.42).hypot(hw * 0.6 + h_max * 0.5 + 3.0);
    let hc = cell * 0.5;
    let cell_r = (cell * 0.71).hypot(h_max * 0.5 + 1.5);

    for tz in 0..nt {
        let z0 = tz * T;
        let z_end = (z0 + T).min(g);
        let tcz = (base_z + z0) as f32 * cell + hw - cam_mod[1];
        for tx in 0..nt {
            let x0 = tx * T;
            let x_end = (x0 + T).min(g);
            let tcx = (base_x + x0) as f32 * cell + hw - cam_mod[0];
            let t_near = (tcx.abs() - hw).max(0.0).hypot((tcz.abs() - hw).max(0.0));
            let t_far = (tcx.abs() + hw).hypot(tcz.abs() + hw);
            if t_near > r_max || t_far < r_min {
                continue;
            }
            let t_gy = fast_height(
                terrain,
                hm_cache,
                field_orig,
                tcx + cam_mod[0],
                tcz + cam_mod[1],
            ) - cam_y;
            if !in_planes(planes, tcx, t_gy + h_max * 0.5, tcz, tile_r) {
                continue;
            }

            for iz in z0..z_end {
                let kz = base_z + iz;
                let wz = (kz as f32 + 0.5) * cell;
                let cz = wz - cam_mod[1];
                let cz_abs = cz.abs();
                let cz_near = (cz_abs - hc).max(0.0);
                let cz_far = cz_abs + hc;
                for ix in x0..x_end {
                    let kx = base_x + ix;
                    let wx = (kx as f32 + 0.5) * cell;
                    let cx = wx - cam_mod[0];
                    let cx_abs = cx.abs();
                    let near = (cx_abs - hc).max(0.0).hypot(cz_near);
                    let far = (cx_abs + hc).hypot(cz_far);
                    if near > r_max || far < r_min {
                        continue;
                    }
                    let gy = fast_height(terrain, hm_cache, field_orig, wx, wz) - cam_y;
                    if in_planes(planes, cx, gy + h_max * 0.5, cz, cell_r) {
                        out.push([kx as f32, kz as f32]);
                    }
                }
            }
        }
    }
}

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
    kx: i32,
    kz: i32,
    now_ms: f64,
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
    pub flower_tile_runs: usize,
    pub flower_instances: i64,
    pub particle_passes: usize,
    pub shadow_rendered: bool,
}

pub(crate) struct MeadowScene {
    gl: MeadowGl,
    seed: u32,
    noise_uploaded: bool,
    hm_orig: [f32; 2],
    hm_dirty: bool,
    field_tall_dirty: bool,
    field_tall: Vec<u8>,
    field_hm: Vec<f32>,
    field_rgba: Vec<u8>,
    cell_scratch: Vec<[f32; 2]>,
    chunks_gen: u64,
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
    pending_keys: HashSet<(i32, i32)>,
    rx: Receiver<ChunkMesh>,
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
        let gl = MeadowGl::create(ctx.gl(), ctx.dialect())?;
        let terrain = Arc::new(Terrain::new(seed));
        let zones = Arc::new(Zones::new(seed, 0.0));
        let forest = Arc::new(Forest::new(seed));

        let (tx_job, rx_job) = mpsc::channel::<ChunkJob>();
        let (tx_res, rx_res) = mpsc::channel::<ChunkMesh>();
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
                    let mesh =
                        job.forest
                            .build(job.kx, job.kz, &job.terrain, &job.zones, job.now_ms);
                    if tx_out.send(mesh).is_err() {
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
            field_tall_dirty: true,
            field_tall: vec![0u8; FIELD_DIM * FIELD_DIM],
            field_hm: vec![0.0f32; FIELD_DIM * FIELD_DIM],
            field_rgba: vec![0u8; FIELD_DIM * FIELD_DIM * 4],
            cell_scratch: Vec::with_capacity(2048),
            chunks_gen: 1,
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

    pub(crate) fn destroy(&mut self, gl: &glow::Context) {
        for c in self.chunks.values() {
            self.gl.destroy_chunk_safe(gl, &c.buffers);
        }
        self.chunks.clear();
        for c in &self.old_chunks {
            self.gl.destroy_chunk_safe(gl, &c.buffers);
        }
        self.old_chunks.clear();
        self.gl.destroy_safe(gl);
    }

    fn rebuild_for_seed(&mut self, gl: &glow::Context, new_seed: u32) {
        self.seed = new_seed;
        self.noise_uploaded = false;
        self.hm_dirty = true;
        self.field_tall_dirty = true;
        self.sh_dirty = true;
        self.chunks_gen = self.chunks_gen.wrapping_add(1);
        let terrain = Arc::new(Terrain::new(new_seed));
        let mut zones = Zones::new(new_seed, 0.0);
        zones.set_lock(self.world_lock, 0.0, true, 0.0);
        let zones = Arc::new(zones);
        self.forest = Arc::new(Forest::new(new_seed));
        self.terrain = terrain;
        self.zones = zones;
        for c in self.chunks.values() {
            self.gl.destroy_chunk_safe(gl, &c.buffers);
        }
        self.chunks.clear();
        for c in &self.old_chunks {
            self.gl.destroy_chunk_safe(gl, &c.buffers);
        }
        self.old_chunks.clear();
        self.pending_keys.clear();
        while self.rx.try_recv().is_ok() {}
    }

    fn refresh_chunks(&mut self, gl: &glow::Context, trans_active: bool, now: f32) {
        self.chunks_gen = self.chunks_gen.wrapping_add(1);
        self.sh_dirty = true;
        if trans_active {
            for (_, mut c) in self.chunks.drain() {
                c.fade_out_t = Some(now);
                self.old_chunks.push(c);
            }
        } else {
            for (_, c) in self.chunks.drain() {
                self.gl.destroy_chunk_safe(gl, &c.buffers);
            }
        }
        self.pending_keys.clear();
        while self.rx.try_recv().is_ok() {}
    }

    fn end_trans(&mut self, gl: &glow::Context, now: f32) {
        let mut i = 0;
        let mut removed = false;
        while i < self.old_chunks.len() {
            if chunk_hide(&self.old_chunks[i], now).is_none() {
                let c = self.old_chunks.swap_remove(i);
                self.gl.destroy_chunk_safe(gl, &c.buffers);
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
        let ckx = (cam_mod[0] / CHUNK).floor() as i32;
        let ckz = (cam_mod[1] / CHUNK).floor() as i32;
        let rad = ((view_d / CHUNK).ceil() as i32).clamp(2, 10);
        let now_ms = f64::from(now) * 1000.0;

        // Evict distant active chunks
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
                self.gl.destroy_chunk_safe(gl, &c.buffers);
            }
        }

        // Upload completed chunks within tier budget (strictly 1/frame on T0)
        let budget = if tier_budget <= 1 {
            1
        } else {
            tier_budget + usize::from(trans_active)
        };
        let mut uploaded = 0;
        while uploaded < budget {
            let Ok(mesh) = self.rx.try_recv() else {
                break;
            };
            let key = (mesh.kx, mesh.kz);
            self.pending_keys.remove(&key);
            if let Ok(buffers) = self.gl.upload_chunk_safe(
                gl, &mesh.mv, &mesh.mi, &mesh.bv, &mesh.bi, &mesh.fv, &mesh.fi,
            ) {
                if in_sh_range(mesh.ox, mesh.oz) {
                    changed = true;
                }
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
                    },
                ) {
                    self.gl.destroy_chunk_safe(gl, &old.buffers);
                }
                uploaded += 1;
            }
        }

        // Synchronous startup fallback so frame 1 already has trees
        if self.chunks.is_empty() {
            let kz_w = ckz.rem_euclid(WRAP_CHUNKS);
            let mesh = self
                .forest
                .build(ckx, kz_w, &self.terrain, &self.zones, now_ms);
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
                    },
                );
                changed = true;
            }
        }
        if changed {
            self.chunks_gen = self.chunks_gen.wrapping_add(1);
        }

        // Queue missing chunks in distance order
        let mut needed = Vec::new();
        for dz in -rad..=rad {
            for dx in -rad..=rad {
                let kx = ckx + dx;
                let kz = (ckz + dz).rem_euclid(WRAP_CHUNKS);
                let key = (kx, kz);
                if !self.chunks.contains_key(&key) && !self.pending_keys.contains(&key) {
                    needed.push((dx * dx + dz * dz, kx, kz));
                }
            }
        }
        needed.sort_unstable_by_key(|&(d2, _, _)| d2);

        if let Some(tx) = &self.tx_job {
            for (_, kx, kz) in needed {
                let key = (kx, kz);
                self.pending_keys.insert(key);
                let _ = tx.send(ChunkJob {
                    kx,
                    kz,
                    now_ms,
                    forest: Arc::clone(&self.forest),
                    terrain: Arc::clone(&self.terrain),
                    zones: Arc::clone(&self.zones),
                });
            }
        }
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

    #[allow(clippy::too_many_arguments)]
    fn set_common_uniforms(
        &mut self,
        gl: &glow::Context,
        prog: usize,
        st: &[f32],
        cam_m: &CamMatrices,
        hm_orig: [f32; 2],
        field_orig: [f32; 2],
        sh_m: [f32; 4],
    ) {
        let cam_mod = [st[14], st[15]];
        let cam_y = st[4];
        self.gl.set_vec2(gl, prog, "uHmOrigin", hm_orig);
        self.gl.set_vec2(gl, prog, "uFieldOrigin", field_orig);
        self.gl.set_vec2(gl, prog, "uCamMod", cam_mod);
        self.gl.set_f32(gl, prog, "uCamY", cam_y);
        self.gl
            .set_vec4(gl, prog, "uTrans", [st[70], st[71], st[72], st[73]]);
        self.gl
            .set_vec4(gl, prog, "uTransC", [st[74], st[75], st[76], st[77]]);
        self.gl.set_f32(gl, prog, "uTransG", st[78]);
        self.gl.set_f32(gl, prog, "uSide", 0.0);
        self.gl
            .set_vec4(gl, prog, "uZone", [st[66], st[67], st[68], st[69]]);
        self.gl.set_f32(gl, prog, "uTime", st[20]);
        self.gl.set_f32(gl, prog, "uWindT", st[21]);
        self.gl
            .set_vec3(gl, prog, "uSunDir", [st[22], st[23], st[24]]);
        self.gl
            .set_vec3(gl, prog, "uSunCol", [st[25], st[26], st[27]]);
        self.gl
            .set_vec3(gl, prog, "uAmbSky", [st[28], st[29], st[30]]);
        self.gl
            .set_vec3(gl, prog, "uAmbGnd", [st[31], st[32], st[33]]);
        self.gl
            .set_vec3(gl, prog, "uFogCol", [st[34], st[35], st[36]]);
        self.gl
            .set_vec4(gl, prog, "uFog", [st[37], st[38], st[39], st[40]]);
        self.gl
            .set_vec4(gl, prog, "uWx", [st[41], st[42], st[43], st[44]]);
        self.gl
            .set_vec4(gl, prog, "uWx2", [st[45], st[46], st[47], st[48]]);
        self.gl
            .set_vec4(gl, prog, "uBeat", [st[49], st[50], st[51], st[52]]);
        self.gl
            .set_vec4(gl, prog, "uBeatT", [st[53], st[54], st[55], st[56]]);
        self.gl
            .set_vec4(gl, prog, "uGust", [st[57], st[58], st[59], st[60]]);
        self.gl
            .set_vec4(gl, prog, "uWave", [st[61], st[62], st[63], st[64]]);
        self.gl.set_vec4(gl, prog, "uShM", sh_m);
        self.gl.set_f32(gl, prog, "uPxAng", cam_m.px_ang);
        self.gl.set_f32(gl, prog, "uNight", st[65]);
        self.gl.set_mat4(gl, prog, "uVP", &cam_m.vp);
        self.gl.set_vec3(gl, prog, "uCamR", cam_m.r);
        self.gl.set_vec3(gl, prog, "uCamU", cam_m.u);
        self.gl.set_vec3(gl, prog, "uCamF", cam_m.f);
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

        let low16 = st[0].round() as u32;
        let high16 = st[1].round() as u32;
        let state_seed = low16 | (high16 << 16);
        if state_seed != 0 && state_seed != self.seed {
            self.rebuild_for_seed(gl, state_seed);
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

        // Upload Themes UBO
        self.gl.upload_themes_ubo_safe(gl, &st[290..962]);

        let budget = MeadowTierBudget::from_tier(prep.profile.tier);

        let cam_y = st[4];
        let cam_f = [st[8], st[9], st[10]];
        let cam_mod = [st[14], st[15]];
        let view_d = st[18].min(budget.view_d_cap);
        let shadow_strength = st[19];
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
            self.refresh_chunks(gl, trans_active, now);
        }
        if self.was_trans_active && !trans_active {
            self.end_trans(gl, now);
        }
        self.was_trans_active = trans_active;

        self.update_chunks(
            gl,
            cam_mod,
            view_d,
            trans_active,
            now,
            budget.chunk_upload_budget,
        );

        // Rebuild heightmap when snapped 16m origin changes
        let hx = ((cam_mod[0] - 256.0) / 16.0).floor() * 16.0;
        let hz = ((cam_mod[1] - 256.0) / 16.0).floor() * 16.0;
        if self.hm_dirty || hx != self.hm_orig[0] || hz != self.hm_orig[1] {
            self.hm_orig = [hx, hz];
            self.hm_dirty = false;
            self.field_tall_dirty = true;

            self.gl.set_blend_dither(gl, false, false);
            self.gl.set_depth_test(gl, false, glow::LESS, true);
            self.gl.set_cull_face(gl, false);
            self.gl.bind_fbo(gl, Some(self.gl.hm_fbo), 256, 256);
            self.gl.use_program(gl, PROG_HM);
            self.gl.bind_textures_hm(gl);
            self.gl.set_vec2(gl, PROG_HM, "uOrig", self.hm_orig);

            let wu = self.terrain.water_uniforms();
            self.gl.set_vec4_slice(gl, PROG_HM, "uLake", &wu.u_lake);
            self.gl
                .set_vec4_slice(gl, PROG_HM, "uLakeLv", &wu.u_lake_lv);
            self.gl.set_f32_slice(gl, PROG_HM, "uStrm", &wu.u_strm);
            self.gl.draw_tri(gl);
        }

        // Bake 128x128 local wind/lean/tall field + CPU height cache centered on the camera
        let field_orig = [self.hm_orig[0] + 128.0, self.hm_orig[1] + 128.0];
        if self.field_tall_dirty {
            bake_tall_and_height_cache(
                &self.terrain,
                field_orig,
                &mut self.field_tall,
                &mut self.field_hm,
            );
            self.field_tall_dirty = false;
        }
        bake_field_texture(
            &self.terrain.table[..],
            field_orig,
            st[20],
            st[21],
            st[60],
            &self.field_tall,
            &mut self.field_rgba,
        );
        self.gl.upload_field_safe(gl, &self.field_rgba);

        let aspect = art_w as f32 / art_h.max(1) as f32;
        let cam_m = matrices(cam_f, aspect, art_h);
        let planes = frustum_planes(&cam_m.vp);

        // Snap shadow origin to 5.0m (exact texel multiple for 256, 384, and 512) with 50m forward bias
        let sh_size = budget.shadow_size;
        if self.gl.ensure_shadow_size_safe(gl, sh_size) {
            self.sh_dirty = true;
        }
        let fw_len = cam_m.f[0].hypot(cam_m.f[2]).max(1e-4);
        let fw = [cam_m.f[0] / fw_len, cam_m.f[2] / fw_len];
        let sox = ((cam_mod[0] + fw[0] * 50.0 - SHADOW_SIZE * 0.5) / 5.0).floor() * 5.0;
        let soz = ((cam_mod[1] + fw[1] * 50.0 - SHADOW_SIZE * 0.5) / 5.0).floor() * 5.0;
        let sh_m = [sox, soz, SHADOW_SIZE, shadow_strength];

        // Collect visible active + fading chunks
        let view_d_sq = (view_d + CHUNK).powi(2);
        let sh_half = SHADOW_SIZE * 0.5 + 16.0;
        let sh_cx = sox + SHADOW_SIZE * 0.5;
        let sh_cz = soz + SHADOW_SIZE * 0.5;
        let mut vis_chunks: Vec<(bool, (i32, i32), f32)> = Vec::new();
        let mut sh_chunks: Vec<((i32, i32), f32)> = Vec::new();
        let mut any_sh_chunk_fading = false;
        for (&key, c) in &self.chunks {
            let (x, yc, z, r) = self.wrapped_chunk_center_rel(c, cam_mod, cam_y);
            let hide_opt = chunk_hide(c, now);
            if let Some(hide) = hide_opt {
                if x * x + z * z <= view_d_sq && in_planes(&planes, x, yc, z, r) {
                    vis_chunks.push((false, key, hide));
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
        let mut old_vis: Vec<(usize, f32)> = Vec::new();
        for (idx, c) in self.old_chunks.iter().enumerate() {
            let (x, yc, z, r) = self.wrapped_chunk_center_rel(c, cam_mod, cam_y);
            if x * x + z * z <= view_d_sq
                && in_planes(&planes, x, yc, z, r)
                && let Some(hide) = chunk_hide(c, now)
            {
                any_sh_chunk_fading = true;
                old_vis.push((idx, hide));
            }
        }

        // Shadow pass (dirty-skip when origin, sun, strength, size, and shadow-box chunks are unchanged)
        let sun_delta = (sun_dir_light[0] - self.last_sh_sun[0]).abs()
            + (sun_dir_light[1] - self.last_sh_sun[1]).abs()
            + (sun_dir_light[2] - self.last_sh_sun[2]).abs();
        let need_shadow = self.sh_dirty
            || any_sh_chunk_fading
            || sox != self.last_sh_origin[0]
            || soz != self.last_sh_origin[1]
            || sun_delta > 0.002
            || (shadow_strength - self.last_sh_strength).abs() > 0.01
            || self.chunks_gen != self.last_sh_chunks_gen
            || sh_size != self.last_sh_size;
        if need_shadow {
            self.gl.set_blend_dither(gl, false, false);
            self.gl.set_depth_test(gl, false, glow::LESS, true);
            self.gl.set_cull_face(gl, false);
            self.gl.bind_fbo(gl, Some(self.gl.sh_fbo), sh_size, sh_size);
            self.gl.clear_buffers(gl, 0.0, 0.0, 0.0, 1.0, false);
            self.gl.use_program(gl, PROG_SHADOW);
            self.gl.bind_textures_3d(gl, false);
            self.set_common_uniforms(gl, PROG_SHADOW, st, &cam_m, self.hm_orig, field_orig, sh_m);

            for (key, hide) in sh_chunks {
                if let Some(c) = self.chunks.get(&key) {
                    let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                    self.gl.set_vec3(gl, PROG_SHADOW, "uOff", off);
                    self.gl.set_f32(gl, PROG_SHADOW, "uHide", hide);
                    self.gl.draw_chunk_blobs(gl, &c.buffers, false);
                }
            }
            self.sh_dirty = false;
            self.last_sh_origin = [sox, soz];
            self.last_sh_sun = sun_dir_light;
            self.last_sh_strength = shadow_strength;
            self.last_sh_chunks_gen = self.chunks_gen;
            self.last_sh_size = sh_size;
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
        self.gl.bind_textures_3d(gl, true);

        // Trees pass (CULL_FACE BACK CCW)
        self.gl.set_cull_face(gl, true);
        self.gl.use_program(gl, PROG_TREE);
        self.set_common_uniforms(gl, PROG_TREE, st, &cam_m, self.hm_orig, field_orig, sh_m);
        for &(_, key, hide) in &vis_chunks {
            if let Some(c) = self.chunks.get(&key) {
                let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                self.gl.set_vec3(gl, PROG_TREE, "uOff", off);
                self.gl.set_f32(gl, PROG_TREE, "uHide", hide);
                self.gl.draw_chunk_mesh(gl, &c.buffers);
            }
        }
        for &(idx, hide) in &old_vis {
            let c = &self.old_chunks[idx];
            let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
            self.gl.set_vec3(gl, PROG_TREE, "uOff", off);
            self.gl.set_f32(gl, PROG_TREE, "uHide", hide);
            self.gl.draw_chunk_mesh(gl, &c.buffers);
        }

        // Blobs pass (no CULL_FACE, near + far LOD)
        self.gl.set_cull_face(gl, false);
        self.gl.use_program(gl, PROG_BLOB);
        self.set_common_uniforms(gl, PROG_BLOB, st, &cam_m, self.hm_orig, field_orig, sh_m);
        for &(_, key, hide) in &vis_chunks {
            if let Some(c) = self.chunks.get(&key) {
                let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
                self.gl.set_vec3(gl, PROG_BLOB, "uOff", off);
                self.gl.set_f32(gl, PROG_BLOB, "uHide", hide);
                self.gl
                    .set_vec3(gl, PROG_BLOB, "uLod", [0.0, LOD_NEAR, LOD_FAR]);
                self.gl.draw_chunk_blobs(gl, &c.buffers, false);
                self.gl
                    .set_vec3(gl, PROG_BLOB, "uLod", [1.0, LOD_NEAR, LOD_FAR]);
                self.gl.draw_chunk_blobs(gl, &c.buffers, true);
            }
        }
        for &(idx, hide) in &old_vis {
            let c = &self.old_chunks[idx];
            let off = self.wrapped_chunk_offset(c, cam_mod, cam_y);
            self.gl.set_vec3(gl, PROG_BLOB, "uOff", off);
            self.gl.set_f32(gl, PROG_BLOB, "uHide", hide);
            self.gl
                .set_vec3(gl, PROG_BLOB, "uLod", [0.0, LOD_NEAR, LOD_FAR]);
            self.gl.draw_chunk_blobs(gl, &c.buffers, false);
            self.gl
                .set_vec3(gl, PROG_BLOB, "uLod", [1.0, LOD_NEAR, LOD_FAR]);
            self.gl.draw_chunk_blobs(gl, &c.buffers, true);
        }

        // Collect all visible grass + flower cells into one contiguous VBO upload per frame
        self.cell_scratch.clear();
        let mut grass_ranges = [(0usize, 0i32); 3];
        let grass_meta: [(f32, f32, StaticMeshId, f32); 3] = [
            (1.0, 1.0, StaticMeshId::BladeNear, 16.0),
            (2.0, 4.0, StaticMeshId::GrassCard, CARD_BLADES),
            (4.0, 4.0, StaticMeshId::GrassCard, CARD_BLADES),
        ];
        for (ri, &(cell, _, _, _)) in grass_meta.iter().enumerate() {
            let base = 250 + ri * 8;
            let r_min = st[base + 2];
            let r_max = st[base + 3];
            let half_r = (r_max / cell).ceil() as i32;
            let g = half_r * 2 + 1;
            let bx = (cam_mod[0] / cell).floor() as i32 - half_r;
            let bz = (cam_mod[1] / cell).floor() as i32 - half_r;
            let r_min_eff = (r_min - 2.5).max(0.0);
            let start = self.cell_scratch.len();
            collect_visible_cells_append(
                bx,
                bz,
                g,
                cell,
                cam_mod,
                cam_y,
                r_min_eff,
                r_max,
                2.5,
                &self.terrain,
                &self.field_hm,
                field_orig,
                &planes,
                &mut self.cell_scratch,
            );
            grass_ranges[ri] = (start, (self.cell_scratch.len() - start) as i32);
        }

        let fl_r = st[279];
        let fl_near_max = budget.flower_near_r.min(10.0);
        let flower_passes: [(f32, f32, f32, StaticMeshId); 2] = [
            (0.0, 7.0, fl_r + 1.0, StaticMeshId::Flower),
            (1.0, -1.0, fl_near_max, StaticMeshId::FlowerNear),
        ];
        let mut flower_ranges = [(0usize, 0i32); 2];
        for (fi, &(_, r_min, r_max, _)) in flower_passes.iter().enumerate() {
            if r_max <= r_min.max(0.0) {
                continue;
            }
            let cell = 2.0f32;
            let half_r = (r_max / cell).ceil() as i32;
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
        self.gl.upload_cells_safe(gl, &self.cell_scratch);

        // Grass rings pass (1 compact draw call per ring)
        let mut grass_tile_runs = 0usize;
        let mut grass_instances = 0i64;
        let g_r = st[274];
        self.gl.use_program(gl, PROG_GRASS);
        self.set_common_uniforms(gl, PROG_GRASS, st, &cam_m, self.hm_orig, field_orig, sh_m);
        self.gl.set_i32(gl, PROG_GRASS, "uGMask", 4095);
        self.gl.set_f32(gl, PROG_GRASS, "uGR", g_r);
        for (ri, &(cell, per, mesh_id, blades)) in grass_meta.iter().enumerate() {
            let (offset, count) = grass_ranges[ri];
            if count <= 0 {
                continue;
            }
            let base = 250 + ri * 8;
            let r_min = st[base + 2];
            let r_max = st[base + 3];
            let den_scale = if ri < 2 {
                budget.grass_den_near_mid
            } else {
                budget.grass_den_far
            };
            let den_x = st[base + 6] * den_scale;
            let den_y = st[base + 7];
            let r_fade = st[base + 4].max(2.5);
            self.gl.set_f32(gl, PROG_GRASS, "uGCell", cell);
            self.gl
                .set_vec4(gl, PROG_GRASS, "uGRing", [r_min, r_max, r_fade, blades]);
            self.gl.set_vec2(gl, PROG_GRASS, "uGDen", [den_x, den_y]);
            self.gl.set_f32(gl, PROG_GRASS, "uGId", ri as f32);
            self.gl.set_f32(gl, PROG_GRASS, "uGPer", per);
            self.gl.draw_static_cells(gl, mesh_id, offset, count);
            grass_tile_runs += 1;
            grass_instances += i64::from(count);
        }

        // Flowers pass (far uFMode=0 first, then near uFMode=1; uGR is always fl_r)
        let mut flower_tile_runs = 0usize;
        let mut flower_instances = 0i64;
        self.gl.use_program(gl, PROG_FLOWER);
        self.set_common_uniforms(gl, PROG_FLOWER, st, &cam_m, self.hm_orig, field_orig, sh_m);
        self.gl.set_i32(gl, PROG_FLOWER, "uGMask", 4095);
        self.gl.set_f32(gl, PROG_FLOWER, "uGCell", 2.0);
        self.gl.set_f32(gl, PROG_FLOWER, "uGPer", budget.flower_per);
        self.gl.set_f32(gl, PROG_FLOWER, "uGR", fl_r);
        for (fi, &(mode, _r_min, _r_max, mesh_id)) in flower_passes.iter().enumerate() {
            let (offset, count) = flower_ranges[fi];
            if count <= 0 {
                continue;
            }
            self.gl.set_f32(gl, PROG_FLOWER, "uFMode", mode);
            self.gl.draw_static_cells(gl, mesh_id, offset, count);
            flower_tile_runs += 1;
            flower_instances += i64::from(count);
        }

        // Ground pass (CULL_FACE BACK CCW, after foreground geometry for early-Z)
        self.gl.set_cull_face(gl, true);
        self.gl.use_program(gl, PROG_GROUND);
        self.set_common_uniforms(gl, PROG_GROUND, st, &cam_m, self.hm_orig, field_orig, sh_m);
        let gx = (cam_mod[0] / 8.0).floor() * 8.0;
        let gz = (cam_mod[1] / 8.0).floor() * 8.0;
        self.gl.set_vec2(
            gl,
            PROG_GROUND,
            "uGridOff",
            [gx - cam_mod[0], gz - cam_mod[1]],
        );
        self.gl.set_vec2(gl, PROG_GROUND, "uGridMod", [gx, gz]);
        self.gl.draw_static(gl, StaticMeshId::Ground, None);
        self.gl.set_cull_face(gl, false);

        // Particles pass
        let part_count = (st[962].round() as usize).min(12);
        self.last_stats = MeadowDrawStats {
            total_chunks: self.chunks.len(),
            visible_chunks: vis_chunks.len(),
            pending_chunks: self.pending_keys.len(),
            grass_tile_runs,
            grass_instances,
            flower_tile_runs,
            flower_instances,
            particle_passes: part_count,
            shadow_rendered: need_shadow,
        };
        if part_count > 0 && st.len() >= 963 + part_count * 23 {
            self.gl.use_program(gl, PROG_PART);
            self.set_common_uniforms(gl, PROG_PART, st, &cam_m, self.hm_orig, field_orig, sh_m);
            self.gl
                .set_vec3(gl, PROG_PART, "uPCam", [st[11], st[12], st[13]]);
            for pi in 0..part_count {
                let p = 963 + pi * 23;
                self.gl.set_vec4(
                    gl,
                    PROG_PART,
                    "uPK",
                    [st[p], st[p + 1], st[p + 2], st[p + 3]],
                );
                self.gl.set_vec4(
                    gl,
                    PROG_PART,
                    "uPK2",
                    [st[p + 4], st[p + 5], st[p + 6], st[p + 7]],
                );
                self.gl.set_vec4(
                    gl,
                    PROG_PART,
                    "uPV",
                    [st[p + 8], st[p + 9], st[p + 10], st[p + 11]],
                );
                self.gl
                    .set_vec3(gl, PROG_PART, "uPOff", [st[p + 12], st[p + 13], st[p + 14]]);
                self.gl
                    .set_vec3(gl, PROG_PART, "uPC0", [st[p + 15], st[p + 16], st[p + 17]]);
                self.gl
                    .set_vec3(gl, PROG_PART, "uPC1", [st[p + 18], st[p + 19], st[p + 20]]);
                let pi_val = st[p + 21];
                let count = st[p + 22].round() as i32;
                self.gl.set_f32(gl, PROG_PART, "uPI", pi_val);
                self.gl
                    .draw_static(gl, StaticMeshId::Part, Some(count.max(0)));
            }
        }

        // Sky pass (LEQUAL, depth_mask false, uZ = 0.99999)
        self.gl.set_depth_test(gl, true, glow::LEQUAL, false);
        self.gl.use_program(gl, PROG_SKY);
        self.set_common_uniforms(gl, PROG_SKY, st, &cam_m, self.hm_orig, field_orig, sh_m);
        self.gl.set_f32(gl, PROG_SKY, "uZ", 0.99999);
        self.gl
            .set_vec3(gl, PROG_SKY, "uZen", [st[79], st[80], st[81]]);
        self.gl
            .set_vec3(gl, PROG_SKY, "uHor", [st[82], st[83], st[84]]);
        self.gl.set_vec2(gl, PROG_SKY, "uTanFov", cam_m.tan_fov);
        let sun_dir = norm3([st[85], st[86], st[87]]);
        let moon_dir = norm3([st[88], st[89], st[90]]);
        self.gl.set_vec3(gl, PROG_SKY, "uSunPos", sun_dir);
        self.gl.set_vec3(gl, PROG_SKY, "uMoonPos", moon_dir);
        self.gl
            .set_vec4(gl, PROG_SKY, "uSky2", [st[91], st[92], st[93], st[94]]);
        self.gl
            .set_vec4(gl, PROG_SKY, "uRealm", [st[95], st[96], st[97], st[98]]);
        self.gl.set_vec4_slice(gl, PROG_SKY, "uMet", &st[130..178]);
        self.gl.set_vec3_slice(gl, PROG_SKY, "uMetS", &st[178..214]);
        self.gl.set_vec3_slice(gl, PROG_SKY, "uMetE", &st[214..250]);
        self.gl
            .set_vec4(gl, PROG_SKY, "uBolt", [st[99], st[100], st[101], st[102]]);
        self.gl
            .set_vec3(gl, PROG_SKY, "uCloudCol", [st[115], st[116], st[117]]);
        self.gl
            .set_vec4(gl, PROG_SKY, "uBow", [st[111], st[112], st[113], st[114]]);
        self.gl
            .set_vec4(gl, PROG_SKY, "uSkyWx", [st[103], st[104], st[105], st[106]]);
        self.gl.set_vec4(
            gl,
            PROG_SKY,
            "uSkyWx2",
            [st[107], st[108], st[109], st[110]],
        );
        self.gl.draw_tri(gl);

        // Restore depth state before post passes
        self.gl.set_depth_test(gl, false, glow::LESS, true);

        let ray_strength = st[125];
        let has_rays = budget.enable_rays && st[122] > 0.5 && ray_strength > 0.003;
        if !has_rays {
            self.gl.invalidate_depth_attachment(gl, scene_fbo);
        }

        let bw = (art_w >> 1).max(1);
        let bh = (art_h >> 1).max(1);
        let b0_fbo = self.gl.bloom_targets[0].as_ref().expect("b0").fbo;
        let b0_tex = self.gl.bloom_targets[0].as_ref().expect("b0").texture;
        let b1_fbo = self.gl.bloom_targets[1].as_ref().expect("b1").fbo;
        let b1_tex = self.gl.bloom_targets[1].as_ref().expect("b1").texture;

        // Bright pass -> b0
        self.gl.bind_fbo(gl, Some(b0_fbo), bw, bh);
        self.gl.use_program(gl, PROG_BRIGHT);
        self.gl.set_f32(gl, PROG_BRIGHT, "uZ", 0.0);
        self.gl.set_vec2(
            gl,
            PROG_BRIGHT,
            "uTexel",
            [1.0 / art_w as f32, 1.0 / art_h as f32],
        );
        self.gl.bind_tex(gl, tu::SCENE, Some(scene_tex));
        self.gl.draw_tri(gl);

        // Blur H: b0 -> b1, Blur V: b1 -> b0
        self.gl.use_program(gl, PROG_BLUR);
        self.gl.set_f32(gl, PROG_BLUR, "uZ", 0.0);
        self.gl.bind_fbo(gl, Some(b1_fbo), bw, bh);
        self.gl
            .set_vec2(gl, PROG_BLUR, "uDir", [1.0 / bw as f32, 0.0]);
        self.gl.bind_tex(gl, tu::BLOOM, Some(b0_tex));
        self.gl.draw_tri(gl);

        self.gl.bind_fbo(gl, Some(b0_fbo), bw, bh);
        self.gl
            .set_vec2(gl, PROG_BLUR, "uDir", [0.0, 1.0 / bh as f32]);
        self.gl.bind_tex(gl, tu::BLOOM, Some(b1_tex));
        self.gl.draw_tri(gl);

        // Rays pass (optional, only when enabled by tier and sun/moon ray is visible)
        let rays_tex = if has_rays {
            let rfbo = self.gl.rays_target.as_ref().expect("rays").fbo;
            let rtex = self.gl.rays_target.as_ref().expect("rays").texture;
            self.gl.bind_fbo(gl, Some(rfbo), bw, bh);
            self.gl.use_program(gl, PROG_RAYS);
            self.gl.set_f32(gl, PROG_RAYS, "uZ", 0.0);
            self.gl.bind_tex(gl, tu::SCENE, Some(scene_tex));
            self.gl.bind_tex(gl, tu::DEPTH, Some(depth_tex));
            self.gl.set_vec4(
                gl,
                PROG_RAYS,
                "uRay",
                [st[123], st[124], ray_strength, st[126]],
            );
            self.gl
                .set_vec3(gl, PROG_RAYS, "uRayCol", [st[127], st[128], st[129]]);
            self.gl.set_f32(gl, PROG_RAYS, "uAsp", aspect);
            self.gl
                .set_i32(gl, PROG_RAYS, "uRaySteps", budget.ray_steps);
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
        self.gl.use_program(gl, PROG_POST);
        self.gl.set_f32(gl, PROG_POST, "uZ", 0.0);
        self.gl.bind_tex(gl, tu::SCENE, Some(scene_tex));
        self.gl.bind_tex(gl, tu::BLOOM, Some(b0_tex));
        self.gl.bind_tex(gl, tu::RAYS, Some(rays_tex));
        self.gl
            .set_f32(gl, PROG_POST, "uRayK", if has_rays { 1.0 } else { 0.0 });
        self.gl
            .set_vec2(gl, PROG_POST, "uArt", [art_w as f32, art_h as f32]);
        self.gl
            .set_vec2(gl, PROG_POST, "uScreen", [post_w as f32, post_h as f32]);
        self.gl.set_f32(gl, PROG_POST, "uScale", px_scale);
        self.gl.set_vec2(
            gl,
            PROG_POST,
            "uOff",
            [
                (art_w as f32 * px_scale - post_w as f32) * 0.5,
                (art_h as f32 * px_scale - post_h as f32) * 0.5,
            ],
        );
        self.gl.set_f32(gl, PROG_POST, "uFlash", st[121]);
        self.gl.set_f32(gl, PROG_POST, "uBloom", 1.0);
        self.gl
            .set_vec3(gl, PROG_POST, "uFlashCol", [st[118], st[119], st[120]]);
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
            (1.0f32, 0.0f32, 18.0f32, 2.5f32),
            (2.0f32, 14.0f32, 46.0f32, 2.5f32),
            (4.0f32, 40.0f32, 110.0f32, 2.5f32),
        ] {
            let half_r = (r_max / cell).ceil() as i32;
            let g = half_r * 2 + 1;
            let bx = (cam_mod[0] / cell).floor() as i32 - half_r;
            let bz = (cam_mod[1] / cell).floor() as i32 - half_r;

            let mut cells = Vec::new();
            collect_visible_cells(
                bx,
                bz,
                g,
                cell,
                cam_mod,
                cam_y,
                r_min,
                r_max,
                h_max,
                &terrain,
                &[],
                [0.0, 0.0],
                &planes,
                &mut cells,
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
    fn cpu_field_baker_matches_glsl_formulas() {
        let terrain = Terrain::new(42);
        let field_orig = [-128.0f32, -128.0f32];
        let time = 3.25f32;
        let wind_t = 4.5f32;
        let gust_w = 0.7f32;
        let mut tall_cache = vec![0u8; FIELD_DIM * FIELD_DIM];
        let mut hm_cache = vec![0.0f32; FIELD_DIM * FIELD_DIM];
        let mut rgba = vec![0u8; FIELD_DIM * FIELD_DIM * 4];
        bake_tall_and_height_cache(&terrain, field_orig, &mut tall_cache, &mut hm_cache);
        bake_field_texture(
            &terrain.table[..],
            field_orig,
            time,
            wind_t,
            gust_w,
            &tall_cache,
            &mut rgba,
        );

        let dir = [0.844f32, 0.537f32];
        let gust_scale = 0.6 + 0.4 * gust_w;
        for &(ix, iz) in &[(0usize, 0usize), (64, 64), (127, 127), (31, 95)] {
            let wx = field_orig[0] + (ix as f32 + 0.5) * FIELD_STEP;
            let wz = field_orig[1] + (iz as f32 + 0.5) * FIELD_STEP;

            let sn_a =
                sample_noise_bilinear(&terrain.table[..], wx * 0.0625 + wind_t * 0.02, wz * 0.0625);
            let a = (wx * dir[0] + wz * dir[1]) * 0.12 - wind_t * 1.4 + (sn_a - 0.5) * 7.0;
            let s = 0.5 + 0.5 * a.sin();
            let sn_b = sample_noise_bilinear(
                &terrain.table[..],
                wx * 0.0625 - dir[0] * wind_t * 0.9,
                wz * 0.0625 - dir[1] * wind_t * 0.9,
            );
            let ww = (s * s * s * (0.3 + 1.4 * sn_b) * gust_scale).clamp(0.0, 1.0);
            let wn = (wx * 0.21 + wz * 0.13 + time * 1.6).sin()
                + 0.6 * (wx * 0.07 - wz * 0.19 + time * 0.9).sin();
            let mag = (0.1 + 0.06 * wn) * gust_scale + ww * 0.3;
            let lx = dir[0] * mag;
            let ly = dir[1] * mag;
            let tall = 0.7
                + 0.45 * sample_noise_bilinear(&terrain.table[..], wx * 0.125, wz * 0.125)
                + 0.2 * sample_noise_bilinear(&terrain.table[..], wx * 0.5, wz * 0.5);

            let base = (iz * FIELD_DIM + ix) * 4;
            let r = rgba[base] as f32 / 255.0;
            let g = (rgba[base + 1] as f32 / 255.0 - 0.5) * 2.0;
            let b = (rgba[base + 2] as f32 / 255.0 - 0.5) * 2.0;
            let a_tall = (rgba[base + 3] as f32 / 255.0) * 1.5;

            assert!((r - ww).abs() < 0.005, "R mismatch at ({ix},{iz})");
            assert!((g - lx).abs() < 0.01, "G mismatch at ({ix},{iz})");
            assert!((b - ly).abs() < 0.01, "B mismatch at ({ix},{iz})");
            assert!((a_tall - tall).abs() < 0.01, "A mismatch at ({ix},{iz})");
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
