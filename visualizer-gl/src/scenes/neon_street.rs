//! Hardware-rasterized Neon Street scene pipeline:
//! - Pass 1 (`street_depth` on T0, `street_depth_mrt` on T1-T3, 0.75x):
//!   Single depth-buffered rasterization pass replacing the legacy 3-pass
//!   ray-marching (`arch` -> `props` -> `ground`) stack:
//!   - Opaque instanced geometry (projecting signs -> solid props -> glyph props
//!     -> facades -> city walls/roofs -> billboards -> SDF cutout props)
//!   - Fullscreen wet ground + sky at `z_ndc = 1.0` (`GL_LEQUAL`, depth write off)
//!   - Blended overhead lantern strings (sorted far-to-near)
//!   - Blended overhead wires (T1-T3 only)
//! - Pass 2 (optional, T1-T3 only, 0.75x): `neon_street_compose.frag` ping-pong
//!   (bypassed when `inkP <= 0 && blurP <= 0`)
//! - Pass 3 (0.75x): `neon_street_grade.frag`
//! - Followed by tier-aware bloom + composite (or SDR bypass on T0/T1).

use std::f32::consts::{PI, TAU};

use anyhow::Result;
use glow::Texture;
use visualizer::{DeviceTier, FrameSnapshot};

use crate::fbo::TextureSampling;
use crate::mesh::{
    BlendMode, CullFace, DepthTest, DepthWrite, GlMeshCtx, StaticMesh, VERTEX_2F, VERTEX_2F_STRIDE,
    VERTEX_POS_NORMAL_6F, VERTEX_POS_NORMAL_6F_STRIDE, instance_vec4_attribs,
};
use crate::renderer::{
    GlHandles, GlOps, ProgramId, RenderDestination, ScenePassContext, TierRenderProfile,
};
use crate::scenes::bind_scene_uniforms;
use crate::state::PackedFrameData;

const TRAIL_KEY: &str = "neon_street:trail";
const DEPTH_T0_KEY: &str = "neon_street:street_depth_t0";
const DEPTH_MRT_KEY: &str = "neon_street:street_depth_mrt";

/// `rvReadParam(21.0)` (`street_torii`).
const PARAM_STREET_TORII: usize = 21;
/// `rvReadParam(24.0)` (`arches`).
const PARAM_ARCHES: usize = 24;
/// `rvReadParam(25.0)` (`roof_torii`).
const PARAM_ROOF_TORII: usize = 25;
/// `rvReadParam(27.0)` (`detail`).
const PARAM_DETAIL: usize = 27;
/// `rvReadParam(33.0)` (`blurP`) in `neon_street_compose.frag`.
const PARAM_BLUR_P: usize = 33;
/// `rvReadParam(42.0)` (`paletteP`) in `neon_street_grade.frag`.
const PARAM_PALETTE_P: usize = 42;
/// `rvReadParam(45.0)` (`inkP`) in `neon_street_compose.frag`.
const PARAM_INK_P: usize = 45;
/// `rvReadCore(24.0)` (`quality`) = `uFrame[208 + 24]`.
const CORE_QUALITY: usize = 208 + 24;

const HALF: f32 = 3.6;
const UNIT: f32 = 4.5;
const COL: f32 = 9.0;
const STOREY: f32 = 3.2;
const BLOCK: f32 = 9.0;
const FAR: f32 = 180.0;
const ROWS: usize = 28;
const STREET_TORII: f32 = 2.2;
const NS_Z_NEAR: f32 = 0.05;

const HERO_TORII: f32 = 0.0;
const HERO_BIKE: f32 = 1.0;
const HERO_SIGNAL: f32 = 2.0;
const HERO_LAMP: f32 = 3.0;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct FacadeShopInstance(pub [f32; 16]);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct FacadeUpperInstance(pub [f32; 16]);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct WallSignInstance(pub [f32; 12]);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct CityQuadInstance(pub [f32; 12]);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct BillboardInstance(pub [f32; 8]);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct SignInstance(pub [f32; 8]);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PropInstance(pub [f32; 16]);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct CutoutPropInstance(pub [f32; 12]);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct StringInstance(pub [f32; 8]);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct WireInstance(pub [f32; 4]);

/// Reusable CPU instance staging buffers for a single Neon Street frame.
pub(crate) struct NeonStreetBatch {
    pub facades_shop_lower: Vec<FacadeShopInstance>,
    pub facades_shop_fascia: Vec<FacadeShopInstance>,
    pub facades_upper: Vec<FacadeUpperInstance>,
    pub wall_signs_opaque: Vec<WallSignInstance>,
    pub wall_signs_alpha: Vec<WallSignInstance>,
    pub city_quads: Vec<CityQuadInstance>,
    pub billboards: Vec<BillboardInstance>,
    pub signs: Vec<SignInstance>,
    pub solid_boxes: Vec<PropInstance>,
    pub solid_rods: Vec<PropInstance>,
    pub solid_spheres: Vec<PropInstance>,
    pub glyph_boxes: Vec<PropInstance>,
    pub glyph_quads: Vec<PropInstance>,
    pub cutouts: Vec<CutoutPropInstance>,
    pub strings: Vec<StringInstance>,
    pub wires: Vec<WireInstance>,
}

impl NeonStreetBatch {
    pub(crate) fn new() -> Self {
        Self {
            facades_shop_lower: Vec::with_capacity(160),
            facades_shop_fascia: Vec::with_capacity(96),
            facades_upper: Vec::with_capacity(160),
            wall_signs_opaque: Vec::with_capacity(128),
            wall_signs_alpha: Vec::with_capacity(32),
            city_quads: Vec::with_capacity(512),
            billboards: Vec::with_capacity(32),
            signs: Vec::with_capacity(64),
            solid_boxes: Vec::with_capacity(512),
            solid_rods: Vec::with_capacity(64),
            solid_spheres: Vec::with_capacity(32),
            glyph_boxes: Vec::with_capacity(64),
            glyph_quads: Vec::with_capacity(128),
            cutouts: Vec::with_capacity(128),
            strings: Vec::with_capacity(32),
            wires: Vec::with_capacity(128),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.facades_shop_lower.clear();
        self.facades_shop_fascia.clear();
        self.facades_upper.clear();
        self.wall_signs_opaque.clear();
        self.wall_signs_alpha.clear();
        self.city_quads.clear();
        self.billboards.clear();
        self.signs.clear();
        self.solid_boxes.clear();
        self.solid_rods.clear();
        self.solid_spheres.clear();
        self.glyph_boxes.clear();
        self.glyph_quads.clear();
        self.cutouts.clear();
        self.strings.clear();
        self.wires.clear();
    }
}

/// GPU meshes and reusable instance buffers for Neon Street.
pub(crate) struct NeonStreetMeshes {
    facade_shop_lower_quad: StaticMesh,
    facade_shop_fascia_quad: StaticMesh,
    facade_upper_quad: StaticMesh,
    wall_sign_opaque_quad: StaticMesh,
    wall_sign_alpha_quad: StaticMesh,
    city_quad: StaticMesh,
    billboard_box: StaticMesh,
    sign_quad: StaticMesh,
    solid_box: StaticMesh,
    solid_rod: StaticMesh,
    solid_sphere: StaticMesh,
    glyph_box: StaticMesh,
    glyph_quad: StaticMesh,
    cutout_quad: StaticMesh,
    string_quad: StaticMesh,
    wire_strip: StaticMesh,
    pub(crate) batch: NeonStreetBatch,
}

/// Programs and textures needed for the single depth-buffered Neon Street pass.
struct NeonStreetPassResources {
    prog_facade_shop_lower: ProgramId,
    prog_facade_shop_fascia: ProgramId,
    prog_facade_upper: ProgramId,
    prog_wall_sign: Option<ProgramId>,
    prog_wall_sign_alpha: Option<ProgramId>,
    prog_city: ProgramId,
    prog_billboard: ProgramId,
    prog_sign: ProgramId,
    prog_solid_prop: ProgramId,
    prog_glyph_prop: ProgramId,
    prog_cutout_prop: ProgramId,
    prog_ground: ProgramId,
    prog_strings: ProgramId,
    prog_wires: Option<ProgramId>,
    glyphs_tex: Texture,
    glyphs_a_tex: Texture,
    has_mrt_depth: bool,
}

impl NeonStreetMeshes {
    pub(crate) fn new(ctx: GlMeshCtx<'_>) -> Result<Self> {
        let (quad_v, quad_i) = build_unit_quad_2f();
        let (box_v, box_i) = build_unit_box_6f();
        let (centered_quad_v, centered_quad_i) = build_centered_quad_6f();
        let (rod_v, rod_i) = build_rod_6f(8);
        let (sphere_v, sphere_i) = build_sphere_6f(12, 8);
        let (wire_v, wire_i) = build_wire_strip_2f(8);

        let quad_1 = instance_vec4_attribs::<1>(1);
        let quad_2 = instance_vec4_attribs::<2>(1);
        let quad_3 = instance_vec4_attribs::<3>(1);
        let quad_4 = instance_vec4_attribs::<4>(1);
        let mesh6_2 = instance_vec4_attribs::<2>(2);
        let mesh6_4 = instance_vec4_attribs::<4>(2);

        Ok(Self {
            facade_shop_lower_quad: StaticMesh::new_instanced::<FacadeShopInstance>(
                ctx,
                &quad_v,
                &quad_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_4,
            )?,
            facade_shop_fascia_quad: StaticMesh::new_instanced::<FacadeShopInstance>(
                ctx,
                &quad_v,
                &quad_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_4,
            )?,
            facade_upper_quad: StaticMesh::new_instanced::<FacadeUpperInstance>(
                ctx,
                &quad_v,
                &quad_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_4,
            )?,
            wall_sign_opaque_quad: StaticMesh::new_instanced::<WallSignInstance>(
                ctx,
                &quad_v,
                &quad_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_3,
            )?,
            wall_sign_alpha_quad: StaticMesh::new_instanced::<WallSignInstance>(
                ctx,
                &quad_v,
                &quad_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_3,
            )?,
            city_quad: StaticMesh::new_instanced::<CityQuadInstance>(
                ctx,
                &quad_v,
                &quad_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_3,
            )?,
            billboard_box: StaticMesh::new_instanced::<BillboardInstance>(
                ctx,
                &box_v,
                &box_i,
                VERTEX_POS_NORMAL_6F_STRIDE,
                VERTEX_POS_NORMAL_6F,
                &mesh6_2,
            )?,
            sign_quad: StaticMesh::new_instanced::<SignInstance>(
                ctx,
                &quad_v,
                &quad_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_2,
            )?,
            solid_box: StaticMesh::new_instanced::<PropInstance>(
                ctx,
                &box_v,
                &box_i,
                VERTEX_POS_NORMAL_6F_STRIDE,
                VERTEX_POS_NORMAL_6F,
                &mesh6_4,
            )?,
            solid_rod: StaticMesh::new_instanced::<PropInstance>(
                ctx,
                &rod_v,
                &rod_i,
                VERTEX_POS_NORMAL_6F_STRIDE,
                VERTEX_POS_NORMAL_6F,
                &mesh6_4,
            )?,
            solid_sphere: StaticMesh::new_instanced::<PropInstance>(
                ctx,
                &sphere_v,
                &sphere_i,
                VERTEX_POS_NORMAL_6F_STRIDE,
                VERTEX_POS_NORMAL_6F,
                &mesh6_4,
            )?,
            glyph_box: StaticMesh::new_instanced::<PropInstance>(
                ctx,
                &box_v,
                &box_i,
                VERTEX_POS_NORMAL_6F_STRIDE,
                VERTEX_POS_NORMAL_6F,
                &mesh6_4,
            )?,
            glyph_quad: StaticMesh::new_instanced::<PropInstance>(
                ctx,
                &centered_quad_v,
                &centered_quad_i,
                VERTEX_POS_NORMAL_6F_STRIDE,
                VERTEX_POS_NORMAL_6F,
                &mesh6_4,
            )?,
            cutout_quad: StaticMesh::new_instanced::<CutoutPropInstance>(
                ctx,
                &quad_v,
                &quad_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_3,
            )?,
            string_quad: StaticMesh::new_instanced::<StringInstance>(
                ctx,
                &quad_v,
                &quad_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_2,
            )?,
            wire_strip: StaticMesh::new_instanced::<WireInstance>(
                ctx,
                &wire_v,
                &wire_i,
                VERTEX_2F_STRIDE,
                VERTEX_2F,
                &quad_1,
            )?,
            batch: NeonStreetBatch::new(),
        })
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        self.facade_shop_lower_quad.destroy(ctx);
        self.facade_shop_fascia_quad.destroy(ctx);
        self.facade_upper_quad.destroy(ctx);
        self.wall_sign_opaque_quad.destroy(ctx);
        self.wall_sign_alpha_quad.destroy(ctx);
        self.city_quad.destroy(ctx);
        self.billboard_box.destroy(ctx);
        self.sign_quad.destroy(ctx);
        self.solid_box.destroy(ctx);
        self.solid_rod.destroy(ctx);
        self.solid_sphere.destroy(ctx);
        self.glyph_box.destroy(ctx);
        self.glyph_quad.destroy(ctx);
        self.cutout_quad.destroy(ctx);
        self.string_quad.destroy(ctx);
        self.wire_strip.destroy(ctx);
    }

    /// Executes the single depth-buffered Neon Street rasterization pass:
    /// opaque geometry (signs -> props -> facades -> city -> billboards ->
    /// cutouts) -> wet ground/sky at `z_ndc = 1.0` -> blended lantern strings
    /// -> blended overhead wires.
    #[allow(clippy::too_many_arguments)]
    fn draw_pass(
        &mut self,
        ops: GlOps<'_>,
        handles: GlHandles,
        snapshot: &FrameSnapshot,
        packed: &PackedFrameData,
        profile: TierRenderProfile,
        state_height: u32,
        out_w: u32,
        out_h: u32,
        res: &NeonStreetPassResources,
    ) {
        let mut pass = ops.begin_3d_pass(if res.has_mrt_depth { 2 } else { 1 });
        pass.clear_depth(1.0);

        // 1. Projecting street signs (double-sided thin quads, frontmost occluders).
        if !self.batch.signs.is_empty() {
            pass.set_cull_face(CullFace::Disabled);
            ops.use_program(res.prog_sign);
            bind_scene_uniforms(
                ops,
                res.prog_sign,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            ops.bind_sampler_2d(res.prog_sign, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(res.prog_sign, "uGlyphs", 1, res.glyphs_tex);
            ops.bind_sampler_2d(res.prog_sign, "uGlyphsA", 2, res.glyphs_a_tex);
            pass.upload_and_draw_instanced(&mut self.sign_quad, &self.batch.signs);
        }

        // 2. Solid opaque props (boxes, rods, spheres — closed CCW solids).
        let has_solid = !self.batch.solid_boxes.is_empty()
            || !self.batch.solid_rods.is_empty()
            || !self.batch.solid_spheres.is_empty();
        if has_solid {
            pass.set_cull_face(CullFace::Back);
            ops.use_program(res.prog_solid_prop);
            bind_scene_uniforms(
                ops,
                res.prog_solid_prop,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            ops.bind_sampler_2d(res.prog_solid_prop, "uState", 0, handles.state_tex);
            pass.upload_and_draw_instanced(&mut self.solid_box, &self.batch.solid_boxes);
            pass.upload_and_draw_instanced(&mut self.solid_rod, &self.batch.solid_rods);
            pass.upload_and_draw_instanced(&mut self.solid_sphere, &self.batch.solid_spheres);
        }

        // 3. Glyph-textured props (arches, boards, banners, front sign faces).
        let has_glyph = !self.batch.glyph_boxes.is_empty() || !self.batch.glyph_quads.is_empty();
        if has_glyph {
            ops.use_program(res.prog_glyph_prop);
            bind_scene_uniforms(
                ops,
                res.prog_glyph_prop,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            ops.bind_sampler_2d(res.prog_glyph_prop, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(res.prog_glyph_prop, "uGlyphs", 1, res.glyphs_tex);
            ops.bind_sampler_2d(res.prog_glyph_prop, "uGlyphsA", 2, res.glyphs_a_tex);

            if !self.batch.glyph_boxes.is_empty() {
                pass.set_cull_face(CullFace::Back);
                pass.upload_and_draw_instanced(&mut self.glyph_box, &self.batch.glyph_boxes);
            }
            if !self.batch.glyph_quads.is_empty() {
                pass.set_cull_face(CullFace::Disabled);
                pass.upload_and_draw_instanced(&mut self.glyph_quad, &self.batch.glyph_quads);
            }
        }

        // 4a. Street-facing ground-floor shop facades without glyphs (y in [0, 2.45]
        // for glyph-bearing shops, y in [0, min(hb, 3.1)] for non-glyph shops).
        if !self.batch.facades_shop_lower.is_empty() {
            pass.set_cull_face(CullFace::Back);
            ops.use_program(res.prog_facade_shop_lower);
            bind_scene_uniforms(
                ops,
                res.prog_facade_shop_lower,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            pass.upload_and_draw_instanced(
                &mut self.facade_shop_lower_quad,
                &self.batch.facades_shop_lower,
            );
        }

        // 4b. Street-facing ground-floor shop glyph fascia strips (y in [2.45, min(hb, 3.1)]).
        if !self.batch.facades_shop_fascia.is_empty() {
            pass.set_cull_face(CullFace::Back);
            ops.use_program(res.prog_facade_shop_fascia);
            bind_scene_uniforms(
                ops,
                res.prog_facade_shop_fascia,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            ops.bind_sampler_2d(res.prog_facade_shop_fascia, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(res.prog_facade_shop_fascia, "uGlyphs", 1, res.glyphs_tex);
            ops.bind_sampler_2d(res.prog_facade_shop_fascia, "uGlyphsA", 2, res.glyphs_a_tex);
            pass.upload_and_draw_instanced(
                &mut self.facade_shop_fascia_quad,
                &self.batch.facades_shop_fascia,
            );
        }

        // 4c. Street-facing upper building facades (y in [3.1, hb], no glyphs).
        if !self.batch.facades_upper.is_empty() {
            pass.set_cull_face(CullFace::Back);
            ops.use_program(res.prog_facade_upper);
            bind_scene_uniforms(
                ops,
                res.prog_facade_upper,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            ops.bind_sampler_2d(res.prog_facade_upper, "uState", 0, handles.state_tex);
            pass.upload_and_draw_instanced(&mut self.facade_upper_quad, &self.batch.facades_upper);
        }

        // 4d. Wall-mounted upper-facade glyph signs (T1-T3 only, coplanar with
        // facade_upper using clip-space depth bias and GL_LEQUAL, zero discard).
        if profile.tier != DeviceTier::T0
            && (!self.batch.wall_signs_opaque.is_empty() || !self.batch.wall_signs_alpha.is_empty())
        {
            pass.set_cull_face(CullFace::Back);
            pass.set_depth_test(DepthTest::LessEqual);
            pass.set_depth_write(DepthWrite::Disabled);

            if let Some(prog_wall_sign) = res.prog_wall_sign
                && !self.batch.wall_signs_opaque.is_empty()
            {
                ops.use_program(prog_wall_sign);
                bind_scene_uniforms(
                    ops,
                    prog_wall_sign,
                    snapshot,
                    packed,
                    out_w,
                    out_h,
                    profile,
                    state_height,
                );
                ops.bind_sampler_2d(prog_wall_sign, "uState", 0, handles.state_tex);
                ops.bind_sampler_2d(prog_wall_sign, "uGlyphs", 1, res.glyphs_tex);
                ops.bind_sampler_2d(prog_wall_sign, "uGlyphsA", 2, res.glyphs_a_tex);
                pass.upload_and_draw_instanced(
                    &mut self.wall_sign_opaque_quad,
                    &self.batch.wall_signs_opaque,
                );
            }

            if let Some(prog_wall_sign_alpha) = res.prog_wall_sign_alpha
                && !self.batch.wall_signs_alpha.is_empty()
            {
                if res.has_mrt_depth {
                    pass.set_color_attachments(1);
                }
                pass.set_blend(BlendMode::Alpha);
                ops.use_program(prog_wall_sign_alpha);
                bind_scene_uniforms(
                    ops,
                    prog_wall_sign_alpha,
                    snapshot,
                    packed,
                    out_w,
                    out_h,
                    profile,
                    state_height,
                );
                ops.bind_sampler_2d(prog_wall_sign_alpha, "uState", 0, handles.state_tex);
                ops.bind_sampler_2d(prog_wall_sign_alpha, "uGlyphs", 1, res.glyphs_tex);
                ops.bind_sampler_2d(prog_wall_sign_alpha, "uGlyphsA", 2, res.glyphs_a_tex);
                pass.upload_and_draw_instanced(
                    &mut self.wall_sign_alpha_quad,
                    &self.batch.wall_signs_alpha,
                );
                pass.set_blend(BlendMode::Disabled);
                if res.has_mrt_depth {
                    pass.set_color_attachments(2);
                }
            }

            pass.set_depth_test(DepthTest::Less);
            pass.set_depth_write(DepthWrite::Enabled);
        }

        // 5. Outer city walls and roofs (CCW outward-facing quads).
        if !self.batch.city_quads.is_empty() {
            pass.set_cull_face(CullFace::Back);
            ops.use_program(res.prog_city);
            bind_scene_uniforms(
                ops,
                res.prog_city,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            ops.bind_sampler_2d(res.prog_city, "uState", 0, handles.state_tex);
            pass.upload_and_draw_instanced(&mut self.city_quad, &self.batch.city_quads);
        }

        // 6. Rooftop billboards (closed CCW boxes).
        if !self.batch.billboards.is_empty() {
            pass.set_cull_face(CullFace::Back);
            ops.use_program(res.prog_billboard);
            bind_scene_uniforms(
                ops,
                res.prog_billboard,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            ops.bind_sampler_2d(res.prog_billboard, "uState", 0, handles.state_tex);
            pass.upload_and_draw_instanced(&mut self.billboard_box, &self.batch.billboards);
        }

        // 7. Alpha-tested cutout props (hero bike wheels, people, parked bikes).
        if !self.batch.cutouts.is_empty() {
            pass.set_cull_face(CullFace::Disabled);
            ops.use_program(res.prog_cutout_prop);
            bind_scene_uniforms(
                ops,
                res.prog_cutout_prop,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            ops.bind_sampler_2d(res.prog_cutout_prop, "uState", 0, handles.state_tex);
            pass.upload_and_draw_instanced(&mut self.cutout_quad, &self.batch.cutouts);
        }

        // 8. Wet ground + sky fullscreen triangle at z_ndc = 1.0 (early-Z rejects covered pixels).
        pass.set_cull_face(CullFace::Disabled);
        pass.set_depth_test(DepthTest::LessEqual);
        pass.set_depth_write(DepthWrite::Disabled);
        ops.use_program(res.prog_ground);
        bind_scene_uniforms(
            ops,
            res.prog_ground,
            snapshot,
            packed,
            out_w,
            out_h,
            profile,
            state_height,
        );
        ops.bind_sampler_2d(res.prog_ground, "uState", 0, handles.state_tex);
        pass.draw_arrays(handles.vao, 0, 3);

        // 9 & 10. Blended overlays (lantern strings & overhead wires).
        // Restrict draw_buffers to COLOR_ATTACHMENT0 so COLOR_ATTACHMENT1
        // (R8 log-depth) is preserved untouched for neon_street_compose.frag.
        let has_overlays = !self.batch.strings.is_empty()
            || (res.prog_wires.is_some() && !self.batch.wires.is_empty());
        if has_overlays {
            pass.set_color_attachments(1);
            pass.set_depth_test(DepthTest::Less);
            pass.set_depth_write(DepthWrite::Disabled);

            // 9. Lantern strings (far-to-near standard alpha blend).
            if !self.batch.strings.is_empty() {
                pass.set_blend(BlendMode::Alpha);
                ops.use_program(res.prog_strings);
                bind_scene_uniforms(
                    ops,
                    res.prog_strings,
                    snapshot,
                    packed,
                    out_w,
                    out_h,
                    profile,
                    state_height,
                );
                pass.upload_and_draw_instanced(&mut self.string_quad, &self.batch.strings);
            }

            // 10. Overhead wires (T1-T3 only; multiplicative darkening).
            if let Some(prog_wires) = res.prog_wires
                && profile.tier != DeviceTier::T0
                && !self.batch.wires.is_empty()
            {
                pass.set_blend(BlendMode::MultiplyInverseAlpha);
                ops.use_program(prog_wires);
                bind_scene_uniforms(
                    ops,
                    prog_wires,
                    snapshot,
                    packed,
                    out_w,
                    out_h,
                    profile,
                    state_height,
                );
                pass.upload_and_draw_instanced(&mut self.wire_strip, &self.batch.wires);
            }
        }
    }
}

fn build_unit_quad_2f() -> (Vec<f32>, Vec<u16>) {
    let verts = vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
    let indices = vec![0, 1, 2, 0, 2, 3];
    (verts, indices)
}

fn build_centered_quad_6f() -> (Vec<f32>, Vec<u16>) {
    let verts = vec![
        -0.5, -0.5, 0.0, 0.0, 0.0, 1.0, // 0
        0.5, -0.5, 0.0, 0.0, 0.0, 1.0, // 1
        0.5, 0.5, 0.0, 0.0, 0.0, 1.0, // 2
        -0.5, 0.5, 0.0, 0.0, 0.0, 1.0, // 3
    ];
    let indices = vec![0, 1, 2, 0, 2, 3];
    (verts, indices)
}

/// Unit box `[-0.5, +0.5]^3` with outward right-handed CCW normals.
fn build_unit_box_6f() -> (Vec<f32>, Vec<u16>) {
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        // +X
        (
            [1.0, 0.0, 0.0],
            [
                [0.5, -0.5, 0.5],
                [0.5, -0.5, -0.5],
                [0.5, 0.5, -0.5],
                [0.5, 0.5, 0.5],
            ],
        ),
        // -X
        (
            [-1.0, 0.0, 0.0],
            [
                [-0.5, -0.5, -0.5],
                [-0.5, -0.5, 0.5],
                [-0.5, 0.5, 0.5],
                [-0.5, 0.5, -0.5],
            ],
        ),
        // +Y
        (
            [0.0, 1.0, 0.0],
            [
                [-0.5, 0.5, 0.5],
                [0.5, 0.5, 0.5],
                [0.5, 0.5, -0.5],
                [-0.5, 0.5, -0.5],
            ],
        ),
        // -Y
        (
            [0.0, -1.0, 0.0],
            [
                [-0.5, -0.5, -0.5],
                [0.5, -0.5, -0.5],
                [0.5, -0.5, 0.5],
                [-0.5, -0.5, 0.5],
            ],
        ),
        // +Z
        (
            [0.0, 0.0, 1.0],
            [
                [-0.5, -0.5, 0.5],
                [0.5, -0.5, 0.5],
                [0.5, 0.5, 0.5],
                [-0.5, 0.5, 0.5],
            ],
        ),
        // -Z
        (
            [0.0, 0.0, -1.0],
            [
                [0.5, -0.5, -0.5],
                [-0.5, -0.5, -0.5],
                [-0.5, 0.5, -0.5],
                [0.5, 0.5, -0.5],
            ],
        ),
    ];
    let mut verts = Vec::with_capacity(6 * 4 * 6);
    let mut indices = Vec::with_capacity(6 * 6);
    for (fi, (n, corners)) in faces.iter().enumerate() {
        let base = (fi * 4) as u16;
        for c in corners {
            verts.extend_from_slice(&[c[0], c[1], c[2], n[0], n[1], n[2]]);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (verts, indices)
}

/// Capped cylinder rod along Y in `[-0.5, +0.5]` with radius `1.0` in XZ.
fn build_rod_6f(sides: usize) -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    for i in 0..sides {
        let a0 = (i as f32) * TAU / (sides as f32);
        let a1 = ((i + 1) as f32) * TAU / (sides as f32);
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let base = (verts.len() / 6) as u16;
        verts.extend_from_slice(&[c0, -0.5, s0, c0, 0.0, s0]);
        verts.extend_from_slice(&[c0, 0.5, s0, c0, 0.0, s0]);
        verts.extend_from_slice(&[c1, 0.5, s1, c1, 0.0, s1]);
        verts.extend_from_slice(&[c1, -0.5, s1, c1, 0.0, s1]);
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    let top_center = (verts.len() / 6) as u16;
    verts.extend_from_slice(&[0.0, 0.5, 0.0, 0.0, 1.0, 0.0]);
    for i in 0..sides {
        let a = (i as f32) * TAU / (sides as f32);
        let (s, c) = a.sin_cos();
        verts.extend_from_slice(&[c, 0.5, s, 0.0, 1.0, 0.0]);
    }
    for i in 0..sides {
        let v0 = top_center + 1 + i as u16;
        let v1 = top_center + 1 + ((i + 1) % sides) as u16;
        indices.extend_from_slice(&[top_center, v1, v0]);
    }
    let bot_center = (verts.len() / 6) as u16;
    verts.extend_from_slice(&[0.0, -0.5, 0.0, 0.0, -1.0, 0.0]);
    for i in 0..sides {
        let a = (i as f32) * TAU / (sides as f32);
        let (s, c) = a.sin_cos();
        verts.extend_from_slice(&[c, -0.5, s, 0.0, -1.0, 0.0]);
    }
    for i in 0..sides {
        let v0 = bot_center + 1 + i as u16;
        let v1 = bot_center + 1 + ((i + 1) % sides) as u16;
        indices.extend_from_slice(&[bot_center, v0, v1]);
    }
    (verts, indices)
}

/// UV sphere of radius `1.0` with outward CCW winding.
fn build_sphere_6f(lon: usize, lat: usize) -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    for iy in 0..=lat {
        let v = iy as f32 / lat as f32;
        let theta = v * PI;
        let (st, ct) = theta.sin_cos();
        for ix in 0..=lon {
            let u = ix as f32 / lon as f32;
            let phi = u * TAU;
            let (sp, cp) = phi.sin_cos();
            let x = st * cp;
            let y = ct;
            let z = st * sp;
            verts.extend_from_slice(&[x, y, z, x, y, z]);
        }
    }
    let stride = (lon + 1) as u16;
    for iy in 0..lat {
        for ix in 0..lon {
            let i00 = (iy as u16) * stride + (ix as u16);
            let i10 = i00 + 1;
            let i01 = i00 + stride;
            let i11 = i01 + 1;
            indices.extend_from_slice(&[i00, i10, i11, i00, i11, i01]);
        }
    }
    (verts, indices)
}

/// 8-segment wire strip (`aSeg = (f in [0, 1], side in {-1, +1})`).
fn build_wire_strip_2f(segments: usize) -> (Vec<f32>, Vec<u16>) {
    let mut verts = Vec::with_capacity((segments + 1) * 4);
    let mut indices = Vec::with_capacity(segments * 6);
    for i in 0..=segments {
        let f = i as f32 / segments as f32;
        verts.extend_from_slice(&[f, -1.0, f, 1.0]);
    }
    for i in 0..segments {
        let b = (i * 2) as u16;
        indices.extend_from_slice(&[b, b + 1, b + 3, b, b + 3, b + 2]);
    }
    (verts, indices)
}

/// Shader pair descriptor selected per tier for Neon Street rasterization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NeonStreetShaderSet {
    pub facade_shop_lower: (&'static str, &'static str),
    pub facade_shop_fascia: (&'static str, &'static str),
    pub facade_upper: (&'static str, &'static str),
    pub wall_sign: Option<(&'static str, &'static str)>,
    pub wall_sign_alpha: Option<(&'static str, &'static str)>,
    pub city: (&'static str, &'static str),
    pub billboard: (&'static str, &'static str),
    pub sign: (&'static str, &'static str),
    pub solid_prop: (&'static str, &'static str),
    pub glyph_prop: (&'static str, &'static str),
    pub cutout_prop: (&'static str, &'static str),
    pub ground: (&'static str, &'static str),
    pub strings: (&'static str, &'static str),
    pub wires: Option<(&'static str, &'static str)>,
}

pub(crate) fn shaders_for_tier(tier: DeviceTier) -> NeonStreetShaderSet {
    match tier {
        DeviceTier::T0 => NeonStreetShaderSet {
            facade_shop_lower: (
                "neon_street/facade_shop.vert",
                "neon_street/facade_shop_lower_t0.frag",
            ),
            facade_shop_fascia: (
                "neon_street/facade_shop.vert",
                "neon_street/facade_shop_fascia_t0.frag",
            ),
            facade_upper: (
                "neon_street/facade_upper.vert",
                "neon_street/facade_upper_t0.frag",
            ),
            wall_sign: None,
            wall_sign_alpha: None,
            city: ("neon_street/city.vert", "neon_street/city_t0.frag"),
            billboard: (
                "neon_street/billboard.vert",
                "neon_street/billboard_t0.frag",
            ),
            sign: ("neon_street/sign.vert", "neon_street/sign_t0.frag"),
            solid_prop: (
                "neon_street/solid_prop.vert",
                "neon_street/solid_prop_t0.frag",
            ),
            glyph_prop: (
                "neon_street/glyph_prop.vert",
                "neon_street/glyph_prop_t0.frag",
            ),
            cutout_prop: (
                "neon_street/cutout_prop.vert",
                "neon_street/cutout_prop_t0.frag",
            ),
            ground: ("neon_street/ground.vert", "neon_street/ground_t0.frag"),
            strings: ("neon_street/strings.vert", "neon_street/strings.frag"),
            wires: None,
        },
        DeviceTier::T1 => NeonStreetShaderSet {
            facade_shop_lower: (
                "neon_street/facade_shop.vert",
                "neon_street/facade_shop_lower.frag",
            ),
            facade_shop_fascia: (
                "neon_street/facade_shop.vert",
                "neon_street/facade_shop_fascia.frag",
            ),
            facade_upper: (
                "neon_street/facade_upper.vert",
                "neon_street/facade_upper_t1.frag",
            ),
            wall_sign: Some(("neon_street/wall_sign.vert", "neon_street/wall_sign.frag")),
            wall_sign_alpha: Some((
                "neon_street/wall_sign.vert",
                "neon_street/wall_sign_alpha.frag",
            )),
            city: ("neon_street/city.vert", "neon_street/city_t1.frag"),
            billboard: ("neon_street/billboard.vert", "neon_street/billboard.frag"),
            sign: ("neon_street/sign.vert", "neon_street/sign.frag"),
            solid_prop: (
                "neon_street/solid_prop.vert",
                "neon_street/solid_prop_lite.frag",
            ),
            glyph_prop: (
                "neon_street/glyph_prop.vert",
                "neon_street/glyph_prop_lite.frag",
            ),
            cutout_prop: (
                "neon_street/cutout_prop.vert",
                "neon_street/cutout_prop_t1.frag",
            ),
            ground: ("neon_street/ground.vert", "neon_street/ground_t1.frag"),
            strings: ("neon_street/strings.vert", "neon_street/strings.frag"),
            wires: Some(("neon_street/wires_lite.vert", "neon_street/wires_lite.frag")),
        },
        DeviceTier::T2 | DeviceTier::T3 => NeonStreetShaderSet {
            facade_shop_lower: (
                "neon_street/facade_shop.vert",
                "neon_street/facade_shop_lower.frag",
            ),
            facade_shop_fascia: (
                "neon_street/facade_shop.vert",
                "neon_street/facade_shop_fascia.frag",
            ),
            facade_upper: (
                "neon_street/facade_upper.vert",
                "neon_street/facade_upper.frag",
            ),
            wall_sign: Some(("neon_street/wall_sign.vert", "neon_street/wall_sign.frag")),
            wall_sign_alpha: Some((
                "neon_street/wall_sign.vert",
                "neon_street/wall_sign_alpha.frag",
            )),
            city: ("neon_street/city.vert", "neon_street/city.frag"),
            billboard: ("neon_street/billboard.vert", "neon_street/billboard.frag"),
            sign: ("neon_street/sign.vert", "neon_street/sign.frag"),
            solid_prop: ("neon_street/solid_prop.vert", "neon_street/solid_prop.frag"),
            glyph_prop: ("neon_street/glyph_prop.vert", "neon_street/glyph_prop.frag"),
            cutout_prop: (
                "neon_street/cutout_prop.vert",
                "neon_street/cutout_prop.frag",
            ),
            ground: ("neon_street/ground.vert", "neon_street/ground.frag"),
            strings: ("neon_street/strings.vert", "neon_street/strings.frag"),
            wires: Some(("neon_street/wires.vert", "neon_street/wires.frag")),
        },
    }
}

/// Returns `true` when `neon_street_compose.frag` is a pure identity pass
/// (`inkP <= 0.0` and `blurP <= 0.0`) so Pass 2 can be skipped and `street_tex`
/// bound directly to `uTrail` in `neon_street_grade.frag`.
pub(crate) fn can_bypass_compose(u_frame: &[f32]) -> bool {
    let ink_p = u_frame.get(PARAM_INK_P).copied().unwrap_or(0.0);
    let blur_p = u_frame.get(PARAM_BLUR_P).copied().unwrap_or(0.0);
    ink_p <= 0.0 && blur_p <= 0.0
}

/// Returns `true` when the log-depth MRT attachment is actually read by
/// `neon_street_compose.frag` (`tier != T0` and `inkP > 0.0`). When `false`,
/// the scene renders to the single-color-attachment depth FBO so mobile TBDR
/// GPUs skip allocating, clearing, and writing back the `R8` depth attachment.
pub(crate) fn needs_mrt_depth(tier: DeviceTier, u_frame: &[f32]) -> bool {
    tier != DeviceTier::T0 && u_frame.get(PARAM_INK_P).copied().unwrap_or(0.0) > 0.0
}

/// Select the ground fragment shader matching both the active quality tier
/// (T0/T1/T2-T3 LOD) and whether MRT log-depth output is required.
pub(crate) fn ground_frag_for_tier(tier: DeviceTier, use_mrt_depth: bool) -> &'static str {
    match (tier, use_mrt_depth) {
        (DeviceTier::T0, _) => "neon_street/ground_t0.frag",
        (DeviceTier::T1, true) => "neon_street/ground_t1.frag",
        (DeviceTier::T1, false) => "neon_street/ground_t1_nomrt.frag",
        (DeviceTier::T2 | DeviceTier::T3, true) => "neon_street/ground.frag",
        (DeviceTier::T2 | DeviceTier::T3, false) => "neon_street/ground_nomrt.frag",
    }
}

// ---- Exact GLSL procedural helpers (using GLSL fract = x - floor(x)) ----

#[inline]
fn glsl_fract(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn rot2(x: f32, y: f32, angle: f32) -> (f32, f32) {
    let (s, c) = angle.sin_cos();
    (c * x - s * y, s * x + c * y)
}

#[inline]
fn ns_h21(px: f32, py: f32) -> f32 {
    let mut p3x = glsl_fract(px * 0.1031);
    let mut p3y = glsl_fract(py * 0.1031);
    let mut p3z = glsl_fract(px * 0.1031);
    let d = p3x * (p3y + 33.33) + p3y * (p3z + 33.33) + p3z * (p3x + 33.33);
    p3x += d;
    p3y += d;
    p3z += d;
    glsl_fract((p3x + p3y) * p3z)
}

#[inline]
fn ns_crossing(n: f32) -> bool {
    (n - BLOCK * (n / BLOCK).floor()) < 0.5
}

#[inline]
fn ns_hero_row(n: f32, hero: [f32; 4]) -> bool {
    hero[3] > 0.5 && n == hero[1]
}

#[inline]
fn ns_busy(n: f32) -> f32 {
    ns_h21((n / BLOCK).floor(), 77.7)
}

#[inline]
fn ns_lantern_block(n: f32) -> bool {
    ns_h21((n / BLOCK).floor(), 12.1) < 0.35
}

#[inline]
fn ns_merged(k: f32, s: f32) -> bool {
    ns_h21(k, s * 5.3 + 2.0) < 0.4 && !ns_crossing(2.0 * k) && !ns_crossing(2.0 * k + 1.0)
}

#[inline]
fn ns_first_row(n: f32, s: f32) -> f32 {
    let k = (n * 0.5).floor();
    if ns_merged(k, s) { 2.0 * k } else { n }
}

#[inline]
fn ns_row_span(n: f32, s: f32) -> (f32, f32) {
    let k = (n * 0.5).floor();
    if ns_merged(k, s) {
        (2.0 * k, 2.0)
    } else {
        (n, 1.0)
    }
}

#[inline]
fn ns_inset_of(n: f32, s: f32) -> f32 {
    let h = ns_h21(ns_first_row(n, s), s * 2.1 + 21.1);
    if h < 0.4 {
        0.5 + 1.6 * glsl_fract(h * 7.3)
    } else {
        0.0
    }
}

#[inline]
fn ns_wall_x(n: f32, s: f32) -> f32 {
    HALF + ns_inset_of(n, s)
}

#[inline]
fn ns_front_kind(n: f32, s: f32) -> f32 {
    ns_h21(ns_first_row(n, s) + 12.7, s + 12.7)
}

fn ns_height_of(i: i32, n: f32) -> f32 {
    if i == 0 || ns_crossing(n) {
        return 0.0;
    }
    let s = if i > 0 { 1.0 } else { -1.0 };
    if i == 1 || i == -1 {
        let h = ns_h21(ns_first_row(n, s), s * 3.7 + 11.0);
        let floors = if h > 0.88 {
            10.0 + (glsl_fract(h * 13.0) * 6.0).floor()
        } else {
            2.0 + (h * 7.5).floor()
        };
        return STOREY * floors + 3.0;
    }
    let h = ns_h21((n * 0.5).floor() * 1.3 + (i as f32) * 17.1, 4.7);
    if h < 0.06 {
        return 0.0;
    }
    STOREY * (3.0 + (h * h * 16.0).floor()) + 3.0
}

#[inline]
fn ns_arch_on(n: f32, arches_p: f32) -> bool {
    let b = (n / BLOCK).floor();
    n - b * BLOCK > 0.5 && n - b * BLOCK < 1.5 && ns_h21(b, 61.1) < arches_p
}

#[inline]
fn ns_pole_on(n: f32, hero: [f32; 4]) -> bool {
    !ns_hero_row(n, hero) && !ns_lantern_block(n) && !ns_crossing(n) && glsl_fract(n * 0.5) < 0.25
}

#[inline]
fn ns_street_torii(n: f32, hero: [f32; 4], street_torii_p: f32, arches_p: f32) -> bool {
    if ns_hero_row(n, hero) {
        return hero[0] == HERO_TORII;
    }
    ns_h21(n, 64.3) < street_torii_p
        && !ns_crossing(n)
        && !ns_arch_on(n, arches_p)
        && !ns_pole_on(n, hero)
}

#[inline]
fn ns_vendings_of(n: f32, s: f32) -> usize {
    (2.0 + (ns_h21(n + 97.1, s + 97.1) * 2.0).floor()) as usize
}

#[inline]
fn ns_bikes_of(n: f32, s: f32) -> usize {
    (2.0 + (ns_h21(n + 95.1, s + 95.1) * 3.0).floor()) as usize
}

#[inline]
fn ns_bike_z(n: f32, k: f32) -> f32 {
    n * UNIT + 0.8 + k * 0.5
}

#[inline]
fn ns_column_span(i: i32) -> (f32, f32) {
    if i == 0 {
        return (-HALF, HALF);
    }
    let a = HALF + ((i.abs() as f32) - 1.0) * COL;
    if i > 0 { (a, a + COL) } else { (-a - COL, -a) }
}

fn ns_cell_box(i: i32, n: f32) -> [f32; 4] {
    let sp = ns_column_span(i);
    if i == 1 || i == -1 {
        let w = ns_wall_x(n, i as f32);
        return if i > 0 {
            [w, sp.1, n * UNIT, n * UNIT + UNIT]
        } else {
            [sp.0, -w, n * UNIT, n * UNIT + UNIT]
        };
    }
    let mut z0 = n * UNIT;
    let mut z1 = z0 + UNIT;
    if glsl_fract(n * 0.5) < 0.25 {
        z0 += 0.6;
    } else {
        z1 -= 0.6;
    }
    [sp.0 + 0.6, sp.1 - 0.6, z0, z1]
}

fn ns_billboard_of(n: f32, s: f32) -> [f32; 2] {
    let b = ns_first_row(n, s);
    let hb = ns_height_of(s as i32, n);
    let on = ns_h21(b + 33.3, s + 33.3) < 0.35 && hb > 3.0 * STOREY;
    if on {
        [hb, hb + 2.5 + 2.0 * ns_h21(b + 3.3, s + 3.3)]
    } else {
        [0.0, 0.0]
    }
}

fn ns_torii_of(i: i32, n: f32, roof_torii_p: f32) -> [f32; 4] {
    let hb = ns_height_of(i, n);
    if hb <= 0.0 {
        return [0.0; 4];
    }
    let (x0, x1, z0, z1, id_x, id_y) = if i == 1 || i == -1 {
        let s = i as f32;
        if ns_billboard_of(n, s)[1] > 0.0 {
            return [0.0; 4];
        }
        let span = ns_row_span(n, s);
        let w = ns_wall_x(n, s);
        let sp = ns_column_span(i);
        let x0 = if s > 0.0 { w } else { sp.0 };
        let x1 = if s > 0.0 { sp.1 } else { -w };
        let z0 = span.0 * UNIT;
        let z1 = z0 + span.1 * UNIT;
        (x0, x1, z0, z1, span.0, s)
    } else {
        let b = ns_cell_box(i, n);
        let k = (n * 0.5).floor();
        let z0 = k * 2.0 * UNIT + 0.6;
        let z1 = z0 + 2.0 * UNIT - 1.2;
        (b[0], b[1], z0, z1, k, (i as f32) * 7.3)
    };
    if ns_h21(id_x + 71.3, id_y + 71.3) >= roof_torii_p {
        return [0.0; 4];
    }
    let sz = (0.85 + 0.45 * ns_h21(id_x + 72.1, id_y + 72.1)).min((x1 - x0) / 3.6);
    let street_side = if i < 0 { x1 } else { x0 };
    let x = street_side + (0.5 * (x0 + x1) - street_side) * 0.45;
    let z = (z0 + 1.0) + ((z1 - 1.0) - (z0 + 1.0)) * ns_h21(id_x + 73.7, id_y + 73.7);
    [x, z, sz, hb]
}

fn ns_stack_of(n: f32, s: f32) -> [f32; 4] {
    let span = ns_row_span(n, s);
    let id_x = span.0;
    let id_y = s;
    let hb = ns_height_of(s as i32, n);
    let width = span.1 * UNIT;
    let busy = ns_busy(n);
    let on = ns_h21(id_x + 51.7, id_y + 51.7) < (0.45 + 0.40 * busy)
        && hb > 12.0
        && ns_front_kind(n, s) >= 0.16;
    if !on {
        return [0.0; 4];
    }
    let w = 0.8 + 0.5 * ns_h21(id_x + 52.3, id_y + 52.3);
    let start = if ns_h21(id_x + 53.9, id_y + 53.9) < 0.5 {
        0.3
    } else {
        width - 0.3 - w
    };
    let top =
        (hb - 0.8).min(3.5 + STOREY * (2.0 + (ns_h21(id_x + 54.1, id_y + 54.1) * 4.0).floor()));
    [start, w, 3.5, top]
}

#[inline]
fn ns_big_shape(id_x: f32, id_y: f32) -> f32 {
    (ns_h21(id_x + 63.7, id_y + 63.7) * 4.0).floor()
}

fn ns_big_box_of(n: f32, s: f32, st: [f32; 4]) -> [f32; 4] {
    let span = ns_row_span(n, s);
    let id_x = span.0;
    let id_y = s;
    let hb = ns_height_of(s as i32, n);
    let width = span.1 * UNIT;
    let (free_x, free_y) = if st[1] > 0.0 {
        if st[0] > 0.5 * width {
            (0.2, st[0] - 0.3)
        } else {
            (st[0] + st[1] + 0.3, width - 0.2)
        }
    } else {
        (0.2, width - 0.2)
    };
    let sz = (1.5 + 0.7 * ns_h21(id_x + 62.9, id_y + 62.9)).min(free_y - free_x);
    let h = if ns_big_shape(id_x, id_y) > 2.5 {
        1.85 * sz
    } else {
        sz
    };
    let on = ns_h21(id_x + 61.3, id_y + 61.3) < 0.55
        && ns_front_kind(n, s) >= 0.16
        && sz >= 1.1
        && hb > 4.6 + h;
    if on {
        [0.5 * (free_x + free_y - sz), 3.6 + h, sz, h]
    } else {
        [0.0; 4]
    }
}

#[inline]
fn ns_front_z(b: f32, width: f32, s: f32, a0: f32, a1: f32) -> (f32, f32) {
    if s > 0.0 {
        (b * UNIT + (width - a1), b * UNIT + (width - a0))
    } else {
        (b * UNIT + a0, b * UNIT + a1)
    }
}

fn ns_board_of(n: f32, s: f32) -> [f32; 4] {
    let zc = n * UNIT + 1.2 + 2.0 * ns_h21(n + 93.1, s + 93.1);
    if ns_h21(n + 93.9, s + 93.9) < 0.45 {
        [s * (HALF - 0.55), zc, 0.24, 0.92]
    } else {
        [
            s * (HALF - 0.5),
            zc,
            0.19 + 0.05 * ns_h21(n + 94.7, s + 94.7),
            1.0 + 0.5 * ns_h21(n + 95.3, s + 95.3),
        ]
    }
}

#[inline]
fn ns_board_depth(b: [f32; 4]) -> f32 {
    if b[2] > 0.235 { 0.17 } else { 0.13 }
}

#[inline]
fn ns_signal_pole(s: f32) -> f32 {
    s * (HALF - 0.35)
}

#[inline]
fn ns_signal_head(s: f32) -> f32 {
    s * (HALF - 2.75)
}

#[inline]
fn ns_signal_side(n: f32) -> f32 {
    if ns_h21(n, 81.3) < 0.5 { -1.0 } else { 1.0 }
}

#[inline]
fn ns_lamp_pole(s: f32) -> f32 {
    s * (HALF - 0.4)
}

#[inline]
fn ns_pole_x(s: f32) -> f32 {
    s * (HALF - 0.3)
}

#[inline]
fn ns_string_z(m: f32) -> f32 {
    m * 2.0 * UNIT + 2.1
}

// ---- Camera & conservative frustum culling ----

struct Camera {
    pos: [f32; 3],
    yaw: f32,
    pitch: f32,
    roll: f32,
    half_x: f32,
    half_y: f32,
}

impl Camera {
    fn from_state(state: &[f32], out_w: u32, out_h: u32) -> Self {
        let pos = [
            state.first().copied().unwrap_or(0.0),
            state.get(1).copied().unwrap_or(1.8),
            state.get(2).copied().unwrap_or(0.0),
        ];
        let yaw = state.get(3).copied().unwrap_or(0.0);
        let pitch = state.get(4).copied().unwrap_or(0.0);
        let roll = state.get(5).copied().unwrap_or(0.0);
        let lens = state.get(6).copied().unwrap_or(1.0).max(1e-4);
        let aspect = (out_w.max(1) as f32) / (out_h.max(1) as f32);
        let scale = lens * 0.72;
        // 6% conservative margin so geometry straddling the frustum edge is never popped.
        Self {
            pos,
            yaw,
            pitch,
            roll,
            half_x: 0.5 * scale * aspect * 1.06,
            half_y: 0.5 * scale * 1.06,
        }
    }

    #[inline]
    fn world_to_cam(&self, p: [f32; 3]) -> [f32; 3] {
        let dx = p[0] - self.pos[0];
        let dy = p[1] - self.pos[1];
        let dz = p[2] - self.pos[2];
        let (vx, vz1) = rot2(dx, dz, -self.yaw);
        let (vy, vz) = rot2(dy, vz1, self.pitch);
        let (qx, qy) = rot2(vx, vy, -self.roll);
        [qx, qy, vz]
    }

    fn aabb_visible(&self, lo: [f32; 3], hi: [f32; 3]) -> bool {
        let mut all_near = true;
        let mut all_far = true;
        let mut all_left = true;
        let mut all_right = true;
        let mut all_bot = true;
        let mut all_top = true;
        let mut any_behind = false;

        for ix in 0..2 {
            let x = if ix == 0 { lo[0] } else { hi[0] };
            for iy in 0..2 {
                let y = if iy == 0 { lo[1] } else { hi[1] };
                for iz in 0..2 {
                    let z = if iz == 0 { lo[2] } else { hi[2] };
                    let c = self.world_to_cam([x, y, z]);
                    if c[2] > NS_Z_NEAR {
                        all_near = false;
                    } else {
                        any_behind = true;
                    }
                    if c[2] < FAR {
                        all_far = false;
                    }
                    let lx = self.half_x * c[2];
                    let ly = self.half_y * c[2];
                    if c[0] >= -lx {
                        all_left = false;
                    }
                    if c[0] <= lx {
                        all_right = false;
                    }
                    if c[1] >= -ly {
                        all_bot = false;
                    }
                    if c[1] <= ly {
                        all_top = false;
                    }
                }
            }
        }
        if all_near || all_far {
            return false;
        }
        if !any_behind && (all_left || all_right || all_bot || all_top) {
            return false;
        }
        true
    }
}

// ---- Geometry emission helpers ----

#[inline]
fn state_v4(state: &[f32], offset: usize) -> [f32; 4] {
    [
        state.get(offset).copied().unwrap_or(0.0),
        state.get(offset + 1).copied().unwrap_or(0.0),
        state.get(offset + 2).copied().unwrap_or(0.0),
        state.get(offset + 3).copied().unwrap_or(0.0),
    ]
}

#[inline]
fn push_aabb_prop(
    dst: &mut Vec<PropInstance>,
    lo: [f32; 3],
    hi: [f32; 3],
    kind: f32,
    p0: f32,
    p1: f32,
    p2: f32,
) {
    let sx = (hi[0] - lo[0]).abs();
    let sy = (hi[1] - lo[1]).abs();
    let sz = (hi[2] - lo[2]).abs();
    if sx <= 1e-6 || sy <= 1e-6 || sz <= 1e-6 {
        return;
    }
    let cx = 0.5 * (lo[0] + hi[0]);
    let cy = 0.5 * (lo[1] + hi[1]);
    let cz = 0.5 * (lo[2] + hi[2]);
    dst.push(PropInstance([
        cx, cy, cz, kind, sx, 0.0, 0.0, p0, 0.0, sy, 0.0, p1, 0.0, 0.0, sz, p2,
    ]));
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn push_rod_prop(
    dst: &mut Vec<PropInstance>,
    a: [f32; 3],
    b: [f32; 3],
    r: f32,
    kind: f32,
    p0: f32,
    p1: f32,
    p2: f32,
) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let len = (dx * dx + dy * dy + dz * dz).sqrt();
    if len <= 1e-6 {
        return;
    }
    let ey_dir = [dx / len, dy / len, dz / len];
    // Extend slightly along axis to approximate capsule end-caps at tube joints.
    let ext_a = if a[1] <= 1e-4 { 0.0 } else { 0.5 * r };
    let ext_b = 0.5 * r;
    let pa = [
        a[0] - ey_dir[0] * ext_a,
        a[1] - ey_dir[1] * ext_a,
        a[2] - ey_dir[2] * ext_a,
    ];
    let pb = [
        b[0] + ey_dir[0] * ext_b,
        b[1] + ey_dir[1] * ext_b,
        b[2] + ey_dir[2] * ext_b,
    ];
    let ey = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
    let origin = [
        0.5 * (pa[0] + pb[0]),
        0.5 * (pa[1] + pb[1]),
        0.5 * (pa[2] + pb[2]),
    ];

    // Pick a stable reference vector not parallel to ey_dir.
    let ref_v = if ey_dir[1].abs() < 0.9 {
        [0.0_f32, 1.0, 0.0]
    } else {
        [1.0_f32, 0.0, 0.0]
    };
    let ux = ref_v[1] * ey_dir[2] - ref_v[2] * ey_dir[1];
    let uy = ref_v[2] * ey_dir[0] - ref_v[0] * ey_dir[2];
    let uz = ref_v[0] * ey_dir[1] - ref_v[1] * ey_dir[0];
    let u_len = (ux * ux + uy * uy + uz * uz).sqrt().max(1e-6);
    let ex_dir = [ux / u_len, uy / u_len, uz / u_len];
    // ez_dir = cross(ex_dir, ey_dir) -> right-handed det([ex, ey, ez]) > 0.
    let ez_dir = [
        ex_dir[1] * ey_dir[2] - ex_dir[2] * ey_dir[1],
        ex_dir[2] * ey_dir[0] - ex_dir[0] * ey_dir[2],
        ex_dir[0] * ey_dir[1] - ex_dir[1] * ey_dir[0],
    ];
    dst.push(PropInstance([
        origin[0],
        origin[1],
        origin[2],
        kind,
        ex_dir[0] * r,
        ex_dir[1] * r,
        ex_dir[2] * r,
        p0,
        ey[0],
        ey[1],
        ey[2],
        p1,
        ez_dir[0] * r,
        ez_dir[1] * r,
        ez_dir[2] * r,
        p2,
    ]));
}

#[inline]
fn push_sphere_prop(
    dst: &mut Vec<PropInstance>,
    center: [f32; 3],
    radii: [f32; 3],
    kind: f32,
    p0: f32,
    p1: f32,
    p2: f32,
) {
    dst.push(PropInstance([
        center[0], center[1], center[2], kind, radii[0], 0.0, 0.0, p0, 0.0, radii[1], 0.0, p1, 0.0,
        0.0, radii[2], p2,
    ]));
}

fn emit_torii_boxes(
    dst: &mut Vec<PropInstance>,
    base: [f32; 3],
    k: f32,
    kind: f32,
    is_rooftop: bool,
    hb: f32,
) {
    let pieces: [([f32; 3], [f32; 3], f32); 4] = [
        ([-1.0, 1.4, 0.0], [0.12, 1.4, 0.12], 0.0),
        ([1.0, 1.4, 0.0], [0.12, 1.4, 0.12], 0.0),
        ([0.0, 2.25, 0.0], [1.25, 0.08, 0.07], 1.0),
        ([0.0, 2.88, 0.0], [1.6, 0.13, 0.17], 2.0),
    ];
    for (c, h, piece_code) in pieces {
        let lo = [
            base[0] + (c[0] - h[0]) * k,
            base[1] + (c[1] - h[1]) * k,
            base[2] + (c[2] - h[2]) * k,
        ];
        let hi = [
            base[0] + (c[0] + h[0]) * k,
            base[1] + (c[1] + h[1]) * k,
            base[2] + (c[2] + h[2]) * k,
        ];
        if is_rooftop {
            push_aabb_prop(dst, lo, hi, kind, k, hb, 2.0 + piece_code);
        } else {
            push_aabb_prop(dst, lo, hi, kind, piece_code, 0.0, 0.0);
        }
    }
}

fn emit_signal(batch: &mut NeonStreetBatch, cam: &Camera, zp: f32, s: f32) {
    let px = ns_signal_pole(s);
    let hx = ns_signal_head(s);
    let e0 = px + s * 0.12;
    let e1 = px - s * 3.2;
    if !cam.aabb_visible([e0.min(e1), 0.0, zp - 0.3], [e0.max(e1), 5.85, zp + 0.2]) {
        return;
    }
    push_rod_prop(
        &mut batch.solid_rods,
        [px, 0.0, zp],
        [px, 5.75, zp],
        0.09,
        4.0,
        s,
        zp,
        0.0,
    );
    push_rod_prop(
        &mut batch.solid_rods,
        [px, 5.55, zp],
        [px - s * 3.1, 5.55, zp],
        0.055,
        4.0,
        s,
        zp,
        0.0,
    );
    push_rod_prop(
        &mut batch.solid_rods,
        [hx, 5.55, zp],
        [hx, 5.33, zp],
        0.03,
        4.0,
        s,
        zp,
        0.0,
    );
    push_aabb_prop(
        &mut batch.solid_boxes,
        [hx - 0.62, 4.95, zp - 0.09],
        [hx + 0.62, 5.35, zp + 0.09],
        4.0,
        s,
        zp,
        1.0,
    );
    for bi in 1..4 {
        let c = hx + 0.4 * ((bi - 2) as f32);
        push_aabb_prop(
            &mut batch.solid_boxes,
            [c - 0.17, 5.29, zp - 0.27],
            [c + 0.17, 5.32, zp - 0.09],
            4.0,
            s,
            zp,
            2.0,
        );
    }
    let xa = px - s * 0.12;
    let xb = px - s * 0.34;
    push_aabb_prop(
        &mut batch.solid_boxes,
        [xa.min(xb), 2.3, zp - 0.18],
        [xa.max(xb), 3.0, zp + 0.18],
        4.0,
        s,
        zp,
        3.0,
    );
    let xc = px - s * 0.06;
    let xd = px - s * 0.6;
    push_aabb_prop(
        &mut batch.solid_boxes,
        [xc.min(xd), 3.55, zp - 0.13],
        [xc.max(xd), 4.1, zp - 0.11],
        4.0,
        s,
        zp,
        4.0,
    );
}

fn emit_hero_lamp(batch: &mut NeonStreetBatch, cam: &Camera, zp: f32, s: f32) {
    let px = ns_lamp_pole(s);
    let e0 = px + s * 0.2;
    let e1 = px - s * 0.75;
    if !cam.aabb_visible([e0.min(e1), 0.0, zp - 0.72], [e0.max(e1), 4.92, zp + 0.72]) {
        return;
    }
    let crown = [px, 4.72, zp];
    push_rod_prop(
        &mut batch.solid_rods,
        [px, 0.0, zp],
        crown,
        0.075,
        5.0,
        0.0,
        0.0,
        0.0,
    );
    push_sphere_prop(
        &mut batch.solid_spheres,
        [px, 4.82, zp],
        [0.07, 0.07, 0.07],
        5.0,
        0.0,
        0.0,
        0.0,
    );
    let arms: [([f32; 3], [f32; 3], f32); 5] = [
        (crown, [px, 4.53, zp - 0.5], 0.028),
        (crown, [px, 4.53, zp + 0.5], 0.028),
        (crown, [px - s * 0.5, 4.53, zp], 0.028),
        ([px, 3.95, zp], [px - s * 0.55, 3.95, zp], 0.018),
        ([px, 2.55, zp], [px - s * 0.55, 2.55, zp], 0.018),
    ];
    for (ca, cb, cr) in arms {
        push_rod_prop(&mut batch.solid_rods, ca, cb, cr, 5.0, 0.0, 0.0, 0.0);
    }
    for g in [
        [px, 4.37, zp - 0.5],
        [px, 4.37, zp + 0.5],
        [px - s * 0.5, 4.37, zp],
    ] {
        push_sphere_prop(
            &mut batch.solid_spheres,
            g,
            [0.16, 0.16, 0.16],
            5.0,
            1.0,
            0.0,
            0.0,
        );
    }
    // Lamp banner (`glyph_quads`, kind = 1.0, p0 = s).
    batch.glyph_quads.push(PropInstance([
        px - s * 0.30,
        3.25,
        zp,
        1.0,
        -s * 0.46,
        0.0,
        0.0,
        s,
        0.0,
        1.30,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ]));
}

fn emit_hero_bike(batch: &mut NeonStreetBatch, cam: &Camera, n: f32, s: f32) {
    let b0 = [s * (ns_wall_x(n, s) - 0.55), 0.0, n * UNIT + 2.25];
    let at = |q: [f32; 3]| [b0[0] - s * q[0], b0[1] + q[1], b0[2] + q[2]];
    let lo_w = at([-0.4, 0.0, -0.33]);
    let hi_w = at([1.4, 1.12, 0.33]);
    if !cam.aabb_visible(
        [lo_w[0].min(hi_w[0]), 0.0, lo_w[2].min(hi_w[2])],
        [lo_w[0].max(hi_w[0]), 1.12, lo_w[2].max(hi_w[2])],
    ) {
        return;
    }
    let rear = at([0.0, 0.33, 0.0]);
    let crank = at([0.45, 0.27, 0.0]);
    let seat = at([0.28, 0.86, 0.0]);
    let stem = at([0.62, 0.42, 0.0]);
    let post = at([0.84, 1.04, 0.0]);
    let tubes: [([f32; 3], [f32; 3], f32, f32); 11] = [
        (rear, crank, 0.018, 0.0),
        (rear, at([0.3, 0.8, 0.0]), 0.015, 0.0),
        (crank, seat, 0.022, 0.0),
        (crank, stem, 0.026, 0.0),
        (stem, at([0.86, 0.82, 0.0]), 0.026, 0.0),
        (at([0.86, 0.8, 0.0]), at([0.88, 0.93, 0.0]), 0.03, 0.0),
        (at([0.88, 0.82, 0.0]), at([1.05, 0.33, 0.0]), 0.02, 0.0),
        (at([0.88, 0.92, 0.0]), post, 0.016, 2.0),
        (post, at([0.68, 1.02, 0.27]), 0.014, 2.0),
        (post, at([0.68, 1.02, -0.27]), 0.014, 2.0),
        (seat, at([0.27, 0.95, 0.0]), 0.014, 2.0),
    ];
    for (ca, cb, cr, part) in tubes {
        push_rod_prop(&mut batch.solid_rods, ca, cb, cr, 6.0, n, s, part);
    }
    let boxes: [([f32; 3], [f32; 3], f32); 4] = [
        ([0.17, 0.94, -0.09], [0.38, 1.0, 0.09], 3.0),
        ([0.93, 0.8, -0.18], [1.27, 1.04, 0.18], 2.0),
        ([-0.12, 0.8, -0.1], [0.24, 0.83, 0.1], 2.0),
        ([0.0, 0.2, 0.03], [0.5, 0.4, 0.06], 4.0),
    ];
    for (blo, bhi, part) in boxes {
        let pa = at(blo);
        let pb = at(bhi);
        push_aabb_prop(
            &mut batch.solid_boxes,
            [pa[0].min(pb[0]), pa[1].min(pb[1]), pa[2].min(pb[2])],
            [pa[0].max(pb[0]), pa[1].max(pb[1]), pa[2].max(pb[2])],
            6.0,
            n,
            s,
            part,
        );
    }
    // Wheels cutout quad at z = b0.z covering u in [-0.4, 1.45], y in [0.0, 0.72].
    let xa = b0[0] - s * (-0.4);
    let xb = b0[0] - s * 1.45;
    let x_min = xa.min(xb);
    let x_max = xa.max(xb);
    batch.cutouts.push(CutoutPropInstance([
        x_min,
        0.0,
        b0[2],
        x_max - x_min,
        0.0,
        0.72,
        n,
        s,
        b0[0],
        0.0,
        0.0,
        0.0,
    ]));
}

const SIGN_CLEARANCE_Z: f32 = 0.12;
const MIN_FRONT_PART_SPAN_Z: f32 = 0.35;

/// Splits a horizontal `[za, zb]` span around up to two sign `(y0, y1, z0, z1)`
/// boxes whose vertical range overlaps `[y_lo, y_hi]`. Each overlapping sign
/// carves out `[z0 - SIGN_CLEARANCE_Z, z1 + SIGN_CLEARANCE_Z]`, and any
/// surviving sub-segment narrower than `MIN_FRONT_PART_SPAN_Z` is dropped.
/// When no sign overlaps, `[za, zb]` is returned unchanged.
fn split_span_around_signs(
    za: f32,
    zb: f32,
    y_lo: f32,
    y_hi: f32,
    signs: &[Option<[f32; 4]>],
) -> ([(f32, f32); 3], usize) {
    let mut segs = [(0.0_f32, 0.0_f32); 3];
    if zb <= za {
        return (segs, 0);
    }
    segs[0] = (za, zb);
    let mut count = 1usize;
    let mut had_overlap = false;

    for sign in signs.iter().flatten() {
        let [sy0, sy1, sz0, sz1] = *sign;
        if y_hi <= sy0 || y_lo >= sy1 {
            continue;
        }
        let cut0 = sz0 - SIGN_CLEARANCE_Z;
        let cut1 = sz1 + SIGN_CLEARANCE_Z;
        if zb <= cut0 || za >= cut1 {
            continue;
        }
        had_overlap = true;
        let mut next = [(0.0_f32, 0.0_f32); 3];
        let mut next_count = 0usize;
        for &(a, b) in &segs[..count] {
            if b <= cut0 || a >= cut1 {
                if next_count < next.len() {
                    next[next_count] = (a, b);
                    next_count += 1;
                }
            } else {
                if a < cut0 && next_count < next.len() {
                    next[next_count] = (a, cut0);
                    next_count += 1;
                }
                if b > cut1 && next_count < next.len() {
                    next[next_count] = (cut1, b);
                    next_count += 1;
                }
            }
        }
        segs = next;
        count = next_count;
    }

    if had_overlap {
        let mut filtered = [(0.0_f32, 0.0_f32); 3];
        let mut f_count = 0usize;
        for &(a, b) in &segs[..count] {
            if b - a >= MIN_FRONT_PART_SPAN_Z {
                filtered[f_count] = (a, b);
                f_count += 1;
            }
        }
        return (filtered, f_count);
    }

    (segs, count)
}

fn emit_front_parts(
    batch: &mut NeonStreetBatch,
    cam: &Camera,
    n: f32,
    s: f32,
    front: [f32; 4],
    w: f32,
) {
    let b = front[0];
    let width = front[1] * UNIT;
    let hb = front[2];
    let kind = front[3];
    if width <= 0.0 || hb <= 0.0 {
        return;
    }
    let za = (n * UNIT).max(b * UNIT + 0.2);
    let zb = (n * UNIT + UNIT).min(b * UNIT + width - 0.2);

    // 1. Stack sign casing + lit face
    let st = ns_stack_of(n, s);
    let st_box = if st[1] > 0.0 {
        let (z_lo, z_hi) = ns_front_z(b, width, s, st[0], st[0] + st[1]);
        let zr0 = z_lo.max(n * UNIT);
        let zr1 = z_hi.min(n * UNIT + UNIT);
        if zr1 > zr0 {
            let xa = s * w;
            let xb = s * (w - 0.3);
            let lo = [xa.min(xb), st[2], zr0];
            let hi = [xa.max(xb), st[3], zr1];
            if cam.aabb_visible(lo, hi) {
                push_aabb_prop(&mut batch.solid_boxes, lo, hi, 9.0, n, s, 4.0);
                batch.glyph_quads.push(PropInstance([
                    s * (w - 0.308),
                    0.5 * (st[2] + st[3]),
                    0.5 * (zr0 + zr1),
                    4.0,
                    0.0,
                    0.0,
                    zr1 - zr0,
                    n,
                    0.0,
                    st[3] - st[2],
                    0.0,
                    s,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                ]));
            }
        }
        Some([st[2], st[3], z_lo, z_hi])
    } else {
        None
    };

    // 2. Big sign casing + lit face
    let bx = ns_big_box_of(n, s, st);
    let shape = ns_big_shape(b, s);
    let bx_box = if bx[2] > 0.0 {
        let (z_lo, z_hi) = ns_front_z(b, width, s, bx[0], bx[0] + bx[2]);
        let y0 = bx[1] - bx[3];
        let y1 = bx[1];
        if shape < 0.5 || shape > 2.5 {
            let zr0 = z_lo.max(n * UNIT);
            let zr1 = z_hi.min(n * UNIT + UNIT);
            if zr1 > zr0 {
                let xa = s * w;
                let xb = s * (w - 0.22);
                let lo = [xa.min(xb), y0, zr0];
                let hi = [xa.max(xb), y1, zr1];
                if cam.aabb_visible(lo, hi) {
                    push_aabb_prop(&mut batch.solid_boxes, lo, hi, 9.0, n, s, 4.0);
                    batch.glyph_quads.push(PropInstance([
                        s * (w - 0.228),
                        0.5 * (y0 + y1),
                        0.5 * (zr0 + zr1),
                        5.0,
                        0.0,
                        0.0,
                        zr1 - zr0,
                        n,
                        0.0,
                        bx[3],
                        0.0,
                        s,
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                    ]));
                }
            }
        }
        Some([y0, y1, z_lo, z_hi])
    } else {
        None
    };
    let sign_boxes = [st_box, bx_box];

    // 3. Architectural facade attachments by front kind
    if kind < 0.16 {
        if hb <= 12.0 {
            return;
        }
        let top = (hb - 1.2).min(3.4 + 4.0 * STOREY);
        let xa = s * w;
        let xb = s * (w - 0.35);
        for k in 0..4 {
            let (y0, y1, z0_raw, z1_raw) = match k {
                0 => (3.15, 3.4, za, zb),
                1 => (top, top + 0.25, za, zb),
                2 => (3.15, top + 0.25, b * UNIT + 0.05, b * UNIT + 0.3),
                _ => (
                    3.15,
                    top + 0.25,
                    b * UNIT + width - 0.3,
                    b * UNIT + width - 0.05,
                ),
            };
            let z0 = z0_raw.max(n * UNIT);
            let z1 = z1_raw.min(n * UNIT + UNIT);
            if z1 <= z0 {
                continue;
            }
            let lo = [xa.min(xb), y0, z0];
            let hi = [xa.max(xb), y1, z1];
            if cam.aabb_visible(lo, hi) {
                push_aabb_prop(&mut batch.solid_boxes, lo, hi, 9.0, n, s, 3.0);
            }
        }
        return;
    }
    if kind < 0.32 {
        return;
    }
    if kind < 0.47 {
        let first = ((za - b * UNIT - 0.3) / 1.2).ceil();
        let xa = s * w;
        let xb = s * (w - 0.3);
        for ki in 0..5 {
            let zf = b * UNIT + 0.3 + (first + ki as f32) * 1.2;
            if zf > zb {
                break;
            }
            let lo = [xa.min(xb), 3.3, zf - 0.03];
            let hi = [xa.max(xb), hb - 0.6, zf + 0.03];
            if cam.aabb_visible(lo, hi) {
                push_aabb_prop(&mut batch.solid_boxes, lo, hi, 9.0, n, s, 2.0);
            }
        }
        return;
    }

    let flats = kind < 0.6;
    let deep = if flats { 0.95 } else { 0.45 };
    let xa = s * w;
    let xb = s * (w - deep);
    let max_f = ((hb - 0.6 - 3.3) / STOREY).floor() as i32;
    if zb <= za {
        return;
    }
    for f in 0..max_f {
        let yb = 3.3 + (f as f32) * STOREY;
        if yb + STOREY > hb - 0.6 {
            break;
        }
        let (sy0, sy1, part_y_lo, part_y_hi) = if flats {
            (yb, yb + 0.15, yb, yb + 1.1)
        } else {
            (yb + 2.6, yb + 2.7, yb + 2.6, yb + 2.7)
        };
        let (segs, seg_count) = split_span_around_signs(za, zb, part_y_lo, part_y_hi, &sign_boxes);
        for &(seg_za, seg_zb) in &segs[..seg_count] {
            let lo = [xa.min(xb), sy0, seg_za];
            let hi = [xa.max(xb), sy1, seg_zb];
            if cam.aabb_visible(lo, hi) {
                push_aabb_prop(&mut batch.solid_boxes, lo, hi, 9.0, n, s, 0.0);
            }
            if flats {
                let xc = s * (w - deep + 0.05);
                let plo = [xb.min(xc), yb + 0.15, seg_za];
                let phi = [xb.max(xc), yb + 1.1, seg_zb];
                if cam.aabb_visible(plo, phi) {
                    push_aabb_prop(&mut batch.solid_boxes, plo, phi, 9.0, n, s, 1.0);
                }
            }
        }
    }
}

/// Populate `batch` with all visible Neon Street geometry instances for the
/// current frame state and tier.
pub(crate) fn extract_batch(
    state: &[f32],
    u_frame: &[f32],
    song_time: f32,
    tier: DeviceTier,
    out_w: u32,
    out_h: u32,
    batch: &mut NeonStreetBatch,
) {
    batch.clear();

    let cam = Camera::from_state(state, out_w, out_h);
    let st_sway = state.get(10).copied().unwrap_or(0.0);
    let st_row0 = state.get(18).copied().unwrap_or(0.0);
    let st_m0_base = state.get(19).copied().unwrap_or(0.0);
    let st_hero = state_v4(state, 20);

    let street_torii_p = u_frame.get(PARAM_STREET_TORII).copied().unwrap_or(0.0);
    let arches_p = u_frame.get(PARAM_ARCHES).copied().unwrap_or(0.0);
    let roof_torii_p = u_frame.get(PARAM_ROOF_TORII).copied().unwrap_or(0.0);
    let detail_p = u_frame.get(PARAM_DETAIL).copied().unwrap_or(45.0);
    let quality = u_frame.get(CORE_QUALITY).copied().unwrap_or(1.0);

    let props_enabled = !matches!(tier, DeviceTier::T0 | DeviceTier::T1) && quality >= 0.6;
    let grid_steps = (40.0 + (72.0 - 40.0) * quality + 0.5).floor() as i32;
    let street_steps = (16.0 + (28.0 - 16.0) * quality + 0.5).floor() as usize;
    let detail = detail_p * (0.6 + 0.4 * quality);

    // 1. Architecture: street facades, city walls/roofs, rooftop billboards, rooftop torii.
    let row0_i = st_row0.floor() as i32;
    for row_off in -1..=grid_steps {
        let n = (row0_i + row_off) as f32;
        if ns_crossing(n) {
            continue;
        }
        let z_row_lo = n * UNIT;
        let z_row_hi = z_row_lo + UNIT;
        if z_row_hi < cam.pos[2] - 2.0 || z_row_lo > cam.pos[2] + FAR {
            continue;
        }

        for col_i in -8..=8 {
            if col_i == 0 {
                continue;
            }
            let h = ns_height_of(col_i, n);
            if h <= 0.0 {
                continue;
            }
            let b = ns_cell_box(col_i, n);
            let (x0, x1, z0, z1) = (b[0], b[1], b[2], b[3]);
            if !cam.aabb_visible([x0, 0.0, z0], [x1, h + 12.0, z1]) {
                continue;
            }

            if col_i == 1 || col_i == -1 {
                let s = col_i as f32;
                let w = ns_wall_x(n, s);
                let span = ns_row_span(n, s);
                // Street-facing facade quads (backface-culled against camera X),
                // split at y = 2.45 (glyph-bearing shop fascia) and y = 3.1 (upper storeys).
                if (s > 0.0 && cam.pos[0] < w) || (s < 0.0 && cam.pos[0] > -w) {
                    let row_idx = (row_off + 2) * 2 + usize::from(s > 0.0) as i32;
                    let (shop_col, sign_col, sg) = if (0..96).contains(&row_idx) {
                        let idx = row_idx as usize;
                        let sh = state_v4(state, 1748 + idx * 4);
                        let sc = state_v4(state, 2132 + idx * 4);
                        let g = state_v4(state, 2516 + idx * 4);
                        let sign_rgb = if g[1] > 0.0 {
                            [sc[0], sc[1], sc[2]]
                        } else {
                            [0.0; 3]
                        };
                        ([sh[0], sh[1], sh[2]], sign_rgb, g)
                    } else {
                        ([0.0; 3], [0.0; 3], [0.0; 4])
                    };

                    let shop_kind = (ns_h21(n + 8.3, s + 8.3) * 9.0).floor();
                    let shop_has_glyph_fascia = matches!(shop_kind as i32, 1 | 2 | 4 | 5 | 6);
                    let shop_top = h.min(3.1);
                    if shop_has_glyph_fascia {
                        let lower_top = shop_top.min(2.45);
                        if lower_top > 0.0 {
                            batch.facades_shop_lower.push(FacadeShopInstance([
                                n,
                                s,
                                w,
                                lower_top,
                                0.0,
                                shop_kind,
                                sg[0],
                                0.0,
                                shop_col[0],
                                shop_col[1],
                                shop_col[2],
                                sg[2],
                                sign_col[0],
                                sign_col[1],
                                sign_col[2],
                                sg[3],
                            ]));
                        }
                        if shop_top > 2.45 {
                            batch.facades_shop_fascia.push(FacadeShopInstance([
                                n,
                                s,
                                w,
                                shop_top,
                                2.45,
                                shop_kind,
                                sg[0],
                                0.0,
                                shop_col[0],
                                shop_col[1],
                                shop_col[2],
                                sg[2],
                                sign_col[0],
                                sign_col[1],
                                sign_col[2],
                                sg[3],
                            ]));
                        }
                    } else {
                        batch.facades_shop_lower.push(FacadeShopInstance([
                            n,
                            s,
                            w,
                            shop_top,
                            0.0,
                            shop_kind,
                            sg[0],
                            0.0,
                            shop_col[0],
                            shop_col[1],
                            shop_col[2],
                            sg[2],
                            sign_col[0],
                            sign_col[1],
                            sign_col[2],
                            sg[3],
                        ]));
                    }

                    if h > 3.1 {
                        let kind = ns_front_kind(n, s);
                        batch.facades_upper.push(FacadeUpperInstance([
                            n,
                            s,
                            w,
                            h,
                            span.0,
                            span.1,
                            kind,
                            sg[0],
                            shop_col[0],
                            shop_col[1],
                            shop_col[2],
                            sg[2],
                            sign_col[0],
                            sign_col[1],
                            sign_col[2],
                            sg[3],
                        ]));

                        if tier != DeviceTier::T0 {
                            // Wall-mounted nsPanel floor strips (kind >= 0.6, per row).
                            if kind >= 0.6 {
                                for fl_i in 0..3 {
                                    let fl = fl_i as f32;
                                    let y0 = 3.1 + fl * STOREY;
                                    let y1 = (y0 + STOREY).min(h - 0.6);
                                    if y1 <= y0 {
                                        continue;
                                    }
                                    if ns_h21(n * 7.0 + fl, s * 13.0 + 1.0) < 0.22 {
                                        batch.wall_signs_opaque.push(WallSignInstance([
                                            s,
                                            w,
                                            n * UNIT,
                                            (n + 1.0) * UNIT,
                                            y0,
                                            y1,
                                            0.0,
                                            n,
                                            span.0,
                                            span.1,
                                            fl,
                                            0.0,
                                        ]));
                                    }
                                }
                            }

                            // Span-deduplicated vStack and vBigBox wall signs.
                            if n == span.0 || row_off == -1 {
                                let st = ns_stack_of(n, s);
                                let width = span.1 * UNIT;
                                if st[1] > 0.0 {
                                    let (sz0, sz1) =
                                        ns_front_z(span.0, width, s, st[0], st[0] + st[1]);
                                    batch.wall_signs_opaque.push(WallSignInstance([
                                        s, w, sz0, sz1, st[2], st[3], 1.0, st[0], span.0, span.1,
                                        st[1], 0.0,
                                    ]));
                                }
                                let bx = ns_big_box_of(n, s, st);
                                if bx[2] > 0.0 {
                                    let (bz0, bz1) =
                                        ns_front_z(span.0, width, s, bx[0], bx[0] + bx[2]);
                                    let big_shape = ns_big_shape(span.0, s);
                                    let big_boxed = !(0.5..=2.5).contains(&big_shape);
                                    let inst = WallSignInstance([
                                        s,
                                        w,
                                        bz0,
                                        bz1,
                                        bx[1] - bx[3],
                                        bx[1],
                                        if big_boxed { 2.0 } else { 3.0 },
                                        bx[0],
                                        span.0,
                                        span.1,
                                        bx[2],
                                        bx[3],
                                    ]);
                                    if big_boxed {
                                        batch.wall_signs_opaque.push(inst);
                                    } else {
                                        batch.wall_signs_alpha.push(inst);
                                    }
                                }
                            }
                        }
                    }
                }
                // Rooftop billboard (deduplicated across merged 2-row spans).
                if n == span.0 || row_off == -1 {
                    let bb = ns_billboard_of(n, s);
                    if bb[1] > 0.0 {
                        let bz0 = span.0 * UNIT + 0.4;
                        let bz1 = bz0 + span.1 * UNIT - 0.8;
                        let bx0 = if s > 0.0 { w } else { -w - 0.3 };
                        let bx1 = bx0 + 0.3;
                        if cam.aabb_visible([bx0, bb[0], bz0], [bx1, bb[1], bz1]) {
                            batch.billboards.push(BillboardInstance([
                                0.5 * (bx0 + bx1),
                                0.5 * (bb[0] + bb[1]),
                                0.5 * (bz0 + bz1),
                                span.0,
                                bx1 - bx0,
                                bb[1] - bb[0],
                                bz1 - bz0,
                                s,
                            ]));
                        }
                    }
                }
            }

            // City building faces (backface-culled on CPU against camera position).
            let ci_f = col_i as f32;
            // -Z face (normal 0,0,-1): du = -(x1-x0) along X, dv = +h along Y
            if cam.pos[2] < z0 {
                batch.city_quads.push(CityQuadInstance([
                    x1,
                    0.0,
                    z0,
                    2.0,
                    -(x1 - x0),
                    0.0,
                    0.0,
                    ci_f,
                    0.0,
                    h,
                    0.0,
                    n,
                ]));
            }
            // +Z face (normal 0,0,+1)
            if cam.pos[2] > z1 {
                batch.city_quads.push(CityQuadInstance([
                    x0,
                    0.0,
                    z1,
                    2.0,
                    x1 - x0,
                    0.0,
                    0.0,
                    ci_f,
                    0.0,
                    h,
                    0.0,
                    n,
                ]));
            }
            // -X face (normal -1,0,0) — skip if col_i == 1 (drawn by facade pass)
            if col_i != 1 && cam.pos[0] < x0 {
                batch.city_quads.push(CityQuadInstance([
                    x0,
                    0.0,
                    z0,
                    1.0,
                    0.0,
                    0.0,
                    z1 - z0,
                    ci_f,
                    0.0,
                    h,
                    0.0,
                    n,
                ]));
            }
            // +X face (normal +1,0,0) — skip if col_i == -1 (drawn by facade pass)
            if col_i != -1 && cam.pos[0] > x1 {
                batch.city_quads.push(CityQuadInstance([
                    x1,
                    0.0,
                    z1,
                    1.0,
                    0.0,
                    0.0,
                    -(z1 - z0),
                    ci_f,
                    0.0,
                    h,
                    0.0,
                    n,
                ]));
            }
            // +Y roof (normal 0,+1,0)
            if cam.pos[1] > h {
                batch.city_quads.push(CityQuadInstance([
                    x0,
                    h,
                    z1,
                    3.0,
                    x1 - x0,
                    0.0,
                    0.0,
                    ci_f,
                    0.0,
                    0.0,
                    -(z1 - z0),
                    n,
                ]));
            }

            // Rooftop torii (deduplicated per building span).
            let emit_torii = if col_i == 1 || col_i == -1 {
                let span = ns_row_span(n, col_i as f32);
                n == span.0 || row_off == -1
            } else {
                (n as i32).rem_euclid(2) == 0 || row_off == -1
            };
            if emit_torii {
                let shrine = ns_torii_of(col_i, n, roof_torii_p);
                if shrine[2] > 0.0 {
                    let k = shrine[2];
                    let base = [shrine[0], shrine[3], shrine[1]];
                    if cam.aabb_visible(
                        [base[0] - 1.7 * k, base[1], base[2] - 0.3 * k],
                        [base[0] + 1.7 * k, base[1] + 3.1 * k, base[2] + 0.3 * k],
                    ) {
                        emit_torii_boxes(&mut batch.solid_boxes, base, k, 0.0, true, shrine[3]);
                    }
                }
            }
        }
    }

    // 2. Hero row prop (bike / signal / lamp; HERO_TORII is handled in the street row loop).
    if st_hero[3] > 0.5 {
        let hn = st_hero[1];
        let hi = hn - st_row0;
        if hi >= 1.0 && hi < (ROWS as f32) && hi < (street_steps as f32) {
            let s = st_hero[2];
            if st_hero[0] == HERO_BIKE {
                emit_hero_bike(batch, &cam, hn, s);
            } else if st_hero[0] == HERO_SIGNAL {
                emit_signal(batch, &cam, hn * UNIT + 1.2, s);
            } else if st_hero[0] == HERO_LAMP {
                emit_hero_lamp(batch, &cam, hn * UNIT + 2.25, s);
            }
        }
    }

    // 3. Street props across visible rows `1..min(ROWS, street_steps)`.
    let max_i = ROWS.min(street_steps);
    for i in 1..max_i {
        let n = st_row0 + i as f32;
        let z_front = n * UNIT;
        let approx_dist = (z_front - cam.pos[2]).max(0.0);
        let small = approx_dist < detail + 10.0;
        let people_near = approx_dist < 1.6 * detail + 12.0;
        let crossing = ns_crossing(n);

        for k in 0..2 {
            let s = if k == 0 { -1.0 } else { 1.0 };
            let row = i * 2 + k;
            let sg = state_v4(state, 40 + row * 4);
            let shop = state_v4(state, 264 + row * 4);
            let wall = shop[0];

            // Projecting street sign
            if sg[1] > 0.0 && sg[3] > sg[2] {
                let x_min = if s > 0.0 {
                    (wall - 0.12) - sg[1]
                } else {
                    -(wall - 0.12)
                };
                let lo = [x_min, sg[2], sg[0] - 0.05];
                let hi = [x_min + sg[1], sg[3], sg[0] + 0.05];
                if cam.aabb_visible(lo, hi) {
                    batch.signs.push(SignInstance([
                        x_min,
                        sg[2],
                        sg[0],
                        sg[1],
                        n,
                        s,
                        sg[3] - sg[2],
                        wall,
                    ]));
                }
            }

            // Crossing traffic signal or shop awning
            if crossing {
                if s == ns_signal_side(n) {
                    emit_signal(batch, &cam, n * UNIT + 0.25, s);
                }
            } else if shop[2] > 0.5 {
                let x0 = if s > 0.0 { wall - 1.0 } else { -wall };
                let lo = [x0, 2.3, n * UNIT + 0.15];
                let hi = [x0 + 1.0, 2.6, n * UNIT + UNIT - 0.15];
                if cam.aabb_visible(lo, hi) {
                    push_aabb_prop(&mut batch.solid_boxes, lo, hi, 2.0, n, s, 0.0);
                }
            }

            // Utility pole
            if shop[3] > 0.5 {
                let px = ns_pole_x(s);
                let zp = n * UNIT + 0.35;
                if cam.aabb_visible([px - 0.9, 0.0, zp - 0.1], [px + 0.9, 9.5, zp + 0.1]) {
                    push_aabb_prop(
                        &mut batch.solid_boxes,
                        [px - 0.13, 0.0, zp - 0.03],
                        [px + 0.13, 9.5, zp + 0.03],
                        3.0,
                        0.0,
                        0.0,
                        0.0,
                    );
                    push_aabb_prop(
                        &mut batch.solid_boxes,
                        [px - 0.85, 8.64, zp - 0.03],
                        [px + 0.85, 8.76, zp + 0.03],
                        3.0,
                        0.0,
                        0.0,
                        0.0,
                    );
                    if ns_h21(n + 6.6, s + 6.6) < 0.4 {
                        let bx = px - s * 0.32;
                        push_aabb_prop(
                            &mut batch.solid_boxes,
                            [bx - 0.22, 6.2, zp - 0.03],
                            [bx + 0.22, 7.0, zp + 0.03],
                            3.0,
                            0.0,
                            0.0,
                            0.0,
                        );
                    }
                }
            }

            // Small sidewalk props (T2/T3 high-quality only)
            if props_enabled && small {
                let what = shop[1];
                if what == 1.0 {
                    // Swaying banners (1 or 2 per row)
                    for ji in 0..2 {
                        if ji > 0 && ns_h21(n + 96.1, s + 96.1) < 0.5 {
                            break;
                        }
                        let j = ji as f32;
                        let pole = [s * (HALF - 0.3), 0.0, n * UNIT + 0.9 + 1.7 * j];
                        let turn = st_sway * (0.9 + 0.6 * ns_h21(n * 2.0 + j + 3.3, s + 3.3));
                        let u = [-s * turn.cos(), 0.0, turn.sin()];
                        if cam.aabb_visible(
                            [pole[0] - 0.55, 0.0, pole[2] - 0.55],
                            [pole[0] + 0.55, 2.25, pole[2] + 0.55],
                        ) {
                            push_rod_prop(
                                &mut batch.solid_rods,
                                pole,
                                [pole[0], 2.2, pole[2]],
                                0.025,
                                11.0,
                                n,
                                s,
                                0.0,
                            );
                            batch.glyph_quads.push(PropInstance([
                                pole[0] + u[0] * 0.255,
                                1.30,
                                pole[2] + u[2] * 0.255,
                                3.0,
                                u[0] * 0.45,
                                0.0,
                                u[2] * 0.45,
                                n,
                                0.0,
                                1.50,
                                0.0,
                                s,
                                0.0,
                                0.0,
                                0.0,
                                j,
                            ]));
                        }
                    }
                } else if what == 2.0 {
                    // Standing board
                    let b = ns_board_of(n, s);
                    let hz = ns_board_depth(b);
                    let lo = [b[0] - b[2], 0.0, b[1] - hz];
                    let hi = [b[0] + b[2], b[3], b[1] + hz];
                    if cam.aabb_visible(lo, hi) {
                        push_aabb_prop(&mut batch.glyph_boxes, lo, hi, 2.0, n, s, 0.0);
                    }
                } else if what == 3.0 {
                    // Parked bicycles
                    let cnt = ns_bikes_of(n, s).min(4);
                    for bi in 0..cnt {
                        let bf = bi as f32;
                        let bz = ns_bike_z(n, bf);
                        let origin_x = s * (HALF - 0.32);
                        let xa = origin_x - s * (-0.4);
                        let xb = origin_x - s * 1.4;
                        let x_min = xa.min(xb);
                        let x_max = xa.max(xb);
                        if cam.aabb_visible([x_min, 0.0, bz - 0.05], [x_max, 1.15, bz + 0.05]) {
                            batch.cutouts.push(CutoutPropInstance([
                                x_min,
                                0.0,
                                bz,
                                x_max - x_min,
                                2.0,
                                1.15,
                                n,
                                s,
                                bf,
                                0.0,
                                0.0,
                                0.0,
                            ]));
                        }
                    }
                } else if what == 4.0 {
                    // Sidewalk shrine
                    let w_signed = s * ns_wall_x(n, s);
                    let zc = n * UNIT + 2.25;
                    let xa_b = w_signed - s * 0.05;
                    let xb_b = w_signed - s * 1.65;
                    if cam.aabb_visible(
                        [xa_b.min(xb_b), 0.0, zc - 0.75],
                        [xa_b.max(xb_b), 1.6, zc + 0.75],
                    ) {
                        let shrine_boxes = [
                            ([0.05, 0.95], [0.0, 0.5], [zc - 0.5, zc + 0.5], 0.0),
                            ([0.15, 0.8], [0.5, 1.25], [zc - 0.38, zc + 0.38], 1.0),
                            ([0.05, 0.92], [1.25, 1.42], [zc - 0.5, zc + 0.5], 2.0),
                            ([1.47, 1.55], [0.0, 1.5], [zc - 0.48, zc - 0.41], 3.0),
                            ([1.47, 1.55], [0.0, 1.5], [zc + 0.41, zc + 0.48], 3.0),
                            ([1.49, 1.53], [1.15, 1.21], [zc - 0.55, zc + 0.55], 3.0),
                            ([1.46, 1.56], [1.42, 1.5], [zc - 0.68, zc + 0.68], 4.0),
                        ];
                        for (xr, yr, zr, part) in shrine_boxes {
                            let xa = w_signed - s * xr[0];
                            let xb = w_signed - s * xr[1];
                            push_aabb_prop(
                                &mut batch.solid_boxes,
                                [xa.min(xb), yr[0], zr[0]],
                                [xa.max(xb), yr[1], zr[1]],
                                10.0,
                                n,
                                s,
                                part,
                            );
                        }
                        let xl = w_signed - s * 1.51;
                        for dz in [-0.6_f32, 0.6_f32] {
                            push_sphere_prop(
                                &mut batch.solid_spheres,
                                [xl, 1.17, zc + dz],
                                [0.09, 0.13, 0.09],
                                10.0,
                                n,
                                s,
                                5.0,
                            );
                        }
                    }
                } else if what == 5.0 {
                    // Vending machines
                    let v_cnt = ns_vendings_of(n, s).min(3);
                    let w = ns_wall_x(n, s);
                    let xa = s * (w - 0.05);
                    let xb = s * (w - 0.75);
                    for vi in 0..v_cnt {
                        let vf = vi as f32;
                        let z0 = n * UNIT + 0.5 + vf * 0.95;
                        let lo = [xa.min(xb), 0.0, z0];
                        let hi = [xa.max(xb), 1.85, z0 + 0.9];
                        if cam.aabb_visible(lo, hi) {
                            push_aabb_prop(&mut batch.solid_boxes, lo, hi, 8.0, n, s, vf);
                        }
                    }
                }
            }

            // Facade front attachments (stack signs, big signs, mullions, balconies)
            if props_enabled && small && !crossing {
                let front = state_v4(state, 488 + row * 4);
                emit_front_parts(batch, &cam, n, s, front, wall);
            }
        }

        // Center-of-street torii
        if ns_street_torii(n, st_hero, street_torii_p, arches_p) {
            let zc = (n + 0.5) * UNIT;
            if cam.aabb_visible(
                [-1.7 * STREET_TORII, 0.0, zc - 0.5],
                [1.7 * STREET_TORII, 3.1 * STREET_TORII, zc + 0.5],
            ) {
                emit_torii_boxes(
                    &mut batch.solid_boxes,
                    [0.0, 0.0, zc],
                    STREET_TORII,
                    1.0,
                    false,
                    0.0,
                );
            }
        }

        // Street arch
        if ns_arch_on(n, arches_p) {
            let z0 = n * UNIT + 0.4;
            if cam.aabb_visible([-HALF - 0.1, 0.0, z0 - 0.1], [HALF + 0.1, 7.15, z0 + 0.4]) {
                push_aabb_prop(
                    &mut batch.solid_boxes,
                    [-HALF + 0.23, 0.0, z0],
                    [-HALF + 0.47, 5.6, z0 + 0.3],
                    7.0,
                    0.0,
                    0.0,
                    0.0,
                );
                push_aabb_prop(
                    &mut batch.solid_boxes,
                    [HALF - 0.47, 0.0, z0],
                    [HALF - 0.23, 5.6, z0 + 0.3],
                    7.0,
                    0.0,
                    0.0,
                    0.0,
                );
                push_aabb_prop(
                    &mut batch.glyph_boxes,
                    [-HALF + 0.15, 5.6, z0],
                    [HALF - 0.15, 7.0, z0 + 0.3],
                    0.0,
                    n,
                    0.0,
                    0.0,
                );
                push_aabb_prop(
                    &mut batch.solid_boxes,
                    [-HALF - 0.1, 7.0, z0 - 0.1],
                    [HALF + 0.1, 7.15, z0 + 0.4],
                    7.0,
                    0.0,
                    0.0,
                    0.0,
                );
            }
        }

        // Walking people (T2/T3 high-quality only)
        if props_enabled && people_near {
            for k in 0..3 {
                let pace = match k {
                    0 => 1.25_f32,
                    1 => -1.15_f32,
                    _ => 0.95_f32,
                };
                for j in 0..2 {
                    let who = state_v4(state, 712 + (i * 6 + k * 2 + j) * 4);
                    if who[2] <= 0.0 {
                        continue;
                    }
                    let m = ((n * UNIT - pace * song_time) / UNIT).floor() + (j as f32);
                    let lo = [who[0] - 0.4, 0.0, who[1] - 0.05];
                    let hi = [who[0] + 0.4, who[2] + 0.05, who[1] + 0.05];
                    if cam.aabb_visible(lo, hi) {
                        batch.cutouts.push(CutoutPropInstance([
                            who[0] - 0.4,
                            0.0,
                            who[1],
                            0.8,
                            1.0,
                            who[2] + 0.05,
                            m,
                            k as f32,
                            who[0],
                            who[2],
                            who[3],
                            0.0,
                        ]));
                    }
                }
            }
        }
    }

    // 4. Overhead lantern strings (sorted far-to-near for alpha blending).
    for idx in 0..28 {
        let st = state_v4(state, 2900 + idx * 4);
        if st[3] < 0.0 {
            continue;
        }
        let m = st_m0_base + idx as f32;
        let z = ns_string_z(m);
        if z <= cam.pos[2] + NS_Z_NEAR || z >= cam.pos[2] + FAR {
            continue;
        }
        if cam.aabb_visible(
            [-HALF, st[3] - 1.35, z - 0.05],
            [HALF, st[3] + 0.35, z + 0.05],
        ) {
            batch
                .strings
                .push(StringInstance([m, z, st[3], 0.0, st[0], st[1], st[2], 0.0]));
        }
    }
    batch
        .strings
        .sort_unstable_by(|a, b| b.0[1].total_cmp(&a.0[1]));

    // 5. Overhead wires (T1-T3 only).
    if tier != DeviceTier::T0 {
        let span_start = ((cam.pos[2] - 0.35) / (2.0 * UNIT)).floor() as i32;
        let span_end = ((cam.pos[2] + FAR - 0.35) / (2.0 * UNIT)).ceil() as i32;
        for span_idx in span_start..=span_end {
            let z0 = 0.35 + (span_idx as f32) * (2.0 * UNIT);
            let z1 = z0 + 2.0 * UNIT;
            if z1 <= cam.pos[2] + NS_Z_NEAR || z0 >= cam.pos[2] + FAR {
                continue;
            }
            if ns_lantern_block((z0 / UNIT).floor())
                && ns_lantern_block(((z0 + UNIT) / UNIT).floor())
            {
                continue;
            }
            for ki in 0..6 {
                let s = if ki < 3 { 1.0 } else { -1.0 };
                let j = (ki % 3) as f32;
                let x0 = ns_pole_x(s) + s * (0.35 * j - 0.35);
                let y0 = 7.6 + 0.45 * j;
                if cam.aabb_visible([x0 - 0.1, y0 - 0.6, z0], [x0 + 0.1, y0 + 0.1, z1]) {
                    batch.wires.push(WireInstance([x0, y0, z0, 0.0]));
                }
            }
        }
    }
}

/// Render the Neon Street scene followed by tier-aware bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Neon Street");
    let tier = prep.profile.tier;
    let use_mrt_depth = needs_mrt_depth(tier, &ctx.packed_frame().u_frame);
    let shader_set = shaders_for_tier(tier);

    let prog_facade_shop_lower = ctx.get_or_compile_program_pair(
        shader_set.facade_shop_lower.0,
        shader_set.facade_shop_lower.1,
    )?;
    let prog_facade_shop_fascia = ctx.get_or_compile_program_pair(
        shader_set.facade_shop_fascia.0,
        shader_set.facade_shop_fascia.1,
    )?;
    let prog_facade_upper =
        ctx.get_or_compile_program_pair(shader_set.facade_upper.0, shader_set.facade_upper.1)?;
    let prog_wall_sign = match shader_set.wall_sign {
        Some((v, f)) => Some(ctx.get_or_compile_program_pair(v, f)?),
        None => None,
    };
    let prog_wall_sign_alpha = match shader_set.wall_sign_alpha {
        Some((v, f)) => Some(ctx.get_or_compile_program_pair(v, f)?),
        None => None,
    };
    let prog_city = ctx.get_or_compile_program_pair(shader_set.city.0, shader_set.city.1)?;
    let prog_billboard =
        ctx.get_or_compile_program_pair(shader_set.billboard.0, shader_set.billboard.1)?;
    let prog_sign = ctx.get_or_compile_program_pair(shader_set.sign.0, shader_set.sign.1)?;
    let prog_solid_prop =
        ctx.get_or_compile_program_pair(shader_set.solid_prop.0, shader_set.solid_prop.1)?;
    let prog_glyph_prop =
        ctx.get_or_compile_program_pair(shader_set.glyph_prop.0, shader_set.glyph_prop.1)?;
    let prog_cutout_prop =
        ctx.get_or_compile_program_pair(shader_set.cutout_prop.0, shader_set.cutout_prop.1)?;
    let ground_frag = ground_frag_for_tier(tier, use_mrt_depth);
    let prog_ground = ctx.get_or_compile_program_pair(shader_set.ground.0, ground_frag)?;
    let prog_strings =
        ctx.get_or_compile_program_pair(shader_set.strings.0, shader_set.strings.1)?;
    let prog_wires = match shader_set.wires {
        Some((v, f)) => Some(ctx.get_or_compile_program_pair(v, f)?),
        None => None,
    };
    let (grade_shader, fuses_ink) = {
        let u = &ctx.packed_frame().u_frame;
        let palette_p = (u.get(PARAM_PALETTE_P).copied().unwrap_or(0.0) + 0.5).floor() as i32;
        let ink_p = u.get(PARAM_INK_P).copied().unwrap_or(0.0);
        let blur_p = u.get(PARAM_BLUR_P).copied().unwrap_or(0.0);
        let is_lite = matches!(tier, DeviceTier::T0 | DeviceTier::T1);
        if palette_p == 0 {
            if tier != DeviceTier::T0 && ink_p > 0.0 && blur_p <= 0.0 {
                let s = if is_lite {
                    "neon_street_grade_ink_p0_lite.frag"
                } else {
                    "neon_street_grade_ink_p0.frag"
                };
                (s, true)
            } else {
                let s = if is_lite {
                    "neon_street_grade_p0_lite.frag"
                } else {
                    "neon_street_grade_p0.frag"
                };
                (s, false)
            }
        } else {
            ("neon_street_grade.frag", false)
        }
    };
    let prog_grade = ctx.get_or_compile_program(grade_shader)?;

    let glyphs_tex =
        ctx.get_or_load_asset_texture("neon_street/glyphs.png", TextureSampling::linear_clamp());
    let glyphs_a_tex =
        ctx.get_or_load_asset_texture("neon_street/glyphs_a.png", TextureSampling::linear_clamp());

    let (street_w, street_h) = (width.max(2), height.max(2));
    let (out_fbo, out_tex) = ctx.ensure_target("neon_street:out", street_w, street_h)?;

    let mut meshes = ctx.take_or_init_neon_street_meshes()?;
    {
        let packed = ctx.packed_frame();
        extract_batch(
            &prep.snapshot.state,
            &packed.u_frame,
            prep.snapshot.song_time,
            tier,
            street_w,
            street_h,
            &mut meshes.batch,
        );
    }

    let pass_res = NeonStreetPassResources {
        prog_facade_shop_lower,
        prog_facade_shop_fascia,
        prog_facade_upper,
        prog_wall_sign,
        prog_wall_sign_alpha,
        prog_city,
        prog_billboard,
        prog_sign,
        prog_solid_prop,
        prog_glyph_prop,
        prog_cutout_prop,
        prog_ground,
        prog_strings,
        prog_wires,
        glyphs_tex,
        glyphs_a_tex,
        has_mrt_depth: use_mrt_depth,
    };

    if tier == DeviceTier::T0 {
        let (street_fbo, street_tex, _depth_tex) =
            ctx.ensure_depth_scene_target(DEPTH_T0_KEY, street_w, street_h)?;
        let handles = ctx.gl_handles();
        {
            let ops = ctx.ops();
            let packed = ctx.packed_frame();
            ops.bind_framebuffer(Some(street_fbo));
            ops.invalidate_current_fbo(1);
            ops.viewport(street_w, street_h);
            meshes.draw_pass(
                ops,
                handles,
                &prep.snapshot,
                packed,
                prep.profile,
                prep.state_height,
                street_w,
                street_h,
                &pass_res,
            );
        }
        ctx.put_neon_street_meshes(meshes);

        {
            let ops = ctx.ops();
            let packed = ctx.packed_frame();
            ops.bind_framebuffer(Some(out_fbo));
            ops.invalidate_current_fbo(1);
            ops.viewport(street_w, street_h);
            ops.use_program(prog_grade);
            bind_scene_uniforms(
                ops,
                prog_grade,
                &prep.snapshot,
                packed,
                street_w,
                street_h,
                prep.profile,
                prep.state_height,
            );
            ops.bind_sampler_2d(prog_grade, "uTrail", 0, street_tex);
            ops.bind_sampler_2d(prog_grade, "uStreet", 1, street_tex);
            ops.draw_fullscreen_triangle(handles.vao);
            ops.invalidate_fbo(street_fbo, 1);
        }

        return ctx.finish_hdr_post(
            &prep.snapshot,
            prep.profile,
            out_fbo,
            out_tex,
            street_w,
            street_h,
            width,
            height,
            1.0,
            destination,
        );
    }

    let bypass_compose = can_bypass_compose(&ctx.packed_frame().u_frame) || fuses_ink;
    let (street_fbo, street_tex, street_depth_tex, mrt_attachments) = if use_mrt_depth {
        let (fbo, tex, depth_tex, _hw_depth_tex) =
            ctx.ensure_depth_mrt_scene_target(DEPTH_MRT_KEY, street_w, street_h)?;
        (fbo, tex, Some(depth_tex), 2)
    } else {
        let (fbo, tex, _hw_depth_tex) =
            ctx.ensure_depth_scene_target(DEPTH_T0_KEY, street_w, street_h)?;
        (fbo, tex, None, 1)
    };

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();
        ops.bind_framebuffer(Some(street_fbo));
        ops.invalidate_current_fbo(mrt_attachments);
        ops.viewport(street_w, street_h);
        meshes.draw_pass(
            ops,
            handles,
            &prep.snapshot,
            packed,
            prep.profile,
            prep.state_height,
            street_w,
            street_h,
            &pass_res,
        );
    }
    ctx.put_neon_street_meshes(meshes);

    let compose_pass = if bypass_compose {
        ctx.mark_ping_pong_dirty(TRAIL_KEY);
        None
    } else {
        let prog_compose = ctx.get_or_compile_program("neon_street_compose.frag")?;
        let (trail_fbo, trail_curr_tex, trail_prev_tex) = ctx.ensure_ping_pong(
            TRAIL_KEY,
            street_w,
            street_h,
            TextureSampling::linear_clamp(),
        )?;
        Some((prog_compose, trail_fbo, trail_curr_tex, trail_prev_tex))
    };

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        let grade_trail_tex =
            if let Some((prog_compose, trail_fbo, trail_curr_tex, trail_prev_tex)) = compose_pass {
                ops.bind_framebuffer(Some(trail_fbo));
                ops.viewport(street_w, street_h);
                ops.use_program(prog_compose);
                bind_scene_uniforms(
                    ops,
                    prog_compose,
                    &prep.snapshot,
                    packed,
                    street_w,
                    street_h,
                    prep.profile,
                    prep.state_height,
                );
                ops.bind_sampler_2d(prog_compose, "uStreet", 0, street_tex);
                ops.bind_sampler_2d(
                    prog_compose,
                    "uDepth",
                    1,
                    street_depth_tex.unwrap_or(handles.fallback_tex),
                );
                ops.bind_sampler_2d(prog_compose, "uPrevTrail", 2, trail_prev_tex);
                ops.draw_fullscreen_triangle(handles.vao);
                trail_curr_tex
            } else {
                street_tex
            };

        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(street_w, street_h);
        ops.use_program(prog_grade);
        bind_scene_uniforms(
            ops,
            prog_grade,
            &prep.snapshot,
            packed,
            street_w,
            street_h,
            prep.profile,
            prep.state_height,
        );
        if fuses_ink {
            ops.bind_sampler_2d(prog_grade, "uStreet", 0, street_tex);
            ops.bind_sampler_2d(
                prog_grade,
                "uDepth",
                1,
                street_depth_tex.unwrap_or(handles.fallback_tex),
            );
        } else {
            ops.bind_sampler_2d(prog_grade, "uTrail", 0, grade_trail_tex);
            ops.bind_sampler_2d(prog_grade, "uStreet", 1, street_tex);
        }
        ops.draw_fullscreen_triangle(handles.vao);

        ops.invalidate_fbo(street_fbo, mrt_attachments);
    }

    if !bypass_compose {
        ctx.swap_ping_pong(TRAIL_KEY);
    }

    ctx.finish_hdr_post(
        &prep.snapshot,
        prep.profile,
        out_fbo,
        out_tex,
        street_w,
        street_h,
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
    fn shader_selection_matches_tier_contracts() {
        let t0 = shaders_for_tier(DeviceTier::T0);
        assert_eq!(
            t0.facade_shop_lower.1,
            "neon_street/facade_shop_lower_t0.frag"
        );
        assert_eq!(
            t0.facade_shop_fascia.1,
            "neon_street/facade_shop_fascia_t0.frag"
        );
        assert_eq!(t0.facade_upper.1, "neon_street/facade_upper_t0.frag");
        assert!(t0.wall_sign.is_none());
        assert!(t0.wall_sign_alpha.is_none());
        assert_eq!(t0.solid_prop.1, "neon_street/solid_prop_t0.frag");
        assert_eq!(t0.glyph_prop.1, "neon_street/glyph_prop_t0.frag");
        assert_eq!(t0.ground.1, "neon_street/ground_t0.frag");
        assert!(t0.wires.is_none());

        let t1 = shaders_for_tier(DeviceTier::T1);
        assert_eq!(t1.facade_shop_lower.1, "neon_street/facade_shop_lower.frag");
        assert_eq!(
            t1.facade_shop_fascia.1,
            "neon_street/facade_shop_fascia.frag"
        );
        assert_eq!(t1.facade_upper.1, "neon_street/facade_upper_t1.frag");
        assert_eq!(
            t1.wall_sign,
            Some(("neon_street/wall_sign.vert", "neon_street/wall_sign.frag"))
        );
        assert_eq!(
            t1.wall_sign_alpha,
            Some((
                "neon_street/wall_sign.vert",
                "neon_street/wall_sign_alpha.frag"
            ))
        );
        assert_eq!(t1.city.1, "neon_street/city_t1.frag");
        assert_eq!(t1.solid_prop.1, "neon_street/solid_prop_lite.frag");
        assert_eq!(t1.glyph_prop.1, "neon_street/glyph_prop_lite.frag");
        assert_eq!(t1.cutout_prop.1, "neon_street/cutout_prop_t1.frag");
        assert_eq!(
            t1.wires,
            Some(("neon_street/wires_lite.vert", "neon_street/wires_lite.frag"))
        );

        let t2 = shaders_for_tier(DeviceTier::T2);
        assert_eq!(t2.facade_shop_lower.1, "neon_street/facade_shop_lower.frag");
        assert_eq!(
            t2.facade_shop_fascia.1,
            "neon_street/facade_shop_fascia.frag"
        );
        assert_eq!(t2.facade_upper.1, "neon_street/facade_upper.frag");
        assert_eq!(
            t2.wall_sign,
            Some(("neon_street/wall_sign.vert", "neon_street/wall_sign.frag"))
        );
        assert_eq!(
            t2.wall_sign_alpha,
            Some((
                "neon_street/wall_sign.vert",
                "neon_street/wall_sign_alpha.frag"
            ))
        );
        assert_eq!(t2.city.1, "neon_street/city.frag");
        assert_eq!(t2.solid_prop.1, "neon_street/solid_prop.frag");
        assert_eq!(t2.glyph_prop.1, "neon_street/glyph_prop.frag");
        assert_eq!(t2.cutout_prop.1, "neon_street/cutout_prop.frag");
        assert_eq!(
            t2.wires,
            Some(("neon_street/wires.vert", "neon_street/wires.frag"))
        );
    }

    #[test]
    fn compose_bypass_triggers_only_when_ink_and_blur_are_zero() {
        let mut u_frame = vec![0.0_f32; 240];
        assert!(can_bypass_compose(&u_frame));

        u_frame[PARAM_INK_P] = 0.25;
        assert!(!can_bypass_compose(&u_frame));

        u_frame[PARAM_INK_P] = 0.0;
        u_frame[PARAM_BLUR_P] = 0.1;
        assert!(!can_bypass_compose(&u_frame));
    }

    #[test]
    fn mrt_depth_triggers_only_when_non_t0_and_ink_enabled() {
        let mut u_frame = vec![0.0_f32; 240];
        assert!(!needs_mrt_depth(DeviceTier::T0, &u_frame));
        assert!(!needs_mrt_depth(DeviceTier::T1, &u_frame));
        assert!(!needs_mrt_depth(DeviceTier::T2, &u_frame));

        u_frame[PARAM_INK_P] = 0.5;
        assert!(!needs_mrt_depth(DeviceTier::T0, &u_frame));
        assert!(needs_mrt_depth(DeviceTier::T1, &u_frame));
        assert!(needs_mrt_depth(DeviceTier::T2, &u_frame));
    }

    #[test]
    fn ground_frag_separates_t0_t1_and_t2_t3_with_and_without_mrt() {
        assert_eq!(
            ground_frag_for_tier(DeviceTier::T0, false),
            "neon_street/ground_t0.frag"
        );
        assert_eq!(
            ground_frag_for_tier(DeviceTier::T0, true),
            "neon_street/ground_t0.frag"
        );
        assert_eq!(
            ground_frag_for_tier(DeviceTier::T1, true),
            "neon_street/ground_t1.frag"
        );
        assert_eq!(
            ground_frag_for_tier(DeviceTier::T1, false),
            "neon_street/ground_t1_nomrt.frag"
        );
        assert_eq!(
            ground_frag_for_tier(DeviceTier::T2, true),
            "neon_street/ground.frag"
        );
        assert_eq!(
            ground_frag_for_tier(DeviceTier::T2, false),
            "neon_street/ground_nomrt.frag"
        );
        assert_eq!(
            ground_frag_for_tier(DeviceTier::T3, true),
            "neon_street/ground.frag"
        );
        assert_eq!(
            ground_frag_for_tier(DeviceTier::T3, false),
            "neon_street/ground_nomrt.frag"
        );
    }

    #[test]
    fn extract_batch_populates_architecture_and_skips_wires_on_t0() {
        let mut state = vec![0.0_f32; 3012];
        state[1] = 1.8; // cam y
        state[6] = 1.0; // lens
        state[18] = 0.0; // row0
        state[19] = 0.0; // m0_base

        let mut u_frame = vec![0.0_f32; 240];
        u_frame[PARAM_STREET_TORII] = 0.2;
        u_frame[PARAM_ARCHES] = 0.5;
        u_frame[PARAM_ROOF_TORII] = 0.3;
        u_frame[PARAM_DETAIL] = 45.0;
        u_frame[CORE_QUALITY] = 1.0;

        let mut batch = NeonStreetBatch::new();
        extract_batch(&state, &u_frame, 1.0, DeviceTier::T0, 224, 168, &mut batch);
        assert!(!batch.facades_shop_lower.is_empty());
        assert!(!batch.facades_shop_fascia.is_empty());
        assert!(batch.wall_signs_opaque.is_empty());
        assert!(batch.wall_signs_alpha.is_empty());
        assert!(!batch.city_quads.is_empty());
        assert!(batch.wires.is_empty());

        extract_batch(&state, &u_frame, 1.0, DeviceTier::T2, 640, 480, &mut batch);
        assert!(!batch.facades_shop_lower.is_empty());
        assert!(!batch.facades_shop_fascia.is_empty());
        assert!(!batch.wall_signs_opaque.is_empty());
        assert!(!batch.wires.is_empty());
    }

    #[test]
    fn split_span_around_signs_splits_overlapping_and_drops_slivers() {
        // No overlap: preserves original span verbatim.
        let (segs, n) = split_span_around_signs(0.2, 4.3, 3.3, 4.4, &[Some([5.0, 10.0, 1.0, 2.5])]);
        assert_eq!(n, 1);
        assert_eq!(segs[0], (0.2, 4.3));

        // Centered sign splits into two segments with SIGN_CLEARANCE_Z margin.
        let (segs, n) = split_span_around_signs(0.2, 4.3, 3.3, 4.4, &[Some([3.0, 9.0, 1.5, 2.5])]);
        assert_eq!(n, 2);
        assert!((segs[0].0 - 0.2).abs() < 1e-5);
        assert!((segs[0].1 - (1.5 - SIGN_CLEARANCE_Z)).abs() < 1e-5);
        assert!((segs[1].0 - (2.5 + SIGN_CLEARANCE_Z)).abs() < 1e-5);
        assert!((segs[1].1 - 4.3).abs() < 1e-5);

        // Edge sign leaving a < MIN_FRONT_PART_SPAN_Z sliver drops that sliver.
        let (segs, n) = split_span_around_signs(0.2, 4.3, 3.3, 4.4, &[Some([3.0, 9.0, 0.4, 2.0])]);
        assert_eq!(n, 1);
        assert!((segs[0].0 - (2.0 + SIGN_CLEARANCE_Z)).abs() < 1e-5);
        assert!((segs[0].1 - 4.3).abs() < 1e-5);
    }
}
