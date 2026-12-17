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

use std::f32::consts::{FRAC_PI_2, PI};

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::{TextureFormat, TextureSampling};
use crate::mesh::{
    CullFace, DepthTest, DepthWrite, GlMeshCtx, InstanceBuffer, StaticMesh, VERTEX_2F,
    VERTEX_2F_STRIDE, VERTEX_3F, VERTEX_3F_STRIDE, VERTEX_POS_NORMAL_6F,
    VERTEX_POS_NORMAL_6F_STRIDE, VertexAttrib,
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
    pub center_plinth: [f32; 4],
    pub half_model: [f32; 4],
    pub id_pad: [f32; 4],
    pub slot: [f32; 4],
}

const CABINET_INSTANCE_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib::new(2, 4, 0),  // aInstCenterPlinth (vec4)
    VertexAttrib::new(3, 4, 16), // aInstHalfModel (vec4)
    VertexAttrib::new(4, 2, 32), // aInstId (vec2)
    VertexAttrib::new(5, 4, 48), // aInstSlot (vec4)
];

/// GPU meshes and reusable instance buffers for hardware-rasterized CRT Wall rendering.
pub(crate) struct CrtWallMeshes {
    screens: [StaticMesh; MODEL_COUNT],
    fronts: [StaticMesh; MODEL_COUNT],
    sides: StaticMesh,
    instance_buf: InstanceBuffer<CabinetInstance>,
    buckets: [Vec<CabinetInstance>; MODEL_COUNT],
    upload_scratch: Vec<CabinetInstance>,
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
                CABINET_INSTANCE_ATTRIBS,
            )?);
            let (f_verts, f_idx) = build_front_mesh(model);
            fronts_vec.push(StaticMesh::new_with_shared_instances(
                ctx,
                &f_verts,
                &f_idx,
                VERTEX_3F_STRIDE,
                VERTEX_3F,
                &instance_buf,
                CABINET_INSTANCE_ATTRIBS,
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
            CABINET_INSTANCE_ATTRIBS,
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
            instance_buf,
            buckets: std::array::from_fn(|_| Vec::with_capacity(48)),
            upload_scratch: Vec::with_capacity(256),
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
        self.instance_buf.destroy(ctx);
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
    gaps: f32,
    frustum: &CameraFrustum,
    buckets: &mut [Vec<CabinetInstance>; MODEL_COUNT],
) -> usize {
    for b in buckets.iter_mut() {
        b.clear();
    }
    let min_len = PLAN_BASE + PLAN_ROWS * PLAN_STRIDE;
    if state.len() < min_len {
        return 0;
    }

    let mut total = 0usize;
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
                if cw_hash(id_x + 0.37, id_y + 0.37) < gaps {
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

                buckets[model].push(CabinetInstance {
                    center_plinth: [centre[0], centre[1], centre[2], plinth],
                    half_model: [half[0], half[1], half[2], model as f32],
                    id_pad: [id_x, id_y, 0.0, 0.0],
                    slot: [x0, x1, y0, y1],
                });
                total += 1;
            }
        }
    }
    total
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
            scale: 0.75,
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

    let prog_scope = ctx.get_or_compile_program("crt_wall_scope.frag")?;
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

    let use_trails = prep.profile.enable_trail_passes;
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

    // Pass 1: crt_wall_scope.frag -> scope_buf (0.30x, R8)
    // Pass 2: Hardware-rasterized cabinets + back wall into out_depth
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        ops.bind_framebuffer(Some(scope_fbo));
        if !use_trails {
            ops.invalidate_current_fbo(1);
        }
        ops.viewport(scope_w, scope_h);
        ops.use_program(prog_scope);
        bind_scene_uniforms(
            ops,
            prog_scope,
            &prep.snapshot,
            packed,
            scope_w,
            scope_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_scope, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_scope, "uPrevScopeBuf", 1, scope_prev_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Extract visible cabinet instances bucketed by model for Pass 2.
        let frustum = CameraFrustum::from_head(&packed.u_head, out_w, out_h);
        let gaps = packed.u_frame[15];
        let total_visible =
            extract_visible_instances(&prep.snapshot.state, gaps, &frustum, &mut meshes.buckets);

        let mut model_ranges = [(0usize, 0usize); MODEL_COUNT];
        meshes.upload_scratch.clear();
        for (range, bucket) in model_ranges.iter_mut().zip(meshes.buckets.iter()) {
            let start = meshes.upload_scratch.len();
            meshes.upload_scratch.extend_from_slice(bucket);
            *range = (start, bucket.len());
        }

        // Bind and invalidate out_depth color before hardware rasterization.
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);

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
                ops.bind_sampler_2d(prog_front, "uCovers", 2, handles.covers_atlas_tex);
                ops.bind_sampler_2d(prog_front, "uPlastic", 3, plastic_tex);
                ops.bind_sampler_2d(prog_front, "uPlasticTone", 4, plastic_tone_tex);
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
            pass.draw_arrays(handles.vao, 0, 3);
        }

        if !use_trails {
            ops.invalidate_fbo(scope_fbo, 1);
        }
    }

    ctx.put_crt_wall_meshes(meshes);

    if use_trails {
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
