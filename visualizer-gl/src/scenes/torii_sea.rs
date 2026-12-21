//! Torii Sea hybrid hardware-rasterized scene pipeline.
//!
//! Renders rigid 3D geometry (torii gates, tapered hexagonal pillars, hanging
//! lanterns) via instanced hardware meshes with `GL_DEPTH_TEST` + `GL_CULL_FACE`
//! (zero `discard` on above-water opaque geometry so Early-Z / PowerVR HSR skips
//! occluded sea/sky pixels), followed by the fullscreen sea/sky pass at
//! `z_ndc = 1.0` (`GL_LEQUAL`), waterline-clipped lower torii bases, and
//! depth-tested alpha-blended paper spirit ribbons and flakes.
//!
//! ZERO `unsafe` code: all GPU mesh/buffer operations go through `crate::mesh`.

use anyhow::Result;
use visualizer::DeviceTier;

use crate::mesh::{
    BlendMode, CullFace, DepthTest, DepthWrite, GlMeshCtx, InstanceBuffer, StaticMesh,
    TextureRgba32f, VERTEX_2F, VERTEX_2F_STRIDE, VERTEX_POS_NORMAL_6F, VERTEX_POS_NORMAL_6F_STRIDE,
    VertexAttrib,
};
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::bind_scene_uniforms;

const ROOT3_HALF: f32 = 0.866_025_4;
const SWELL_MAX: f32 = 1.5;
const ROUGH_MAX: f32 = 1.6;
const SPIRITS: usize = 5;
const POINTS: usize = 40;
const MAX_TORII: usize = 384;
const PILLAR_TEX_WIDTH: u32 = 6;
const PILLAR_TEX_ROWS: u32 = 128;

const STATE_SPIRIT_OFF: usize = 20;
const STATE_RIBBON_OFF: usize = 260;
const STATE_RIBBON_Z_OFF: usize = 1060;
const STATE_RIBBON_N_OFF: usize = 1860;
const STATE_FLAKE_OFF: usize = 3460;
const STATE_FLAKE_N_OFF: usize = 4260;
const STATE_TORII_A_OFF: usize = 5060;
const STATE_TORII_B_OFF: usize = 6596;
const STATE_TORII_C_OFF: usize = 8132;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct ToriiBoxInstance {
    row0: [f32; 4],
    row1: [f32; 4],
    row2: [f32; 4],
    gate_meta: [f32; 4], // (slot, part, kind, broken)
    gate_base: [f32; 4], // (g_base, unscaled_size, cap_enabled, g_size)
    cap_row: [f32; 4],   // (R0y*hs.x, R1y*hs.y, R2y*hs.z, c_gate.y)
}

const TORII_BOX_INSTANCE_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib::new(2, 4, 0),
    VertexAttrib::new(3, 4, 16),
    VertexAttrib::new(4, 4, 32),
    VertexAttrib::new(5, 4, 48),
    VertexAttrib::new(6, 4, 64),
    VertexAttrib::new(7, 4, 80),
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct PillarInstance {
    gate_pos_scale: [f32; 4], // (g.x, g.base, g.z, g.size)
    gate_rot: [f32; 4],       // (cya, sya, cla, sla)
    pillar_shape: [f32; 4],   // (cx, rb, rt, y0)
    pillar_top: [f32; 4],     // (y1, slant.x, slant.y, y_bot_clip)
    gate_meta: [f32; 4],      // (slot, part, kind, broken)
    gate_extra: [f32; 4],     // (unscaled_size, y_top_clip, use_top_clip, 0.0)
}

const PILLAR_INSTANCE_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib::new(2, 4, 0),
    VertexAttrib::new(3, 4, 16),
    VertexAttrib::new(4, 4, 32),
    VertexAttrib::new(5, 4, 48),
    VertexAttrib::new(6, 4, 64),
    VertexAttrib::new(7, 4, 80),
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct LanternInstance {
    row0: [f32; 4],
    row1: [f32; 4],
    row2: [f32; 4],
    meta: [f32; 4], // (slot_i, 0, 0, 0)
}

const LANTERN_INSTANCE_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib::new(2, 4, 0),
    VertexAttrib::new(3, 4, 16),
    VertexAttrib::new(4, 4, 32),
    VertexAttrib::new(5, 4, 48),
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SpiritRibbonInstance {
    tri_ab: [f32; 4],
    tri_cz: [f32; 4],
    age_z: [f32; 4],
    normal_present: [f32; 4],
    live: [f32; 4],
}

const SPIRIT_RIBBON_INSTANCE_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib::new(1, 4, 0),
    VertexAttrib::new(2, 4, 16),
    VertexAttrib::new(3, 4, 32),
    VertexAttrib::new(4, 4, 48),
    VertexAttrib::new(5, 4, 64),
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SpiritFlakeInstance {
    flake_pos: [f32; 4],
    flake_n: [f32; 4],
    meta: [f32; 4],
}

const SPIRIT_FLAKE_INSTANCE_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib::new(1, 4, 0),
    VertexAttrib::new(2, 4, 16),
    VertexAttrib::new(3, 4, 32),
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct HorizonPolyInstance {
    v01: [f32; 4],
    v23: [f32; 4],
    v4: [f32; 4],
}

const HORIZON_POLY_INSTANCE_ATTRIBS: &[VertexAttrib] = &[
    VertexAttrib::new(1, 4, 0),
    VertexAttrib::new(2, 4, 16),
    VertexAttrib::new(3, 4, 32),
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SeaCellInstance {
    cell_xz_s: [f32; 4], // (x00, z00, facet_size, 0.0)
    heights: [f32; 4],   // (h00, h10, h01, h11)
}

const SEA_CELL_INSTANCE_ATTRIBS: &[VertexAttrib] =
    &[VertexAttrib::new(1, 4, 0), VertexAttrib::new(2, 4, 16)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PillarTableKey {
    i_min: i32,
    params_bits: [u32; 11],
}

/// GPU meshes and reusable scratch buffers for hardware-rasterized Torii Sea.
pub(crate) struct ToriiSeaMeshes {
    unit_box: StaticMesh,
    box_buf: InstanceBuffer<ToriiBoxInstance>,
    unit_hex_pillar: StaticMesh,
    pillar_buf: InstanceBuffer<PillarInstance>,
    unit_hex_lantern: StaticMesh,
    lantern_buf: InstanceBuffer<LanternInstance>,
    horizon_poly: StaticMesh,
    horizon_buf: InstanceBuffer<HorizonPolyInstance>,
    unit_sea_cell: StaticMesh,
    sea_cell_buf: InstanceBuffer<SeaCellInstance>,
    pillar_tex: TextureRgba32f,
    spirit_ribbon: StaticMesh,
    ribbon_buf: InstanceBuffer<SpiritRibbonInstance>,
    spirit_flake: StaticMesh,
    flake_buf: InstanceBuffer<SpiritFlakeInstance>,
    boxes_above: Vec<(f32, ToriiBoxInstance)>,
    boxes_clip: Vec<(f32, ToriiBoxInstance)>,
    boxes_upload: Vec<ToriiBoxInstance>,
    pillars_above: Vec<(f32, PillarInstance)>,
    pillars_clip: Vec<(f32, PillarInstance)>,
    pillars_upload: Vec<PillarInstance>,
    lanterns: Vec<(f32, LanternInstance)>,
    lanterns_upload: Vec<LanternInstance>,
    horizon_upload: Vec<HorizonPolyInstance>,
    sea_cells_upload: Vec<SeaCellInstance>,
    sea_heights: Vec<f32>,
    sea_vert_mask: Vec<u8>,
    sea_cell_coords: Vec<(usize, usize)>,
    pillar_tex_floats: Vec<f32>,
    pillar_table_key: Option<PillarTableKey>,
    ribbons: Vec<(f32, SpiritRibbonInstance)>,
    ribbons_upload: Vec<SpiritRibbonInstance>,
    flakes: Vec<(f32, SpiritFlakeInstance)>,
    flakes_upload: Vec<SpiritFlakeInstance>,
}

impl ToriiSeaMeshes {
    pub(crate) fn new(ctx: GlMeshCtx<'_>) -> Result<Self> {
        let box_buf = InstanceBuffer::<ToriiBoxInstance>::new(ctx)?;
        let (box_v, box_i) = build_unit_box_mesh();
        let unit_box = StaticMesh::new_with_shared_instances(
            ctx,
            &box_v,
            &box_i,
            VERTEX_POS_NORMAL_6F_STRIDE,
            VERTEX_POS_NORMAL_6F,
            &box_buf,
            TORII_BOX_INSTANCE_ATTRIBS,
        )?;

        let pillar_buf = InstanceBuffer::<PillarInstance>::new(ctx)?;
        let (pil_v, pil_i) = build_unit_hex_pillar_mesh();
        let unit_hex_pillar = StaticMesh::new_with_shared_instances(
            ctx,
            &pil_v,
            &pil_i,
            VERTEX_POS_NORMAL_6F_STRIDE,
            VERTEX_POS_NORMAL_6F,
            &pillar_buf,
            PILLAR_INSTANCE_ATTRIBS,
        )?;

        let lantern_buf = InstanceBuffer::<LanternInstance>::new(ctx)?;
        let (lan_v, lan_i) = build_unit_hex_lantern_mesh();
        let unit_hex_lantern = StaticMesh::new_with_shared_instances(
            ctx,
            &lan_v,
            &lan_i,
            VERTEX_POS_NORMAL_6F_STRIDE,
            VERTEX_POS_NORMAL_6F,
            &lantern_buf,
            LANTERN_INSTANCE_ATTRIBS,
        )?;

        let horizon_buf = InstanceBuffer::<HorizonPolyInstance>::new(ctx)?;
        let (hp_v, hp_i) = build_horizon_poly_mesh();
        let horizon_poly = StaticMesh::new_with_shared_instances(
            ctx,
            &hp_v,
            &hp_i,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &horizon_buf,
            HORIZON_POLY_INSTANCE_ATTRIBS,
        )?;

        let sea_cell_buf = InstanceBuffer::<SeaCellInstance>::new(ctx)?;
        let (sc_v, sc_i) = build_unit_sea_cell_mesh();
        let unit_sea_cell = StaticMesh::new_with_shared_instances(
            ctx,
            &sc_v,
            &sc_i,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &sea_cell_buf,
            SEA_CELL_INSTANCE_ATTRIBS,
        )?;

        let pillar_tex_floats = vec![0.0_f32; (PILLAR_TEX_WIDTH * PILLAR_TEX_ROWS * 4) as usize];
        let pillar_tex =
            TextureRgba32f::new(ctx, PILLAR_TEX_WIDTH, PILLAR_TEX_ROWS, &pillar_tex_floats)?;

        let ribbon_buf = InstanceBuffer::<SpiritRibbonInstance>::new(ctx)?;
        let (rib_v, rib_i) = build_unit_quad_01_mesh();
        let spirit_ribbon = StaticMesh::new_with_shared_instances(
            ctx,
            &rib_v,
            &rib_i,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &ribbon_buf,
            SPIRIT_RIBBON_INSTANCE_ATTRIBS,
        )?;

        let flake_buf = InstanceBuffer::<SpiritFlakeInstance>::new(ctx)?;
        let (flk_v, flk_i) = build_unit_quad_sym_mesh();
        let spirit_flake = StaticMesh::new_with_shared_instances(
            ctx,
            &flk_v,
            &flk_i,
            VERTEX_2F_STRIDE,
            VERTEX_2F,
            &flake_buf,
            SPIRIT_FLAKE_INSTANCE_ATTRIBS,
        )?;

        Ok(Self {
            unit_box,
            box_buf,
            unit_hex_pillar,
            pillar_buf,
            unit_hex_lantern,
            lantern_buf,
            horizon_poly,
            horizon_buf,
            unit_sea_cell,
            sea_cell_buf,
            pillar_tex,
            spirit_ribbon,
            ribbon_buf,
            spirit_flake,
            flake_buf,
            boxes_above: Vec::with_capacity(512),
            boxes_clip: Vec::with_capacity(256),
            boxes_upload: Vec::with_capacity(768),
            pillars_above: Vec::with_capacity(256),
            pillars_clip: Vec::with_capacity(256),
            pillars_upload: Vec::with_capacity(512),
            lanterns: Vec::with_capacity(256),
            lanterns_upload: Vec::with_capacity(256),
            horizon_upload: Vec::with_capacity(2),
            sea_cells_upload: Vec::with_capacity(2048),
            sea_heights: Vec::with_capacity(4096),
            sea_vert_mask: Vec::with_capacity(4096),
            sea_cell_coords: Vec::with_capacity(2048),
            pillar_tex_floats,
            pillar_table_key: None,
            ribbons: Vec::with_capacity(256),
            ribbons_upload: Vec::with_capacity(256),
            flakes: Vec::with_capacity(200),
            flakes_upload: Vec::with_capacity(200),
        })
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        self.unit_box.destroy(ctx);
        self.box_buf.destroy(ctx);
        self.unit_hex_pillar.destroy(ctx);
        self.pillar_buf.destroy(ctx);
        self.unit_hex_lantern.destroy(ctx);
        self.lantern_buf.destroy(ctx);
        self.horizon_poly.destroy(ctx);
        self.horizon_buf.destroy(ctx);
        self.unit_sea_cell.destroy(ctx);
        self.sea_cell_buf.destroy(ctx);
        self.pillar_tex.destroy(ctx);
        self.spirit_ribbon.destroy(ctx);
        self.ribbon_buf.destroy(ctx);
        self.spirit_flake.destroy(ctx);
        self.flake_buf.destroy(ctx);
    }
}

/// Legacy single-pass shader name kept for tier-routing parity tests.
#[allow(dead_code)]
pub(crate) fn shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "torii_sea_t0.frag",
        DeviceTier::T1 => "torii_sea_lite.frag",
        DeviceTier::T2 | DeviceTier::T3 => "torii_sea.frag",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ToriiSeaShaders {
    torii_frag: &'static str,
    torii_clip_frag: &'static str,
    lantern_frag: &'static str,
    sky_frag: &'static str,
    sea_frag: &'static str,
    sea_mesh_frag: Option<&'static str>,
    spirit_ribbon_frag: &'static str,
    spirit_flake_frag: &'static str,
}

fn shaders_for_mode(tier: DeviceTier, marks: bool) -> ToriiSeaShaders {
    match tier {
        DeviceTier::T0 => ToriiSeaShaders {
            torii_frag: "torii_sea/torii_marks_lite.frag",
            torii_clip_frag: "torii_sea/torii_marks_lite_clip.frag",
            lantern_frag: "torii_sea/lantern_lite.frag",
            sky_frag: "torii_sea/sky_t0.frag",
            sea_frag: "torii_sea/sea_t0.frag",
            sea_mesh_frag: None,
            spirit_ribbon_frag: "torii_sea/spirit_ribbon_lite.frag",
            spirit_flake_frag: "torii_sea/spirit_flake_lite.frag",
        },
        DeviceTier::T1 => {
            if marks {
                ToriiSeaShaders {
                    torii_frag: "torii_sea/torii_marks_lite.frag",
                    torii_clip_frag: "torii_sea/torii_marks_lite_clip.frag",
                    lantern_frag: "torii_sea/lantern_lite.frag",
                    sky_frag: "torii_sea/sky_lite.frag",
                    sea_frag: "torii_sea/sea_marks_lite.frag",
                    sea_mesh_frag: None,
                    spirit_ribbon_frag: "torii_sea/spirit_ribbon_lite.frag",
                    spirit_flake_frag: "torii_sea/spirit_flake_lite.frag",
                }
            } else {
                ToriiSeaShaders {
                    torii_frag: "torii_sea/torii_faceted_lite.frag",
                    torii_clip_frag: "torii_sea/torii_faceted_lite_clip.frag",
                    lantern_frag: "torii_sea/lantern_lite.frag",
                    sky_frag: "torii_sea/sky_lite.frag",
                    sea_frag: "torii_sea/sea_faceted_lite.frag",
                    sea_mesh_frag: Some("torii_sea/sea_mesh_faceted_lite.frag"),
                    spirit_ribbon_frag: "torii_sea/spirit_ribbon_lite.frag",
                    spirit_flake_frag: "torii_sea/spirit_flake_lite.frag",
                }
            }
        }
        DeviceTier::T2 | DeviceTier::T3 => {
            if marks {
                ToriiSeaShaders {
                    torii_frag: "torii_sea/torii_marks.frag",
                    torii_clip_frag: "torii_sea/torii_marks_clip.frag",
                    lantern_frag: "torii_sea/lantern.frag",
                    sky_frag: "torii_sea/sky.frag",
                    sea_frag: "torii_sea/sea_marks.frag",
                    sea_mesh_frag: None,
                    spirit_ribbon_frag: "torii_sea/spirit_ribbon.frag",
                    spirit_flake_frag: "torii_sea/spirit_flake.frag",
                }
            } else {
                ToriiSeaShaders {
                    torii_frag: "torii_sea/torii_faceted.frag",
                    torii_clip_frag: "torii_sea/torii_faceted_clip.frag",
                    lantern_frag: "torii_sea/lantern.frag",
                    sky_frag: "torii_sea/sky.frag",
                    sea_frag: "torii_sea/sea_faceted.frag",
                    sea_mesh_frag: Some("torii_sea/sea_mesh_faceted.frag"),
                    spirit_ribbon_frag: "torii_sea/spirit_ribbon.frag",
                    spirit_flake_frag: "torii_sea/spirit_flake.frag",
                }
            }
        }
    }
}

// ---- Static Mesh Builders (CCW in NDC under tsProjectWorld's Y-flip) ----

fn push_quad_cw_world(
    verts: &mut Vec<f32>,
    idx: &mut Vec<u16>,
    p0: [f32; 3],
    p1: [f32; 3],
    p2: [f32; 3],
    p3: [f32; 3],
    n: [f32; 3],
) {
    // Under tsProjectWorld, `(right, up, +fwd)` has +Z into the screen and
    // `clipY = -2*qy` flips Y — two reflections cancel, so standard outward
    // CCW (`dot(cross(p1 - p0, p2 - p0), n) > 0`) is CCW in NDC.
    let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let cx = e1[1] * e2[2] - e1[2] * e2[1];
    let cy = e1[2] * e2[0] - e1[0] * e2[2];
    let cz = e1[0] * e2[1] - e1[1] * e2[0];
    let d = cx * n[0] + cy * n[1] + cz * n[2];

    let base = (verts.len() / 6) as u16;
    for p in [p0, p1, p2, p3] {
        verts.extend_from_slice(&[p[0], p[1], p[2], n[0], n[1], n[2]]);
    }
    if d > 0.0 {
        idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    } else {
        idx.extend_from_slice(&[base, base + 2, base + 1, base, base + 3, base + 2]);
    }
}

fn push_tri_cw_world(
    verts: &mut Vec<f32>,
    idx: &mut Vec<u16>,
    p0: [f32; 3],
    p1: [f32; 3],
    p2: [f32; 3],
    n: [f32; 3],
) {
    let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let cx = e1[1] * e2[2] - e1[2] * e2[1];
    let cy = e1[2] * e2[0] - e1[0] * e2[2];
    let cz = e1[0] * e2[1] - e1[1] * e2[0];
    let d = cx * n[0] + cy * n[1] + cz * n[2];

    let base = (verts.len() / 6) as u16;
    for p in [p0, p1, p2] {
        verts.extend_from_slice(&[p[0], p[1], p[2], n[0], n[1], n[2]]);
    }
    if d > 0.0 {
        idx.extend_from_slice(&[base, base + 1, base + 2]);
    } else {
        idx.extend_from_slice(&[base, base + 2, base + 1]);
    }
}

/// Unit cube `[-1, 1]^3` with per-face flat normals, wound CCW in NDC.
fn build_unit_box_mesh() -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::with_capacity(24 * 6);
    let mut idx = Vec::with_capacity(36);
    // +X
    push_quad_cw_world(
        &mut verts,
        &mut idx,
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [1.0, 1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 0.0, 0.0],
    );
    // -X
    push_quad_cw_world(
        &mut verts,
        &mut idx,
        [-1.0, -1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, -1.0],
        [-1.0, 0.0, 0.0],
    );
    // +Y
    push_quad_cw_world(
        &mut verts,
        &mut idx,
        [-1.0, 1.0, -1.0],
        [-1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, 1.0, -1.0],
        [0.0, 1.0, 0.0],
    );
    // -Y
    push_quad_cw_world(
        &mut verts,
        &mut idx,
        [-1.0, -1.0, 1.0],
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, -1.0, 1.0],
        [0.0, -1.0, 0.0],
    );
    // +Z
    push_quad_cw_world(
        &mut verts,
        &mut idx,
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [0.0, 0.0, 1.0],
    );
    // -Z
    push_quad_cw_world(
        &mut verts,
        &mut idx,
        [1.0, -1.0, -1.0],
        [-1.0, -1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [1.0, 1.0, -1.0],
        [0.0, 0.0, -1.0],
    );
    (verts, idx)
}

/// 6 unit-apothem hexagon corners matching `taperedPillar` / `lanternHexHit`
/// face normals `(0, +-1)`, `(+-sqrt(3)/2, +-0.5)`.
const HEX_INV_S3: f32 = 0.577_350_26; // 1 / sqrt(3)
const HEX_S3_2: f32 = 0.866_025_4; // sqrt(3) / 2
const HEX_CORNERS: [[f32; 2]; 6] = [
    [2.0 * HEX_INV_S3, 0.0],
    [HEX_INV_S3, 1.0],
    [-HEX_INV_S3, 1.0],
    [-2.0 * HEX_INV_S3, 0.0],
    [-HEX_INV_S3, -1.0],
    [HEX_INV_S3, -1.0],
];
const HEX_SIDE_NORMALS: [[f32; 2]; 6] = [
    [HEX_S3_2, 0.5],
    [0.0, 1.0],
    [-HEX_S3_2, 0.5],
    [-HEX_S3_2, -0.5],
    [0.0, -1.0],
    [HEX_S3_2, -0.5],
];

/// Unit hex prism for `pillar.vert`: `y in [0, 1]`, `aNormal.y == 0` on sides,
/// `+1` on top cap, `-1` on bottom cap.
fn build_unit_hex_pillar_mesh() -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::with_capacity(60 * 6);
    let mut idx = Vec::with_capacity(72);
    for k in 0..6 {
        let c0 = HEX_CORNERS[k];
        let c1 = HEX_CORNERS[(k + 1) % 6];
        let sn = HEX_SIDE_NORMALS[k];
        push_quad_cw_world(
            &mut verts,
            &mut idx,
            [c0[0], 0.0, c0[1]],
            [c1[0], 0.0, c1[1]],
            [c1[0], 1.0, c1[1]],
            [c0[0], 1.0, c0[1]],
            [sn[0], 0.0, sn[1]],
        );
        // Top cap (+Y)
        push_tri_cw_world(
            &mut verts,
            &mut idx,
            [0.0, 1.0, 0.0],
            [c0[0], 1.0, c0[1]],
            [c1[0], 1.0, c1[1]],
            [0.0, 1.0, 0.0],
        );
        // Bottom cap (-Y)
        push_tri_cw_world(
            &mut verts,
            &mut idx,
            [0.0, 0.0, 0.0],
            [c1[0], 0.0, c1[1]],
            [c0[0], 0.0, c0[1]],
            [0.0, -1.0, 0.0],
        );
    }
    (verts, idx)
}

/// Exact hex lantern prism matching `lanternHexHit`: apothem `0.22`, `y in [-0.32, +0.32]`.
fn build_unit_hex_lantern_mesh() -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::with_capacity(60 * 6);
    let mut idx = Vec::with_capacity(72);
    let r = 0.22_f32;
    let hy = 0.32_f32;
    for k in 0..6 {
        let c0 = [HEX_CORNERS[k][0] * r, HEX_CORNERS[k][1] * r];
        let c1 = [
            HEX_CORNERS[(k + 1) % 6][0] * r,
            HEX_CORNERS[(k + 1) % 6][1] * r,
        ];
        let sn = HEX_SIDE_NORMALS[k];
        push_quad_cw_world(
            &mut verts,
            &mut idx,
            [c0[0], -hy, c0[1]],
            [c1[0], -hy, c1[1]],
            [c1[0], hy, c1[1]],
            [c0[0], hy, c0[1]],
            [sn[0], 0.0, sn[1]],
        );
        push_tri_cw_world(
            &mut verts,
            &mut idx,
            [0.0, hy, 0.0],
            [c0[0], hy, c0[1]],
            [c1[0], hy, c1[1]],
            [0.0, 1.0, 0.0],
        );
        push_tri_cw_world(
            &mut verts,
            &mut idx,
            [0.0, -hy, 0.0],
            [c1[0], -hy, c1[1]],
            [c0[0], -hy, c0[1]],
            [0.0, -1.0, 0.0],
        );
    }
    (verts, idx)
}

fn build_unit_quad_01_mesh() -> (Vec<f32>, Vec<u16>) {
    let verts = vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
    let idx = vec![0, 1, 2, 0, 2, 3];
    (verts, idx)
}

fn build_unit_quad_sym_mesh() -> (Vec<f32>, Vec<u16>) {
    let verts = vec![-1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0];
    let idx = vec![0, 1, 2, 0, 2, 3];
    (verts, idx)
}

/// 5-vertex triangle fan (`3` triangles) indexing `HorizonPolyInstance` corners `0..=4`.
fn build_horizon_poly_mesh() -> (Vec<f32>, Vec<u16>) {
    let verts = vec![0.0, 0.0, 1.0, 0.0, 2.0, 0.0, 3.0, 0.0, 4.0, 0.0];
    let idx = vec![0, 1, 2, 0, 2, 3, 0, 3, 4];
    (verts, idx)
}

/// 6-vertex (2 non-shared triangles) instanced equilateral-triangle lattice cell
/// for `sea_mesh.vert` so each triangle gets an exact provoking flat normal.
fn build_unit_sea_cell_mesh() -> (Vec<f32>, Vec<u16>) {
    let verts = vec![0.0, 0.0, 1.0, 0.0, 2.0, 0.0, 3.0, 0.0, 4.0, 0.0, 5.0, 0.0];
    let idx = vec![0, 1, 2, 3, 4, 5];
    (verts, idx)
}

fn clip_ndc_halfspace(a: f32, b: f32, c: f32, keep_positive: bool) -> Option<HorizonPolyInstance> {
    let quad = [[-1.0_f32, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    let eval = |p: [f32; 2]| -> f32 {
        let v = a * p[0] + b * p[1] + c;
        if keep_positive { v } else { -v }
    };
    let mut out = [[0.0_f32; 2]; 5];
    let mut len = 0usize;
    for i in 0..4 {
        let p0 = quad[i];
        let p1 = quad[(i + 1) % 4];
        let d0 = eval(p0);
        let d1 = eval(p1);
        let in0 = d0 >= 0.0;
        let in1 = d1 >= 0.0;
        if in0 && len < 5 {
            out[len] = p0;
            len += 1;
        }
        if in0 != in1 && len < 5 {
            // Compute intersection in canonical edge order so Sky and Sea share
            // bit-identical horizon endpoints with zero cracks or overdraw.
            let (e0, e1, v0, v1) = if i < (i + 1) % 4 {
                (p0, p1, a * p0[0] + b * p0[1] + c, a * p1[0] + b * p1[1] + c)
            } else {
                (p1, p0, a * p1[0] + b * p1[1] + c, a * p0[0] + b * p0[1] + c)
            };
            let denom = v0 - v1;
            let t = if denom.abs() > 1e-12 {
                (v0 / denom).clamp(0.0, 1.0)
            } else {
                0.5
            };
            out[len] = [e0[0] + (e1[0] - e0[0]) * t, e0[1] + (e1[1] - e0[1]) * t];
            len += 1;
        }
    }
    if len < 3 {
        return None;
    }
    let last = out[len - 1];
    while len < 5 {
        out[len] = last;
        len += 1;
    }
    Some(HorizonPolyInstance {
        v01: [out[0][0], out[0][1], out[1][0], out[1][1]],
        v23: [out[2][0], out[2][1], out[3][0], out[3][1]],
        v4: [out[4][0], out[4][1], 0.0, 0.0],
    })
}

/// Splits the fullscreen NDC square `[-1, 1]^2` along the exact `d.y = -1e-4`
/// horizon line into watertight, non-overlapping Sky (`d.y >= -1e-4`) and
/// Sea (`d.y <= -1e-4`) convex polygons.
fn clip_horizon_polygons(
    state: &[f32],
    out_w: u32,
    out_h: u32,
) -> (Option<HorizonPolyInstance>, Option<HorizonPolyInstance>) {
    let head0 = read_v4(state, 0);
    let head1 = read_v4(state, 4);
    let fl = (head1[0] * head1[0] + head1[1] * head1[1] + head1[2] * head1[2])
        .sqrt()
        .max(1e-6);
    let fwd_x = head1[0] / fl;
    let fwd_y = head1[1] / fl;
    let fwd_z = head1[2] / fl;
    let up_y = (fwd_x * fwd_x + fwd_z * fwd_z).sqrt();
    let lens = head1[3].max(0.05);
    let roll = head0[3];
    let aspect = out_w as f32 / (out_h.max(1) as f32);
    let scale = up_y * lens * 0.8;
    let a = scale * 0.5 * roll.sin() * aspect;
    let b = -scale * 0.5 * roll.cos();
    let c = fwd_y + 1e-4;
    (
        clip_ndc_halfspace(a, b, c, true),
        clip_ndc_halfspace(a, b, c, false),
    )
}

// ---- Math Helpers (1:1 with torii_sea_body.glsl) ----

#[inline]
fn ts_hash(x: f32, y: f32) -> f32 {
    let mut p3 = [
        (x * 0.1031).fract(),
        (y * 0.1031).fract(),
        (x * 0.1031).fract(),
    ];
    for v in &mut p3 {
        if *v < 0.0 {
            *v += 1.0;
        }
    }
    let d = p3[0] * (p3[1] + 33.33) + p3[1] * (p3[2] + 33.33) + p3[2] * (p3[0] + 33.33);
    p3[0] += d;
    p3[1] += d;
    p3[2] += d;
    let r = ((p3[0] + p3[1]) * p3[2]).fract();
    if r < 0.0 { r + 1.0 } else { r }
}

#[inline]
fn path_x(z: f32, w: f32) -> f32 {
    w * (7.0 * (z * 0.011).sin() + 3.5 * (z * 0.027 + 1.3).sin() + 1.2 * (z * 0.061 + 0.4).sin())
}

#[inline]
fn path_dx(z: f32, w: f32) -> f32 {
    w * (7.0 * 0.011 * (z * 0.011).cos()
        + 3.5 * 0.027 * (z * 0.027 + 1.3).cos()
        + 1.2 * 0.061 * (z * 0.061 + 0.4).cos())
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn ts_broad(px: f32, pz: f32) -> f32 {
    0.75 * (px * 1.7 + pz * 0.6 + 0.8 * (px * -0.5 + pz * 1.3 + 1.1).sin()).sin()
        * (px * 0.4 + pz * -1.5 + 2.3).sin()
}

#[inline]
fn crest(t: f32) -> f32 {
    let s = (0.5 + 0.5 * t.sin()).max(0.0);
    2.0 * (s * s * s.sqrt()) - 0.7
}

#[inline]
fn sea_h(x: f32, z: f32, sea_gen: f32, sea_amp: f32) -> f32 {
    let g = sea_gen;
    let sets = 0.3
        + (SWELL_MAX - 0.3)
            * smoothstep(
                -0.4,
                0.4,
                ts_broad(x / 85.0 + g * 0.05, z / 85.0 + g * 0.02),
            );
    let a = sea_amp * sets;
    let bend = 2.2 * ts_broad(x / 55.0 + 3.1, z / 55.0 + 7.7);
    let mut h = 0.0;
    h += a * 0.6 * crest((x * 0.95 + z * 0.31) * 0.16 - g * 0.9 + bend);
    h += a * 0.3 * crest((x * 0.6 - z * 0.8) * 0.29 - g * 1.4 + 2.0 + 0.6 * bend);
    h += a * 0.12 * ((x * 0.2 + z * 0.98) * 0.5 - g * 1.9 + 4.0).sin();
    h
}

#[inline]
#[allow(clippy::approx_constant)]
fn corner_h(vx: f32, vz: f32, sea_gen: f32, sea_amp: f32, facet_rough: f32) -> f32 {
    let g = sea_gen;
    let cycle = (g * 0.8 + ts_hash(vx * 0.517 + 3.0, vz * 0.517 + 3.0) * 6.2832).cos();
    let chop = 0.4
        + (ROUGH_MAX - 0.4)
            * smoothstep(-0.35, 0.35, ts_broad(vx / 37.0 + 9.0, vz / 37.0 + g * 0.04));
    let rough = (ts_hash(vx * 0.731, vz * 0.731) - 0.5 + 0.35 * cycle)
        * facet_rough
        * chop
        * (0.6 + 0.4 * sea_amp.min(2.0));
    sea_h(vx, vz, sea_gen, sea_amp) + rough
}

#[inline]
fn grid_uv(x: f32, z: f32, s: f32) -> (f32, f32) {
    let v = z / (s * ROOT3_HALF);
    (x / s - 0.5 * v, v)
}

#[inline]
fn corner_at(ku: f32, kv: f32, s: f32) -> (f32, f32) {
    (s * (ku + 0.5 * kv), s * kv * ROOT3_HALF)
}

/// Builds the world-locked, frustum-culled equilateral-triangle heightfield
/// cells for Pass 1d (`!marks`), covering all pixels where `far < 1.0` with
/// generous margin so the mesh seamlessly hands off to the Far-Sea fallback.
fn build_faceted_sea_mesh(
    state: &[f32],
    params: &[f32],
    out_w: u32,
    out_h: u32,
    meshes: &mut ToriiSeaMeshes,
) {
    meshes.sea_cells_upload.clear();

    let facet_size = params[67].max(0.25);
    let facet_rough = params[68];
    let head0 = read_v4(state, 0);
    let head1 = read_v4(state, 4);
    let head2 = read_v4(state, 8);
    let head3 = read_v4(state, 12);

    let cam = [head0[0], head0[1], head0[2]];
    let roll = head0[3];
    let fl = (head1[0] * head1[0] + head1[1] * head1[1] + head1[2] * head1[2])
        .sqrt()
        .max(1e-6);
    let fwd = [head1[0] / fl, head1[1] / fl, head1[2] / fl];
    let rx = fwd[2];
    let rz = -fwd[0];
    let rl = (rx * rx + rz * rz).sqrt().max(1e-6);
    let right = [rx / rl, 0.0, rz / rl];
    let up = [
        fwd[1] * right[2] - fwd[2] * right[1],
        fwd[2] * right[0] - fwd[0] * right[2],
        fwd[0] * right[1] - fwd[1] * right[0],
    ];

    let lens = head1[3].max(0.05);
    let sea_gen = head2[3];
    let sea_amp = head3[3];
    let aspect = out_w as f32 / (out_h.max(1) as f32);
    let pixel = lens * 0.8 / (out_h.max(1) as f32);

    let max_h = sea_amp.abs() * 1.3 * SWELL_MAX + facet_rough.abs() * 1.2 * ROUGH_MAX + 0.05;
    let cam_above = (cam[1] + max_h).max(1.5);
    // `far >= 1.0` when `across = dist * pixel / (-d.y) >= 0.35 * facet_size`.
    // Add 35% safety margin + 2 cells so the mesh edge is strictly inside `far == 1.0`.
    let dist_far = (0.35 * facet_size * cam_above / pixel.max(1e-6)).sqrt();
    let max_dist = (dist_far * 1.35 + facet_size * 2.5).clamp(facet_size * 10.0, 260.0);

    let cr = roll.cos().abs();
    let sr = roll.sin().abs();
    let tan_x = 0.5 * (aspect * cr + sr) * lens * 0.8;
    let tan_y = 0.5 * (aspect * sr + cr) * lens * 0.8;

    // Conservative XZ bounding box of the camera frustum up to `max_dist`.
    let mut min_x = cam[0];
    let mut max_x = cam[0];
    let mut min_z = cam[2];
    let mut max_z = cam[2];
    for sx in [-1.0_f32, 1.0] {
        for sy in [-1.0_f32, 1.0] {
            let dx = fwd[0] + right[0] * (sx * tan_x) + up[0] * (sy * tan_y);
            let dz = fwd[2] + right[2] * (sx * tan_x) + up[2] * (sy * tan_y);
            let px = cam[0] + dx * max_dist;
            let pz = cam[2] + dz * max_dist;
            min_x = min_x.min(px);
            max_x = max_x.max(px);
            min_z = min_z.min(pz);
            max_z = max_z.max(pz);
        }
    }
    let pad = facet_size * 2.0 + max_h;
    min_x -= pad;
    max_x += pad;
    min_z -= pad;
    max_z += pad;

    // Convert XZ AABB corners to integer-snapped lattice `(u, v)` bounds.
    let mut u_min_f = f32::INFINITY;
    let mut u_max_f = f32::NEG_INFINITY;
    let mut v_min_f = f32::INFINITY;
    let mut v_max_f = f32::NEG_INFINITY;
    for &(x, z) in &[
        (min_x, min_z),
        (max_x, min_z),
        (min_x, max_z),
        (max_x, max_z),
    ] {
        let (u, v) = grid_uv(x, z, facet_size);
        u_min_f = u_min_f.min(u);
        u_max_f = u_max_f.max(u);
        v_min_f = v_min_f.min(v);
        v_max_f = v_max_f.max(v);
    }

    let u_min = u_min_f.floor() as i32;
    let u_max = u_max_f.ceil() as i32;
    let v_min = v_min_f.floor() as i32;
    let v_max = v_max_f.ceil() as i32;

    let cell_w = (u_max - u_min).clamp(0, 192) as usize;
    let cell_h = (v_max - v_min).clamp(0, 192) as usize;
    if cell_w == 0 || cell_h == 0 {
        return;
    }

    let vert_w = cell_w + 1;
    let vert_h = cell_h + 1;
    let vert_count = vert_w * vert_h;
    meshes.sea_vert_mask.clear();
    meshes.sea_vert_mask.resize(vert_count, 0);
    meshes.sea_heights.resize(vert_count, 0.0);
    meshes.sea_cell_coords.clear();

    // Cell center offset from `c00` is `(0.75 * s, 0, 0.433 * s)` with radius `<= 0.9 * s + max_h`.
    let cell_r = facet_size * 1.15 + max_h;
    let cx_off = 0.75 * facet_size;
    let cz_off = 0.5 * ROOT3_HALF * facet_size;

    for dv in 0..cell_h {
        let kv = (v_min + dv as i32) as f32;
        for du in 0..cell_w {
            let ku = (u_min + du as i32) as f32;
            let (x00, z00) = corner_at(ku, kv, facet_size);
            let rx = (x00 + cx_off) - cam[0];
            let ry = -cam[1];
            let rz = (z00 + cz_off) - cam[2];

            let z_cam = rx * fwd[0] + ry * fwd[1] + rz * fwd[2];
            if z_cam + cell_r < 0.05 || z_cam - cell_r > max_dist {
                continue;
            }
            let z_pos = z_cam.max(0.05);
            let x_cam = rx * right[0] + rz * right[2];
            if x_cam.abs() > z_pos * tan_x + cell_r {
                continue;
            }
            let y_cam = rx * up[0] + ry * up[1] + rz * up[2];
            if y_cam.abs() > z_pos * tan_y + cell_r {
                continue;
            }

            let idx00 = dv * vert_w + du;
            meshes.sea_vert_mask[idx00] = 1;
            meshes.sea_vert_mask[idx00 + 1] = 1;
            meshes.sea_vert_mask[idx00 + vert_w] = 1;
            meshes.sea_vert_mask[idx00 + vert_w + 1] = 1;
            meshes.sea_cell_coords.push((du, dv));
        }
    }

    // Evaluate `corner_h` once per unique marked lattice vertex.
    for dv in 0..vert_h {
        let kv = (v_min + dv as i32) as f32;
        let row_off = dv * vert_w;
        for du in 0..vert_w {
            let idx = row_off + du;
            if meshes.sea_vert_mask[idx] != 0 {
                let ku = (u_min + du as i32) as f32;
                let (vx, vz) = corner_at(ku, kv, facet_size);
                meshes.sea_heights[idx] = corner_h(vx, vz, sea_gen, sea_amp, facet_rough);
            }
        }
    }

    for &(du, dv) in &meshes.sea_cell_coords {
        let ku = (u_min + du as i32) as f32;
        let kv = (v_min + dv as i32) as f32;
        let (x00, z00) = corner_at(ku, kv, facet_size);
        let idx00 = dv * vert_w + du;
        meshes.sea_cells_upload.push(SeaCellInstance {
            cell_xz_s: [x00, z00, facet_size, 0.0],
            heights: [
                meshes.sea_heights[idx00],
                meshes.sea_heights[idx00 + 1],
                meshes.sea_heights[idx00 + vert_w],
                meshes.sea_heights[idx00 + vert_w + 1],
            ],
        });
    }
}

/// Computes the exact world-space pillar circles `(cx, cz, r, 0)` for gate row
/// `i`, matching `pillarGap()` 1:1.
fn pillar_circles_for_row(i: f32, params: &[f32]) -> ([f32; 24], usize) {
    let through = params[41];
    let spacing = params[46];
    let winding = params[47];
    let jitter = params[51];
    let line_crooked = params[53];
    let missing = params[54];
    let scatter = params[55];
    let sunk_p = params[56];
    let stray_reach = params[57];
    let strays = params[58];
    let grand_every = params[59];

    let mut out = [0.0_f32; 24];
    let mut count = 0usize;

    for wi in 0..3 {
        let (gx, gz, gsize, gbase, glean, gturn, here) = if wi == 0 {
            let mut gsize = 0.85 + (1.5 - 0.85) * ts_hash(i, 6.6).max(0.0).powf(1.3);
            let gz = (i + (ts_hash(i, 33.1) - 0.5) * jitter) * spacing;
            let mut gx = path_x(gz, winding) + (ts_hash(i, 2.2) - 0.5) * 2.0 * scatter;
            let mut gbase =
                (-(0.3 + (1.8 - 0.3) * ts_hash(i, 1.3))).max(through + 1.0 - 4.28 * gsize);
            let mut glean = (ts_hash(i, 4.8) - 0.5) * 0.04;
            let mut gturn = 0.0_f32;
            if ts_hash(i, 21.3) < line_crooked {
                glean = (ts_hash(i, 22.1) - 0.5) * 0.36;
                gturn = (ts_hash(i, 23.4) - 0.5) * 0.6;
            }
            let grand = grand_every > 0.5 && (i - grand_every * (i / grand_every).floor()) < 0.5;
            if grand {
                gsize = 1.8;
                gbase = -0.6;
                gx = path_x(gz, winding);
                glean = 0.0;
                gturn = 0.0;
            }
            let here = ts_hash(i, 5.3) > missing || grand;
            (gx, gz, gsize, gbase, glean, gturn, here)
        } else {
            let j = 2.0 * i + (wi as f32) - 1.0;
            let ii = (j * 0.5).floor();
            let side = if j - 2.0 * ii > 0.5 {
                1.0_f32
            } else {
                -1.0_f32
            };
            let cluster = smoothstep(
                -0.3,
                0.3,
                (ii * 0.23 + side * 2.1).sin() * (ii * 0.087 + side * 0.7 + 1.0).sin(),
            );
            let here = ts_hash(j, 15.3) < strays * (0.15 + (1.4 - 0.15) * cluster);
            if here {
                let gsize = 0.6 + (1.6 - 0.6) * ts_hash(j, 16.6);
                let gz = (ii + ts_hash(j, 12.7) - 0.5) * spacing;
                let r_dist = ts_hash(j, 12.2).max(0.0);
                let gx = path_x(gz, winding)
                    + side * (11.0 + 3.2 * gsize + stray_reach * (r_dist * r_dist.sqrt()));
                let gbase = if ts_hash(j, 19.4) < sunk_p {
                    -(0.3 + (0.65 - 0.3) * ts_hash(j, 11.3)) * 5.6 * gsize
                } else {
                    -(0.2 + (1.8 - 0.2) * ts_hash(j, 11.3))
                };
                let mut glean = (ts_hash(j, 14.8) - 0.5) * 0.6;
                if ts_hash(j, 14.1) < 0.15 {
                    let sgn = if glean > 0.0 {
                        1.0
                    } else if glean < 0.0 {
                        -1.0
                    } else {
                        0.0
                    };
                    glean = sgn * (0.4 + (0.7 - 0.4) * ts_hash(j, 14.3));
                }
                let gturn = (ts_hash(j, 26.1) - 0.5) * 3.2;
                (gx, gz, gsize, gbase, glean, gturn, true)
            } else {
                (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, false)
            }
        };

        if !here {
            continue;
        }
        let ya = path_dx(gz, winding).atan2(1.0) + gturn;
        let cya = ya.cos();
        let sya = ya.sin();
        let shift = gbase * glean.tan();
        let r = 0.38 * gsize;
        for k in [-1.0_f32, 1.0] {
            let px = 2.0 * k * gsize - shift;
            // Exact inverse of `qx = rel.x*cya - rel.y*sya`, `qz = rel.x*sya + rel.y*cya`.
            let cx = gx + px * cya;
            let cz = gz - px * sya;
            let base = count * 4;
            out[base] = cx;
            out[base + 1] = cz;
            out[base + 2] = r;
            out[base + 3] = 0.0;
            count += 1;
        }
    }

    (out, count)
}

/// Refreshes the cached `6 x 128` RGBA32F pillar circle table when camera row
/// window or gate layout parameters change. Returns `(uPillarGrid, dirty)`.
fn update_pillar_table(
    state: &[f32],
    params: &[f32],
    meshes: &mut ToriiSeaMeshes,
) -> ([f32; 4], bool) {
    let spacing = params[46].max(1e-4);
    let cam_z = state.get(2).copied().unwrap_or(0.0);
    let fwd_z = state.get(6).copied().unwrap_or(1.0);
    let cam_row = (cam_z / spacing).floor() as i32;
    let raw_min = if fwd_z >= 0.0 {
        cam_row - 12
    } else {
        cam_row - (PILLAR_TEX_ROWS as i32 - 12)
    };
    let i_min = raw_min.div_euclid(8) * 8;

    let key = PillarTableKey {
        i_min,
        params_bits: [
            params[41].to_bits(),
            params[46].to_bits(),
            params[47].to_bits(),
            params[51].to_bits(),
            params[53].to_bits(),
            params[54].to_bits(),
            params[55].to_bits(),
            params[56].to_bits(),
            params[57].to_bits(),
            params[58].to_bits(),
            params[59].to_bits(),
        ],
    };

    let grid = [spacing, i_min as f32, PILLAR_TEX_ROWS as f32, 0.0];
    if meshes.pillar_table_key == Some(key) {
        return (grid, false);
    }

    let row_stride = (PILLAR_TEX_WIDTH * 4) as usize;
    for r in 0..(PILLAR_TEX_ROWS as usize) {
        let i = (i_min + r as i32) as f32;
        let (circles, _) = pillar_circles_for_row(i, params);
        let dst = r * row_stride;
        meshes.pillar_tex_floats[dst..dst + row_stride].copy_from_slice(&circles);
    }
    meshes.pillar_table_key = Some(key);
    (grid, true)
}

#[inline]
fn read_v4(state: &[f32], off: usize) -> [f32; 4] {
    [
        state.get(off).copied().unwrap_or(0.0),
        state.get(off + 1).copied().unwrap_or(0.0),
        state.get(off + 2).copied().unwrap_or(0.0),
        state.get(off + 3).copied().unwrap_or(0.0),
    ]
}

/// 3x4 affine transform `p_world = M * p_local + t` stored as 3 rows.
#[derive(Clone, Copy)]
struct Affine3 {
    r0: [f32; 4],
    r1: [f32; 4],
    r2: [f32; 4],
}

impl Affine3 {
    /// Gate local `ro` -> world space:
    /// `u = (ro.x*cla + ro.y*sla, -ro.x*sla + ro.y*cla, ro.z)`
    /// `w = (u.x*cya + u.z*sya, u.y, -u.x*sya + u.z*cya) * size + (gx, gbase, gz)`
    #[allow(clippy::too_many_arguments)]
    fn gate_to_world(
        gx: f32,
        gbase: f32,
        gz: f32,
        size: f32,
        cya: f32,
        sya: f32,
        cla: f32,
        sla: f32,
    ) -> Self {
        Self {
            r0: [cya * cla * size, cya * sla * size, sya * size, gx],
            r1: [-sla * size, cla * size, 0.0, gbase],
            r2: [-sya * cla * size, -sya * sla * size, cya * size, gz],
        }
    }

    fn mul(&self, rhs: &Self) -> Self {
        let dot_row = |a: [f32; 4], col: usize| -> f32 {
            a[0] * rhs.r0[col] + a[1] * rhs.r1[col] + a[2] * rhs.r2[col]
        };
        Self {
            r0: [
                dot_row(self.r0, 0),
                dot_row(self.r0, 1),
                dot_row(self.r0, 2),
                dot_row(self.r0, 3) + self.r0[3],
            ],
            r1: [
                dot_row(self.r1, 0),
                dot_row(self.r1, 1),
                dot_row(self.r1, 2),
                dot_row(self.r1, 3) + self.r1[3],
            ],
            r2: [
                dot_row(self.r2, 0),
                dot_row(self.r2, 1),
                dot_row(self.r2, 2),
                dot_row(self.r2, 3) + self.r2[3],
            ],
        }
    }

    fn box_y_bounds(&self) -> (f32, f32) {
        let cy = self.r1[3];
        let ey = self.r1[0].abs() + self.r1[1].abs() + self.r1[2].abs();
        (cy - ey, cy + ey)
    }

    fn world_center(&self) -> [f32; 3] {
        [self.r0[3], self.r1[3], self.r2[3]]
    }
}

/// Local box `c + R_z(-a) * (hs * aPos)` matching `tippedBox(ro, rd, c, hs, a)`
/// where `ro2 = R_z(+a) * (ro - c)` so `ro = c + R_z(-a) * ro2`.
fn tipped_box_local(c: [f32; 3], hs: [f32; 3], a: f32) -> Affine3 {
    let ca = a.cos();
    let sa = a.sin();
    Affine3 {
        r0: [ca * hs[0], -sa * hs[1], 0.0, c[0]],
        r1: [sa * hs[0], ca * hs[1], 0.0, c[1]],
        r2: [0.0, 0.0, hs[2], c[2]],
    }
}

/// Local box matching `lyingBox(ro, rd, c, hs, yaw, tilt)`:
/// `ro = c + R_y(-yaw) * R_z(-tilt) * (hs * aPos)`.
fn lying_box_local(c: [f32; 3], hs: [f32; 3], yaw: f32, tilt: f32) -> Affine3 {
    let cy = yaw.cos();
    let sy = yaw.sin();
    let rot_y = Affine3 {
        r0: [cy, 0.0, sy, c[0]],
        r1: [0.0, 1.0, 0.0, c[1]],
        r2: [-sy, 0.0, cy, c[2]],
    };
    rot_y.mul(&tipped_box_local([0.0, 0.0, 0.0], hs, tilt))
}

/// Askew transform around `(0, 5.86, 0)`:
/// `rk = (ro.x*csk + (ro.y-5.86)*ssk, -ro.x*ssk + (ro.y-5.86)*csk + 5.86, ro.z)`
/// Inverse (`rk -> ro`): `ro = (rk.x*csk - (rk.y-5.86)*ssk, rk.x*ssk + (rk.y-5.86)*csk + 5.86, rk.z)`.
fn askew_to_gate(sk: f32) -> Affine3 {
    let csk = sk.cos();
    let ssk = sk.sin();
    let py = 5.86_f32;
    Affine3 {
        r0: [csk, -ssk, 0.0, py * ssk],
        r1: [ssk, csk, 0.0, py * (1.0 - csk)],
        r2: [0.0, 0.0, 1.0, 0.0],
    }
}

struct GateEmitCtx<'a> {
    cam_pos: [f32; 3],
    cam_fwd: [f32; 3],
    sea_top: f32,
    sea_bot: f32,
    boxes_above: &'a mut Vec<(f32, ToriiBoxInstance)>,
    boxes_clip: &'a mut Vec<(f32, ToriiBoxInstance)>,
    pillars_above: &'a mut Vec<(f32, PillarInstance)>,
    pillars_clip: &'a mut Vec<(f32, PillarInstance)>,
}

impl<'a> GateEmitCtx<'a> {
    fn z_cam(&self, p: [f32; 3]) -> f32 {
        (p[0] - self.cam_pos[0]) * self.cam_fwd[0]
            + (p[1] - self.cam_pos[1]) * self.cam_fwd[1]
            + (p[2] - self.cam_pos[2]) * self.cam_fwd[2]
    }

    #[allow(clippy::too_many_arguments)]
    fn push_box(
        &mut self,
        gate_to_world: &Affine3,
        box_in_gate: &Affine3,
        slot: f32,
        part: f32,
        kind: f32,
        broken: f32,
        g_base: f32,
        unscaled_size: f32,
        cap_enabled: f32,
        g_size: f32,
    ) {
        let world = gate_to_world.mul(box_in_gate);
        let (min_y, max_y) = world.box_y_bounds();
        if max_y < self.sea_bot {
            return;
        }
        let z = self.z_cam(world.world_center());
        let inst = ToriiBoxInstance {
            row0: world.r0,
            row1: world.r1,
            row2: world.r2,
            gate_meta: [slot, part, kind, broken],
            gate_base: [g_base, unscaled_size, cap_enabled, g_size],
            cap_row: box_in_gate.r1,
        };
        if min_y >= self.sea_top {
            self.boxes_above.push((z, inst));
        } else {
            self.boxes_clip.push((z, inst));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_box_split_vertical(
        &mut self,
        gate_to_world: &Affine3,
        cx: f32,
        y0: f32,
        y1: f32,
        hx: f32,
        hz: f32,
        slot: f32,
        part: f32,
        kind: f32,
        broken: f32,
        g_base: f32,
        unscaled_size: f32,
        cap_enabled: f32,
        g_size: f32,
    ) {
        let full = tipped_box_local([cx, 0.5 * (y0 + y1), 0.0], [hx, 0.5 * (y1 - y0), hz], 0.0);
        let world = gate_to_world.mul(&full);
        let (min_y, max_y) = world.box_y_bounds();
        if max_y < self.sea_bot {
            return;
        }
        if min_y >= self.sea_top {
            self.push_box(
                gate_to_world,
                &full,
                slot,
                part,
                kind,
                broken,
                g_base,
                unscaled_size,
                cap_enabled,
                g_size,
            );
            return;
        }
        // Check if we can cleanly split vertically at `y_cut` in gate-local space
        // so the upper portion runs in Pass 1 (zero discard, full Early-Z!).
        let cla = gate_to_world.r1[1] / g_size.max(1e-4);
        let sla = -gate_to_world.r1[0] / g_size.max(1e-4);
        if cla.abs() > 0.35 {
            // World Y = g_base + g_size * (-sla * x + cla * y).
            // Worst-case minimum world Y at local y_cut across x in [cx-hx, cx+hx]:
            // min_world_y = g_base + g_size * (-sla * cx - |sla| * hx + cla * y_cut) >= sea_top
            let y_cut =
                ((self.sea_top - g_base) / g_size.max(1e-4) + sla * cx + sla.abs() * hx) / cla;
            if y_cut > y0 + 0.05 && y_cut < y1 - 0.05 {
                let upper_y0 = y_cut;
                let lower_y1 = (y_cut + 0.005).min(y1);
                let upper = tipped_box_local(
                    [cx, 0.5 * (upper_y0 + y1), 0.0],
                    [hx, 0.5 * (y1 - upper_y0), hz],
                    0.0,
                );
                let lower = tipped_box_local(
                    [cx, 0.5 * (y0 + lower_y1), 0.0],
                    [hx, 0.5 * (lower_y1 - y0), hz],
                    0.0,
                );
                let w_up = gate_to_world.mul(&upper);
                let z_up = self.z_cam(w_up.world_center());
                self.boxes_above.push((
                    z_up,
                    ToriiBoxInstance {
                        row0: w_up.r0,
                        row1: w_up.r1,
                        row2: w_up.r2,
                        gate_meta: [slot, part, kind, broken],
                        gate_base: [g_base, unscaled_size, cap_enabled, g_size],
                        cap_row: upper.r1,
                    },
                ));
                let w_lo = gate_to_world.mul(&lower);
                let z_lo = self.z_cam(w_lo.world_center());
                self.boxes_clip.push((
                    z_lo,
                    ToriiBoxInstance {
                        row0: w_lo.r0,
                        row1: w_lo.r1,
                        row2: w_lo.r2,
                        gate_meta: [slot, part, kind, broken],
                        gate_base: [g_base, unscaled_size, cap_enabled, g_size],
                        cap_row: lower.r1,
                    },
                ));
                return;
            }
        }
        self.push_box(
            gate_to_world,
            &full,
            slot,
            part,
            kind,
            broken,
            g_base,
            unscaled_size,
            cap_enabled,
            g_size,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn push_pillar(
        &mut self,
        gx: f32,
        g_base: f32,
        gz: f32,
        g_size: f32,
        cya: f32,
        sya: f32,
        cla: f32,
        sla: f32,
        cx: f32,
        rb: f32,
        rt: f32,
        y0: f32,
        y1: f32,
        slant: [f32; 2],
        slot: f32,
        part: f32,
        kind: f32,
        broken: f32,
        unscaled_size: f32,
    ) {
        let max_r = rb.max(rt) * 2.0 * HEX_INV_S3;
        let slant_extra = max_r * (slant[0].abs() + slant[1].abs());
        let y_top_hi = y1 + slant_extra;
        let y_top_lo = y1 - slant_extra;
        let min_world_y = g_base + g_size * (cla * y0 - sla * cx - sla.abs() * max_r);
        let max_world_y = g_base + g_size * (cla * y_top_hi - sla * cx + sla.abs() * max_r);
        if max_world_y < self.sea_bot {
            return;
        }
        let mid_y = 0.5 * (y0 + y1);
        let ux = cx * cla + mid_y * sla;
        let uy = -cx * sla + mid_y * cla;
        let z = self.z_cam([
            ux * cya * g_size + gx,
            uy * g_size + g_base,
            -ux * sya * g_size + gz,
        ]);

        if min_world_y >= self.sea_top {
            self.pillars_above.push((
                z,
                PillarInstance {
                    gate_pos_scale: [gx, g_base, gz, g_size],
                    gate_rot: [cya, sya, cla, sla],
                    pillar_shape: [cx, rb, rt, y0],
                    pillar_top: [y1, slant[0], slant[1], y0],
                    gate_meta: [slot, part, kind, broken],
                    gate_extra: [unscaled_size, 0.0, 0.0, 0.0],
                },
            ));
            return;
        }

        if cla > 0.35 {
            let y_cut =
                ((self.sea_top - g_base) / g_size.max(1e-4) + sla * cx + sla.abs() * max_r) / cla;
            if y_cut > y0 + 0.05 && y_cut < y_top_lo - 0.05 {
                // Upper part: [y_cut, exact slanted top] -> Pass 1 (zero discard)
                self.pillars_above.push((
                    z,
                    PillarInstance {
                        gate_pos_scale: [gx, g_base, gz, g_size],
                        gate_rot: [cya, sya, cla, sla],
                        pillar_shape: [cx, rb, rt, y0],
                        pillar_top: [y1, slant[0], slant[1], y_cut],
                        gate_meta: [slot, part, kind, broken],
                        gate_extra: [unscaled_size, 0.0, 0.0, 0.0],
                    },
                ));
                // Lower part: [y0, y_cut + 0.005] -> Pass 3 (waterline clip)
                self.pillars_clip.push((
                    z,
                    PillarInstance {
                        gate_pos_scale: [gx, g_base, gz, g_size],
                        gate_rot: [cya, sya, cla, sla],
                        pillar_shape: [cx, rb, rt, y0],
                        pillar_top: [y1, slant[0], slant[1], y0],
                        gate_meta: [slot, part, kind, broken],
                        gate_extra: [unscaled_size, y_cut + 0.005, 1.0, 0.0],
                    },
                ));
                return;
            }
        }

        self.pillars_clip.push((
            z,
            PillarInstance {
                gate_pos_scale: [gx, g_base, gz, g_size],
                gate_rot: [cya, sya, cla, sla],
                pillar_shape: [cx, rb, rt, y0],
                pillar_top: [y1, slant[0], slant[1], y0],
                gate_meta: [slot, part, kind, broken],
                gate_extra: [unscaled_size, 0.0, 0.0, 0.0],
            },
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_torii_and_lanterns(
    state: &[f32],
    quality: f32,
    low_quality: bool,
    marks: bool,
    lanterns_param: f32,
    lantern_swing: f32,
    wander: f32,
    facet_rough: f32,
    song_time: f32,
    meshes: &mut ToriiSeaMeshes,
) {
    meshes.boxes_above.clear();
    meshes.boxes_clip.clear();
    meshes.pillars_above.clear();
    meshes.pillars_clip.clear();
    meshes.lanterns.clear();

    let count = state
        .get(17)
        .copied()
        .unwrap_or(0.0)
        .round()
        .clamp(0.0, MAX_TORII as f32) as usize;
    if count == 0 {
        return;
    }

    let head0 = read_v4(state, 0);
    let head1 = read_v4(state, 4);
    let head3 = read_v4(state, 12);
    let cam_pos = [head0[0], head0[1], head0[2]];
    let fwd_len = (head1[0] * head1[0] + head1[1] * head1[1] + head1[2] * head1[2])
        .sqrt()
        .max(1e-6);
    let cam_fwd = [head1[0] / fwd_len, head1[1] / fwd_len, head1[2] / fwd_len];
    let lens = head1[3].max(0.05);
    let focal = 1.0 / (lens * 0.8);
    let sea_amp = head3[3];

    let (sea_top, sea_bot) = if marks {
        let hy = sea_amp.abs() * SWELL_MAX * 1.3 + 0.02;
        (hy, -hy)
    } else {
        (
            sea_amp * 1.3 * SWELL_MAX + facet_rough * 1.2 * ROUGH_MAX + 0.02,
            -(sea_amp * 0.76 * SWELL_MAX + facet_rough * 1.2 * ROUGH_MAX) - 0.02,
        )
    };

    let size_scale = if quality < 0.30 {
        1.22
    } else if quality < 0.60 {
        1.10
    } else {
        1.0
    };
    let plain = if quality < 0.75 {
        let t = (quality * 2.0).clamp(0.0, 1.0);
        0.17 + (0.11 - 0.17) * t
    } else {
        0.0
    };

    let mut emit = GateEmitCtx {
        cam_pos,
        cam_fwd,
        sea_top,
        sea_bot,
        boxes_above: &mut meshes.boxes_above,
        boxes_clip: &mut meshes.boxes_clip,
        pillars_above: &mut meshes.pillars_above,
        pillars_clip: &mut meshes.pillars_clip,
    };

    for id in 0..count {
        let a = read_v4(state, STATE_TORII_A_OFF + id * 4);
        let b = read_v4(state, STATE_TORII_B_OFF + id * 4);
        let c = read_v4(state, STATE_TORII_C_OFF + id * 4);

        let kind = a[0];
        let broken = a[1];
        let g_size = a[2];
        let gx = a[3];
        let gz = b[0];
        let g_base = b[1];
        let g_lean = b[2];
        let dist_hint = b[3];
        let g_turn = c[0];
        let g_askew = c[1];
        let mut g_lod = c[2];
        let slot = c[3];

        if g_lod < 0.5 && focal * 7.2 * g_size < plain * (dist_hint + 5.0 * g_size) {
            g_lod = 0.75;
        }
        if low_quality {
            g_lod = g_lod.max(0.75);
        }

        let unscaled_size = g_size / size_scale;
        let cap_enabled = if g_lod < 0.9 { 1.0 } else { 0.0 };
        let i_idx = if slot >= 0.0 { slot } else { -1.0 - slot };

        let ya = path_dx(gz, wander).atan() + g_turn;
        let cya = ya.cos();
        let sya = ya.sin();
        let cla = g_lean.cos();
        let sla = g_lean.sin();
        let g2w = Affine3::gate_to_world(gx, g_base, gz, g_size, cya, sya, cla, sla);

        let side = if ts_hash(i_idx, 31.7) < 0.5 {
            -1.0
        } else {
            1.0
        };
        let mut top_l = 5.6_f32;
        let mut top_r = 5.6_f32;
        let mut cut_l = [0.0_f32, 0.0];
        let mut cut_r = [0.0_f32, 0.0];
        if broken > 2.5 {
            top_l = 1.0 + 3.0 * ts_hash(i_idx, 1.1);
            top_r = 1.0 + 3.0 * ts_hash(i_idx, 2.2);
            cut_l = [
                (ts_hash(i_idx, 3.3) - 0.5) * 1.6,
                (ts_hash(i_idx, 4.4) - 0.5) * 1.6,
            ];
            cut_r = [
                (ts_hash(i_idx, 5.5) - 0.5) * 1.6,
                (ts_hash(i_idx, 6.6) - 0.5) * 1.6,
            ];
        } else if broken > 1.5 {
            let low = 2.8 + 1.6 * ts_hash(i_idx, 7.7);
            let cut = [
                (ts_hash(i_idx, 8.8) - 0.5) * 1.4,
                (ts_hash(i_idx, 9.9) - 0.5) * 1.4,
            ];
            if side > 0.0 {
                top_r = low;
                cut_r = cut;
            } else {
                top_l = low;
                cut_l = cut;
            }
        }

        if g_lod > 0.5 {
            // Plain box gate (T0/T1 and distant T2/T3 gates)
            for (cx, tp) in [(-2.0_f32, top_l), (2.0_f32, top_r)] {
                emit.push_box_split_vertical(
                    &g2w,
                    cx,
                    -3.0,
                    tp,
                    0.27,
                    0.27,
                    slot,
                    0.0,
                    kind,
                    broken,
                    g_base,
                    unscaled_size,
                    cap_enabled,
                    g_size,
                );
            }
            if broken < 1.5 {
                let nuki = tipped_box_local([0.0, 4.45, 0.0], [2.75, 0.17, 0.11], 0.0);
                emit.push_box(
                    &g2w,
                    &nuki,
                    slot,
                    1.0,
                    kind,
                    broken,
                    g_base,
                    unscaled_size,
                    cap_enabled,
                    g_size,
                );
                let kasagi = tipped_box_local([0.0, 5.75, 0.0], [3.3, 0.3, 0.3], 0.0);
                emit.push_box(
                    &g2w,
                    &kasagi,
                    slot,
                    1.0,
                    kind,
                    broken,
                    g_base,
                    unscaled_size,
                    cap_enabled,
                    g_size,
                );
            }
        } else {
            // Detailed gate (T2/T3 near gates): tapered hex pillars + stone bases + detailed beams
            for (cx, tp, cut) in [(-2.0_f32, top_l, cut_l), (2.0_f32, top_r, cut_r)] {
                // Pillar (part 0.0)
                emit.push_pillar(
                    gx,
                    g_base,
                    gz,
                    g_size,
                    cya,
                    sya,
                    cla,
                    sla,
                    cx,
                    0.29,
                    0.23,
                    -3.0,
                    tp,
                    cut,
                    slot,
                    0.0,
                    kind,
                    broken,
                    unscaled_size,
                );
                // Stone base (part 3.0)
                emit.push_pillar(
                    gx,
                    g_base,
                    gz,
                    g_size,
                    cya,
                    sya,
                    cla,
                    sla,
                    cx,
                    0.5,
                    0.36,
                    -3.0,
                    0.45,
                    [0.0, 0.0],
                    slot,
                    3.0,
                    kind,
                    broken,
                    unscaled_size,
                );
            }

            if broken < 1.5 {
                let nuki = tipped_box_local([0.0, 4.45, 0.0], [2.75, 0.17, 0.11], 0.0);
                emit.push_box(
                    &g2w,
                    &nuki,
                    slot,
                    1.0,
                    kind,
                    broken,
                    g_base,
                    unscaled_size,
                    cap_enabled,
                    g_size,
                );
            } else if broken < 2.5 {
                let a_tip = 0.5_f32;
                let nuki = tipped_box_local(
                    [
                        -side * 2.0 + side * 2.3 * a_tip.cos(),
                        4.45 - 2.3 * a_tip.sin(),
                        0.0,
                    ],
                    [2.3, 0.17, 0.11],
                    -side * a_tip,
                );
                emit.push_box(
                    &g2w,
                    &nuki,
                    slot,
                    1.0,
                    kind,
                    broken,
                    g_base,
                    unscaled_size,
                    cap_enabled,
                    g_size,
                );
            }

            if broken < 1.5 {
                if broken > 0.5 {
                    let b0 = tipped_box_local([side * 1.45, 5.5, 0.0], [1.5, 0.13, 0.17], 0.0);
                    let b1 = tipped_box_local([side * 0.55, 5.86, 0.0], [0.55, 0.2, 0.3], 0.0);
                    let b2 =
                        tipped_box_local([1.83 * side, 5.9, 0.0], [0.76, 0.2, 0.3], 0.06 * side);
                    let b3 =
                        tipped_box_local([2.95 * side, 6.04, 0.0], [0.42, 0.21, 0.31], 0.2 * side);
                    let b4 = tipped_box_local(
                        [-side * 0.3, 5.55, 0.02],
                        [0.34, 0.18, 0.27],
                        side * 0.95,
                    );
                    for bx in [b0, b1, b2, b3, b4] {
                        emit.push_box(
                            &g2w,
                            &bx,
                            slot,
                            1.0,
                            kind,
                            broken,
                            g_base,
                            unscaled_size,
                            cap_enabled,
                            g_size,
                        );
                    }
                } else {
                    let shimaki = tipped_box_local([0.0, 5.5, 0.0], [2.95, 0.13, 0.17], 0.0);
                    let gakuzuka = tipped_box_local([0.0, 4.98, 0.0], [0.16, 0.38, 0.08], 0.0);
                    for bx in [shimaki, gakuzuka] {
                        emit.push_box(
                            &g2w,
                            &bx,
                            slot,
                            1.0,
                            kind,
                            broken,
                            g_base,
                            unscaled_size,
                            cap_enabled,
                            g_size,
                        );
                    }
                    let askew = askew_to_gate(g_askew);
                    let k_center =
                        askew.mul(&tipped_box_local([0.0, 5.86, 0.0], [1.1, 0.2, 0.3], 0.0));
                    emit.push_box(
                        &g2w,
                        &k_center,
                        slot,
                        1.0,
                        kind,
                        broken,
                        g_base,
                        unscaled_size,
                        cap_enabled,
                        g_size,
                    );
                    for k in [-1.0_f32, 1.0] {
                        let wing1 = askew.mul(&tipped_box_local(
                            [1.83 * k, 5.9, 0.0],
                            [0.76, 0.2, 0.3],
                            0.06 * k,
                        ));
                        let wing2 = askew.mul(&tipped_box_local(
                            [2.95 * k, 6.04, 0.0],
                            [0.42, 0.21, 0.31],
                            0.2 * k,
                        ));
                        for bx in [wing1, wing2] {
                            emit.push_box(
                                &g2w,
                                &bx,
                                slot,
                                1.0,
                                kind,
                                broken,
                                g_base,
                                unscaled_size,
                                cap_enabled,
                                g_size,
                            );
                        }
                    }
                }
            }

            if broken > 1.5 {
                let water = -g_base / g_size.max(1e-4);
                let h1 = ts_hash(i_idx, 41.3);
                let h2 = ts_hash(i_idx, 42.9);
                let zs = if h2 < 0.5 { -1.0 } else { 1.0 };
                let lb0 = lying_box_local(
                    [side * (0.8 + 0.8 * h1), water + 0.04, zs * (1.6 + 0.8 * h2)],
                    [2.2, 0.2, 0.3],
                    (h1 - 0.5) * 1.4,
                    (h2 - 0.5) * 0.35,
                );
                emit.push_box(
                    &g2w,
                    &lb0,
                    slot,
                    1.0,
                    kind,
                    broken,
                    g_base,
                    unscaled_size,
                    cap_enabled,
                    g_size,
                );
                if broken > 2.5 {
                    let lb1 = lying_box_local(
                        [-side * (0.6 + h2), water + 0.02, -zs * (1.4 + 0.9 * h1)],
                        [2.0, 0.17, 0.11],
                        (h2 - 0.5) * 2.0,
                        (h1 - 0.5) * 0.3,
                    );
                    emit.push_box(
                        &g2w,
                        &lb1,
                        slot,
                        1.0,
                        kind,
                        broken,
                        g_base,
                        unscaled_size,
                        cap_enabled,
                        g_size,
                    );
                }
            }
        }

        // Hanging lanterns (independent of g_lod promotion; uses original c.z < 0.9)
        if lanterns_param > 0.0 && slot >= 0.0 && c[2] < 0.9 && broken < 0.5 {
            let askew = askew_to_gate(g_askew);
            let g2w_askew = g2w.mul(&askew);
            for kk in [-1.0_f32, 1.0] {
                let sw = lantern_swing
                    * (song_time * (0.5 + 0.25 * ts_hash(slot, kk + 3.0)) + slot * 1.3 + kk * 0.9)
                        .sin();
                let cs = sw.cos();
                let sn = sw.sin();
                // q = R_x(-sw) * (p_lan + (0, -0.71, 0)) + (3.1*kk, 5.66, 0)
                let lan_local = Affine3 {
                    r0: [1.0, 0.0, 0.0, 3.1 * kk],
                    r1: [0.0, cs, -sn, 5.66 - 0.71 * cs],
                    r2: [0.0, sn, cs, -0.71 * sn],
                };
                let world = g2w_askew.mul(&lan_local);
                let z = emit.z_cam(world.world_center());
                meshes.lanterns.push((
                    z,
                    LanternInstance {
                        row0: world.r0,
                        row1: world.r1,
                        row2: world.r2,
                        meta: [slot, 0.0, 0.0, 0.0],
                    },
                ));
            }
        }
    }

    // Sort opaque geometry front-to-back for Early-Z efficiency.
    meshes
        .boxes_above
        .sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    meshes
        .boxes_clip
        .sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    meshes
        .pillars_above
        .sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    meshes
        .pillars_clip
        .sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    meshes.lanterns.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
}

fn extract_spirits(state: &[f32], bands: [f32; 3], live_param: f32, meshes: &mut ToriiSeaMeshes) {
    meshes.ribbons.clear();
    meshes.flakes.clear();

    for h in 0..SPIRITS {
        let sp = read_v4(state, STATE_SPIRIT_OFF + h * 4);
        let present = sp[3];
        if present < 0.01 {
            continue;
        }
        let band_amp = (0.2 + 0.8 * bands[h % 3]).clamp(0.2, 2.1);
        let live = 1.0 + (band_amp * band_amp.sqrt() - 1.0) * live_param;

        // Ribbon segments (j in 0..POINTS-1)
        let mut za = read_v4(state, STATE_RIBBON_Z_OFF + (h * POINTS) * 4);
        let mut ra = read_v4(state, STATE_RIBBON_OFF + (h * POINTS) * 4);
        for j in 0..(POINTS - 1) {
            let zb = read_v4(state, STATE_RIBBON_Z_OFF + (h * POINTS + j + 1) * 4);
            let rb = read_v4(state, STATE_RIBBON_OFF + (h * POINTS + j + 1) * 4);
            if za[2] >= 0.5 && zb[2] >= 0.5 {
                let n0 = read_v4(state, STATE_RIBBON_N_OFF + (2 * (h * POINTS + j)) * 4);
                let n1 = read_v4(state, STATE_RIBBON_N_OFF + (2 * (h * POINTS + j) + 1) * 4);

                // Triangle 0: (ra.xy, ra.zw, rb.xy)
                let z0_min = za[0].min(za[1]).min(zb[0]);
                if z0_min >= 0.3 {
                    let z0_avg = (za[0] + za[1] + zb[0]) / 3.0;
                    meshes.ribbons.push((
                        z0_avg,
                        SpiritRibbonInstance {
                            tri_ab: [ra[0], ra[1], ra[2], ra[3]],
                            tri_cz: [rb[0], rb[1], za[0], za[1]],
                            age_z: [zb[0], za[3], za[3], zb[3]],
                            normal_present: [n0[0], n0[1], n0[2], present],
                            live: [live, 0.0, 0.0, 0.0],
                        },
                    ));
                }

                // Triangle 1: (ra.zw, rb.zw, rb.xy)
                let z1_min = za[1].min(zb[1]).min(zb[0]);
                if z1_min >= 0.3 {
                    let z1_avg = (za[1] + zb[1] + zb[0]) / 3.0;
                    meshes.ribbons.push((
                        z1_avg,
                        SpiritRibbonInstance {
                            tri_ab: [ra[2], ra[3], rb[2], rb[3]],
                            tri_cz: [rb[0], rb[1], za[1], zb[1]],
                            age_z: [zb[0], za[3], zb[3], zb[3]],
                            normal_present: [n1[0], n1[1], n1[2], present],
                            live: [live, 0.0, 0.0, 0.0],
                        },
                    ));
                }
            }
            za = zb;
            ra = rb;
        }

        // Flakes (j in 2..POINTS)
        for j in 2..POINTS {
            let fl = read_v4(state, STATE_FLAKE_N_OFF + (h * POINTS + j) * 4);
            if fl[3] <= 0.0 {
                continue;
            }
            let f = read_v4(state, STATE_FLAKE_OFF + (h * POINTS + j) * 4);
            if f[2] < 0.1 {
                continue;
            }
            meshes.flakes.push((
                f[2],
                SpiritFlakeInstance {
                    flake_pos: f,
                    flake_n: fl,
                    meta: [present, 0.0, 0.0, 0.0],
                },
            ));
        }
    }

    // Sort transparent spirit pieces back-to-front for alpha blending.
    meshes.ribbons.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    meshes.flakes.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
}

/// Render the Torii Sea scene via hybrid hardware rasterization followed by
/// tier-aware bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Torii Sea");
    let tier = prep.profile.tier;
    let marks = tier == DeviceTier::T0 || (prep.snapshot.params[70] + 0.5).floor() < 0.5;
    let shaders = shaders_for_mode(tier, marks);
    let low_quality =
        matches!(tier, DeviceTier::T0 | DeviceTier::T1) || prep.snapshot.quality < 0.6;

    let prog_box =
        ctx.get_or_compile_program_pair("torii_sea/torii_box.vert", shaders.torii_frag)?;
    let prog_lantern =
        ctx.get_or_compile_program_pair("torii_sea/lantern.vert", shaders.lantern_frag)?;
    let prog_sky = ctx.get_or_compile_program_pair("torii_sea/horizon.vert", shaders.sky_frag)?;
    let prog_sea = ctx.get_or_compile_program_pair("torii_sea/horizon.vert", shaders.sea_frag)?;
    let prog_sea_mesh = if let Some(frag) = shaders.sea_mesh_frag {
        Some(ctx.get_or_compile_program_pair("torii_sea/sea_mesh.vert", frag)?)
    } else {
        None
    };
    let prog_ribbon = ctx
        .get_or_compile_program_pair("torii_sea/spirit_ribbon.vert", shaders.spirit_ribbon_frag)?;
    let prog_flake =
        ctx.get_or_compile_program_pair("torii_sea/spirit_flake.vert", shaders.spirit_flake_frag)?;

    // Only compile pillar programs on T2/T3 when detailed gates can exist.
    let prog_pillar = if !low_quality {
        Some(ctx.get_or_compile_program_pair("torii_sea/pillar.vert", shaders.torii_frag)?)
    } else {
        None
    };

    let (out_w, out_h) = (width.max(2), height.max(2));
    let (out_fbo, out_tex, _depth_tex) =
        ctx.ensure_depth_scene_target("torii_sea:out_depth", out_w, out_h)?;

    let mut meshes = ctx.take_or_init_torii_sea_meshes()?;

    extract_torii_and_lanterns(
        &prep.snapshot.state,
        prep.snapshot.quality,
        low_quality,
        marks,
        prep.snapshot.params[3],
        prep.snapshot.params[4],
        prep.snapshot.params[47],
        prep.snapshot.params[68],
        prep.snapshot.song_time,
        &mut meshes,
    );
    let (sky_poly, sea_poly) = clip_horizon_polygons(&prep.snapshot.state, out_w, out_h);
    meshes.horizon_upload.clear();
    let sky_idx = sky_poly.map(|poly| {
        let idx = meshes.horizon_upload.len();
        meshes.horizon_upload.push(poly);
        idx
    });
    let sea_idx = sea_poly.map(|poly| {
        let idx = meshes.horizon_upload.len();
        meshes.horizon_upload.push(poly);
        idx
    });
    extract_spirits(
        &prep.snapshot.state,
        [
            prep.snapshot.inputs[21],
            prep.snapshot.inputs[22],
            prep.snapshot.inputs[23],
        ],
        prep.snapshot.params[26],
        &mut meshes,
    );

    let pillar_grid = if !marks {
        build_faceted_sea_mesh(
            &prep.snapshot.state,
            &prep.snapshot.params,
            out_w,
            out_h,
            &mut meshes,
        );
        let (grid, dirty) =
            update_pillar_table(&prep.snapshot.state, &prep.snapshot.params, &mut meshes);
        if dirty {
            meshes
                .pillar_tex
                .update(ctx.mesh_ctx(), &meshes.pillar_tex_floats);
        }
        Some(grid)
    } else {
        meshes.sea_cells_upload.clear();
        None
    };

    let boxes_above_count = meshes.boxes_above.len();
    let boxes_clip_count = meshes.boxes_clip.len();
    meshes.boxes_upload.clear();
    meshes
        .boxes_upload
        .extend(meshes.boxes_above.iter().map(|(_, inst)| *inst));
    meshes
        .boxes_upload
        .extend(meshes.boxes_clip.iter().map(|(_, inst)| *inst));

    let pillars_above_count = meshes.pillars_above.len();
    let pillars_clip_count = meshes.pillars_clip.len();
    meshes.pillars_upload.clear();
    meshes
        .pillars_upload
        .extend(meshes.pillars_above.iter().map(|(_, inst)| *inst));
    meshes
        .pillars_upload
        .extend(meshes.pillars_clip.iter().map(|(_, inst)| *inst));

    meshes.lanterns_upload.clear();
    meshes
        .lanterns_upload
        .extend(meshes.lanterns.iter().map(|(_, inst)| *inst));

    meshes.ribbons_upload.clear();
    meshes
        .ribbons_upload
        .extend(meshes.ribbons.iter().map(|(_, inst)| *inst));

    meshes.flakes_upload.clear();
    meshes
        .flakes_upload
        .extend(meshes.flakes.iter().map(|(_, inst)| *inst));

    // Lazily compile waterline-clipped variants only when clipped instances exist.
    let clip_progs = (|| -> Result<_> {
        let prog_box_clip =
            if boxes_clip_count > 0 {
                Some(ctx.get_or_compile_program_pair(
                    "torii_sea/torii_box.vert",
                    shaders.torii_clip_frag,
                )?)
            } else {
                None
            };
        let prog_pillar_clip = if !low_quality && pillars_clip_count > 0 {
            Some(ctx.get_or_compile_program_pair("torii_sea/pillar.vert", shaders.torii_clip_frag)?)
        } else {
            None
        };
        Ok((prog_box_clip, prog_pillar_clip))
    })();
    let (prog_box_clip, prog_pillar_clip) = match clip_progs {
        Ok(progs) => progs,
        Err(err) => {
            ctx.put_torii_sea_meshes(meshes);
            return Err(err);
        }
    };

    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);

        {
            let mut pass = ops.begin_3d_pass(1);
            pass.clear_depth(1.0);
            pass.set_depth_test(DepthTest::Less);
            pass.set_depth_write(DepthWrite::Enabled);
            pass.set_cull_face(CullFace::Back);
            pass.set_blend(BlendMode::Disabled);

            if !meshes.boxes_upload.is_empty() {
                pass.upload_instance_buffer(&mut meshes.box_buf, &meshes.boxes_upload);
            }
            if !meshes.pillars_upload.is_empty() {
                pass.upload_instance_buffer(&mut meshes.pillar_buf, &meshes.pillars_upload);
            }
            if !meshes.lanterns_upload.is_empty() {
                pass.upload_instance_buffer(&mut meshes.lantern_buf, &meshes.lanterns_upload);
            }

            // Pass 1a: Above-water torii boxes (zero discard, full Early-Z)
            if boxes_above_count > 0 {
                ops.use_program(prog_box);
                bind_scene_uniforms(
                    ops,
                    prog_box,
                    &prep.snapshot,
                    packed,
                    out_w,
                    out_h,
                    prep.profile,
                    prep.state_height,
                );
                pass.draw_instanced_from(&meshes.unit_box, &meshes.box_buf, 0, boxes_above_count);
            }

            // Pass 1b: Above-water tapered hex pillars (T2/T3 detailed gates)
            if pillars_above_count > 0
                && let Some(prog_pil) = prog_pillar
            {
                ops.use_program(prog_pil);
                bind_scene_uniforms(
                    ops,
                    prog_pil,
                    &prep.snapshot,
                    packed,
                    out_w,
                    out_h,
                    prep.profile,
                    prep.state_height,
                );
                pass.draw_instanced_from(
                    &meshes.unit_hex_pillar,
                    &meshes.pillar_buf,
                    0,
                    pillars_above_count,
                );
            }

            // Pass 1c: Hanging hex lanterns (zero discard, full Early-Z)
            if !meshes.lanterns_upload.is_empty() {
                ops.use_program(prog_lantern);
                bind_scene_uniforms(
                    ops,
                    prog_lantern,
                    &prep.snapshot,
                    packed,
                    out_w,
                    out_h,
                    prep.profile,
                    prep.state_height,
                );
                pass.draw_instanced_from(
                    &meshes.unit_hex_lantern,
                    &meshes.lantern_buf,
                    0,
                    meshes.lanterns_upload.len(),
                );
            }

            // Pass 1d: Hardware equilateral-triangle faceted sea mesh (zero discard, full Early-Z)
            if !meshes.sea_cells_upload.is_empty()
                && let Some(prog_sm) = prog_sea_mesh
            {
                pass.upload_instance_buffer(&mut meshes.sea_cell_buf, &meshes.sea_cells_upload);
                ops.use_program(prog_sm);
                bind_scene_uniforms(
                    ops,
                    prog_sm,
                    &prep.snapshot,
                    packed,
                    out_w,
                    out_h,
                    prep.profile,
                    prep.state_height,
                );
                if let Some(grid) = pillar_grid {
                    ops.bind_sampler_2d(prog_sm, "uPillars", 1, meshes.pillar_tex.texture());
                    ops.set_uniform_4f(prog_sm, "uPillarGrid", grid[0], grid[1], grid[2], grid[3]);
                }
                pass.draw_instanced_from(
                    &meshes.unit_sea_cell,
                    &meshes.sea_cell_buf,
                    0,
                    meshes.sea_cells_upload.len(),
                );
            }

            // Pass 2: Horizon-split Sky & Sea at z_ndc = 1.0 (GL_LEQUAL Early-Z skips Pass 1!)
            pass.set_depth_test(DepthTest::LessEqual);
            pass.set_depth_write(DepthWrite::Disabled);
            pass.set_cull_face(CullFace::Disabled);
            if !meshes.horizon_upload.is_empty() {
                pass.upload_instance_buffer(&mut meshes.horizon_buf, &meshes.horizon_upload);
            }
            if let Some(idx) = sky_idx {
                ops.use_program(prog_sky);
                bind_scene_uniforms(
                    ops,
                    prog_sky,
                    &prep.snapshot,
                    packed,
                    out_w,
                    out_h,
                    prep.profile,
                    prep.state_height,
                );
                pass.draw_instanced_from(&meshes.horizon_poly, &meshes.horizon_buf, idx, 1);
            }
            if let Some(idx) = sea_idx {
                ops.use_program(prog_sea);
                bind_scene_uniforms(
                    ops,
                    prog_sea,
                    &prep.snapshot,
                    packed,
                    out_w,
                    out_h,
                    prep.profile,
                    prep.state_height,
                );
                if let Some(grid) = pillar_grid {
                    ops.bind_sampler_2d(prog_sea, "uPillars", 1, meshes.pillar_tex.texture());
                    ops.set_uniform_4f(prog_sea, "uPillarGrid", grid[0], grid[1], grid[2], grid[3]);
                }
                pass.draw_instanced_from(&meshes.horizon_poly, &meshes.horizon_buf, idx, 1);
            }

            // Pass 3: Waterline-clipped lower torii bases & lying beams
            if boxes_clip_count > 0 || pillars_clip_count > 0 {
                pass.set_depth_test(DepthTest::Less);
                pass.set_depth_write(DepthWrite::Enabled);
                pass.set_cull_face(CullFace::Back);

                if boxes_clip_count > 0
                    && let Some(prog_box_clip) = prog_box_clip
                {
                    ops.use_program(prog_box_clip);
                    bind_scene_uniforms(
                        ops,
                        prog_box_clip,
                        &prep.snapshot,
                        packed,
                        out_w,
                        out_h,
                        prep.profile,
                        prep.state_height,
                    );
                    pass.draw_instanced_from(
                        &meshes.unit_box,
                        &meshes.box_buf,
                        boxes_above_count,
                        boxes_clip_count,
                    );
                }

                if pillars_clip_count > 0
                    && let Some(prog_pil_clip) = prog_pillar_clip
                {
                    ops.use_program(prog_pil_clip);
                    bind_scene_uniforms(
                        ops,
                        prog_pil_clip,
                        &prep.snapshot,
                        packed,
                        out_w,
                        out_h,
                        prep.profile,
                        prep.state_height,
                    );
                    pass.draw_instanced_from(
                        &meshes.unit_hex_pillar,
                        &meshes.pillar_buf,
                        pillars_above_count,
                        pillars_clip_count,
                    );
                }
            }

            // Pass 4: Paper spirits (ribbons + flakes), depth-tested & alpha-blended
            if !meshes.ribbons_upload.is_empty() || !meshes.flakes_upload.is_empty() {
                pass.set_depth_test(DepthTest::Less);
                pass.set_depth_write(DepthWrite::Disabled);
                pass.set_cull_face(CullFace::Disabled);
                pass.set_blend(BlendMode::Alpha);

                if !meshes.ribbons_upload.is_empty() {
                    pass.upload_instance_buffer(&mut meshes.ribbon_buf, &meshes.ribbons_upload);
                    ops.use_program(prog_ribbon);
                    bind_scene_uniforms(
                        ops,
                        prog_ribbon,
                        &prep.snapshot,
                        packed,
                        out_w,
                        out_h,
                        prep.profile,
                        prep.state_height,
                    );
                    pass.draw_instanced_from(
                        &meshes.spirit_ribbon,
                        &meshes.ribbon_buf,
                        0,
                        meshes.ribbons_upload.len(),
                    );
                }

                if !meshes.flakes_upload.is_empty() {
                    pass.upload_instance_buffer(&mut meshes.flake_buf, &meshes.flakes_upload);
                    ops.use_program(prog_flake);
                    bind_scene_uniforms(
                        ops,
                        prog_flake,
                        &prep.snapshot,
                        packed,
                        out_w,
                        out_h,
                        prep.profile,
                        prep.state_height,
                    );
                    pass.draw_instanced_from(
                        &meshes.spirit_flake,
                        &meshes.flake_buf,
                        0,
                        meshes.flakes_upload.len(),
                    );
                }
            }
        }
        ops.invalidate_current_depth();
    }

    ctx.put_torii_sea_meshes(meshes);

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

    fn ts_project_ndc(world: [f32; 3], cam: [f32; 3], fwd: [f32; 3]) -> [f32; 3] {
        let rel = [world[0] - cam[0], world[1] - cam[1], world[2] - cam[2]];
        let fl = (fwd[0] * fwd[0] + fwd[1] * fwd[1] + fwd[2] * fwd[2]).sqrt();
        let f = [fwd[0] / fl, fwd[1] / fl, fwd[2] / fl];
        // right = normalize(cross((0, 1, 0), f)) = (f.z, 0, -f.x)
        let rx = f[2];
        let rz = -f[0];
        let rl = (rx * rx + rz * rz).sqrt();
        let right = [rx / rl, 0.0, rz / rl];
        // up = cross(f, right)
        let up = [
            f[1] * right[2] - f[2] * right[1],
            f[2] * right[0] - f[0] * right[2],
            f[0] * right[1] - f[1] * right[0],
        ];
        let z_cam = rel[0] * f[0] + rel[1] * f[1] + rel[2] * f[2];
        let qx = (rel[0] * right[0] + rel[1] * right[1] + rel[2] * right[2]) / 0.8;
        let qy = (rel[0] * up[0] + rel[1] * up[1] + rel[2] * up[2]) / 0.8;
        let aspect = 4.0 / 3.0;
        let ndc_x = (2.0 * qx / aspect) / z_cam;
        let ndc_y = (-2.0 * qy) / z_cam;
        [ndc_x, ndc_y, z_cam]
    }

    fn verify_mesh_ccw_in_ndc(name: &str, verts: &[f32], idx: &[u16]) {
        for tri in idx.as_chunks::<3>().0 {
            let v = |k: usize| -> ([f32; 3], [f32; 3]) {
                let o = tri[k] as usize * 6;
                (
                    [verts[o], verts[o + 1], verts[o + 2]],
                    [verts[o + 3], verts[o + 4], verts[o + 5]],
                )
            };
            let (p0, n) = v(0);
            let (p1, _) = v(1);
            let (p2, _) = v(2);
            let center = [
                (p0[0] + p1[0] + p2[0]) / 3.0,
                (p0[1] + p1[1] + p2[1]) / 3.0,
                (p0[2] + p1[2] + p2[2]) / 3.0,
            ];
            // Position camera looking directly at this face from along +n
            // (with a tiny horizontal offset if n is purely vertical so cross((0,1,0), fwd) != 0).
            let mut dir = [-n[0], -n[1], -n[2]];
            if n[0].abs() < 1e-4 && n[2].abs() < 1e-4 {
                dir[2] = 0.05;
            }
            let cam = [
                center[0] - dir[0] * 10.0,
                center[1] - dir[1] * 10.0,
                center[2] - dir[2] * 10.0,
            ];
            let a = ts_project_ndc(p0, cam, dir);
            let b = ts_project_ndc(p1, cam, dir);
            let c = ts_project_ndc(p2, cam, dir);
            let area2 = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            assert!(
                area2 > 0.0,
                "{name}: triangle {tri:?} with normal {n:?} had non-CCW NDC area2={area2}"
            );
        }
    }

    #[test]
    fn static_meshes_are_ccw_in_ndc_for_backface_culling() {
        let (bv, bi) = build_unit_box_mesh();
        verify_mesh_ccw_in_ndc("unit_box", &bv, &bi);

        let (pv, pi) = build_unit_hex_pillar_mesh();
        verify_mesh_ccw_in_ndc("unit_hex_pillar", &pv, &pi);

        let (lv, li) = build_unit_hex_lantern_mesh();
        verify_mesh_ccw_in_ndc("unit_hex_lantern", &lv, &li);
    }

    #[test]
    fn sea_cell_mesh_is_ccw_in_ndc_for_backface_culling() {
        let s = 4.5_f32;
        let x00 = 1.0_f32;
        let z00 = 20.0_f32;
        let e01x = 0.5 * s;
        let e01z = s * ROOT3_HALF;
        let c00 = [x00, 0.2, z00];
        let c10 = [x00 + s, -0.1, z00];
        let c01 = [x00 + e01x, 0.1, z00 + e01z];
        let c11 = [x00 + s + e01x, 0.0, z00 + e01z];
        let cam = [x00 + s, 6.0, z00 - 15.0];
        let fwd = [0.0, -0.3, 1.0];

        for (name, tri) in [("tri0", [c00, c01, c10]), ("tri1", [c11, c10, c01])] {
            let a = ts_project_ndc(tri[0], cam, fwd);
            let b = ts_project_ndc(tri[1], cam, fwd);
            let c = ts_project_ndc(tri[2], cam, fwd);
            let area2 = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            assert!(
                area2 > 0.0,
                "{name} must be CCW in NDC for CullFace::Back, got area2={area2}"
            );
        }
    }

    #[test]
    fn cpu_pillar_circle_matches_glsl_rotated_frame() {
        let mut params = [0.0_f32; 80];
        params[41] = 2.0; // through
        params[46] = 14.0; // spacing
        params[47] = 1.0; // winding
        params[51] = 0.25; // jitter
        params[53] = 0.2; // lineCrooked
        params[54] = 0.05; // missing
        params[55] = 1.5; // scatter
        params[56] = 0.1; // sunkP
        params[57] = 18.0; // strayReach
        params[58] = 0.8; // strays
        params[59] = 5.0; // grandEvery

        let (circles, count) = pillar_circles_for_row(3.0, &params);
        assert!((2..=6).contains(&count));

        // Verify the algebraic identity directly against the rotated-frame distance formula.
        let gx = 4.25_f32;
        let gz = 41.5_f32;
        let ya = 0.43_f32;
        let cya = ya.cos();
        let sya = ya.sin();
        let px = -3.1_f32;
        let r = 0.55_f32;
        let cx = gx + px * cya;
        let cz = gz - px * sya;
        let test_pt = [6.1_f32, 43.2_f32];
        let rel_x = test_pt[0] - gx;
        let rel_z = test_pt[1] - gz;
        let qx = rel_x * cya - rel_z * sya;
        let qz = rel_x * sya + rel_z * cya;
        let d_glsl = ((qx - px).powi(2) + qz.powi(2)).sqrt() - r;
        let d_cpu = ((test_pt[0] - cx).powi(2) + (test_pt[1] - cz).powi(2)).sqrt() - r;
        assert!(
            (d_glsl - d_cpu).abs() < 1e-5,
            "pillar circle distance mismatch: glsl={d_glsl}, cpu={d_cpu}"
        );
        // Unused circle slots must have r == 0.0 so shader exits early.
        for slot in count..6 {
            assert_eq!(circles[slot * 4 + 2], 0.0);
        }
    }

    #[test]
    fn tier_and_look_shader_routing_is_exhaustive() {
        let t0 = shaders_for_mode(DeviceTier::T0, true);
        assert_eq!(t0.sea_frag, "torii_sea/sea_t0.frag");
        assert_eq!(t0.sea_mesh_frag, None);

        let t1_marks = shaders_for_mode(DeviceTier::T1, true);
        assert_eq!(t1_marks.sea_frag, "torii_sea/sea_marks_lite.frag");
        assert_eq!(t1_marks.sea_mesh_frag, None);

        let t1_fac = shaders_for_mode(DeviceTier::T1, false);
        assert_eq!(t1_fac.sea_frag, "torii_sea/sea_faceted_lite.frag");
        assert_eq!(
            t1_fac.sea_mesh_frag,
            Some("torii_sea/sea_mesh_faceted_lite.frag")
        );

        let t2_marks = shaders_for_mode(DeviceTier::T2, true);
        assert_eq!(t2_marks.sea_frag, "torii_sea/sea_marks.frag");
        assert_eq!(t2_marks.sea_mesh_frag, None);

        let t3_fac = shaders_for_mode(DeviceTier::T3, false);
        assert_eq!(t3_fac.sea_frag, "torii_sea/sea_faceted.frag");
        assert_eq!(
            t3_fac.sea_mesh_frag,
            Some("torii_sea/sea_mesh_faceted.frag")
        );
    }
}
