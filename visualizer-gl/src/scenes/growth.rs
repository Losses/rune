//! Growth scene hardware-rasterized 3D pipeline:
//! - Pass 1 (Shadow Map, depth-only `DEPTH_COMPONENT24`, skipped when `pShadow <= 0`):
//!   `growth/shadow.vert` + `growth/shadow.frag` (instanced tower plates, orthographic sun frustum)
//! - Pass 2 (Main 3D Scene Pass -> `growth:lit_depth` RGBA8+D24 on T0/T1,
//!   `growth:lit_mrt_depth` RGBA8+R8+D24 on T2/T3; zero `discard`, strict opaque-first):
//!   - Draw 2a: Instanced concrete plates (`growth/plate.vert` + `plate(_lite).frag`,
//!     `DepthTest::Less`, `DepthWrite::Enabled`, `CullFace::Back`, `BlendMode::Disabled`)
//!   - Draw 2b: Central luminous rod cylinder (`growth/rod.vert` + `rod(_lite).frag`,
//!     `DepthTest::Less`, `DepthWrite::Enabled`, `CullFace::Back`, `BlendMode::Disabled`)
//!   - Draw 2c: Sky/haze + rod glow + dust (`growth/sky.vert` + `sky(_lite).frag` at `z_ndc = 1.0`,
//!     `DepthTest::LessEqual`, `DepthWrite::Disabled` — hardware Early-Z / PowerVR HSR skips all
//!     occluded pixels)
//! - Pass 3 (T2/T3 only): `growth_dof.frag` at 1.0x
//! - Followed by tier-aware bloom + composite (or SDR bypass on T0/T1).
//!
//! ZERO `unsafe` code: all GPU mesh/buffer operations go through `crate::mesh`.

use std::f32::consts::TAU;

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::TextureSampling;
use crate::mesh::{
    BlendMode, CullFace, DepthTest, DepthWrite, GlMeshCtx, InstanceBuffer, StaticMesh, VERTEX_3F,
    VERTEX_3F_STRIDE, VERTEX_POS_NORMAL_6F, VERTEX_POS_NORMAL_6F_STRIDE, VertexAttrib,
    instance_vec4_attribs,
};
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const CELL_X: f32 = 1.6;
const CELL_Y: f32 = 0.9;
const CELL_Z: f32 = 1.6;
const FILL_LAYERS: usize = 256;
const FILL_GIRTH_MIN: f32 = 0.55;
const FILL_GIRTH_MAX: f32 = 1.35;
const MAX_LAYER_CACHE: usize = 128;
const ROD_SEGMENTS: usize = 16;
const GR_Z_NEAR: f32 = 0.2;
const GR_Z_FAR: f32 = 512.0;

pub(crate) fn view_shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "growth/plate_t0.frag",
        DeviceTier::T1 => "growth/plate_lite.frag",
        DeviceTier::T2 | DeviceTier::T3 => "growth/plate.frag",
    }
}

pub(crate) fn rod_shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "growth/rod_t0.frag",
        DeviceTier::T1 => "growth/rod_lite.frag",
        DeviceTier::T2 | DeviceTier::T3 => "growth/rod.frag",
    }
}

pub(crate) fn sky_shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "growth/sky_t0.frag",
        DeviceTier::T1 => "growth/sky_lite.frag",
        DeviceTier::T2 | DeviceTier::T3 => "growth/sky.frag",
    }
}

pub(crate) fn view_scale_for_tier(_tier: DeviceTier) -> f32 {
    1.0
}

pub(crate) fn shadow_map_size_for_tier(tier: DeviceTier) -> u32 {
    match tier {
        DeviceTier::T0 => 256,
        DeviceTier::T1 => 384,
        DeviceTier::T2 | DeviceTier::T3 => 1024,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct PlateInstance {
    center_half_y: [f32; 4], // (centre.xyz, halfSz.y)
    half_xz_whole: [f32; 4], // (halfSz.x, halfSz.z, wholeC.x, wholeC.z)
    whole_h_uv: [f32; 4],    // (wholeH.x, wholeH.z, uvOff.x, uvOff.y)
    albedo_girth: [f32; 4],  // (albedoBase.rgb, invGirth11)
}

const PLATE_INSTANCE_ATTRIBS: [VertexAttrib; 4] = instance_vec4_attribs::<4>(2);

#[derive(Clone, Copy, Debug)]
struct RestPlate {
    centre: [f32; 3],
    half_sz: [f32; 3],
    whole_c_xz: [f32; 2],
    whole_h_xz: [f32; 2],
    uv_off: [f32; 2],
    shade_kind: i8, // -1 dark, 0 pale, 1 mid, 2 odd
    albedo_jitter: f32,
    due: f32,
    arrive_delay: f32,
    out_dir: [f32; 2],
    inv_girth_11: f32,
}

#[derive(Clone, PartialEq, Eq)]
struct LayerCacheKey {
    layer_y: i32,
    settled: bool,
    r_max_bits: u32,
    fc_bits: u32,
    ring_lim_bits: u32,
    active_count: u8,
    squares_bits: [[u32; 4]; 5],
    params_bits: [u32; 7], // scatter, girth, vary, taper, loose, core, fill_bits
}

struct CachedLayer {
    key: LayerCacheKey,
    plates: Vec<RestPlate>,
}

/// Persistent GPU meshes, instance buffers, and per-layer rest-plate cache for Growth.
pub(crate) struct GrowthMeshes {
    cube_mesh: StaticMesh,
    rod_mesh: StaticMesh,
    plate_instances: InstanceBuffer<PlateInstance>,
    visible_cpu: Vec<PlateInstance>,
    shadow_only_cpu: Vec<PlateInstance>,
    layer_cache: Vec<Option<CachedLayer>>,
}

impl GrowthMeshes {
    pub(crate) fn new(ctx: GlMeshCtx<'_>) -> Result<Self> {
        let plate_instances = InstanceBuffer::<PlateInstance>::new(ctx)?;
        let (cube_verts, cube_indices) = build_unit_cube_ccw_ndc();
        let cube_mesh = StaticMesh::new_with_shared_instances(
            ctx,
            &cube_verts,
            &cube_indices,
            VERTEX_POS_NORMAL_6F_STRIDE,
            VERTEX_POS_NORMAL_6F,
            &plate_instances,
            &PLATE_INSTANCE_ATTRIBS,
        )?;
        let (rod_verts, rod_indices) = build_rod_cylinder_ccw_ndc(ROD_SEGMENTS);
        let rod_mesh = StaticMesh::new(ctx, &rod_verts, &rod_indices, VERTEX_3F_STRIDE, VERTEX_3F)?;
        Ok(Self {
            cube_mesh,
            rod_mesh,
            plate_instances,
            visible_cpu: Vec::with_capacity(2048),
            shadow_only_cpu: Vec::with_capacity(2048),
            layer_cache: (0..MAX_LAYER_CACHE).map(|_| None).collect(),
        })
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        self.cube_mesh.destroy(ctx);
        self.rod_mesh.destroy(ctx);
        self.plate_instances.destroy(ctx);
    }
}

/// Builds a 12-vertex, 6-triangle 3-face positive shell (`+X`, `+Y`, `+Z`) of
/// the unit cube `[-1, 1]^3` with outward-CCW winding under `grProjectWorld`.
/// `plate.vert` and `shadow.vert` mirror each face onto the viewer/sun-facing
/// side via a 180-degree rotation around an orthogonal axis, preserving CCW
/// winding while cutting vertex/triangle throughput in half.
fn build_unit_cube_ccw_ndc() -> (Vec<f32>, Vec<u16>) {
    let faces: [([f32; 3], [[f32; 3]; 4]); 3] = [
        (
            [1.0, 0.0, 0.0],
            [
                [1.0, -1.0, 1.0],
                [1.0, -1.0, -1.0],
                [1.0, 1.0, -1.0],
                [1.0, 1.0, 1.0],
            ],
        ),
        (
            [0.0, 1.0, 0.0],
            [
                [-1.0, 1.0, 1.0],
                [1.0, 1.0, 1.0],
                [1.0, 1.0, -1.0],
                [-1.0, 1.0, -1.0],
            ],
        ),
        (
            [0.0, 0.0, 1.0],
            [
                [-1.0, -1.0, 1.0],
                [1.0, -1.0, 1.0],
                [1.0, 1.0, 1.0],
                [-1.0, 1.0, 1.0],
            ],
        ),
    ];

    let mut verts = Vec::with_capacity(12 * 6);
    let mut indices = Vec::with_capacity(18);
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

/// Builds an open vertical unit cylinder (`radius = 1`, `y in [-1, +1]`) with
/// outward-CCW winding for `CullFace::Back` under `grProjectWorld`.
fn build_rod_cylinder_ccw_ndc(segments: usize) -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::with_capacity((segments + 1) * 2 * 3);
    for i in 0..=segments {
        let a = (i as f32 / segments as f32) * TAU;
        let x = a.cos();
        let z = a.sin();
        verts.extend_from_slice(&[x, -1.0, z]);
        verts.extend_from_slice(&[x, 1.0, z]);
    }
    let mut indices = Vec::with_capacity(segments * 6);
    for i in 0..segments {
        let b0 = (i * 2) as u16;
        let t0 = b0 + 1;
        let b1 = ((i + 1) * 2) as u16;
        let t1 = b1 + 1;
        indices.extend_from_slice(&[b0, t0, t1, b0, t1, b1]);
    }
    (verts, indices)
}

#[inline]
fn fract_f32(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn mix_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn gr_hash3(x: f32, y: f32, z: f32) -> f32 {
    let mut p0 = fract_f32(x * 0.1031);
    let mut p1 = fract_f32(y * 0.1031);
    let mut p2 = fract_f32(z * 0.1031);
    let d = p0 * (p2 + 31.32) + p1 * (p1 + 31.32) + p2 * (p0 + 31.32);
    p0 += d;
    p1 += d;
    p2 += d;
    fract_f32((p0 + p1) * p2)
}

#[inline]
fn hash21(x: f32, y: f32) -> f32 {
    let mut p0 = fract_f32(x * 0.1031);
    let mut p1 = fract_f32(y * 0.1031);
    let mut p2 = fract_f32(x * 0.1031);
    let d = p0 * (p1 + 33.33) + p1 * (p2 + 33.33) + p2 * (p0 + 33.33);
    p0 += d;
    p1 += d;
    p2 += d;
    fract_f32((p0 + p1) * p2)
}

#[inline]
fn rv_gradient(ix: f32, iy: f32) -> [f32; 2] {
    let a = hash21(ix.floor(), iy.floor()) * TAU;
    [a.cos(), a.sin()]
}

#[inline]
fn rv_noise(px: f32, py: f32) -> f32 {
    let ix = px.floor();
    let iy = py.floor();
    let fx = fract_f32(px);
    let fy = fract_f32(py);
    let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let uy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0);
    let ga = rv_gradient(ix, iy);
    let gb = rv_gradient(ix + 1.0, iy);
    let gc = rv_gradient(ix, iy + 1.0);
    let gd = rv_gradient(ix + 1.0, iy + 1.0);
    let a = ga[0] * fx + ga[1] * fy;
    let b = gb[0] * (fx - 1.0) + gb[1] * fy;
    let c = gc[0] * fx + gc[1] * (fy - 1.0);
    let d = gd[0] * (fx - 1.0) + gd[1] * (fy - 1.0);
    mix_f32(mix_f32(a, b, ux), mix_f32(c, d, ux), uy)
}

#[inline]
fn gr_tier(h: f32, s0: f32, s1: f32, s2: f32) -> f32 {
    if h > 0.82 {
        s2
    } else if h > 0.5 {
        s1
    } else {
        s0
    }
}

#[inline]
fn gr_way_out(cx: f32, cz: f32) -> [f32; 2] {
    let mx = (cx + 0.5) * CELL_X;
    let mz = (cz + 0.5) * CELL_Z;
    if mx.abs().max(mz.abs()) < 0.5 {
        return [1.0, 0.0];
    }
    if mz.abs() > mx.abs() {
        [0.0, mz.signum()]
    } else {
        [mx.signum(), 0.0]
    }
}

#[inline]
fn gr_in_active_square(cx: f32, cz: f32, sq: [f32; 4]) -> bool {
    let rx = cx - sq[0];
    let rz = cz - sq[1];
    rx >= 0.0 && rz >= 0.0 && rx < sq[2] && rz < sq[2]
}

#[inline]
fn gr_girth_at(y: f32, p_girth: f32, p_vary: f32, fill: f32) -> f32 {
    let slow = rv_noise(y * 0.02, 1.3);
    let layer = gr_hash3(0.0, (y / CELL_Y).floor(), 41.0);
    let own = mix_f32(0.25, 1.6, layer.powf(1.3));
    let full = mix_f32(FILL_GIRTH_MIN, FILL_GIRTH_MAX, fill);
    p_girth * (1.0 + 0.4 * slow) * mix_f32(1.0, own, p_vary) * full + 1.0
}

#[inline]
fn shade_kind_from_tone(tone: f32) -> i8 {
    if tone < 0.3 {
        -1
    } else if tone > 0.95 {
        2
    } else if tone > 0.65 {
        1
    } else {
        0
    }
}

#[allow(clippy::too_many_arguments)]
fn build_rest_plates_for_layer(
    y: f32,
    r_max: f32,
    fc: f32,
    ring_lim: f32,
    active_count: usize,
    squares: &[[f32; 4]; 5],
    settled: bool,
    p_scatter: f32,
    p_girth: f32,
    p_vary: f32,
    p_taper: f32,
    p_loose: f32,
    p_core: f32,
    fill: f32,
) -> Vec<RestPlate> {
    let mut out = Vec::new();
    let mid_y = (y + 0.5) * CELL_Y;
    let slope = p_taper / p_girth.max(0.1);
    let hollow = r_max > p_core * 3.0;

    // Determine which active slabs can be losslessly merged into a single box:
    // settled layer, n > 1, no cell clipped by ring_lim or hollow core, and no
    // cell overlapped by an earlier active square.
    let mut merged_slab = [false; 5];
    if settled {
        for idx in 0..active_count {
            let sq = squares[idx];
            let n = sq[2].round() as i32;
            if n <= 1 {
                continue;
            }
            let x0 = sq[0].round() as i32;
            let z0 = sq[1].round() as i32;
            let mut clean = true;
            'check: for dz in 0..n {
                for dx in 0..n {
                    let cx = (x0 + dx) as f32;
                    let cz = (z0 + dz) as f32;
                    let mx = (cx + 0.5) * CELL_X;
                    let mz = (cz + 0.5) * CELL_Z;
                    let ring = mx.abs().max(mz.abs());
                    if ring > ring_lim || (hollow && ring < p_core) {
                        clean = false;
                        break 'check;
                    }
                    for prev in &squares[..idx] {
                        if gr_in_active_square(cx, cz, *prev) {
                            clean = false;
                            break 'check;
                        }
                    }
                }
            }
            if clean {
                merged_slab[idx] = true;
                let slab = sq[3];
                let hy = CELL_Y * 0.5 * gr_tier(gr_hash3(5.5, y + 5.5, slab + 5.5), 0.1, 0.2, 0.38);
                let half_y = hy.max(0.001);
                let slack = CELL_Y * 0.5 - hy;
                let lift = (gr_hash3(6.6, y + 6.6, slab + 6.6) * 2.0 - 1.0) * slack * 0.95;
                let cy = mid_y + lift;
                let wc_x = (sq[0] + sq[2] * 0.5) * CELL_X;
                let wc_z = (sq[1] + sq[2] * 0.5) * CELL_Z;
                let wh_x = (sq[2] * CELL_X * 0.5).max(0.001);
                let wh_z = (sq[2] * CELL_Z * 0.5).max(0.001);
                let tone = gr_hash3(8.8, y + 8.8, slab + 8.8);
                let jitter = 0.96 + 0.08 * gr_hash3(9.9, y + 9.9, slab + 9.9);
                let uv_off = [
                    gr_hash3(21.1, y + 21.1, slab + 21.1),
                    gr_hash3(22.2, y + 22.2, slab + 22.2),
                ];
                let inv_girth_11 = 1.0 / (gr_girth_at(cy, p_girth, p_vary, fill) * 1.1).max(1e-4);
                out.push(RestPlate {
                    centre: [wc_x, cy, wc_z],
                    half_sz: [wh_x, half_y, wh_z],
                    whole_c_xz: [wc_x, wc_z],
                    whole_h_xz: [wh_x, wh_z],
                    uv_off,
                    shade_kind: shade_kind_from_tone(tone),
                    albedo_jitter: jitter,
                    due: -1e9,
                    arrive_delay: 0.0,
                    out_dir: [1.0, 0.0],
                    inv_girth_11,
                });
            }
        }
    }

    let c_min = (-ring_lim / CELL_X - 0.5).ceil() as i32;
    let c_max = (ring_lim / CELL_X - 0.5).floor() as i32;

    for cz_i in c_min..=c_max {
        let cz = cz_i as f32;
        let mz = (cz + 0.5) * CELL_Z;
        for cx_i in c_min..=c_max {
            let cx = cx_i as f32;
            let mx = (cx + 0.5) * CELL_X;
            let ring = mx.abs().max(mz.abs());
            if ring > ring_lim || (hollow && ring < p_core) {
                continue;
            }

            let mut slab_idx: Option<usize> = None;
            for (idx, sq) in squares.iter().enumerate().take(active_count) {
                if gr_in_active_square(cx, cz, *sq) {
                    slab_idx = Some(idx);
                    break;
                }
            }

            let (mut centre, half_sz, whole_c_xz, whole_h_xz, key) = if let Some(idx) = slab_idx {
                if merged_slab[idx] {
                    continue;
                }
                let sq = squares[idx];
                let slab = sq[3];
                let key = [0.0, y, slab];
                let hy = CELL_Y
                    * 0.5
                    * gr_tier(
                        gr_hash3(key[0] + 5.5, key[1] + 5.5, key[2] + 5.5),
                        0.1,
                        0.2,
                        0.38,
                    );
                let half_sz = [CELL_X * 0.5, hy, CELL_Z * 0.5];
                let whole_c_xz = [
                    (sq[0] + sq[2] * 0.5) * CELL_X,
                    (sq[1] + sq[2] * 0.5) * CELL_Z,
                ];
                let whole_h_xz = [sq[2] * CELL_X * 0.5, sq[2] * CELL_Z * 0.5];
                ([mx, mid_y, mz], half_sz, whole_c_xz, whole_h_xz, key)
            } else {
                let h = gr_hash3(cx, y, cz);
                let inside = ring < r_max && h < p_scatter * fc;
                let loose = ring >= r_max && h > 1.0 - p_loose * 0.04;
                if !inside && !loose {
                    continue;
                }
                let key = [cx, y, cz];
                let s = gr_tier(gr_hash3(cx + 2.1, y + 2.1, cz + 2.1), 0.4, 0.65, 0.9);
                let hy =
                    CELL_Y * 0.5 * gr_tier(gr_hash3(cx + 4.4, y + 4.4, cz + 4.4), 0.1, 0.2, 0.38);
                let half_sz = [CELL_X * 0.5 * s, hy, CELL_Z * 0.5 * s];
                let ox =
                    (gr_hash3(cx + 5.5, y + 5.5, cz + 5.5) - 0.5) * (CELL_X - 2.0 * half_sz[0]);
                let oz =
                    (gr_hash3(cx + 7.7, y + 7.7, cz + 7.7) - 0.5) * (CELL_Z - 2.0 * half_sz[2]);
                let c = [mx + ox, mid_y, mz + oz];
                (c, half_sz, [c[0], c[2]], [half_sz[0], half_sz[2]], key)
            };

            let slack = CELL_Y * 0.5 - half_sz[1];
            let lift =
                (gr_hash3(key[0] + 6.6, key[1] + 6.6, key[2] + 6.6) * 2.0 - 1.0) * slack * 0.95;
            centre[1] += lift;
            let clamped_half = [
                half_sz[0].max(0.001),
                half_sz[1].max(0.001),
                half_sz[2].max(0.001),
            ];
            let clamped_whole_h = [whole_h_xz[0].max(0.001), whole_h_xz[1].max(0.001)];
            let tone = gr_hash3(key[0] + 8.8, key[1] + 8.8, key[2] + 8.8);
            let jitter = 0.96 + 0.08 * gr_hash3(key[0] + 9.9, key[1] + 9.9, key[2] + 9.9);
            let uv_off = [
                gr_hash3(key[0] + 21.1, key[1] + 21.1, key[2] + 21.1),
                gr_hash3(key[0] + 22.2, key[1] + 22.2, key[2] + 22.2),
            ];
            let arrive_delay = 0.06 * gr_hash3(key[0] + 13.1, key[1] + 13.1, key[2] + 13.1);
            let due = mid_y + ring * slope;
            let inv_girth_11 =
                1.0 / (gr_girth_at(centre[1], p_girth, p_vary, fill) * 1.1).max(1e-4);

            out.push(RestPlate {
                centre,
                half_sz: clamped_half,
                whole_c_xz,
                whole_h_xz: clamped_whole_h,
                uv_off,
                shade_kind: shade_kind_from_tone(tone),
                albedo_jitter: jitter,
                due,
                arrive_delay,
                out_dir: gr_way_out(cx, cz),
                inv_girth_11,
            });
        }
    }

    out
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let l = dot3(v, v).sqrt().max(1e-8);
    [v[0] / l, v[1] / l, v[2] / l]
}

struct CameraBasis {
    pos: [f32; 3],
    r_rot: [f32; 3],
    u_rot: [f32; 3],
    fwd: [f32; 3],
    half_k: f32,
    half_k_aspect: f32,
}

impl CameraBasis {
    fn from_state(state: &[f32], width: u32, height: u32) -> Self {
        let pos = [state[0], state[1], state[2]];
        let roll = state[3];
        let look = [state[4], state[5], state[6]];
        let lens = state[7];
        let azimuth = state[14];
        let fwd = normalize3([look[0] - pos[0], look[1] - pos[1], look[2] - pos[2]]);
        let right = [-azimuth.sin(), 0.0, azimuth.cos()];
        let up = normalize3(cross3(fwd, right));
        let (s, c) = roll.sin_cos();
        let r_rot = [
            c * right[0] + s * up[0],
            c * right[1] + s * up[1],
            c * right[2] + s * up[2],
        ];
        let u_rot = [
            -s * right[0] + c * up[0],
            -s * right[1] + c * up[1],
            -s * right[2] + c * up[2],
        ];
        let half_k = 0.5 * (lens * 0.9).max(1e-4);
        let aspect = width as f32 / (height.max(1) as f32);
        Self {
            pos,
            r_rot,
            u_rot,
            fwd,
            half_k,
            half_k_aspect: half_k * aspect,
        }
    }

    /// Conservative AABB-vs-frustum test in camera space.
    #[inline]
    fn aabb_visible(&self, centre: [f32; 3], half: [f32; 3]) -> bool {
        let v = [
            centre[0] - self.pos[0],
            centre[1] - self.pos[1],
            centre[2] - self.pos[2],
        ];
        let z = dot3(v, self.fwd);
        let rz =
            half[0] * self.fwd[0].abs() + half[1] * self.fwd[1].abs() + half[2] * self.fwd[2].abs();
        if z + rz < GR_Z_NEAR || z - rz > GR_Z_FAR {
            return false;
        }
        let z_max = (z + rz).max(GR_Z_NEAR);
        let x = dot3(v, self.r_rot);
        let rx = half[0] * self.r_rot[0].abs()
            + half[1] * self.r_rot[1].abs()
            + half[2] * self.r_rot[2].abs();
        if x.abs() - rx > z_max * self.half_k_aspect {
            return false;
        }
        let y = dot3(v, self.u_rot);
        let ry = half[0] * self.u_rot[0].abs()
            + half[1] * self.u_rot[1].abs()
            + half[2] * self.u_rot[2].abs();
        if y.abs() - ry > z_max * self.half_k {
            return false;
        }
        true
    }

    /// Precomputed dot-product rows for `grProjectWorld` in vertex shaders.
    #[inline]
    fn proj_rows(&self) -> ([f32; 4], [f32; 4], [f32; 4]) {
        let inv_x = 1.0 / self.half_k_aspect;
        let inv_y = -1.0 / self.half_k;
        let row_x = [
            self.r_rot[0] * inv_x,
            self.r_rot[1] * inv_x,
            self.r_rot[2] * inv_x,
            -dot3(self.pos, self.r_rot) * inv_x,
        ];
        let row_y = [
            self.u_rot[0] * inv_y,
            self.u_rot[1] * inv_y,
            self.u_rot[2] * inv_y,
            -dot3(self.pos, self.u_rot) * inv_y,
        ];
        let row_w = [
            self.fwd[0],
            self.fwd[1],
            self.fwd[2],
            -dot3(self.pos, self.fwd),
        ];
        (row_x, row_y, row_w)
    }
}

struct ShadowOrtho {
    row_x: [f32; 4],
    row_y: [f32; 4],
    row_z: [f32; 4],
    bias: [f32; 4],
    sun_sign: [f32; 4],
}

fn build_shadow_ortho_and_cull_casters(
    sun: [f32; 3],
    vis_min: [f32; 3],
    vis_max: [f32; 3],
    shadow_only: &mut Vec<PlateInstance>,
    shadow_size: u32,
) -> ShadowOrtho {
    // Light rays travel along sun_fwd = -sun (smaller NDC Z is closer to the sun).
    let sun_n = normalize3(sun);
    let sun_fwd = [-sun_n[0], -sun_n[1], -sun_n[2]];
    let sun_sign = [
        if sun_n[0] >= 0.0 { 1.0 } else { -1.0 },
        if sun_n[1] >= 0.0 { 1.0 } else { -1.0 },
        if sun_n[2] >= 0.0 { 1.0 } else { -1.0 },
        0.0,
    ];
    let ref_up = if sun_fwd[1].abs() < 0.95 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let sun_right = normalize3(cross3(ref_up, sun_fwd));
    let sun_up = cross3(sun_fwd, sun_right);

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;

    for ix in 0..2 {
        let cx = if ix == 0 { vis_min[0] } else { vis_max[0] };
        for iy in 0..2 {
            let cy = if iy == 0 { vis_min[1] } else { vis_max[1] };
            for iz in 0..2 {
                let cz = if iz == 0 { vis_min[2] } else { vis_max[2] };
                let p = [cx, cy, cz];
                let lx = dot3(p, sun_right);
                let ly = dot3(p, sun_up);
                let lz = dot3(p, sun_fwd);
                min_x = min_x.min(lx);
                max_x = max_x.max(lx);
                min_y = min_y.min(ly);
                max_y = max_y.max(ly);
                min_z = min_z.min(lz);
                max_z = max_z.max(lz);
            }
        }
    }

    let pad = 0.5;
    let half_w = ((max_x - min_x) * 0.5 + pad).max(1.0);
    let half_h = ((max_y - min_y) * 0.5 + pad).max(1.0);
    let mid_x = (min_x + max_x) * 0.5;
    let mid_y = (min_y + max_y) * 0.5;

    // Cull off-screen shadow casters that cannot project onto the visible XY
    // footprint or lie behind all visible geometry relative to the sun, and
    // extend min_z so surviving casters are not clipped by the shadow near plane.
    let rx_abs = [sun_right[0].abs(), sun_right[1].abs(), sun_right[2].abs()];
    let ry_abs = [sun_up[0].abs(), sun_up[1].abs(), sun_up[2].abs()];
    let rz_abs = [sun_fwd[0].abs(), sun_fwd[1].abs(), sun_fwd[2].abs()];
    let mut caster_min_z = min_z;
    shadow_only.retain(|inst| {
        let c = [
            inst.center_half_y[0],
            inst.center_half_y[1],
            inst.center_half_y[2],
        ];
        let h = [
            inst.half_xz_whole[0],
            inst.center_half_y[3],
            inst.half_xz_whole[1],
        ];
        let lx = dot3(c, sun_right);
        let ex = dot3(h, rx_abs);
        if (lx - mid_x).abs() - ex > half_w {
            return false;
        }
        let ly = dot3(c, sun_up);
        let ey = dot3(h, ry_abs);
        if (ly - mid_y).abs() - ey > half_h {
            return false;
        }
        let lz = dot3(c, sun_fwd);
        let ez = dot3(h, rz_abs);
        if lz - ez > max_z {
            return false;
        }
        caster_min_z = caster_min_z.min(lz - ez);
        true
    });

    let half_d = ((max_z - caster_min_z) * 0.5 + 1.0).max(1.0);
    let mid_z = (caster_min_z + max_z) * 0.5;

    let inv_w = 1.0 / half_w;
    let inv_h = 1.0 / half_h;
    let inv_d = 1.0 / half_d;

    // Scale depth bias gently with shadow texel size in world units.
    let texel_world = (2.0 * half_w.max(half_h)) / (shadow_size.max(1) as f32);
    let depth_span = 2.0 * half_d;
    let base_bias = (0.04 / depth_span).max(0.0005);
    let slope_bias = (texel_world * 1.1 / depth_span).max(0.0012);

    ShadowOrtho {
        row_x: [
            sun_right[0] * inv_w,
            sun_right[1] * inv_w,
            sun_right[2] * inv_w,
            -mid_x * inv_w,
        ],
        row_y: [
            sun_up[0] * inv_h,
            sun_up[1] * inv_h,
            sun_up[2] * inv_h,
            -mid_y * inv_h,
        ],
        row_z: [
            sun_fwd[0] * inv_d,
            sun_fwd[1] * inv_d,
            sun_fwd[2] * inv_d,
            -mid_z * inv_d,
        ],
        bias: [base_bias, slope_bias, 0.0, 0.0],
        sun_sign,
    }
}

/// Populate `meshes.visible_cpu` (frustum-culled) and `meshes.shadow_only_cpu`
/// (off-screen shadow casters) and return the world AABB of all active plates.
fn populate_plate_instances(
    meshes: &mut GrowthMeshes,
    state: &[f32],
    params: &[f32],
    cam: &CameraBasis,
    need_shadows: bool,
) -> ([f32; 3], [f32; 3]) {
    meshes.visible_cpu.clear();
    meshes.shadow_only_cpu.clear();

    if state.len() < 328 {
        return ([0.0; 3], [0.0; 3]);
    }

    let prm = |idx: usize| params.get(idx).copied().unwrap_or(0.0);
    let p_arrive = prm(7).max(0.02);
    let p_fly = prm(8);
    let p_scatter = prm(9);
    let p_girth = prm(10);
    let p_vary = prm(11);
    let p_taper = prm(12);
    let p_loose = prm(14);
    let p_core = prm(15);

    let top_to = state[12];
    let since_beat = state[13];
    let top_prev = state[15];
    let first_layer = state[17];
    let layer_count = (state[18] + 0.5).floor().max(0.0) as usize;

    // Theme albedos from state[20..72] (uHead[5 + k].xyz)
    let pale = [state[32], state[33], state[34]];
    let mid = [state[36], state[37], state[38]];
    let dark = [state[40], state[41], state[42]];
    let odd = [state[44], state[45], state[46]];

    let slope = p_taper / p_girth.max(0.1);
    let mut aabb_min = [f32::INFINITY; 3];
    let mut aabb_max = [f32::NEG_INFINITY; 3];

    for slot in 0..layer_count {
        let base = 328 + slot * 24;
        if base + 24 > state.len() {
            break;
        }
        let y = first_layer + slot as f32;
        let mid_y = (y + 0.5) * CELL_Y;
        if top_to < mid_y {
            continue;
        }

        let r_max = state[base];
        let fc = state[base + 1];
        let ring_lim = state[base + 2];
        let active_count = ((state[base + 3] + 0.5).floor() as usize).min(5);
        let mut squares = [[0.0_f32; 4]; 5];
        let mut squares_bits = [[0u32; 4]; 5];
        for idx in 0..active_count {
            let sb = base + 4 + idx * 4;
            squares[idx] = [state[sb], state[sb + 1], state[sb + 2], state[sb + 3]];
            squares_bits[idx] = [
                squares[idx][0].to_bits(),
                squares[idx][1].to_bits(),
                squares[idx][2].to_bits(),
                squares[idx][3].to_bits(),
            ];
        }

        let yi = (y + 0.1).floor() as i32;
        let fill_idx = yi.rem_euclid(FILL_LAYERS as i32) as usize;
        let fill = state[72 + fill_idx];

        let max_due_in_layer = mid_y + ring_lim * slope;
        let settled = max_due_in_layer <= top_prev;

        let key = LayerCacheKey {
            layer_y: yi,
            settled,
            r_max_bits: r_max.to_bits(),
            fc_bits: fc.to_bits(),
            ring_lim_bits: ring_lim.to_bits(),
            active_count: active_count as u8,
            squares_bits,
            params_bits: [
                p_scatter.to_bits(),
                p_girth.to_bits(),
                p_vary.to_bits(),
                p_taper.to_bits(),
                p_loose.to_bits(),
                p_core.to_bits(),
                fill.to_bits(),
            ],
        };

        let cache_idx = yi.rem_euclid(MAX_LAYER_CACHE as i32) as usize;
        let cache_hit = meshes.layer_cache[cache_idx]
            .as_ref()
            .is_some_and(|c| c.key == key);
        if !cache_hit {
            let plates = build_rest_plates_for_layer(
                y,
                r_max,
                fc,
                ring_lim,
                active_count,
                &squares,
                settled,
                p_scatter,
                p_girth,
                p_vary,
                p_taper,
                p_loose,
                p_core,
                fill,
            );
            meshes.layer_cache[cache_idx] = Some(CachedLayer { key, plates });
        }

        let cached = meshes.layer_cache[cache_idx].as_ref().expect("populated");
        for rp in &cached.plates {
            if top_to < rp.due {
                continue;
            }
            let mut cx = rp.centre[0];
            let cy = rp.centre[1];
            let mut cz = rp.centre[2];
            let mut wcx = rp.whole_c_xz[0];
            let mut wcz = rp.whole_c_xz[1];

            if rp.due > top_prev {
                let settle = ((since_beat - rp.arrive_delay) / p_arrive).clamp(0.0, 1.0);
                let u = 1.0 - settle;
                let away = (u * u) * (u * u);
                let dist_shift = away * CELL_X * 0.95 * p_fly;
                let sx = rp.out_dir[0] * dist_shift;
                let sz = rp.out_dir[1] * dist_shift;
                cx += sx;
                cz += sz;
                wcx += sx;
                wcz += sz;
            }

            let centre = [cx, cy, cz];
            let visible = cam.aabb_visible(centre, rp.half_sz);
            if !visible && !need_shadows {
                continue;
            }

            if visible && need_shadows {
                for k in 0..3 {
                    aabb_min[k] = aabb_min[k].min(centre[k] - rp.half_sz[k]);
                    aabb_max[k] = aabb_max[k].max(centre[k] + rp.half_sz[k]);
                }
            }

            let base_col = match rp.shade_kind {
                -1 => dark,
                1 => mid,
                2 => odd,
                _ => pale,
            };
            let inst = PlateInstance {
                center_half_y: [cx, cy, cz, rp.half_sz[1]],
                half_xz_whole: [rp.half_sz[0], rp.half_sz[2], wcx, wcz],
                whole_h_uv: [
                    rp.whole_h_xz[0],
                    rp.whole_h_xz[1],
                    rp.uv_off[0],
                    rp.uv_off[1],
                ],
                albedo_girth: [
                    base_col[0] * rp.albedo_jitter,
                    base_col[1] * rp.albedo_jitter,
                    base_col[2] * rp.albedo_jitter,
                    rp.inv_girth_11,
                ],
            };

            if visible {
                meshes.visible_cpu.push(inst);
            } else {
                meshes.shadow_only_cpu.push(inst);
            }
        }
    }

    if !aabb_min[0].is_finite() {
        ([0.0; 3], [0.0; 3])
    } else {
        (aabb_min, aabb_max)
    }
}

/// Render the Growth scene followed by tier-aware bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Growth");
    let tier = prep.profile.tier;
    let use_dof = prep.profile.enable_dof;

    let prog_shadow =
        ctx.get_or_compile_program_pair("growth/shadow.vert", "growth/shadow.frag")?;
    let prog_plate =
        ctx.get_or_compile_program_pair("growth/plate.vert", view_shader_for_tier(tier))?;
    let prog_rod = ctx.get_or_compile_program_pair("growth/rod.vert", rod_shader_for_tier(tier))?;
    let prog_sky = ctx.get_or_compile_program_pair("growth/sky.vert", sky_shader_for_tier(tier))?;
    let prog_dof = if use_dof {
        Some(ctx.get_or_compile_program("growth_dof.frag")?)
    } else {
        None
    };

    let surface_tex =
        ctx.get_or_load_asset_texture("growth/surface.png", TextureSampling::linear_repeat());
    let surface_tone_tex =
        ctx.get_or_load_asset_texture("growth/surface_tone.png", TextureSampling::linear_repeat());

    let (lit_w, lit_h) = pass_size(width, height, view_scale_for_tier(tier));
    let p_shadow = prep.snapshot.params.get(21).copied().unwrap_or(0.0);
    let rod_width = prep.snapshot.params.get(27).copied().unwrap_or(0.0);
    let need_shadows = p_shadow > 0.0;
    let shadow_size = shadow_map_size_for_tier(tier);

    let (shadow_fbo, shadow_tex) = if need_shadows {
        let (fbo, tex) = ctx.ensure_depth_only_target("growth:shadow", shadow_size, shadow_size)?;
        (Some(fbo), Some(tex))
    } else {
        (None, None)
    };

    let mut meshes = ctx.take_or_init_growth_meshes()?;
    let cam = if prep.snapshot.state.len() >= 20 {
        CameraBasis::from_state(&prep.snapshot.state, lit_w, lit_h)
    } else {
        CameraBasis {
            pos: [0.0, 0.0, 10.0],
            r_rot: [1.0, 0.0, 0.0],
            u_rot: [0.0, 1.0, 0.0],
            fwd: [0.0, 0.0, -1.0],
            half_k: 0.45,
            half_k_aspect: 0.45 * (lit_w as f32 / lit_h.max(1) as f32),
        }
    };

    let (vis_aabb_min, vis_aabb_max) = populate_plate_instances(
        &mut meshes,
        &prep.snapshot.state,
        &prep.snapshot.params,
        &cam,
        need_shadows,
    );

    // Sort visible plates front-to-back along camera forward so Early-Z / FPK
    // rejects occluded plate fragments on TBDR GPUs (Mali-G52, PowerVR).
    let cam_fwd = cam.fwd;
    meshes.visible_cpu.sort_unstable_by(|a, b| {
        let za = a.center_half_y[0] * cam_fwd[0]
            + a.center_half_y[1] * cam_fwd[1]
            + a.center_half_y[2] * cam_fwd[2];
        let zb = b.center_half_y[0] * cam_fwd[0]
            + b.center_half_y[1] * cam_fwd[1]
            + b.center_half_y[2] * cam_fwd[2];
        za.total_cmp(&zb)
    });

    let sun = if prep.snapshot.state.len() >= 72 {
        [
            prep.snapshot.state[68],
            prep.snapshot.state[69],
            prep.snapshot.state[70],
        ]
    } else {
        [0.78, 0.3, 0.45]
    };
    let shadow_ortho = if need_shadows {
        build_shadow_ortho_and_cull_casters(
            sun,
            vis_aabb_min,
            vis_aabb_max,
            &mut meshes.shadow_only_cpu,
            shadow_size,
        )
    } else {
        ShadowOrtho {
            row_x: [1.0, 0.0, 0.0, 0.0],
            row_y: [0.0, 1.0, 0.0, 0.0],
            row_z: [0.0, 0.0, 1.0, 0.0],
            bias: [0.001, 0.002, 0.0, 0.0],
            sun_sign: [1.0, 1.0, 1.0, 0.0],
        }
    };

    let visible_count = meshes.visible_cpu.len();
    // Append surviving off-screen shadow casters right after visible plates so
    // one streaming VBO upload serves both Pass 1 (all casters) and Pass 2 (visible).
    if need_shadows {
        meshes
            .visible_cpu
            .extend_from_slice(&meshes.shadow_only_cpu);
    }
    let total_count = meshes.visible_cpu.len();
    let (proj_row_x, proj_row_y, proj_row_w) = cam.proj_rows();

    let rod_y_min = cam.pos[1] - 220.0;
    let rod_y_max = cam.pos[1] + 220.0;

    if !use_dof {
        let (lit_fbo, lit_tex, _lit_depth) =
            ctx.ensure_depth_scene_target("growth:lit_depth", lit_w, lit_h)?;
        let handles = ctx.gl_handles();
        {
            let ops = ctx.ops();
            let packed = ctx.packed_frame();

            // Single streaming instance upload for both shadow + main passes.
            meshes
                .plate_instances
                .upload(ops.mesh_ctx(), &meshes.visible_cpu);

            // Pass 1: Hardware orthographic shadow map (depth-only).
            if let Some(s_fbo) = shadow_fbo {
                ops.bind_framebuffer(Some(s_fbo));
                ops.viewport(shadow_size, shadow_size);
                let mut pass = ops.begin_3d_pass(0);
                pass.clear_depth(1.0);
                if total_count > 0 {
                    pass.set_depth_test(DepthTest::Less);
                    pass.set_depth_write(DepthWrite::Enabled);
                    pass.set_cull_face(CullFace::Disabled);
                    pass.set_blend(BlendMode::Disabled);
                    ops.use_program(prog_shadow);
                    ops.set_uniform_4f(
                        prog_shadow,
                        "uShadowRowX",
                        shadow_ortho.row_x[0],
                        shadow_ortho.row_x[1],
                        shadow_ortho.row_x[2],
                        shadow_ortho.row_x[3],
                    );
                    ops.set_uniform_4f(
                        prog_shadow,
                        "uShadowRowY",
                        shadow_ortho.row_y[0],
                        shadow_ortho.row_y[1],
                        shadow_ortho.row_y[2],
                        shadow_ortho.row_y[3],
                    );
                    ops.set_uniform_4f(
                        prog_shadow,
                        "uShadowRowZ",
                        shadow_ortho.row_z[0],
                        shadow_ortho.row_z[1],
                        shadow_ortho.row_z[2],
                        shadow_ortho.row_z[3],
                    );
                    ops.set_uniform_4f(
                        prog_shadow,
                        "uShadowSunSign",
                        shadow_ortho.sun_sign[0],
                        shadow_ortho.sun_sign[1],
                        shadow_ortho.sun_sign[2],
                        shadow_ortho.sun_sign[3],
                    );
                    pass.draw_instanced(&meshes.cube_mesh, total_count);
                }
            }

            // Pass 2: Main 3D scene pass -> growth:lit_depth (opaque-first, zero discard).
            ops.bind_framebuffer(Some(lit_fbo));
            ops.invalidate_current_fbo(1);
            ops.viewport(lit_w, lit_h);
            {
                let mut pass = ops.begin_3d_pass(1);
                pass.clear_depth(1.0);
                pass.set_depth_test(DepthTest::Less);
                pass.set_depth_write(DepthWrite::Enabled);
                pass.set_cull_face(CullFace::Back);
                pass.set_blend(BlendMode::Disabled);

                // Draw 2a: Opaque concrete plates (visible subset only).
                if visible_count > 0 {
                    ops.use_program(prog_plate);
                    bind_scene_uniforms(
                        ops,
                        prog_plate,
                        &prep.snapshot,
                        packed,
                        lit_w,
                        lit_h,
                        prep.profile,
                        prep.state_height,
                    );
                    ops.set_uniform_4f(
                        prog_plate,
                        "uProjRowX",
                        proj_row_x[0],
                        proj_row_x[1],
                        proj_row_x[2],
                        proj_row_x[3],
                    );
                    ops.set_uniform_4f(
                        prog_plate,
                        "uProjRowY",
                        proj_row_y[0],
                        proj_row_y[1],
                        proj_row_y[2],
                        proj_row_y[3],
                    );
                    ops.set_uniform_4f(
                        prog_plate,
                        "uProjRowW",
                        proj_row_w[0],
                        proj_row_w[1],
                        proj_row_w[2],
                        proj_row_w[3],
                    );
                    ops.set_uniform_4f(
                        prog_plate,
                        "uShadowRowX",
                        shadow_ortho.row_x[0],
                        shadow_ortho.row_x[1],
                        shadow_ortho.row_x[2],
                        shadow_ortho.row_x[3],
                    );
                    ops.set_uniform_4f(
                        prog_plate,
                        "uShadowRowY",
                        shadow_ortho.row_y[0],
                        shadow_ortho.row_y[1],
                        shadow_ortho.row_y[2],
                        shadow_ortho.row_y[3],
                    );
                    ops.set_uniform_4f(
                        prog_plate,
                        "uShadowRowZ",
                        shadow_ortho.row_z[0],
                        shadow_ortho.row_z[1],
                        shadow_ortho.row_z[2],
                        shadow_ortho.row_z[3],
                    );
                    ops.set_uniform_4f(
                        prog_plate,
                        "uShadowBias",
                        shadow_ortho.bias[0],
                        shadow_ortho.bias[1],
                        shadow_ortho.bias[2],
                        shadow_ortho.bias[3],
                    );
                    ops.bind_sampler_2d(prog_plate, "uSurface", 1, surface_tex);
                    ops.bind_sampler_2d(prog_plate, "uSurfaceTone", 2, surface_tone_tex);
                    ops.bind_sampler_2d(
                        prog_plate,
                        "uShadowMap",
                        3,
                        shadow_tex.unwrap_or(handles.fallback_tex),
                    );
                    pass.draw_instanced(&meshes.cube_mesh, visible_count);
                }

                // Draw 2b: Opaque central rod cylinder.
                if rod_width > 1e-4 {
                    ops.use_program(prog_rod);
                    bind_scene_uniforms(
                        ops,
                        prog_rod,
                        &prep.snapshot,
                        packed,
                        lit_w,
                        lit_h,
                        prep.profile,
                        prep.state_height,
                    );
                    ops.set_uniform_4f(
                        prog_rod,
                        "uProjRowX",
                        proj_row_x[0],
                        proj_row_x[1],
                        proj_row_x[2],
                        proj_row_x[3],
                    );
                    ops.set_uniform_4f(
                        prog_rod,
                        "uProjRowY",
                        proj_row_y[0],
                        proj_row_y[1],
                        proj_row_y[2],
                        proj_row_y[3],
                    );
                    ops.set_uniform_4f(
                        prog_rod,
                        "uProjRowW",
                        proj_row_w[0],
                        proj_row_w[1],
                        proj_row_w[2],
                        proj_row_w[3],
                    );
                    ops.set_uniform_4f(
                        prog_rod,
                        "uRodBounds",
                        rod_width,
                        rod_y_min,
                        rod_y_max,
                        0.0,
                    );
                    pass.draw_indexed(&meshes.rod_mesh);
                }

                // Draw 2c: Sky/haze background at z_ndc = 1.0 (Early-Z / HSR skips occluded pixels).
                pass.set_depth_test(DepthTest::LessEqual);
                pass.set_depth_write(DepthWrite::Disabled);
                pass.set_cull_face(CullFace::Disabled);
                ops.use_program(prog_sky);
                bind_scene_uniforms(
                    ops,
                    prog_sky,
                    &prep.snapshot,
                    packed,
                    lit_w,
                    lit_h,
                    prep.profile,
                    prep.state_height,
                );
                pass.draw_arrays(handles.vao, 0, 3);
            }

            if let Some(s_fbo) = shadow_fbo {
                ops.invalidate_fbo_depth(s_fbo);
            }
        }

        ctx.put_growth_meshes(meshes);
        return ctx.finish_hdr_post(
            &prep.snapshot,
            prep.profile,
            lit_fbo,
            lit_tex,
            lit_w,
            lit_h,
            width,
            height,
            1.0,
            destination,
        );
    }

    // T2/T3: MRT (RGBA8 HDR + R8 log-depth) with 24-bit hardware depth -> growth_dof.frag
    let prog_dof = prog_dof.expect("prog_dof compiled when use_dof is true");
    let (lit_fbo, lit_tex, depth_tex, _hw_depth) =
        ctx.ensure_depth_mrt_scene_target("growth:lit_mrt_depth", lit_w, lit_h)?;
    let (out_fbo, out_tex) = ctx.ensure_target("growth:out", width, height)?;
    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        meshes
            .plate_instances
            .upload(ops.mesh_ctx(), &meshes.visible_cpu);

        // Pass 1: Hardware orthographic shadow map (depth-only).
        if let Some(s_fbo) = shadow_fbo {
            ops.bind_framebuffer(Some(s_fbo));
            ops.viewport(shadow_size, shadow_size);
            let mut pass = ops.begin_3d_pass(0);
            pass.clear_depth(1.0);
            if total_count > 0 {
                pass.set_depth_test(DepthTest::Less);
                pass.set_depth_write(DepthWrite::Enabled);
                pass.set_cull_face(CullFace::Disabled);
                pass.set_blend(BlendMode::Disabled);
                ops.use_program(prog_shadow);
                ops.set_uniform_4f(
                    prog_shadow,
                    "uShadowRowX",
                    shadow_ortho.row_x[0],
                    shadow_ortho.row_x[1],
                    shadow_ortho.row_x[2],
                    shadow_ortho.row_x[3],
                );
                ops.set_uniform_4f(
                    prog_shadow,
                    "uShadowRowY",
                    shadow_ortho.row_y[0],
                    shadow_ortho.row_y[1],
                    shadow_ortho.row_y[2],
                    shadow_ortho.row_y[3],
                );
                ops.set_uniform_4f(
                    prog_shadow,
                    "uShadowRowZ",
                    shadow_ortho.row_z[0],
                    shadow_ortho.row_z[1],
                    shadow_ortho.row_z[2],
                    shadow_ortho.row_z[3],
                );
                ops.set_uniform_4f(
                    prog_shadow,
                    "uShadowSunSign",
                    shadow_ortho.sun_sign[0],
                    shadow_ortho.sun_sign[1],
                    shadow_ortho.sun_sign[2],
                    shadow_ortho.sun_sign[3],
                );
                pass.draw_instanced(&meshes.cube_mesh, total_count);
            }
        }

        // Pass 2: Main 3D MRT scene pass -> growth:lit_mrt_depth (0.67x, color + R8 log-depth).
        ops.bind_framebuffer(Some(lit_fbo));
        ops.invalidate_current_fbo(2);
        ops.viewport(lit_w, lit_h);
        {
            let mut pass = ops.begin_3d_pass(2);
            pass.clear_depth(1.0);
            pass.set_depth_test(DepthTest::Less);
            pass.set_depth_write(DepthWrite::Enabled);
            pass.set_cull_face(CullFace::Back);
            pass.set_blend(BlendMode::Disabled);

            if visible_count > 0 {
                ops.use_program(prog_plate);
                bind_scene_uniforms(
                    ops,
                    prog_plate,
                    &prep.snapshot,
                    packed,
                    lit_w,
                    lit_h,
                    prep.profile,
                    prep.state_height,
                );
                ops.set_uniform_4f(
                    prog_plate,
                    "uProjRowX",
                    proj_row_x[0],
                    proj_row_x[1],
                    proj_row_x[2],
                    proj_row_x[3],
                );
                ops.set_uniform_4f(
                    prog_plate,
                    "uProjRowY",
                    proj_row_y[0],
                    proj_row_y[1],
                    proj_row_y[2],
                    proj_row_y[3],
                );
                ops.set_uniform_4f(
                    prog_plate,
                    "uProjRowW",
                    proj_row_w[0],
                    proj_row_w[1],
                    proj_row_w[2],
                    proj_row_w[3],
                );
                ops.set_uniform_4f(
                    prog_plate,
                    "uShadowRowX",
                    shadow_ortho.row_x[0],
                    shadow_ortho.row_x[1],
                    shadow_ortho.row_x[2],
                    shadow_ortho.row_x[3],
                );
                ops.set_uniform_4f(
                    prog_plate,
                    "uShadowRowY",
                    shadow_ortho.row_y[0],
                    shadow_ortho.row_y[1],
                    shadow_ortho.row_y[2],
                    shadow_ortho.row_y[3],
                );
                ops.set_uniform_4f(
                    prog_plate,
                    "uShadowRowZ",
                    shadow_ortho.row_z[0],
                    shadow_ortho.row_z[1],
                    shadow_ortho.row_z[2],
                    shadow_ortho.row_z[3],
                );
                ops.set_uniform_4f(
                    prog_plate,
                    "uShadowBias",
                    shadow_ortho.bias[0],
                    shadow_ortho.bias[1],
                    shadow_ortho.bias[2],
                    shadow_ortho.bias[3],
                );
                ops.bind_sampler_2d(prog_plate, "uSurface", 1, surface_tex);
                ops.bind_sampler_2d(prog_plate, "uSurfaceTone", 2, surface_tone_tex);
                ops.bind_sampler_2d(
                    prog_plate,
                    "uShadowMap",
                    3,
                    shadow_tex.unwrap_or(handles.fallback_tex),
                );
                pass.draw_instanced(&meshes.cube_mesh, visible_count);
            }

            if rod_width > 1e-4 {
                ops.use_program(prog_rod);
                bind_scene_uniforms(
                    ops,
                    prog_rod,
                    &prep.snapshot,
                    packed,
                    lit_w,
                    lit_h,
                    prep.profile,
                    prep.state_height,
                );
                ops.set_uniform_4f(
                    prog_rod,
                    "uProjRowX",
                    proj_row_x[0],
                    proj_row_x[1],
                    proj_row_x[2],
                    proj_row_x[3],
                );
                ops.set_uniform_4f(
                    prog_rod,
                    "uProjRowY",
                    proj_row_y[0],
                    proj_row_y[1],
                    proj_row_y[2],
                    proj_row_y[3],
                );
                ops.set_uniform_4f(
                    prog_rod,
                    "uProjRowW",
                    proj_row_w[0],
                    proj_row_w[1],
                    proj_row_w[2],
                    proj_row_w[3],
                );
                ops.set_uniform_4f(prog_rod, "uRodBounds", rod_width, rod_y_min, rod_y_max, 0.0);
                pass.draw_indexed(&meshes.rod_mesh);
            }

            pass.set_depth_test(DepthTest::LessEqual);
            pass.set_depth_write(DepthWrite::Disabled);
            pass.set_cull_face(CullFace::Disabled);
            ops.use_program(prog_sky);
            bind_scene_uniforms(
                ops,
                prog_sky,
                &prep.snapshot,
                packed,
                lit_w,
                lit_h,
                prep.profile,
                prep.state_height,
            );
            pass.draw_arrays(handles.vao, 0, 3);
        }

        if let Some(s_fbo) = shadow_fbo {
            ops.invalidate_fbo_depth(s_fbo);
        }

        // Pass 3: growth_dof.frag -> out (1.0x)
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(width, height);
        ops.use_program(prog_dof);
        bind_scene_uniforms(
            ops,
            prog_dof,
            &prep.snapshot,
            packed,
            width,
            height,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_dof, "uLit", 0, lit_tex);
        ops.bind_sampler_2d(prog_dof, "uDepth", 1, depth_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        ops.invalidate_fbo(lit_fbo, 2);
    }

    ctx.put_growth_meshes(meshes);
    ctx.finish_hdr_post(
        &prep.snapshot,
        prep.profile,
        out_fbo,
        out_tex,
        width,
        height,
        width,
        height,
        1.0,
        destination,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growth_all_tiers_use_native_scale() {
        assert_eq!(view_shader_for_tier(DeviceTier::T0), "growth/plate_t0.frag");
        assert_eq!(
            view_shader_for_tier(DeviceTier::T1),
            "growth/plate_lite.frag"
        );
        assert_eq!(view_shader_for_tier(DeviceTier::T2), "growth/plate.frag");
        assert_eq!(view_shader_for_tier(DeviceTier::T3), "growth/plate.frag");
        assert_eq!(rod_shader_for_tier(DeviceTier::T0), "growth/rod_t0.frag");
        assert_eq!(rod_shader_for_tier(DeviceTier::T1), "growth/rod_lite.frag");
        assert_eq!(sky_shader_for_tier(DeviceTier::T0), "growth/sky_t0.frag");
        assert_eq!(sky_shader_for_tier(DeviceTier::T1), "growth/sky_lite.frag");

        assert_eq!(view_scale_for_tier(DeviceTier::T0), 1.0);
        assert_eq!(view_scale_for_tier(DeviceTier::T1), 1.0);
        assert_eq!(view_scale_for_tier(DeviceTier::T2), 1.0);
        assert_eq!(view_scale_for_tier(DeviceTier::T3), 1.0);
        assert_eq!(
            pass_size(224, 168, view_scale_for_tier(DeviceTier::T0)),
            (224, 168)
        );
        assert_eq!(shadow_map_size_for_tier(DeviceTier::T0), 256);
        assert_eq!(shadow_map_size_for_tier(DeviceTier::T1), 384);
        assert_eq!(shadow_map_size_for_tier(DeviceTier::T2), 1024);
        assert_eq!(shadow_map_size_for_tier(DeviceTier::T3), 1024);
    }

    #[test]
    fn unit_cube_and_rod_meshes_have_valid_winding_and_counts() {
        let (cv, ci) = build_unit_cube_ccw_ndc();
        assert_eq!(cv.len(), 12 * 6);
        assert_eq!(ci.len(), 18);
        let (rv, ri) = build_rod_cylinder_ccw_ndc(ROD_SEGMENTS);
        assert_eq!(rv.len(), (ROD_SEGMENTS + 1) * 2 * 3);
        assert_eq!(ri.len(), ROD_SEGMENTS * 6);
    }
}
