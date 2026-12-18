//! CRT Wall scene pipeline:
//! - Pass 1 (`scope_buf`, 0.30x, persistent ping-pong on T1-T3, no trail on T0):
//!   `crt_wall_scope.frag`
//! - Pass 2 (`out_depth`, 0.75x on T0, 1.0x on T1-T3, with 24-bit depth attachment):
//!   Hardware-rasterized 3D cabinets using instanced draw calls, hardware depth
//!   testing (`GL_DEPTH_TEST`), back-face culling (`GL_CULL_FACE`), and zero
//!   `discard` in every opaque pass (enabling PowerVR GE8300 HSR and Mali-G52 Early-Z):
//!   - Pass 2a: Rounded-rect CRT screens (7 model meshes, instanced per model)
//!   - Pass 2b: Watertight front bezels/panels/grilles/knobs (7 model meshes, instanced per model)
//!   - Pass 2c: Cabinet sides/top/bottom faces (1 shared mesh, single instanced draw)
//!   - Pass 2d: Back wall + miss fullscreen triangle at `z_ndc = 1.0` (`GL_LEQUAL`, depth write off)
//! - Followed by tier-aware bloom + composite (or SDR bypass on T0/T1).

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::{TextureFormat, TextureSampling};
use crate::mesh::{
    BlendMode, CullFace, DepthTest, DepthWrite, GlMeshCtx, InstanceBuffer, StaticMesh, TextureR8,
    TextureRg8, VERTEX_2F, VERTEX_2F_STRIDE, VERTEX_3F, VERTEX_3F_STRIDE, VERTEX_POS_NORMAL_6F,
    VERTEX_POS_NORMAL_6F_STRIDE, instance_vec4_attribs,
};
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const SCOPE_BUF_KEY: &str = "crt_wall:scope_buf";
const OUT_DEPTH_KEY: &str = "crt_wall:out_depth";

pub(crate) const MODEL_COUNT: usize = 7;
const N_ARC: usize = 6;
const PLAN_ROWS: usize = 64;
const PLAN_BASE: usize = 676;
const PLAN_STRIDE: usize = 72;
const PILE_STRIDE: usize = 12;
const SIDE_GAP: f32 = 0.04;
const CW_Z_NEAR: f32 = 0.05;
const CW_Z_FAR: f32 = 64.0;
const COVER_AT: f32 = 1000.0;

const SCOPE_POINTS: usize = 96;
const SCOPE_STEREO_BASE: usize = 244;
const SCOPE_WAVE_BASE: usize = 484;

const POOL_TEX_SIZE: usize = 64;
const POOL_CELL_X: f32 = 3.2;
const POOL_CELL_Y: f32 = 2.8;
const POOL_SPAN_X: f32 = 24.0;
const POOL_SPAN_Y: f32 = 16.0;

const NOISE_TEX_SIZE: usize = 256;
const NOISE_CELLS: usize = 16;
const NOISE_CELLS_GRIME: usize = 28;

const SIZES: [[f32; 3]; MODEL_COUNT] = [
    [0.46, 0.40, 0.40],
    [0.66, 0.54, 0.50],
    [0.86, 0.66, 0.60],
    [0.34, 0.32, 0.34],
    [0.80, 0.56, 0.50],
    [0.58, 0.50, 0.52],
    [0.52, 0.70, 0.48],
];

const SCREEN_RECTS: [[f32; 4]; MODEL_COUNT] = [
    [0.03, 0.04, 0.345, 0.36],
    [0.04, 0.05, 0.50, 0.49],
    [0.05, 0.16, 0.81, 0.62],
    [0.025, 0.07, 0.315, 0.30],
    [0.30, 0.05, 0.77, 0.51],
    [0.04, 0.12, 0.54, 0.47],
    [0.05, 0.30, 0.47, 0.66],
];

const MODEL_ROUND: [f32; MODEL_COUNT] = [0.16, 0.16, 0.16, 0.08, 0.20, 0.06, 0.30];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct CabinetInstance {
    pub center_plinth: [f32; 4],      // loc 2: (cx, cy, cz, plinth)
    pub half_model: [f32; 4],         // loc 3: (hx, hy, hz, model)
    pub id_meta: [f32; 4],            // loc 4: (id.x, id.y, roll, tag)
    pub slot: [f32; 4],               // loc 5: (x0, x1, y0, y1)
    pub fin_albedo_shine: [f32; 4],   // loc 6: (albedo.rgb, shine)
    pub fin_sharp_wood_age: [f32; 4], // loc 7: (sharp, wood, age, covers_playing)
    pub screen_chan: [f32; 4],        // loc 8: (chan, seed, old_chan, old_seed)
    pub screen_glow: [f32; 4],        // loc 9: (glow.rgb, screen_glow_mask)
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct ScopeSegInstance {
    seg: [f32; 4],  // loc 1: (p0.x, p0.y, p1.x, p1.y)
    meta: [f32; 4], // loc 2: (half_sign, pad, inv_w2, 0.0)
}

const CABINET_INSTANCE_ATTRIBS: [crate::mesh::VertexAttrib; 8] = instance_vec4_attribs::<8>(2);
const SCOPE_SEG_ATTRIBS: [crate::mesh::VertexAttrib; 2] = instance_vec4_attribs::<2>(1);

/// SoA scratch buffer for SIMD-friendly 4-wide per-cabinet batch computation.
#[derive(Default)]
struct VisibleCabinetSoa {
    cx: Vec<f32>,
    cy: Vec<f32>,
    cz: Vec<f32>,
    plinth: Vec<f32>,
    hx: Vec<f32>,
    hy: Vec<f32>,
    hz: Vec<f32>,
    model: Vec<u8>,
    id_x: Vec<f32>,
    id_y: Vec<f32>,
    slot: Vec<[f32; 4]>,
}

impl VisibleCabinetSoa {
    fn clear(&mut self) {
        self.cx.clear();
        self.cy.clear();
        self.cz.clear();
        self.plinth.clear();
        self.hx.clear();
        self.hy.clear();
        self.hz.clear();
        self.model.clear();
        self.id_x.clear();
        self.id_y.clear();
        self.slot.clear();
    }

    fn len(&self) -> usize {
        self.cx.len()
    }
}

/// GPU meshes, lookup textures, and reusable instance buffers for CRT Wall.
pub(crate) struct CrtWallMeshes {
    screens: [StaticMesh; MODEL_COUNT],
    fronts: [StaticMesh; MODEL_COUNT],
    sides: StaticMesh,
    scope_quad: StaticMesh,
    instance_buf: InstanceBuffer<CabinetInstance>,
    pool_tex: TextureR8,
    pool_buf: Vec<u8>,
    last_pool_origin: Option<[f32; 2]>,
    noise_tex: TextureRg8,
    scope_trail_level: f32,
    scope_zero_passes: u8,
    last_scope_size: (u32, u32),
    soa_scratch: VisibleCabinetSoa,
    buckets: [Vec<CabinetInstance>; MODEL_COUNT],
    upload_scratch: Vec<CabinetInstance>,
    scope_scratch: Vec<ScopeSegInstance>,
}

impl CrtWallMeshes {
    pub(crate) fn new(ctx: GlMeshCtx<'_>) -> Result<Self> {
        let instance_buf = InstanceBuffer::<CabinetInstance>::new(ctx)?;

        let mut screens_vec = Vec::with_capacity(MODEL_COUNT);
        let mut fronts_vec = Vec::with_capacity(MODEL_COUNT);
        for model in 0..MODEL_COUNT {
            let (s_verts, s_idx) = build_screen_mesh(model);
            screens_vec.push(StaticMesh::new_with_shared_instances(
                ctx,
                &s_verts,
                &s_idx,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &instance_buf,
                &CABINET_INSTANCE_ATTRIBS,
            )?);
            let (f_verts, f_idx) = build_front_mesh(model);
            fronts_vec.push(StaticMesh::new_with_shared_instances(
                ctx,
                &f_verts,
                &f_idx,
                VERTEX_3F_STRIDE,
                VERTEX_3F,
                &instance_buf,
                &CABINET_INSTANCE_ATTRIBS,
            )?);
        }
        let (side_verts, side_idx) = build_sides_mesh();
        let sides = StaticMesh::new_with_shared_instances(
            ctx,
            &side_verts,
            &side_idx,
            VERTEX_POS_NORMAL_6F_STRIDE,
            VERTEX_POS_NORMAL_6F,
            &instance_buf,
            &CABINET_INSTANCE_ATTRIBS,
        )?;

        // Unit quad for hardware-rasterized AA scope polyline capsules.
        const SCOPE_VERTS: [f32; 8] = [-1.0, -1.0, -1.0, 1.0, 1.0, 1.0, 1.0, -1.0];
        const SCOPE_IDX: [u16; 6] = [0, 1, 2, 0, 2, 3];
        let scope_quad = StaticMesh::new_instanced::<ScopeSegInstance>(
            ctx,
            &SCOPE_VERTS,
            &SCOPE_IDX,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &SCOPE_SEG_ATTRIBS,
        )?;

        let pool_buf = vec![0_u8; POOL_TEX_SIZE * POOL_TEX_SIZE];
        let pool_tex = TextureR8::new(
            ctx,
            POOL_TEX_SIZE as u32,
            POOL_TEX_SIZE as u32,
            TextureSampling::linear_clamp(),
            &pool_buf,
        )?;

        let noise_bytes = bake_tileable_noise_256_rg8();
        let noise_tex = TextureRg8::new(
            ctx,
            NOISE_TEX_SIZE as u32,
            NOISE_TEX_SIZE as u32,
            TextureSampling::linear_repeat(),
            &noise_bytes,
        )?;

        let screens = screens_vec
            .try_into()
            .ok()
            .expect("exactly MODEL_COUNT screen meshes");
        let fronts = fronts_vec
            .try_into()
            .ok()
            .expect("exactly MODEL_COUNT front meshes");

        Ok(Self {
            screens,
            fronts,
            sides,
            scope_quad,
            instance_buf,
            pool_tex,
            pool_buf,
            last_pool_origin: None,
            noise_tex,
            scope_trail_level: 0.0,
            scope_zero_passes: 2,
            last_scope_size: (0, 0),
            soa_scratch: VisibleCabinetSoa::default(),
            buckets: std::array::from_fn(|_| Vec::with_capacity(48)),
            upload_scratch: Vec::with_capacity(256),
            scope_scratch: Vec::with_capacity((SCOPE_POINTS - 1) * 2),
        })
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        for m in &mut self.screens {
            m.destroy(ctx);
        }
        for m in &mut self.fronts {
            m.destroy(ctx);
        }
        self.sides.destroy(ctx);
        self.scope_quad.destroy(ctx);
        self.instance_buf.destroy(ctx);
        self.pool_tex.destroy(ctx);
        self.noise_tex.destroy(ctx);
    }
}

/// Generates the 28 CW perimeter points of the rounded screen aperture in model
/// `u`-space (`(0..w, 0..h)`). Shared identically between screen and front bezel
/// meshes so the seam is mathematically watertight with zero T-junctions.
fn rounded_screen_perimeter(model: usize) -> Vec<[f32; 2]> {
    let [x0, y0, x1, y1] = SCREEN_RECTS[model];
    let shx = 0.5 * (x1 - x0);
    let shy = 0.5 * (y1 - y0);
    let r = MODEL_ROUND[model] * shx.min(shy);
    let cx_r = x1 - r;
    let cx_l = x0 + r;
    let cy_t = y1 - r;
    let cy_b = y0 + r;

    let corners = [
        (cx_r, cy_t, FRAC_PI_2, 0.0_f32),
        (cx_r, cy_b, 0.0_f32, -FRAC_PI_2),
        (cx_l, cy_b, -FRAC_PI_2, -PI),
        (cx_l, cy_t, PI, FRAC_PI_2),
    ];

    let mut pts = Vec::with_capacity(4 * (N_ARC + 1));
    for &(cx, cy, a0, a1) in &corners {
        for k in 0..=N_ARC {
            let t = k as f32 / N_ARC as f32;
            let a = a0 + (a1 - a0) * t;
            pts.push([cx + r * a.cos(), cy + r * a.sin()]);
        }
    }
    pts
}

pub(crate) fn build_screen_mesh(model: usize) -> (Vec<f32>, Vec<u16>) {
    let [x0, y0, x1, y1] = SCREEN_RECTS[model];
    let perim = rounded_screen_perimeter(model);
    let n = perim.len();
    let mut verts = Vec::with_capacity((n + 1) * 2);
    for p in &perim {
        verts.push(p[0]);
        verts.push(p[1]);
    }
    let center_idx = n as u16;
    verts.push(0.5 * (x0 + x1));
    verts.push(0.5 * (y0 + y1));

    let mut indices = Vec::with_capacity(n * 3);
    for i in 0..n {
        let next = (i + 1) % n;
        indices.push(center_idx);
        indices.push(i as u16);
        indices.push(next as u16);
    }
    (verts, indices)
}

pub(crate) fn build_front_mesh(model: usize) -> (Vec<f32>, Vec<u16>) {
    let [w, h, _] = SIZES[model];
    let perim = rounded_screen_perimeter(model);
    let n = perim.len();
    let pts_per_corner = N_ARC + 1;
    let mut verts = Vec::with_capacity((n + 4) * 3);
    for p in &perim {
        verts.push(p[0]);
        verts.push(p[1]);
        verts.push(0.0); // inner aperture sits above plinth
    }
    // Outer cabinet corners in CW order: TR, BR, BL, TL.
    // Bottom corners carry is_bottom_edge = 1.0 so the front face extends down
    // across the plinth to low.y.
    let outer = [[w, h, 0.0], [w, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, h, 0.0]];
    for o in &outer {
        verts.extend_from_slice(o);
    }

    let mut indices = Vec::with_capacity((4 * N_ARC + 8) * 3);
    for c in 0..4 {
        let o_curr = (n + c) as u16;
        let o_next = (n + (c + 1) % 4) as u16;
        let start = c * pts_per_corner;
        for k in 0..N_ARC {
            indices.push(o_curr);
            indices.push((start + k + 1) as u16);
            indices.push((start + k) as u16);
        }
        let p_end = (start + N_ARC) as u16;
        let p_next_start = (((c + 1) % 4) * pts_per_corner) as u16;
        indices.push(o_curr);
        indices.push(o_next);
        indices.push(p_next_start);
        indices.push(o_curr);
        indices.push(p_next_start);
        indices.push(p_end);
    }
    (verts, indices)
}

pub(crate) fn build_sides_mesh() -> (Vec<f32>, Vec<u16>) {
    // Four side faces (-X, +X, -Y, +Y) of unit cube [-1, 1]^3 with outward
    // normals and winding matching GL_CCW under cwProjectWorld.
    let faces: [([f32; 3], [[f32; 3]; 4]); 4] = [
        (
            [-1.0, 0.0, 0.0],
            [
                [-1.0, -1.0, -1.0],
                [-1.0, -1.0, 1.0],
                [-1.0, 1.0, 1.0],
                [-1.0, 1.0, -1.0],
            ],
        ),
        (
            [1.0, 0.0, 0.0],
            [
                [1.0, -1.0, -1.0],
                [1.0, 1.0, -1.0],
                [1.0, 1.0, 1.0],
                [1.0, -1.0, 1.0],
            ],
        ),
        (
            [0.0, -1.0, 0.0],
            [
                [-1.0, -1.0, -1.0],
                [1.0, -1.0, -1.0],
                [1.0, -1.0, 1.0],
                [-1.0, -1.0, 1.0],
            ],
        ),
        (
            [0.0, 1.0, 0.0],
            [
                [-1.0, 1.0, -1.0],
                [-1.0, 1.0, 1.0],
                [1.0, 1.0, 1.0],
                [1.0, 1.0, -1.0],
            ],
        ),
    ];

    let mut verts = Vec::with_capacity(16 * 6);
    let mut indices = Vec::with_capacity(8 * 3);
    for (fi, (n, corners)) in faces.iter().enumerate() {
        let base = (fi * 4) as u16;
        for c in corners {
            verts.extend_from_slice(c);
            verts.extend_from_slice(n);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (verts, indices)
}

#[inline]
fn fract_f32(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn sat_f32(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

#[inline]
fn smoothstep_f32(e0: f32, e1: f32, x: f32) -> f32 {
    let t = sat_f32((x - e0) / (e1 - e0));
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn cw_hash(px: f32, py: f32) -> f32 {
    let mut x = fract_f32(px * 0.1031);
    let mut y = fract_f32(py * 0.1031);
    let mut z = fract_f32(px * 0.1031);
    let d = x * (y + 33.33) + y * (z + 33.33) + z * (x + 33.33);
    x += d;
    y += d;
    z += d;
    fract_f32((x + y) * z)
}

/// Branchless 4-wide SIMD-friendly `cw_hash` (auto-vectorizes to NEON/SSE).
#[inline]
fn cw_hash4(px: [f32; 4], py: [f32; 4]) -> [f32; 4] {
    let mut out = [0.0_f32; 4];
    for i in 0..4 {
        let mut x = fract_f32(px[i] * 0.1031);
        let mut y = fract_f32(py[i] * 0.1031);
        let mut z = x;
        let d = x * (y + 33.33) + y * (z + 33.33) + z * (x + 33.33);
        x += d;
        y += d;
        z += d;
        out[i] = fract_f32((x + y) * z);
    }
    out
}

/// Bakes a deterministic 256x256 tileable gradient noise plane with `cells x cells`
/// period into `R8` (`round((v / 1.5 + 0.5) * 255.0)`).
fn bake_tileable_noise_plane(cells: usize, seed: u32) -> Vec<u8> {
    let mut gx = vec![0.0_f32; cells * cells];
    let mut gy = vec![0.0_f32; cells * cells];
    let mut state: u32 = seed;
    for k in 0..(cells * cells) {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let angle = (state as f32 / 4_294_967_296.0) * TAU;
        gx[k] = angle.cos();
        gy[k] = angle.sin();
    }

    let mut out = vec![0_u8; NOISE_TEX_SIZE * NOISE_TEX_SIZE];
    let cells_per_texel = cells as f32 / NOISE_TEX_SIZE as f32;

    for ty in 0..NOISE_TEX_SIZE {
        let y = (ty as f32 + 0.5) * cells_per_texel;
        let iy = (y.floor() as usize) % cells;
        let iy1 = (iy + 1) % cells;
        let fy = y - y.floor();
        let uy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0);
        let row0 = iy * cells;
        let row1 = iy1 * cells;
        let dst_row = ty * NOISE_TEX_SIZE;

        for tx_base in (0..NOISE_TEX_SIZE).step_by(4) {
            let mut vals = [0.0_f32; 4];
            for (lane, val) in vals.iter_mut().enumerate() {
                let x = ((tx_base + lane) as f32 + 0.5) * cells_per_texel;
                let ix = (x.floor() as usize) % cells;
                let ix1 = (ix + 1) % cells;
                let fx = x - x.floor();
                let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);

                let i00 = row0 + ix;
                let i10 = row0 + ix1;
                let i01 = row1 + ix;
                let i11 = row1 + ix1;

                let a = gx[i00] * fx + gy[i00] * fy;
                let b = gx[i10] * (fx - 1.0) + gy[i10] * fy;
                let c = gx[i01] * fx + gy[i01] * (fy - 1.0);
                let d = gx[i11] * (fx - 1.0) + gy[i11] * (fy - 1.0);
                let top = a + (b - a) * ux;
                let bot = c + (d - c) * ux;
                *val = top + (bot - top) * uy;
            }
            for (lane, &val) in vals.iter().enumerate() {
                let enc = ((val / 1.5 + 0.5) * 255.0).round().clamp(0.0, 255.0);
                out[dst_row + tx_base + lane] = enc as u8;
            }
        }
    }
    out
}

/// Packs two seamlessly tileable gradient-noise channels into 256x256 `RG8`:
/// - `R`: 28x28 cells (grime at `uv = at * 0.25` -> `at * 7.0`)
/// - `G`: 16x16 cells (dust at `uv = at * 0.25` -> `at * 4.0`, and wood at `p / 16.0`)
fn bake_tileable_noise_256_rg8() -> Vec<u8> {
    let grime = bake_tileable_noise_plane(NOISE_CELLS_GRIME, 0x85EB_CA6B);
    let dust = bake_tileable_noise_plane(NOISE_CELLS, 0x9E37_79B9);
    let mut out = vec![0_u8; NOISE_TEX_SIZE * NOISE_TEX_SIZE * 2];
    for i in 0..(NOISE_TEX_SIZE * NOISE_TEX_SIZE) {
        out[i * 2] = grime[i];
        out[i * 2 + 1] = dust[i];
    }
    out
}

/// Bakes `min(sum_3x3(poolOf), 1.2) / 1.2` into a 64x64 `R8` grid covering
/// `[origin.x .. origin.x + POOL_SPAN_X] x [origin.y .. origin.y + POOL_SPAN_Y]`
/// using a precomputed SoA cell table and 4-wide SIMD-friendly pixel loops.
fn bake_pool_grid_r8(origin: [f32; 2], out: &mut [u8]) {
    debug_assert_eq!(out.len(), POOL_TEX_SIZE * POOL_TEX_SIZE);

    let min_cx = (origin[0] / POOL_CELL_X).floor() as i32 - 1;
    let max_cx = ((origin[0] + POOL_SPAN_X) / POOL_CELL_X).floor() as i32 + 1;
    let min_cy = (origin[1] / POOL_CELL_Y).floor() as i32 - 1;
    let max_cy = ((origin[1] + POOL_SPAN_Y) / POOL_CELL_Y).floor() as i32 + 1;

    let nx = (max_cx - min_cx + 1) as usize;
    let ny = (max_cy - min_cy + 1) as usize;
    let total_cells = nx * ny;

    // Precompute all contributing pool centers and intensities once (<= 140 cells).
    let mut cell_px = vec![0.0_f32; total_cells];
    let mut cell_py = vec![0.0_f32; total_cells];
    let mut cell_w = vec![0.0_f32; total_cells];
    for j in 0..ny {
        let cy = (min_cy + j as i32) as f32;
        for i in 0..nx {
            let cx = (min_cx + i as i32) as f32;
            let idx = j * nx + i;
            let jx = (cw_hash(cx + 0.17, cy + 0.17) - 0.5) * 0.6;
            let jy = (cw_hash(cx + 0.59, cy + 0.59) - 0.5) * 0.6;
            cell_px[idx] = (cx + 0.5 + jx) * POOL_CELL_X;
            cell_py[idx] = (cy + 0.5 + jy) * POOL_CELL_Y;
            cell_w[idx] = 0.6 + 0.6 * cw_hash(cx + 0.83, cy + 0.83);
        }
    }

    let step_x = POOL_SPAN_X / POOL_TEX_SIZE as f32;
    let step_y = POOL_SPAN_Y / POOL_TEX_SIZE as f32;
    let inv_cell_x = 1.0 / POOL_CELL_X;
    let inv_cell_y = 1.0 / POOL_CELL_Y;
    let neg_inv_1p8 = -1.0 / 1.8;
    let enc_scale = 255.0 / 1.2;

    for ty in 0..POOL_TEX_SIZE {
        let py = origin[1] + (ty as f32 + 0.5) * step_y;
        let base_cy = (py * inv_cell_y).floor() as i32;
        let cy_idx = (base_cy - min_cy) as usize;
        let row_off = ty * POOL_TEX_SIZE;

        for tx_base in (0..POOL_TEX_SIZE).step_by(4) {
            let px4 = [
                origin[0] + (tx_base as f32 + 0.5) * step_x,
                origin[0] + (tx_base as f32 + 1.5) * step_x,
                origin[0] + (tx_base as f32 + 2.5) * step_x,
                origin[0] + (tx_base as f32 + 3.5) * step_x,
            ];
            let mut sum4 = [0.0_f32; 4];

            for lane in 0..4 {
                let px = px4[lane];
                let base_cx = (px * inv_cell_x).floor() as i32;
                let cx_idx = (base_cx - min_cx) as usize;
                let mut s = 0.0_f32;
                for dy in 0..3usize {
                    let r = (cy_idx + dy - 1) * nx;
                    for dx in 0..3usize {
                        let c = r + (cx_idx + dx - 1);
                        let ddx = px - cell_px[c];
                        let ddy = py - cell_py[c];
                        s += cell_w[c] * ((ddx * ddx + ddy * ddy) * neg_inv_1p8).exp();
                    }
                }
                sum4[lane] = s.min(1.2);
            }

            for lane in 0..4 {
                out[row_off + tx_base + lane] =
                    (sum4[lane] * enc_scale).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

struct CabinetFrameParams<'a> {
    gaps: f32,
    share: f32,
    change_time: f32,
    now_p: f32,
    cover_light: f32,
    group_p: f32,
    cabinet_p: f32,
    wear_p: f32,
    odd_p: f32,
    covers_count_f: f32,
    covers_playing: bool,
    slot_avg_linear: &'a [[f32; 3]; 64],
    count: f32,
    step_age: f32,
    st_dark: f32,
    st_section: f32,
    hero_active: bool,
    hero_id_x: f32,
    hero_id_y: f32,
    hero_kind: i32,
    hero_cell_frac: f32,
    phosphor_rgb: [f32; 3],
    screens_light: f32,
    snow_w: f32,
    scope_w: f32,
    cover_p: f32,
}

impl<'a> CabinetFrameParams<'a> {
    fn from_packed(
        u_frame: &[f32],
        u_head: &[f32],
        slot_avg_linear: &'a [[f32; 3]; 64],
        covers_playing: bool,
    ) -> Self {
        let covers_count_f = u_frame[231]; // rvReadCore(23.0)
        Self {
            gaps: u_frame[15],
            share: u_frame[0].clamp(0.01, 1.0),
            change_time: u_frame[1],
            now_p: u_frame[7],
            cover_light: u_frame[8],
            group_p: u_frame[9],
            cabinet_p: u_frame[16],
            wear_p: u_frame[17],
            odd_p: u_frame[18],
            covers_count_f,
            covers_playing,
            slot_avg_linear,
            count: u_head[8],
            step_age: u_head[9],
            st_dark: u_head[13],
            st_section: u_head[14],
            hero_active: u_head[16] > 0.5,
            hero_id_x: u_head[17],
            hero_id_y: u_head[18],
            hero_kind: (u_head[19] + 0.5).floor() as i32,
            hero_cell_frac: u_head[20],
            phosphor_rgb: [u_head[24], u_head[25], u_head[26]],
            screens_light: u_head[64],
            snow_w: u_head[66],
            scope_w: u_head[67],
            cover_p: if covers_count_f > 0.5 {
                u_head[68]
            } else {
                0.0
            },
        }
    }

    #[inline]
    fn hero_picture(&self) -> (i32, f32) {
        let n = self.covers_count_f.min(64.0);
        let kind = self.hero_kind;
        let library = n > 1.5;
        let cell = 1.0
            + (self.hero_cell_frac * ((n.max(2.0) as i32 - 1) as f32))
                .min(n.max(2.0) - 2.0)
                .floor();
        let playing = n > 0.5 && self.covers_playing;
        if kind == 1 || kind == 3 {
            if (kind == 3 || !library) && playing {
                return (2, COVER_AT);
            }
            if library {
                return (2, COVER_AT + cell);
            }
        }
        (1, if kind >= 2 { 0.25 } else { 0.75 })
    }

    #[inline]
    fn cover_cell(&self, seed: f32) -> usize {
        let n = self.covers_count_f.min(64.0);
        let k = if seed >= COVER_AT {
            (seed - COVER_AT + 0.5).floor().min((n - 1.0).max(0.0))
        } else if n <= 1.5 {
            0.0
        } else {
            let now = fract_f32(seed * 5.31) < self.now_p;
            if now && self.covers_playing {
                0.0
            } else {
                1.0 + (fract_f32(seed * 0.7310) * (n - 1.0))
                    .floor()
                    .min((n - 2.0).max(0.0))
            }
        };
        (k.max(0.0) as usize).min(63)
    }

    #[inline]
    fn channel_glow(&self, chan: i32, seed: f32) -> [f32; 3] {
        match chan {
            0 => [
                self.phosphor_rgb[0] * 0.3,
                self.phosphor_rgb[1] * 0.3,
                self.phosphor_rgb[2] * 0.3,
            ],
            1 => [
                self.phosphor_rgb[0] * 0.1,
                self.phosphor_rgb[1] * 0.1,
                self.phosphor_rgb[2] * 0.1,
            ],
            2 if self.covers_count_f > 0.5 => {
                let slot = self.cover_cell(seed);
                let avg = self.slot_avg_linear[slot];
                let s = 0.35 * self.cover_light;
                [avg[0] * s, avg[1] * s, avg[2] * s]
            }
            _ => [0.0; 3],
        }
    }

    #[inline]
    fn screen_glow(
        &self,
        chan: i32,
        seed: f32,
        old_chan: i32,
        old_seed: f32,
        roll: f32,
    ) -> [f32; 3] {
        let g0 = self.channel_glow(chan, seed);
        let c = if roll >= 1.0 {
            g0
        } else {
            let g1 = self.channel_glow(old_chan, old_seed);
            let r = 1.0 - sat_f32(roll);
            let e = 1.0 - r * r * r;
            [
                g1[0] + (g0[0] - g1[0]) * e,
                g1[1] + (g0[1] - g1[1]) * e,
                g1[2] + (g0[2] - g1[2]) * e,
            ]
        };
        let sl = self.screens_light;
        [c[0] * sl, c[1] * sl, c[2] * sl]
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn finish_for_cabinet(
    model: usize,
    h53: f32,
    h19: f32,
    h47: f32,
    h67: f32,
    h61: f32,
    odd_p: f32,
    cabinet_p: f32,
    wear_p: f32,
) -> ([f32; 3], f32, f32, bool, f32) {
    let mut f = match model {
        0 => {
            if h53 > 0.75 {
                5
            } else if h53 > 0.4 {
                1
            } else {
                0
            }
        }
        1 => {
            if h53 > 0.8 {
                1
            } else if h53 > 0.45 {
                0
            } else {
                2
            }
        }
        2 => {
            if h53 > 0.6 {
                0
            } else {
                3
            }
        }
        3 => {
            if h53 > 0.8 {
                4
            } else if h53 > 0.5 {
                2
            } else {
                1
            }
        }
        4 => 3,
        5 => {
            if h53 > 0.5 {
                4
            } else {
                2
            }
        }
        _ => {
            if h53 > 0.5 {
                1
            } else {
                3
            }
        }
    };
    if h19 < odd_p {
        f = 5;
    }

    let (base_albedo, mut shine, mut sharp, wood) = match f {
        1 => ([0.42, 0.37, 0.28], 0.3, 30.0, false),
        2 => ([0.2, 0.21, 0.22], 0.45, 40.0, false),
        3 => ([0.17, 0.08, 0.035], 0.35, 30.0, true),
        4 => ([0.012, 0.012, 0.012], 1.2, 120.0, false),
        5 => ([0.3, 0.045, 0.03], 0.35, 30.0, false),
        _ => ([cabinet_p, cabinet_p, cabinet_p], 0.25, 24.0, false),
    };

    let age = sat_f32(h47.max(0.0).powf(0.6) * wear_p);
    let tint = h67 - 0.5;
    let mul = 0.8 + 0.4 * h61;
    let mut albedo = [
        base_albedo[0] * mul * (1.0 + 0.12 * tint),
        base_albedo[1] * mul,
        base_albedo[2] * mul * (1.0 - 0.12 * tint),
    ];

    if !wood {
        let base_luma = 0.2126 * base_albedo[0] + 0.7152 * base_albedo[1] + 0.0722 * base_albedo[2];
        let light = smoothstep_f32(0.05, 0.2, base_luma);
        let t = age * light;
        albedo[0] = albedo[0] * (1.0 + 0.06 * t) + 0.022 * age * (1.0 - light);
        albedo[1] = albedo[1] * (1.0 - 0.06 * t) + 0.019 * age * (1.0 - light);
        albedo[2] = albedo[2] * (1.0 - 0.34 * t) + 0.015 * age * (1.0 - light);
    } else {
        let t = age * 0.35;
        albedo[0] = albedo[0] + (albedo[0] * 0.4 + 0.015) * t;
        albedo[1] = albedo[1] + (albedo[1] * 0.4 + 0.01) * t;
        albedo[2] = albedo[2] + (albedo[2] * 0.4 + 0.005) * t;
    }

    shine *= 1.0 - 0.6 * age;
    sharp *= 1.0 - 0.4 * age;
    (albedo, shine, sharp, wood, age)
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn chan_pick(
    kk: f32,
    id_x: f32,
    id_y: f32,
    dark: bool,
    group_p: f32,
    region_u: f32,
    snow_w: f32,
    scope_w: f32,
    w_sum: f32,
) -> i32 {
    if dark {
        return 3;
    }
    let u = if cw_hash(kk.mul_add(1.7, id_x), id_y + 9.1) < group_p {
        region_u
    } else {
        cw_hash(id_x.mul_add(2.11, kk), id_y.mul_add(2.11, 6.6))
    };
    let x = u * w_sum;
    if x < snow_w {
        0
    } else if x < snow_w + scope_w {
        1
    } else {
        2
    }
}

fn build_scope_segments(state: &[f32], scope_h: u32, out: &mut Vec<ScopeSegInstance>) {
    out.clear();
    if state.len() < SCOPE_WAVE_BASE + SCOPE_POINTS * 2 {
        return;
    }
    let w = 4.0 / (scope_h as f32).max(1.0);
    let pad = 6.0 * w;
    let inv_w2 = 1.0 / (w * w).max(1e-8);

    // Left half: stereo XY Lissajous (95 segments).
    let left_meta = [-1.0_f32, pad, inv_w2, 0.0];
    let mut p0x = state[SCOPE_STEREO_BASE];
    let mut p0y = state[SCOPE_STEREO_BASE + 1];
    for i in 1..SCOPE_POINTS {
        let base = SCOPE_STEREO_BASE + i * 2;
        let p1x = state[base];
        let p1y = state[base + 1];
        out.push(ScopeSegInstance {
            seg: [p0x, p0y, p1x, p1y],
            meta: left_meta,
        });
        p0x = p1x;
        p0y = p1y;
    }

    // Right half: waveform trace (95 segments).
    let right_meta = [1.0_f32, pad, inv_w2, 0.0];
    p0x = state[SCOPE_WAVE_BASE];
    p0y = state[SCOPE_WAVE_BASE + 1];
    for i in 1..SCOPE_POINTS {
        let base = SCOPE_WAVE_BASE + i * 2;
        let p1x = state[base];
        let p1y = state[base + 1];
        out.push(ScopeSegInstance {
            seg: [p0x, p0y, p1x, p1y],
            meta: right_meta,
        });
        p0x = p1x;
        p0y = p1y;
    }
}

struct CameraFrustum {
    cam_pos: [f32; 3],
    f: [f32; 3],
    r: [f32; 3],
    u: [f32; 3],
    lens_x: f32,
    lens_y: f32,
}

impl CameraFrustum {
    fn from_head(u_head: &[f32], width: u32, height: u32) -> Self {
        let cam_pos = [u_head[0], u_head[1], u_head[2]];
        let f = [u_head[52], u_head[53], u_head[54]];
        let two_lens = u_head[55].max(1e-4);
        let inv_two_lens = 1.0 / two_lens;
        let lens = 0.5 * two_lens;
        let r = [
            u_head[56] * inv_two_lens,
            u_head[57] * inv_two_lens,
            u_head[58] * inv_two_lens,
        ];
        let u = [
            u_head[60] * inv_two_lens,
            u_head[61] * inv_two_lens,
            u_head[62] * inv_two_lens,
        ];
        let aspect = width as f32 / (height as f32).max(1.0);
        Self {
            cam_pos,
            f,
            r,
            u,
            lens_x: lens * aspect * 1.02,
            lens_y: lens * 1.02,
        }
    }

    #[inline]
    fn intersects_aabb(&self, centre: [f32; 3], half: [f32; 3]) -> bool {
        let vx = centre[0] - self.cam_pos[0];
        let vy = centre[1] - self.cam_pos[1];
        let vz = centre[2] - self.cam_pos[2];

        let zc = vx * self.f[0] + vy * self.f[1] + vz * self.f[2];
        let ez = half[0] * self.f[0].abs() + half[1] * self.f[1].abs() + half[2] * self.f[2].abs();
        if zc + ez < CW_Z_NEAR || zc - ez > CW_Z_FAR {
            return false;
        }

        let z_max = (zc + ez).max(CW_Z_NEAR);
        let xc = vx * self.r[0] + vy * self.r[1] + vz * self.r[2];
        let ex = half[0] * self.r[0].abs() + half[1] * self.r[1].abs() + half[2] * self.r[2].abs();
        let max_x = z_max * self.lens_x;
        if xc + ex < -max_x || xc - ex > max_x {
            return false;
        }

        let yc = vx * self.u[0] + vy * self.u[1] + vz * self.u[2];
        let ey = half[0] * self.u[0].abs() + half[1] * self.u[1].abs() + half[2] * self.u[2].abs();
        let max_y = z_max * self.lens_y;
        if yc + ey < -max_y || yc - ey > max_y {
            return false;
        }

        true
    }
}

fn extract_visible_instances(
    state: &[f32],
    params: &CabinetFrameParams<'_>,
    frustum: &CameraFrustum,
    soa: &mut VisibleCabinetSoa,
    buckets: &mut [Vec<CabinetInstance>; MODEL_COUNT],
) -> (usize, bool) {
    for b in buckets.iter_mut() {
        b.clear();
    }
    soa.clear();
    let min_len = PLAN_BASE + PLAN_ROWS * PLAN_STRIDE;
    if state.len() < min_len {
        return (0, false);
    }

    // Phase 1: frustum-cull visible cabinets into contiguous SoA arrays.
    for r in 0..PLAN_ROWS {
        let r_base = PLAN_BASE + r * PLAN_STRIDE;
        let b = state[r_base];
        let kb = state[r_base + 1];
        let col_count = (state[r_base + 11].round() as i32).clamp(0, 5) as usize;
        if col_count == 0 {
            continue;
        }
        let x = [
            state[r_base + 4],
            state[r_base + 5],
            state[r_base + 6],
            state[r_base + 7],
            state[r_base + 8],
            state[r_base + 9],
        ];

        for col_j in 0..col_count {
            let x0 = x[col_j];
            let x1 = x[col_j + 1];
            let col_id = b * 8.0 + col_j as f32 + kb * 1009.0;
            let p_base = r_base + 12 + col_j * PILE_STRIDE;
            let m0 = state[p_base + 8].round().max(0.0) as u32;
            let m1 = state[p_base + 9].round().max(0.0) as u32;
            let plinth = state[p_base + 10];
            let push = state[p_base + 11];
            let set_count = ((m1 >> 9) & 7).min(7) as usize;

            for set_j in 0..set_count {
                let y0 = state[p_base + set_j];
                let y1 = state[p_base + set_j + 1];
                let model = if set_j < 4 {
                    ((m0 >> (set_j * 3)) & 7) as usize
                } else {
                    ((m1 >> ((set_j - 4) * 3)) & 7) as usize
                };
                if model >= MODEL_COUNT {
                    continue;
                }
                let id_x = col_id;
                let id_y = (y0 * 7.0).floor();
                if cw_hash(id_x + 0.37, id_y + 0.37) < params.gaps {
                    continue;
                }
                let m = SIZES[model];
                let room = x1 - x0 - SIDE_GAP - m[0];
                let side = (cw_hash(id_x + 0.71, id_y + 0.71) * 3.0).floor() * 0.5;
                let cx = x0 + 0.5 * SIDE_GAP + room * side + 0.5 * m[0];
                let depth = m[2] + push + 0.08 * cw_hash(id_x + 0.93, id_y + 0.93);
                let height = m[1] + plinth;
                let centre = [cx, y0 + 0.5 * height, -0.5 * depth];
                let half = [0.5 * m[0], 0.5 * height, 0.5 * depth];

                if !frustum.intersects_aabb(centre, half) {
                    continue;
                }

                soa.cx.push(centre[0]);
                soa.cy.push(centre[1]);
                soa.cz.push(centre[2]);
                soa.plinth.push(plinth);
                soa.hx.push(half[0]);
                soa.hy.push(half[1]);
                soa.hz.push(half[2]);
                soa.model.push(model as u8);
                soa.id_x.push(id_x);
                soa.id_y.push(id_y);
                soa.slot.push([x0, x1, y0, y1]);
            }
        }
    }

    // Phase 2: 4-wide SIMD-friendly batch finish / screen / glow computation.
    let total = soa.len();
    let w_sum = (params.snow_w + params.scope_w + params.cover_p).max(1e-3);
    let covers_playing_f = if params.covers_playing {
        1.0_f32
    } else {
        0.0_f32
    };
    let wear_tag_thresh = params.wear_p * 0.45;
    let hero_pic = if params.hero_active {
        params.hero_picture()
    } else {
        (0, 0.0)
    };

    let mut has_visible_scope = false;
    let mut base = 0usize;
    while base < total {
        let count = (total - base).min(4);
        let mut ix4 = [0.0_f32; 4];
        let mut iy4 = [0.0_f32; 4];
        let mut cx4 = [0.0_f32; 4];
        let mut cy4 = [0.0_f32; 4];
        for lane in 0..count {
            let idx = base + lane;
            ix4[lane] = soa.id_x[idx];
            iy4[lane] = soa.id_y[idx];
            cx4[lane] = soa.cx[idx];
            cy4[lane] = soa.cy[idx];
        }

        // Batch 4-wide hashes for finish, tag, and screen schedule.
        let h53 = cw_hash4(
            [ix4[0] + 0.53, ix4[1] + 0.53, ix4[2] + 0.53, ix4[3] + 0.53],
            [iy4[0] + 0.53, iy4[1] + 0.53, iy4[2] + 0.53, iy4[3] + 0.53],
        );
        let h19 = cw_hash4(
            [ix4[0] + 0.19, ix4[1] + 0.19, ix4[2] + 0.19, ix4[3] + 0.19],
            [iy4[0] + 0.19, iy4[1] + 0.19, iy4[2] + 0.19, iy4[3] + 0.19],
        );
        let h47 = cw_hash4(
            [ix4[0] + 0.47, ix4[1] + 0.47, ix4[2] + 0.47, ix4[3] + 0.47],
            [iy4[0] + 0.47, iy4[1] + 0.47, iy4[2] + 0.47, iy4[3] + 0.47],
        );
        let h67 = cw_hash4(
            [ix4[0] + 0.67, ix4[1] + 0.67, ix4[2] + 0.67, ix4[3] + 0.67],
            [iy4[0] + 0.67, iy4[1] + 0.67, iy4[2] + 0.67, iy4[3] + 0.67],
        );
        let h61 = cw_hash4(
            [ix4[0] + 0.61, ix4[1] + 0.61, ix4[2] + 0.61, ix4[3] + 0.61],
            [iy4[0] + 0.61, iy4[1] + 0.61, iy4[2] + 0.61, iy4[3] + 0.61],
        );
        let tag4 = cw_hash4(
            [ix4[0] + 0.29, ix4[1] + 0.29, ix4[2] + 0.29, ix4[3] + 0.29],
            [iy4[0] + 0.29, iy4[1] + 0.29, iy4[2] + 0.29, iy4[3] + 0.29],
        );
        let h_sched = cw_hash4(
            [ix4[0] + 2.9, ix4[1] + 2.9, ix4[2] + 2.9, ix4[3] + 2.9],
            [iy4[0] + 2.9, iy4[1] + 2.9, iy4[2] + 2.9, iy4[3] + 2.9],
        );
        let h_dark = cw_hash4(
            [
                ix4[0].mul_add(1.37, params.st_section),
                ix4[1].mul_add(1.37, params.st_section),
                ix4[2].mul_add(1.37, params.st_section),
                ix4[3].mul_add(1.37, params.st_section),
            ],
            [
                iy4[0].mul_add(1.37, 4.4),
                iy4[1].mul_add(1.37, 4.4),
                iy4[2].mul_add(1.37, 4.4),
                iy4[3].mul_add(1.37, 4.4),
            ],
        );
        let sec7 = params.st_section * 7.1;
        let h_reg = cw_hash4(
            [
                (cx4[0] / 1.8).floor() + sec7,
                (cx4[1] / 1.8).floor() + sec7,
                (cx4[2] / 1.8).floor() + sec7,
                (cx4[3] / 1.8).floor() + sec7,
            ],
            [
                (cy4[0] / 1.3).floor() + 2.3,
                (cy4[1] / 1.3).floor() + 2.3,
                (cy4[2] / 1.3).floor() + 2.3,
                (cy4[3] / 1.3).floor() + 2.3,
            ],
        );

        for lane in 0..count {
            let idx = base + lane;
            let model = soa.model[idx] as usize;
            let id_x = ix4[lane];
            let id_y = iy4[lane];
            let (albedo, shine, sharp, wood, age) = finish_for_cabinet(
                model,
                h53[lane],
                h19[lane],
                h47[lane],
                h67[lane],
                h61[lane],
                params.odd_p,
                params.cabinet_p,
                params.wear_p,
            );

            let (chan, seed, old_chan, old_seed, roll) =
                if params.hero_active && id_x == params.hero_id_x && id_y == params.hero_id_y {
                    (hero_pic.0, hero_pic.1, hero_pic.0, hero_pic.1, 1.0_f32)
                } else {
                    let dark = h_dark[lane] < params.st_dark;
                    let kk = (params.count * params.share + h_sched[lane]).floor();
                    let chan = chan_pick(
                        kk,
                        id_x,
                        id_y,
                        dark,
                        params.group_p,
                        h_reg[lane],
                        params.snow_w,
                        params.scope_w,
                        w_sum,
                    );
                    let seed = cw_hash(id_x + kk * 0.61, id_y) * 97.0;
                    let before = ((params.count - 1.0) * params.share + h_sched[lane]).floor();
                    if params.step_age < params.change_time && kk != before {
                        let old_chan = chan_pick(
                            before,
                            id_x,
                            id_y,
                            dark,
                            params.group_p,
                            h_reg[lane],
                            params.snow_w,
                            params.scope_w,
                            w_sum,
                        );
                        let old_seed = cw_hash(id_x + before * 0.61, id_y) * 97.0;
                        let roll = params.step_age / params.change_time.max(1e-4);
                        (chan, seed, old_chan, old_seed, roll)
                    } else {
                        (chan, seed, chan, seed, 1.0_f32)
                    }
                };

            if chan == 1 || (roll < 1.0 && old_chan == 1) {
                has_visible_scope = true;
            }
            let glow = params.screen_glow(chan, seed, old_chan, old_seed, roll);
            let tag = tag4[lane];
            let screen_glow_mask = if tag < wear_tag_thresh {
                1.0_f32
            } else {
                0.0_f32
            };

            buckets[model].push(CabinetInstance {
                center_plinth: [soa.cx[idx], soa.cy[idx], soa.cz[idx], soa.plinth[idx]],
                half_model: [soa.hx[idx], soa.hy[idx], soa.hz[idx], model as f32],
                id_meta: [id_x, id_y, roll, tag],
                slot: soa.slot[idx],
                fin_albedo_shine: [albedo[0], albedo[1], albedo[2], shine],
                fin_sharp_wood_age: [sharp, if wood { 1.0 } else { 0.0 }, age, covers_playing_f],
                screen_chan: [chan as f32, seed, old_chan as f32, old_seed],
                screen_glow: [glow[0], glow[1], glow[2], screen_glow_mask],
            });
        }
        base += 4;
    }

    (total, has_visible_scope)
}

pub(crate) struct CrtWallShaderSet {
    pub screen: (&'static str, &'static str),
    pub front: (&'static str, &'static str),
    pub sides: (&'static str, &'static str),
    pub back: (&'static str, &'static str),
    pub scale: f32,
}

pub(crate) fn shaders_for_tier(tier: DeviceTier) -> CrtWallShaderSet {
    match tier {
        DeviceTier::T0 => CrtWallShaderSet {
            screen: ("crt_wall/screen_lite.vert", "crt_wall/screen_t0.frag"),
            front: ("crt_wall/front_lite.vert", "crt_wall/front_t0.frag"),
            sides: ("crt_wall/sides_lite.vert", "crt_wall/sides_t0.frag"),
            back: ("crt_wall/back.vert", "crt_wall/back_t0.frag"),
            scale: 1.0,
        },
        DeviceTier::T1 => CrtWallShaderSet {
            screen: ("crt_wall/screen_lite.vert", "crt_wall/screen_lite.frag"),
            front: ("crt_wall/front_lite.vert", "crt_wall/front_lite.frag"),
            sides: ("crt_wall/sides_lite.vert", "crt_wall/sides_lite.frag"),
            back: ("crt_wall/back.vert", "crt_wall/back_lite.frag"),
            scale: 1.0,
        },
        DeviceTier::T2 | DeviceTier::T3 => CrtWallShaderSet {
            screen: ("crt_wall/screen.vert", "crt_wall/screen.frag"),
            front: ("crt_wall/front.vert", "crt_wall/front.frag"),
            sides: ("crt_wall/sides.vert", "crt_wall/sides.frag"),
            back: ("crt_wall/back.vert", "crt_wall/back.frag"),
            scale: 1.0,
        },
    }
}

/// Render the CRT Wall scene followed by tier-aware post-processing.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "CRT Wall");
    let tier = prep.profile.tier;
    let shader_set = shaders_for_tier(tier);
    let use_trails = prep.profile.enable_trail_passes;
    let use_pool_tex = tier != DeviceTier::T0;
    let use_noise_tex = tier == DeviceTier::T1;

    let prog_scope_decay = if use_trails {
        Some(ctx.get_or_compile_program("crt_wall/scope_decay.frag")?)
    } else {
        None
    };
    let prog_scope_line =
        ctx.get_or_compile_program_pair("crt_wall/scope_line.vert", "crt_wall/scope_line.frag")?;
    let prog_screen = ctx.get_or_compile_program_pair(shader_set.screen.0, shader_set.screen.1)?;
    let prog_front = ctx.get_or_compile_program_pair(shader_set.front.0, shader_set.front.1)?;
    let prog_sides = ctx.get_or_compile_program_pair(shader_set.sides.0, shader_set.sides.1)?;
    let prog_back = ctx.get_or_compile_program_pair(shader_set.back.0, shader_set.back.1)?;

    let plastic_tex =
        ctx.get_or_load_asset_texture("crt_wall/plastic.png", TextureSampling::linear_repeat());
    let plastic_tone_tex = ctx.get_or_load_asset_texture(
        "crt_wall/plastic_tone.png",
        TextureSampling::linear_repeat(),
    );

    let (scope_w, scope_h) = pass_size(width, height, 0.30);
    let (out_w, out_h) = pass_size(width, height, shader_set.scale);

    let (scope_fbo, scope_curr_tex, scope_prev_tex) = if use_trails {
        ctx.ensure_ping_pong_with_format(
            SCOPE_BUF_KEY,
            scope_w,
            scope_h,
            TextureFormat::R8,
            TextureSampling::linear_clamp(),
        )?
    } else {
        let (fbo, tex) = ctx.ensure_target_with_format(
            "crt_wall:scope_buf_notrail",
            scope_w,
            scope_h,
            TextureFormat::R8,
            TextureSampling::linear_clamp(),
        )?;
        (fbo, tex, ctx.gl_handles().fallback_tex)
    };
    let (out_fbo, out_tex, _depth_tex) =
        ctx.ensure_depth_scene_target(OUT_DEPTH_KEY, out_w, out_h)?;

    let mut meshes = ctx.take_or_init_crt_wall_meshes()?;
    let handles = ctx.gl_handles();
    let mesh_ctx = ctx.mesh_ctx();
    let cover_slot_avg = *ctx.cover_slot_avg_linear();
    let covers_playing = ctx.covers_playing();

    // Pass 1: Hardware-rasterized AA polyline scope -> scope_buf (0.30x, R8), skipped when idle
    // Pass 2: Hardware-rasterized cabinets + back wall into out_depth
    let ran_scope_pass;
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        if meshes.last_scope_size != (scope_w, scope_h) {
            meshes.last_scope_size = (scope_w, scope_h);
            meshes.scope_trail_level = 0.0;
            meshes.scope_zero_passes = 2;
        }

        // Extract visible cabinet instances first so we know whether any visible
        // screen displays the oscilloscope (`chan == 1` or rolling `old_chan == 1`).
        let frustum = CameraFrustum::from_head(&packed.u_head, out_w, out_h);
        let cab_params = CabinetFrameParams::from_packed(
            &packed.u_frame,
            &packed.u_head,
            &cover_slot_avg,
            covers_playing,
        );
        let (total_visible, has_visible_scope) = extract_visible_instances(
            &prep.snapshot.state,
            &cab_params,
            &frustum,
            &mut meshes.soa_scratch,
            &mut meshes.buckets,
        );

        let mut model_ranges = [(0usize, 0usize); MODEL_COUNT];
        meshes.upload_scratch.clear();
        for (range, bucket) in model_ranges.iter_mut().zip(meshes.buckets.iter()) {
            let start = meshes.upload_scratch.len();
            meshes.upload_scratch.extend_from_slice(bucket);
            *range = (start, bucket.len());
        }

        // Update baked 64x64 R8 light-pool grid only when camera shifts across a pool cell.
        let pool_origin = [
            (packed.u_head[0] / POOL_CELL_X).floor() * POOL_CELL_X - 0.5 * POOL_SPAN_X,
            (packed.u_head[1] / POOL_CELL_Y).floor() * POOL_CELL_Y - 0.5 * POOL_SPAN_Y,
        ];
        if use_pool_tex && meshes.last_pool_origin != Some(pool_origin) {
            bake_pool_grid_r8(pool_origin, &mut meshes.pool_buf);
            meshes.pool_tex.update(mesh_ctx, &meshes.pool_buf);
            meshes.last_pool_origin = Some(pool_origin);
        }
        let pool_inv_span = [1.0 / POOL_SPAN_X, 1.0 / POOL_SPAN_Y];

        // Pass 1: scope_buf (skip completely when no visible cabinet uses scope
        // and any prior persistence buffer has already decayed to zero).
        let need_decay_tail = use_trails
            && (meshes.scope_trail_level > (0.5 / 255.0) || meshes.scope_zero_passes < 2);
        ran_scope_pass = has_visible_scope || need_decay_tail;
        if ran_scope_pass {
            ops.bind_framebuffer(Some(scope_fbo));
            ops.invalidate_current_fbo(1);
            ops.viewport(scope_w, scope_h);

            if let Some(prog_decay) = prog_scope_decay {
                ops.use_program(prog_decay);
                bind_scene_uniforms(
                    ops,
                    prog_decay,
                    &prep.snapshot,
                    packed,
                    scope_w,
                    scope_h,
                    prep.profile,
                    prep.state_height,
                );
                ops.bind_sampler_2d(prog_decay, "uPrevScopeBuf", 1, scope_prev_tex);
                ops.draw_fullscreen_triangle(handles.vao);
            }

            if has_visible_scope {
                build_scope_segments(&prep.snapshot.state, scope_h, &mut meshes.scope_scratch);
                let mut scope_pass = ops.begin_3d_pass(1);
                if prog_scope_decay.is_none() {
                    scope_pass.clear_color_zero();
                }
                scope_pass.set_depth_test(DepthTest::Disabled);
                scope_pass.set_depth_write(DepthWrite::Disabled);
                scope_pass.set_cull_face(CullFace::Disabled);
                scope_pass.set_blend(BlendMode::Max);

                if !meshes.scope_scratch.is_empty() {
                    ops.use_program(prog_scope_line);
                    ops.set_uniform_2f(prog_scope_line, "uSize", scope_w as f32, scope_h as f32);
                    scope_pass
                        .upload_and_draw_instanced(&mut meshes.scope_quad, &meshes.scope_scratch);
                }
                if use_trails {
                    meshes.scope_trail_level = 1.0;
                    meshes.scope_zero_passes = 0;
                }
            } else if use_trails {
                let dt = prep.snapshot.dt.max(0.0);
                let decay_tau = packed.u_frame[14].max(0.01);
                meshes.scope_trail_level *= (-dt / decay_tau).exp();
                if meshes.scope_trail_level <= (0.5 / 255.0) {
                    meshes.scope_trail_level = 0.0;
                    meshes.scope_zero_passes = meshes.scope_zero_passes.saturating_add(1);
                }
            }
        }

        // Bind and invalidate out_depth color before hardware rasterization.
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);

        let pool_tex_handle = meshes.pool_tex.texture();
        let noise_tex_handle = meshes.noise_tex.texture();

        {
            let mut pass = ops.begin_3d_pass(1);
            pass.clear_depth(1.0);
            pass.set_cull_face(CullFace::Back);

            if total_visible > 0 {
                pass.upload_instance_buffer(
                    &mut meshes.instance_buf,
                    &meshes.upload_scratch[..total_visible],
                );

                // Pass 2a: CRT screens (instanced per model, 7 models)
                ops.use_program(prog_screen);
                bind_scene_uniforms(
                    ops,
                    prog_screen,
                    &prep.snapshot,
                    packed,
                    out_w,
                    out_h,
                    prep.profile,
                    prep.state_height,
                );
                ops.bind_sampler_2d(prog_screen, "uState", 0, handles.state_tex);
                ops.bind_sampler_2d(prog_screen, "uScopeBuf", 1, scope_curr_tex);
                ops.bind_sampler_2d(prog_screen, "uCovers", 2, handles.covers_atlas_tex);
                if use_pool_tex {
                    ops.bind_sampler_2d(prog_screen, "uPoolTex", 5, pool_tex_handle);
                    ops.set_uniform_4f(
                        prog_screen,
                        "uPoolOriginScale",
                        pool_origin[0],
                        pool_origin[1],
                        pool_inv_span[0],
                        pool_inv_span[1],
                    );
                }
                for (model, &(start, count)) in model_ranges.iter().enumerate() {
                    if count > 0 {
                        pass.draw_instanced_from(
                            &meshes.screens[model],
                            &meshes.instance_buf,
                            start,
                            count,
                        );
                    }
                }

                // Pass 2b: Front bezels/panels/grilles/knobs (instanced per model, 7 models)
                ops.use_program(prog_front);
                bind_scene_uniforms(
                    ops,
                    prog_front,
                    &prep.snapshot,
                    packed,
                    out_w,
                    out_h,
                    prep.profile,
                    prep.state_height,
                );
                ops.bind_sampler_2d(prog_front, "uState", 0, handles.state_tex);
                ops.bind_sampler_2d(prog_front, "uPlastic", 3, plastic_tex);
                ops.bind_sampler_2d(prog_front, "uPlasticTone", 4, plastic_tone_tex);
                if use_pool_tex {
                    ops.bind_sampler_2d(prog_front, "uPoolTex", 5, pool_tex_handle);
                    ops.set_uniform_4f(
                        prog_front,
                        "uPoolOriginScale",
                        pool_origin[0],
                        pool_origin[1],
                        pool_inv_span[0],
                        pool_inv_span[1],
                    );
                }
                if use_noise_tex {
                    ops.bind_sampler_2d(prog_front, "uNoiseTex", 6, noise_tex_handle);
                }
                for (model, &(start, count)) in model_ranges.iter().enumerate() {
                    if count > 0 {
                        pass.draw_instanced_from(
                            &meshes.fronts[model],
                            &meshes.instance_buf,
                            start,
                            count,
                        );
                    }
                }

                // Pass 2c: Cabinet sides/top/bottom (single instanced draw for all visible cabinets)
                ops.use_program(prog_sides);
                bind_scene_uniforms(
                    ops,
                    prog_sides,
                    &prep.snapshot,
                    packed,
                    out_w,
                    out_h,
                    prep.profile,
                    prep.state_height,
                );
                ops.bind_sampler_2d(prog_sides, "uState", 0, handles.state_tex);
                ops.bind_sampler_2d(prog_sides, "uPlastic", 3, plastic_tex);
                ops.bind_sampler_2d(prog_sides, "uPlasticTone", 4, plastic_tone_tex);
                if use_pool_tex {
                    ops.bind_sampler_2d(prog_sides, "uPoolTex", 5, pool_tex_handle);
                    ops.set_uniform_4f(
                        prog_sides,
                        "uPoolOriginScale",
                        pool_origin[0],
                        pool_origin[1],
                        pool_inv_span[0],
                        pool_inv_span[1],
                    );
                }
                if use_noise_tex {
                    ops.bind_sampler_2d(prog_sides, "uNoiseTex", 6, noise_tex_handle);
                }
                pass.draw_instanced(&meshes.sides, total_visible);
            }

            // Pass 2d: Back wall + miss fullscreen triangle at z_ndc = 1.0
            pass.set_cull_face(CullFace::Disabled);
            pass.set_depth_test(DepthTest::LessEqual);
            pass.set_depth_write(DepthWrite::Disabled);
            ops.use_program(prog_back);
            bind_scene_uniforms(
                ops,
                prog_back,
                &prep.snapshot,
                packed,
                out_w,
                out_h,
                prep.profile,
                prep.state_height,
            );
            ops.bind_sampler_2d(prog_back, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(prog_back, "uPlastic", 3, plastic_tex);
            ops.bind_sampler_2d(prog_back, "uPlasticTone", 4, plastic_tone_tex);
            if use_pool_tex {
                ops.bind_sampler_2d(prog_back, "uPoolTex", 5, pool_tex_handle);
                ops.set_uniform_4f(
                    prog_back,
                    "uPoolOriginScale",
                    pool_origin[0],
                    pool_origin[1],
                    pool_inv_span[0],
                    pool_inv_span[1],
                );
            }
            pass.draw_arrays(handles.vao, 0, 3);
        }

        if !use_trails && ran_scope_pass {
            ops.invalidate_fbo(scope_fbo, 1);
        }
    }

    ctx.put_crt_wall_meshes(meshes);

    if use_trails && ran_scope_pass {
        ctx.swap_ping_pong(SCOPE_BUF_KEY);
    }

    ctx.finish_hdr_post(
        &prep.snapshot,
        prep.profile,
        out_fbo,
        out_tex,
        out_w,
        out_h,
        width,
        height,
        1.0,
        destination,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_ndc(p: [f32; 3], cam: [f32; 3], f: [f32; 3], r: [f32; 3], u: [f32; 3]) -> [f32; 2] {
        let v = [p[0] - cam[0], p[1] - cam[1], p[2] - cam[2]];
        let zc = v[0] * f[0] + v[1] * f[1] + v[2] * f[2];
        let xc = v[0] * r[0] + v[1] * r[1] + v[2] * r[2];
        let yc = v[0] * u[0] + v[1] * u[1] + v[2] * u[2];
        let lens = 0.5;
        let aspect = 16.0 / 9.0;
        [xc / (lens * aspect * zc), -yc / (lens * zc)]
    }

    fn ndc_area2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    }

    #[test]
    fn screen_and_front_meshes_are_ccw_in_ndc_and_watertight() {
        let cam = [0.4, 0.3, -2.5];
        let f = [0.0, 0.0, 1.0];
        let r = [1.0, 0.0, 0.0];
        let u = [0.0, 1.0, 0.0];

        for model in 0..MODEL_COUNT {
            let (sv, si) = build_screen_mesh(model);
            assert_eq!(si.len() % 3, 0);
            for tri in si.chunks_exact(3) {
                let p0 = [sv[tri[0] as usize * 2], sv[tri[0] as usize * 2 + 1], -0.4];
                let p1 = [sv[tri[1] as usize * 2], sv[tri[1] as usize * 2 + 1], -0.4];
                let p2 = [sv[tri[2] as usize * 2], sv[tri[2] as usize * 2 + 1], -0.4];
                let area = ndc_area2(
                    project_ndc(p0, cam, f, r, u),
                    project_ndc(p1, cam, f, r, u),
                    project_ndc(p2, cam, f, r, u),
                );
                assert!(area > 0.0, "model {model} screen tri not CCW: {area}");
            }

            let (fv, fi) = build_front_mesh(model);
            assert_eq!(fi.len() % 3, 0);
            for tri in fi.chunks_exact(3) {
                let p0 = [fv[tri[0] as usize * 3], fv[tri[0] as usize * 3 + 1], -0.4];
                let p1 = [fv[tri[1] as usize * 3], fv[tri[1] as usize * 3 + 1], -0.4];
                let p2 = [fv[tri[2] as usize * 3], fv[tri[2] as usize * 3 + 1], -0.4];
                let area = ndc_area2(
                    project_ndc(p0, cam, f, r, u),
                    project_ndc(p1, cam, f, r, u),
                    project_ndc(p2, cam, f, r, u),
                );
                assert!(area > 0.0, "model {model} front tri not CCW: {area}");
            }

            // Perimeter vertices 0..28 must match bit-for-bit between screen and front bezel.
            for i in 0..(4 * (N_ARC + 1)) {
                assert_eq!(sv[i * 2], fv[i * 3], "model {model} seam x mismatch at {i}");
                assert_eq!(
                    sv[i * 2 + 1],
                    fv[i * 3 + 1],
                    "model {model} seam y mismatch at {i}"
                );
            }
        }
    }

    #[test]
    fn sides_mesh_faces_have_ccw_winding_when_viewed_from_outside() {
        let (v, idx) = build_sides_mesh();
        let f = [0.0, 0.0, 1.0];
        let r = [1.0, 0.0, 0.0];
        let u = [0.0, 1.0, 0.0];

        let view_cams: [([f32; 3], [f32; 3], [f32; 3], [f32; 3]); 4] = [
            ([-4.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0], u), // looking at -X (R x U = F)
            ([4.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], u),  // looking at +X (R x U = F)
            ([0.0, -4.0, 0.0], [0.0, 1.0, 0.0], r, [0.0, 0.0, -1.0]), // looking at -Y (R x U = F)
            ([0.0, 4.0, 0.0], [0.0, -1.0, 0.0], r, f),                // looking at +Y (R x U = F)
        ];
        for (fi, &(cam, cf, cr, cu)) in view_cams.iter().enumerate() {
            for t in 0..2 {
                let base = (fi * 2 + t) * 3;
                let a = idx[base] as usize * 6;
                let b = idx[base + 1] as usize * 6;
                let c = idx[base + 2] as usize * 6;
                let area = ndc_area2(
                    project_ndc([v[a], v[a + 1], v[a + 2]], cam, cf, cr, cu),
                    project_ndc([v[b], v[b + 1], v[b + 2]], cam, cf, cr, cu),
                    project_ndc([v[c], v[c + 1], v[c + 2]], cam, cf, cr, cu),
                );
                assert!(area > 0.0, "side face {fi} tri {t} not CCW: {area}");
            }
        }
    }
}
