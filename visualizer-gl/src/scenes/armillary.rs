//! Armillary hybrid hardware-rasterized scene pipeline.
//!
//! Renders the central planet sphere (`GL_DEPTH_TEST` + `GL_CULL_FACE`),
//! background sky + stars (`GL_LEQUAL` at `z_ndc = 1.0`, skipped behind the
//! planet by Early-Z / PowerVR HSR), instanced spectrum ring ribbons, instanced
//! ring bead/plus/tick quads, instanced floating polygon quads, and the screen-
//! space ASCII planet overlay into a linear `RGBA16F` HDR target (`armillary:hdr`),
//! then resolves via `armillary/resolve(_lite).frag` (`rvFinishScene`) into
//! `armillary:out` for tier-aware bloom/composite or SDR bypass.
//!
//! ZERO `unsafe` code: all GPU mesh/buffer operations go through `crate::mesh`.

use std::f32::consts::{PI, TAU};

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::TextureFormat;
use crate::mesh::{
    BlendMode, CullFace, DepthTest, DepthWrite, GlMeshCtx, InstanceBuffer, RenderPass3d,
    RenderState, StaticMesh, VERTEX_2F, VERTEX_2F_STRIDE, VERTEX_3F, VERTEX_3F_STRIDE,
    VertexAttrib, instance_vec4_attribs,
};
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const LIT_LINE: f32 = 6.0;
const LIT_DOTS: f32 = 7.0;
const RING_SEGMENTS: usize = 96;
const SPHERE_LON: usize = 36;
const SPHERE_LAT: usize = 24;
const MAX_RINGS: usize = 5;
const MAX_SHAPES: usize = 96;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct RingLineInstance {
    ring_x: [f32; 4],   // (rx.xyz, rMid)
    ring_y: [f32; 4],   // (ry.xyz, amp)
    ring_z: [f32; 4],   // (rz.xyz, farPx)
    ring_col: [f32; 4], // (colBase.rgb, 0.0)
}

const RING_LINE_INSTANCE_ATTRIBS: [VertexAttrib; 4] = instance_vec4_attribs::<4>(1);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct MarkInstance {
    geom: [f32; 4], // (sx, sy, zCam, rad)
    col: [f32; 4],  // (col.rgb, plusFlag)
}

const MARK_INSTANCE_ATTRIBS: [VertexAttrib; 2] = instance_vec4_attribs::<2>(1);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct ShapeInstance {
    scr: [f32; 4], // (cx, cy, rad, sDepth)
    pos: [f32; 4], // (pos.xyz, size)
    n: [f32; 4],   // (nn.xyz, sides)
    u: [f32; 4],   // (uAxis.xyz, lit)
    col: [f32; 4], // (color.rgb, 0.0)
}

const SHAPE_INSTANCE_ATTRIBS: [VertexAttrib; 5] = instance_vec4_attribs::<5>(1);

/// Persistent GPU meshes and reusable CPU instance staging buffers for Armillary.
pub(crate) struct ArmillaryMeshes {
    planet_mesh: StaticMesh,
    ring_mesh: StaticMesh,
    mark_mesh: StaticMesh,
    shape_mesh: StaticMesh,
    ascii_quad_mesh: StaticMesh,
    ring_instances: InstanceBuffer<RingLineInstance>,
    mark_instances: InstanceBuffer<MarkInstance>,
    shape_instances: InstanceBuffer<ShapeInstance>,
    ring_cpu: Vec<RingLineInstance>,
    mark_cpu: Vec<MarkInstance>,
    shape_cpu: Vec<ShapeInstance>,
}

impl ArmillaryMeshes {
    pub(crate) fn new(ctx: GlMeshCtx<'_>) -> Result<Self> {
        let (sphere_verts, sphere_indices) = build_uv_sphere_ccw_ndc(SPHERE_LON, SPHERE_LAT);
        let planet_mesh = StaticMesh::new(
            ctx,
            &sphere_verts,
            &sphere_indices,
            VERTEX_3F_STRIDE,
            VERTEX_3F,
        )?;

        let (ring_verts, ring_indices) = build_ring_ribbon(RING_SEGMENTS);
        let ring_instances = InstanceBuffer::<RingLineInstance>::new(ctx)?;
        let ring_mesh = StaticMesh::new_with_shared_instances(
            ctx,
            &ring_verts,
            &ring_indices,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &ring_instances,
            &RING_LINE_INSTANCE_ATTRIBS,
        )?;

        let (quad_verts, quad_indices) = build_unit_quad();
        let mark_instances = InstanceBuffer::<MarkInstance>::new(ctx)?;
        let mark_mesh = StaticMesh::new_with_shared_instances(
            ctx,
            &quad_verts,
            &quad_indices,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &mark_instances,
            &MARK_INSTANCE_ATTRIBS,
        )?;

        let shape_instances = InstanceBuffer::<ShapeInstance>::new(ctx)?;
        let shape_mesh = StaticMesh::new_with_shared_instances(
            ctx,
            &quad_verts,
            &quad_indices,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &shape_instances,
            &SHAPE_INSTANCE_ATTRIBS,
        )?;

        let ascii_quad_mesh =
            StaticMesh::new(ctx, &quad_verts, &quad_indices, VERTEX_2F_STRIDE, VERTEX_2F)?;

        Ok(Self {
            planet_mesh,
            ring_mesh,
            mark_mesh,
            shape_mesh,
            ascii_quad_mesh,
            ring_instances,
            mark_instances,
            shape_instances,
            ring_cpu: Vec::with_capacity(MAX_RINGS),
            mark_cpu: Vec::with_capacity(640),
            shape_cpu: Vec::with_capacity(MAX_SHAPES),
        })
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        self.planet_mesh.destroy(ctx);
        self.ring_mesh.destroy(ctx);
        self.mark_mesh.destroy(ctx);
        self.shape_mesh.destroy(ctx);
        self.ascii_quad_mesh.destroy(ctx);
        self.ring_instances.destroy(ctx);
        self.mark_instances.destroy(ctx);
        self.shape_instances.destroy(ctx);
    }
}

/// Builds a unit UV-sphere whose front-facing triangles are CCW in NDC under
/// `armProjectWorld` (which flips `CAM_UP` to `-Y` in clip space).
fn build_uv_sphere_ccw_ndc(lon_segs: usize, lat_segs: usize) -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::with_capacity((lat_segs + 1) * (lon_segs + 1) * 3);
    for iy in 0..=lat_segs {
        let v = iy as f32 / lat_segs as f32;
        let theta = v * PI;
        let st = theta.sin();
        let ct = theta.cos();
        for ix in 0..=lon_segs {
            let u = ix as f32 / lon_segs as f32;
            let phi = u * TAU;
            let x = st * phi.cos();
            let y = ct;
            let z = st * phi.sin();
            verts.extend_from_slice(&[x, y, z]);
        }
    }
    let stride = lon_segs + 1;
    let mut indices = Vec::with_capacity(lat_segs * lon_segs * 6);
    for iy in 0..lat_segs {
        for ix in 0..lon_segs {
            let a = (iy * stride + ix) as u16;
            let b = (iy * stride + ix + 1) as u16;
            let c = ((iy + 1) * stride + ix) as u16;
            let d = ((iy + 1) * stride + ix + 1) as u16;
            // Armillary's camera basis is left-handed (right x up = +fwd) and
            // armProjectWorld flips Y, so the two reflections cancel and standard
            // outward-CCW winding projects to CCW in NDC for CullFace::Back.
            if iy > 0 {
                indices.extend_from_slice(&[a, b, c]);
            }
            if iy + 1 < lat_segs {
                indices.extend_from_slice(&[b, d, c]);
            }
        }
    }
    (verts, indices)
}

/// Builds a connected annular ribbon of `segments` quads with per-vertex
/// `(u in [0, 1], side in {-1, +1})`.
fn build_ring_ribbon(segments: usize) -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::with_capacity((segments + 1) * 2 * 2);
    for s in 0..=segments {
        let u = s as f32 / segments as f32;
        verts.extend_from_slice(&[u, -1.0, u, 1.0]);
    }
    let mut indices = Vec::with_capacity(segments * 6);
    for s in 0..segments {
        let base = (s * 2) as u16;
        indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
    }
    (verts, indices)
}

/// Builds a unit quad `[-1, 1]^2` for instanced billboards and overlays.
fn build_unit_quad() -> (Vec<f32>, Vec<u16>) {
    let verts = vec![-1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0];
    let indices = vec![0, 1, 2, 0, 2, 3];
    (verts, indices)
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn fract(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn read_v3(state: &[f32], off: usize) -> [f32; 3] {
    if off + 2 < state.len() {
        [state[off], state[off + 1], state[off + 2]]
    } else {
        [0.0; 3]
    }
}

#[inline]
fn read_v4(state: &[f32], off: usize) -> [f32; 4] {
    if off + 3 < state.len() {
        [state[off], state[off + 1], state[off + 2], state[off + 3]]
    } else {
        [0.0; 4]
    }
}

#[inline]
fn read_f(slice: &[f32], idx: usize) -> f32 {
    slice.get(idx).copied().unwrap_or(0.0)
}

#[inline]
fn round_spectrum(spectrum: &[f32], u: f32) -> f32 {
    let folded = 1.0 - (2.0 * fract(u) - 1.0).abs();
    let idx = (folded.clamp(0.0, 1.0) * 63.0 + 0.5).floor() as i32;
    let clamped = idx.clamp(0, 63) as usize;
    spectrum.get(clamped).copied().unwrap_or(0.0).max(0.0)
}

#[allow(clippy::too_many_arguments)]
fn build_frame_instances(
    state: &[f32],
    params: &[f32],
    inputs: &[f32],
    spectrum: &[f32],
    bloom_enabled: bool,
    out_w: u32,
    out_h: u32,
    rings_out: &mut Vec<RingLineInstance>,
    marks_out: &mut Vec<MarkInstance>,
    shapes_out: &mut Vec<ShapeInstance>,
) {
    rings_out.clear();
    marks_out.clear();
    shapes_out.clear();

    if state.len() < 160 {
        return;
    }

    let layer_mix = read_f(state, 1);
    let focal = read_f(state, 2).max(0.1);
    let hit_n = ((read_f(state, 3) + 0.5).floor() as usize).min(MAX_SHAPES);

    let cam_pos = read_v3(state, 4);
    let cam_fwd = read_v3(state, 8);
    let cam_right = read_v3(state, 12);
    let cam_up = read_v3(state, 16);

    let neg_cam_fwd = [-cam_fwd[0], -cam_fwd[1], -cam_fwd[2]];
    let light_energy = lerp(0.65, 1.25, read_f(inputs, 1));
    let pal1 = read_v3(state, 108 + 4);
    let pal2 = read_v3(state, 108 + 8);

    let p_tick_spec = read_f(params, 13);
    let p_spec_amp = read_f(params, 14);
    let p_bead_gap = read_f(params, 15).max(0.05);
    let p_gap_grow = read_f(params, 16);
    let p_bead_size = read_f(params, 17);
    let p_ring_glow = read_f(params, 24);
    let p_shape_glow = read_f(params, 27);

    let px1 = 1.0 / (out_h.max(1) as f32);
    let half_w = 0.5 * (out_w as f32) * px1;
    let far_px = if bloom_enabled { 24.0 } else { 14.0 };

    // 1. Active spectrum ring lines + ring bead/plus marks (+ ring 2 ticks).
    for i in 0..MAX_RINGS {
        let rx_w = read_v4(state, 20 + i * 4);
        let ry_w = read_v4(state, 40 + i * 4);
        let rz_w = read_v4(state, 60 + i * 4);
        let on = read_v4(state, 80 + i * 4);
        let spec = read_f(state, 100 + i);
        let ring_tint = read_v3(state, 140 + i * 4);

        let rx = [rx_w[0], rx_w[1], rx_w[2]];
        let ry = [ry_w[0], ry_w[1], ry_w[2]];
        let rz = [rz_w[0], rz_w[1], rz_w[2]];
        let r = rx_w[3] - ry_w[3] * 0.5;
        let amp = spec * p_spec_amp;

        if spec > 0.01 {
            let scale = spec * p_ring_glow * light_energy;
            let on_lit = on[1] * LIT_LINE;
            let col_base = [
                (pal1[0] * 0.3 + pal2[0] * on_lit) * scale,
                (pal1[1] * 0.3 + pal2[1] * on_lit) * scale,
                (pal1[2] * 0.3 + pal2[2] * on_lit) * scale,
            ];
            rings_out.push(RingLineInstance {
                ring_x: [rx[0], rx[1], rx[2], r],
                ring_y: [ry[0], ry[1], ry[2], amp],
                ring_z: [rz[0], rz[1], rz[2], far_px],
                ring_col: [col_base[0], col_base[1], col_base[2], 0.0],
            });
        }

        let gap = p_bead_gap * (r / 2.2).powf(p_gap_grow);
        let n = (TAU * r / gap + 0.5).floor().max(12.0);
        let n_int = n as usize;
        let inv_n = 1.0 / n;
        let inv_r = 1.0 / r.max(1e-6);
        let half_inv_n = 0.5 * inv_n;
        let plus = i == 1 || i == 3;
        let mark_weight = 1.0 - spec;
        let rest_base = (if i == 2 { 0.12 } else { 0.075 })
            * lerp(1.0, 0.3, layer_mix)
            * p_ring_glow
            * light_energy;

        if mark_weight > 1e-6 {
            for k in 0..n_int {
                let u = k as f32 * inv_n;
                let ang = u * TAU;
                let (sa, ca) = ang.sin_cos();
                let out_vec = [
                    rx[0] * ca + ry[0] * sa,
                    rx[1] * ca + ry[1] * sa,
                    rx[2] * ca + ry[2] * sa,
                ];
                let lift = if amp >= r * 2.9802322e-8 {
                    amp * round_spectrum(spectrum, u)
                } else {
                    0.0
                };
                let rad_pt = r + lift;
                let b = [
                    out_vec[0] * rad_pt,
                    out_vec[1] * rad_pt,
                    out_vec[2] * rad_pt,
                ];
                let v = sub3(b, cam_pos);
                let zc = dot3(v, cam_fwd);
                if zc < 0.3 {
                    continue;
                }
                let sx = focal * dot3(v, cam_right) / zc;
                let sy = focal * dot3(v, cam_up) / zc;

                let side = (dot3(b, neg_cam_fwd) * inv_r).clamp(-1.0, 1.0) * 0.5 + 0.5;
                let from_start = fract(u - on[0]).min(fract(on[0] - u));
                let glow = if from_start <= on[3] + half_inv_n {
                    on[1]
                } else {
                    0.0
                };
                let size = p_bead_size * lerp(0.7, 1.15, side) * (1.0 + 0.6 * glow);
                let true_rad = focal * size / zc;
                let rad = true_rad.max(px1 * 0.6).min(0.02);
                let half_size = if plus {
                    rad * 1.7 + px1 * 1.25
                } else {
                    rad + px1 * 0.75
                };
                if sx.abs() > half_w + half_size || sy.abs() > 0.5 + half_size {
                    continue;
                }

                let rad_ratio = true_rad / rad.max(1e-6);
                let dim = (rad_ratio * rad_ratio).min(1.0) * mark_weight;
                let side_rest = rest_base * lerp(0.3, 1.0, side);
                let glow_e = glow * LIT_DOTS * light_energy;
                let col = [
                    (ring_tint[0] * side_rest + pal2[0] * glow_e) * dim,
                    (ring_tint[1] * side_rest + pal2[1] * glow_e) * dim,
                    (ring_tint[2] * side_rest + pal2[2] * glow_e) * dim,
                ];
                marks_out.push(MarkInstance {
                    geom: [sx, sy, zc, rad],
                    col: [col[0], col[1], col[2], if plus { 1.0 } else { 0.0 }],
                });
            }
        }

        // Ring 2 radial ticks (every 6th mark).
        if i == 2 {
            for k in (0..n_int).step_by(6) {
                let u = k as f32 * inv_n;
                let ang = u * TAU;
                let (sa, ca) = ang.sin_cos();
                let out_vec = [
                    rx[0] * ca + ry[0] * sa,
                    rx[1] * ca + ry[1] * sa,
                    rx[2] * ca + ry[2] * sa,
                ];
                let loud = round_spectrum(spectrum, u);
                let lift = if amp >= r * 2.9802322e-8 {
                    amp * loud
                } else {
                    0.0
                };
                let rad_pt = r + lift;
                let b_ref = [
                    out_vec[0] * rad_pt,
                    out_vec[1] * rad_pt,
                    out_vec[2] * rad_pt,
                ];
                let side = (dot3(b_ref, neg_cam_fwd) * inv_r).clamp(-1.0, 1.0) * 0.5 + 0.5;
                let count = ((1.0 + loud * 4.0 * p_tick_spec / 0.4).floor() as usize).min(4);
                let tick_scale = rest_base * lerp(0.3, 1.0, side) * (0.6 + loud);
                let tick_size = p_bead_size * 0.7 * lerp(0.75, 1.35, side);

                for j in 1..=count {
                    let rt = r - (j as f32) * gap * 0.9;
                    let bt = [out_vec[0] * rt, out_vec[1] * rt, out_vec[2] * rt];
                    let v = sub3(bt, cam_pos);
                    let zc = dot3(v, cam_fwd);
                    if zc < 0.3 {
                        continue;
                    }
                    let sx = focal * dot3(v, cam_right) / zc;
                    let sy = focal * dot3(v, cam_up) / zc;
                    let true_rad = focal * tick_size / zc;
                    let rad = true_rad.max(px1 * 0.6).min(0.02);
                    let half_size = rad + px1 * 0.75;
                    if sx.abs() > half_w + half_size || sy.abs() > 0.5 + half_size {
                        continue;
                    }
                    let rad_ratio = true_rad / rad.max(1e-6);
                    let dim = (rad_ratio * rad_ratio).min(1.0);
                    let s = tick_scale * dim;
                    marks_out.push(MarkInstance {
                        geom: [sx, sy, zc, rad],
                        col: [ring_tint[0] * s, ring_tint[1] * s, ring_tint[2] * s, 0.0],
                    });
                }
            }
        }
    }

    // 2. Floating polygon shapes.
    if state.len() >= 2848 {
        for j in 0..hit_n {
            let h = read_v4(state, 160 + j * 4);
            let i = ((h[3] + 0.5).floor() as usize).min(MAX_SHAPES - 1);
            let s_depth = read_f(state, 2080 + i * 4 + 3);
            if s_depth <= 0.1 {
                continue;
            }
            if h[0].abs() > half_w + h[2] || h[1].abs() > 0.5 + h[2] {
                continue;
            }
            let pos = read_v4(state, 544 + i * 4);
            let nn = read_v4(state, 928 + i * 4);
            let u_axis = read_v3(state, 1312 + i * 4);
            let lit = read_f(state, 1696 + i * 4 + 1);
            let tint = read_v3(state, 2464 + i * 4);
            let gain = 1.6 * lit * (lit * 2.5).min(1.0) * p_shape_glow * light_energy;
            shapes_out.push(ShapeInstance {
                scr: [h[0], h[1], h[2], s_depth],
                pos,
                n: nn,
                u: [u_axis[0], u_axis[1], u_axis[2], lit],
                col: [tint[0] * gain, tint[1] * gain, tint[2] * gain, 0.0],
            });
        }
    }
}

#[cfg(test)]
pub(crate) fn shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 | DeviceTier::T1 => "armillary_lite.frag",
        DeviceTier::T2 | DeviceTier::T3 => "armillary.frag",
    }
}

fn is_lite_tier(tier: DeviceTier) -> bool {
    matches!(tier, DeviceTier::T0 | DeviceTier::T1)
}

/// Render the Armillary scene via hybrid hardware 3D rasterization followed by
/// tier-aware bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Armillary");
    let lite = is_lite_tier(prep.profile.tier);

    let prog_planet =
        ctx.get_or_compile_program_pair("armillary/planet.vert", "armillary/planet.frag")?;
    let prog_sky = ctx.get_or_compile_program_pair("armillary/sky.vert", "armillary/sky.frag")?;
    let prog_ring = ctx.get_or_compile_program_pair(
        "armillary/ring_line.vert",
        if lite {
            "armillary/ring_line_lite.frag"
        } else {
            "armillary/ring_line.frag"
        },
    )?;
    let prog_mark =
        ctx.get_or_compile_program_pair("armillary/mark.vert", "armillary/mark.frag")?;
    let prog_shape = ctx.get_or_compile_program_pair(
        "armillary/shape.vert",
        if lite {
            "armillary/shape_lite.frag"
        } else {
            "armillary/shape.frag"
        },
    )?;
    let prog_ascii = ctx.get_or_compile_program_pair(
        "armillary/ascii_planet.vert",
        "armillary/ascii_planet.frag",
    )?;
    let prog_resolve = ctx.get_or_compile_program(if lite {
        "armillary/resolve_lite.frag"
    } else {
        "armillary/resolve.frag"
    })?;

    let (out_w, out_h) = pass_size(width, height, 0.75);
    let (hdr_fbo, hdr_tex, _hdr_depth) = ctx.ensure_depth_scene_target_with_format(
        "armillary:hdr",
        out_w,
        out_h,
        TextureFormat::Rgba16f,
    )?;
    let (out_fbo, out_tex) = ctx.ensure_target("armillary:out", out_w, out_h)?;

    let mut meshes = ctx.take_or_init_armillary_meshes()?;
    let handles = ctx.gl_handles();

    {
        let packed = ctx.packed_frame();
        build_frame_instances(
            &prep.snapshot.state,
            &prep.snapshot.params,
            &prep.snapshot.inputs,
            &prep.snapshot.spectrum,
            !lite,
            out_w,
            out_h,
            &mut meshes.ring_cpu,
            &mut meshes.mark_cpu,
            &mut meshes.shape_cpu,
        );

        let ops = ctx.ops();
        let bind_common = |ops: &crate::renderer::GlOps<'_>, prog| {
            bind_scene_uniforms(
                *ops,
                prog,
                &prep.snapshot,
                packed,
                out_w,
                out_h,
                prep.profile,
                prep.state_height,
            );
        };

        // Pass 1: 3D hardware rasterization into RGBA16F HDR + depth target.
        ops.bind_framebuffer(Some(hdr_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);

        {
            let mut pass = RenderPass3d::begin(ops, 1);
            pass.clear_depth(1.0);

            // 1a. Opaque planet sphere (writes planet albedo + depth).
            pass.set_state(RenderState {
                depth_test: DepthTest::Less,
                depth_write: DepthWrite::Enabled,
                cull_face: CullFace::Back,
                blend: BlendMode::Disabled,
            });
            ops.use_program(prog_planet);
            bind_common(&ops, prog_planet);
            pass.draw_indexed(&meshes.planet_mesh);

            // 1b. Opaque sky + stars at z_ndc = 1.0 (Early-Z skips planet pixels).
            pass.set_state(RenderState {
                depth_test: DepthTest::LessEqual,
                depth_write: DepthWrite::Disabled,
                cull_face: CullFace::Disabled,
                blend: BlendMode::Disabled,
            });
            ops.use_program(prog_sky);
            bind_common(&ops, prog_sky);
            pass.draw_arrays(handles.vao, 0, 3);

            // 1c. Ring dots, pluses, and ring 2 ticks using GL_MAX blending to
            // match armillary_body.glsl's per-ring `max(best, ink * m)` without
            // over-brightening overlapping beads along edge-on ring limbs.
            if !meshes.mark_cpu.is_empty() {
                pass.set_state(RenderState {
                    depth_test: DepthTest::Less,
                    depth_write: DepthWrite::Disabled,
                    cull_face: CullFace::Disabled,
                    blend: BlendMode::Max,
                });
                ops.use_program(prog_mark);
                bind_common(&ops, prog_mark);
                pass.upload_instance_buffer(&mut meshes.mark_instances, &meshes.mark_cpu);
                pass.draw_instanced(&meshes.mark_mesh, meshes.mark_cpu.len());
            }

            // 1d. Additive spectrum ring ribbons (depth-tested against planet).
            if !meshes.ring_cpu.is_empty() {
                pass.set_state(RenderState {
                    depth_test: DepthTest::Less,
                    depth_write: DepthWrite::Disabled,
                    cull_face: CullFace::Disabled,
                    blend: BlendMode::Additive,
                });
                ops.use_program(prog_ring);
                bind_common(&ops, prog_ring);
                ops.bind_sampler_2d(prog_ring, "uState", 0, handles.state_tex);
                pass.upload_instance_buffer(&mut meshes.ring_instances, &meshes.ring_cpu);
                pass.draw_instanced(&meshes.ring_mesh, meshes.ring_cpu.len());
            }

            // 1e. Additive floating polygon shapes (depth-tested against planet).
            if !meshes.shape_cpu.is_empty() {
                pass.set_state(RenderState {
                    depth_test: DepthTest::Less,
                    depth_write: DepthWrite::Disabled,
                    cull_face: CullFace::Disabled,
                    blend: BlendMode::Additive,
                });
                ops.use_program(prog_shape);
                bind_common(&ops, prog_shape);
                pass.upload_instance_buffer(&mut meshes.shape_instances, &meshes.shape_cpu);
                pass.draw_instanced(&meshes.shape_mesh, meshes.shape_cpu.len());
            }

            // 1f. Additive ASCII planet overlay (unoccluded, matching armillary_body.glsl).
            pass.set_state(RenderState {
                depth_test: DepthTest::Disabled,
                depth_write: DepthWrite::Disabled,
                cull_face: CullFace::Disabled,
                blend: BlendMode::Additive,
            });
            ops.use_program(prog_ascii);
            bind_common(&ops, prog_ascii);
            pass.draw_indexed(&meshes.ascii_quad_mesh);
        }

        // Pass 2: Resolve RGBA16F linear HDR -> RGBA8 (AgX+vignette+IGN on T0/T1,
        // rvEncodeHdr on T2/T3).
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);
        ops.use_program(prog_resolve);
        bind_common(&ops, prog_resolve);
        ops.bind_sampler_2d(prog_resolve, "uHdr", 0, hdr_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Discard transient HDR color attachment after resolve.
        ops.bind_framebuffer(Some(hdr_fbo));
        ops.invalidate_current_fbo(1);
    }

    ctx.put_armillary_meshes(meshes);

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

    #[test]
    fn uv_sphere_front_faces_are_ccw_in_ndc_under_arm_project_world() {
        let (verts, indices) = build_uv_sphere_ccw_ndc(12, 8);
        // Match Armillary's left-handed camera basis:
        // level_right = upward.cross(fwd), level_up = fwd.cross(level_right).
        let cam_pos = [0.0f32, 0.0, 6.0];
        let cam_fwd = [0.0f32, 0.0, -1.0];
        let cam_right = [-1.0f32, 0.0, 0.0];
        let cam_up = [0.0f32, 1.0, 0.0];
        let focal = 1.6f32;
        let aspect = 4.0 / 3.0;

        let project = |p: [f32; 3]| -> [f32; 2] {
            let rel = sub3(p, cam_pos);
            let z = dot3(rel, cam_fwd);
            let cx = (2.0 * focal / aspect) * dot3(rel, cam_right);
            let cy = (-2.0 * focal) * dot3(rel, cam_up);
            [cx / z, cy / z]
        };

        let mut front_checked = 0usize;
        for tri in indices.chunks_exact(3) {
            let p0 = [
                verts[tri[0] as usize * 3],
                verts[tri[0] as usize * 3 + 1],
                verts[tri[0] as usize * 3 + 2],
            ];
            let p1 = [
                verts[tri[1] as usize * 3],
                verts[tri[1] as usize * 3 + 1],
                verts[tri[1] as usize * 3 + 2],
            ];
            let p2 = [
                verts[tri[2] as usize * 3],
                verts[tri[2] as usize * 3 + 1],
                verts[tri[2] as usize * 3 + 2],
            ];
            let avg_z = (p0[2] + p1[2] + p2[2]) / 3.0;
            if avg_z > 0.3 {
                let s0 = project(p0);
                let s1 = project(p1);
                let s2 = project(p2);
                let area2 = (s1[0] - s0[0]) * (s2[1] - s0[1]) - (s1[1] - s0[1]) * (s2[0] - s0[0]);
                assert!(
                    area2 > 0.0,
                    "Front-facing UV-sphere triangle must be CCW in NDC (area2={area2})"
                );
                front_checked += 1;
            }
        }
        assert!(front_checked > 20);
    }

    #[test]
    fn ring_ribbon_has_expected_topology() {
        let (verts, indices) = build_ring_ribbon(RING_SEGMENTS);
        assert_eq!(verts.len(), (RING_SEGMENTS + 1) * 4);
        assert_eq!(indices.len(), RING_SEGMENTS * 6);
    }
}
