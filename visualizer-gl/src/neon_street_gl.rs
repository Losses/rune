//! Unsafe OpenGL / OpenGL ES 3.0 meshes, streaming instance VBOs, and
//! depth-buffered pass orchestration for the hardware-rasterized Neon Street
//! scene.
//!
//! Kept outside `scenes/` so `scenes/` remains `#![forbid(unsafe_code)]`.

use std::f32::consts::{PI, TAU};

use anyhow::Result;
use glow::{Buffer, HasContext, Texture, VertexArray};
use visualizer::{DeviceTier, FrameSnapshot};

use crate::renderer::{GlHandles, GlOps, ProgramId, TierRenderProfile};
use crate::scenes::bind_scene_uniforms;
use crate::scenes::neon_street::{
    BillboardInstance, CityQuadInstance, CutoutPropInstance, FacadeInstance, NeonStreetBatch,
    PropInstance, SignInstance, StringInstance, WireInstance,
};
use crate::state::PackedFrameData;

struct StaticMesh {
    vao: VertexArray,
    vbo: Buffer,
    ibo: Buffer,
    index_count: i32,
}

impl StaticMesh {
    unsafe fn destroy(&self, gl: &glow::Context) {
        // SAFETY: Active GL context guaranteed by caller.
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
            gl.delete_buffer(self.ibo);
        }
    }
}

struct StreamingVbo {
    vbo: Buffer,
    capacity_bytes: usize,
}

impl StreamingVbo {
    unsafe fn new(gl: &glow::Context) -> Result<Self> {
        let vbo = unsafe { gl.create_buffer() }
            .map_err(|e| anyhow::anyhow!("create neon_street instance VBO: {e}"))?;
        Ok(Self {
            vbo,
            capacity_bytes: 0,
        })
    }

    unsafe fn upload<T: Copy>(&mut self, gl: &glow::Context, data: &[T]) {
        if data.is_empty() {
            return;
        }
        // SAFETY: Active GL context guaranteed by caller; `T: Copy` is plain data.
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            let byte_len = std::mem::size_of_val(data);
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, byte_len);
            let needed = byte_len.next_power_of_two().max(1024);
            if needed > self.capacity_bytes {
                self.capacity_bytes = needed;
            }
            // Orphan once per upload so tiled mobile GPUs never stall on in-flight frames.
            gl.buffer_data_size(
                glow::ARRAY_BUFFER,
                self.capacity_bytes as i32,
                glow::STREAM_DRAW,
            );
            gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
        }
    }

    unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe { gl.delete_buffer(self.vbo) };
    }
}

/// GPU meshes and reusable streaming instance buffers for Neon Street.
pub(crate) struct NeonStreetMeshes {
    facade_quad: StaticMesh,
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

    facade_vbo: StreamingVbo,
    city_vbo: StreamingVbo,
    billboard_vbo: StreamingVbo,
    sign_vbo: StreamingVbo,
    solid_box_vbo: StreamingVbo,
    solid_rod_vbo: StreamingVbo,
    solid_sphere_vbo: StreamingVbo,
    glyph_box_vbo: StreamingVbo,
    glyph_quad_vbo: StreamingVbo,
    cutout_vbo: StreamingVbo,
    string_vbo: StreamingVbo,
    wire_vbo: StreamingVbo,

    pub(crate) batch: NeonStreetBatch,
}

/// Programs and textures needed for the single depth-buffered Neon Street pass.
pub(crate) struct NeonStreetPassResources {
    pub prog_facade: ProgramId,
    pub prog_city: ProgramId,
    pub prog_billboard: ProgramId,
    pub prog_sign: ProgramId,
    pub prog_solid_prop: ProgramId,
    pub prog_glyph_prop: ProgramId,
    pub prog_cutout_prop: ProgramId,
    pub prog_ground: ProgramId,
    pub prog_strings: ProgramId,
    pub prog_wires: Option<ProgramId>,
    pub glyphs_tex: Texture,
    pub glyphs_a_tex: Texture,
    pub has_mrt_depth: bool,
}

impl NeonStreetMeshes {
    pub(crate) unsafe fn new(gl: &glow::Context) -> Result<Self> {
        // SAFETY: Active GL context guaranteed by caller.
        unsafe {
            let facade_vbo = StreamingVbo::new(gl)?;
            let city_vbo = StreamingVbo::new(gl)?;
            let billboard_vbo = StreamingVbo::new(gl)?;
            let sign_vbo = StreamingVbo::new(gl)?;
            let solid_box_vbo = StreamingVbo::new(gl)?;
            let solid_rod_vbo = StreamingVbo::new(gl)?;
            let solid_sphere_vbo = StreamingVbo::new(gl)?;
            let glyph_box_vbo = StreamingVbo::new(gl)?;
            let glyph_quad_vbo = StreamingVbo::new(gl)?;
            let cutout_vbo = StreamingVbo::new(gl)?;
            let string_vbo = StreamingVbo::new(gl)?;
            let wire_vbo = StreamingVbo::new(gl)?;

            let (quad_v, quad_i) = build_unit_quad_2f();
            let (box_v, box_i) = build_unit_box_6f();
            let (centered_quad_v, centered_quad_i) = build_centered_quad_6f();
            let (rod_v, rod_i) = build_rod_6f(8);
            let (sphere_v, sphere_i) = build_sphere_6f(12, 8);
            let (wire_v, wire_i) = build_wire_strip_2f(8);

            let facade_quad = create_quad_mesh(
                gl,
                &quad_v,
                &quad_i,
                facade_vbo.vbo,
                std::mem::size_of::<FacadeInstance>() as i32,
                1,
            )?;
            let city_quad = create_quad_mesh(
                gl,
                &quad_v,
                &quad_i,
                city_vbo.vbo,
                std::mem::size_of::<CityQuadInstance>() as i32,
                3,
            )?;
            let billboard_box = create_mesh_6f(
                gl,
                &box_v,
                &box_i,
                billboard_vbo.vbo,
                std::mem::size_of::<BillboardInstance>() as i32,
                2,
            )?;
            let sign_quad = create_quad_mesh(
                gl,
                &quad_v,
                &quad_i,
                sign_vbo.vbo,
                std::mem::size_of::<SignInstance>() as i32,
                2,
            )?;
            let prop_stride = std::mem::size_of::<PropInstance>() as i32;
            let solid_box = create_mesh_6f(gl, &box_v, &box_i, solid_box_vbo.vbo, prop_stride, 4)?;
            let solid_rod = create_mesh_6f(gl, &rod_v, &rod_i, solid_rod_vbo.vbo, prop_stride, 4)?;
            let solid_sphere = create_mesh_6f(
                gl,
                &sphere_v,
                &sphere_i,
                solid_sphere_vbo.vbo,
                prop_stride,
                4,
            )?;
            let glyph_box = create_mesh_6f(gl, &box_v, &box_i, glyph_box_vbo.vbo, prop_stride, 4)?;
            let glyph_quad = create_mesh_6f(
                gl,
                &centered_quad_v,
                &centered_quad_i,
                glyph_quad_vbo.vbo,
                prop_stride,
                4,
            )?;
            let cutout_quad = create_quad_mesh(
                gl,
                &quad_v,
                &quad_i,
                cutout_vbo.vbo,
                std::mem::size_of::<CutoutPropInstance>() as i32,
                3,
            )?;
            let string_quad = create_quad_mesh(
                gl,
                &quad_v,
                &quad_i,
                string_vbo.vbo,
                std::mem::size_of::<StringInstance>() as i32,
                2,
            )?;
            let wire_strip = create_quad_mesh(
                gl,
                &wire_v,
                &wire_i,
                wire_vbo.vbo,
                std::mem::size_of::<WireInstance>() as i32,
                1,
            )?;

            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);

            Ok(Self {
                facade_quad,
                city_quad,
                billboard_box,
                sign_quad,
                solid_box,
                solid_rod,
                solid_sphere,
                glyph_box,
                glyph_quad,
                cutout_quad,
                string_quad,
                wire_strip,
                facade_vbo,
                city_vbo,
                billboard_vbo,
                sign_vbo,
                solid_box_vbo,
                solid_rod_vbo,
                solid_sphere_vbo,
                glyph_box_vbo,
                glyph_quad_vbo,
                cutout_vbo,
                string_vbo,
                wire_vbo,
                batch: NeonStreetBatch::new(),
            })
        }
    }

    pub(crate) unsafe fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: Active GL context guaranteed by caller.
        unsafe {
            self.facade_quad.destroy(gl);
            self.city_quad.destroy(gl);
            self.billboard_box.destroy(gl);
            self.sign_quad.destroy(gl);
            self.solid_box.destroy(gl);
            self.solid_rod.destroy(gl);
            self.solid_sphere.destroy(gl);
            self.glyph_box.destroy(gl);
            self.glyph_quad.destroy(gl);
            self.cutout_quad.destroy(gl);
            self.string_quad.destroy(gl);
            self.wire_strip.destroy(gl);

            self.facade_vbo.destroy(gl);
            self.city_vbo.destroy(gl);
            self.billboard_vbo.destroy(gl);
            self.sign_vbo.destroy(gl);
            self.solid_box_vbo.destroy(gl);
            self.solid_rod_vbo.destroy(gl);
            self.solid_sphere_vbo.destroy(gl);
            self.glyph_box_vbo.destroy(gl);
            self.glyph_quad_vbo.destroy(gl);
            self.cutout_vbo.destroy(gl);
            self.string_vbo.destroy(gl);
            self.wire_vbo.destroy(gl);
        }
    }

    /// Executes the single depth-buffered Neon Street rasterization pass:
    /// opaque geometry (signs -> props -> facades -> city -> billboards ->
    /// cutouts) -> wet ground/sky at `z_ndc = 1.0` -> blended lantern strings
    /// -> blended overhead wires.
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn draw_pass(
        &mut self,
        gl: &glow::Context,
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
        // SAFETY: Active GL context, bound depth-enabled FBO, and valid mesh VAOs.
        unsafe {
            if res.has_mrt_depth {
                gl.draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]);
            }
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(true);
            gl.depth_func(glow::LESS);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::BLEND);
            gl.front_face(glow::CCW);
            gl.cull_face(glow::BACK);

            // 1. Projecting street signs (double-sided thin quads, frontmost occluders).
            if !self.batch.signs.is_empty() {
                gl.disable(glow::CULL_FACE);
                self.sign_vbo.upload(gl, &self.batch.signs);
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
                gl.bind_vertex_array(Some(self.sign_quad.vao));
                gl.draw_elements_instanced(
                    glow::TRIANGLES,
                    self.sign_quad.index_count,
                    glow::UNSIGNED_SHORT,
                    0,
                    self.batch.signs.len() as i32,
                );
            }

            // 2. Solid opaque props (boxes, rods, spheres — closed CCW solids).
            let has_solid = !self.batch.solid_boxes.is_empty()
                || !self.batch.solid_rods.is_empty()
                || !self.batch.solid_spheres.is_empty();
            if has_solid {
                gl.enable(glow::CULL_FACE);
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

                if !self.batch.solid_boxes.is_empty() {
                    self.solid_box_vbo.upload(gl, &self.batch.solid_boxes);
                    gl.bind_vertex_array(Some(self.solid_box.vao));
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        self.solid_box.index_count,
                        glow::UNSIGNED_SHORT,
                        0,
                        self.batch.solid_boxes.len() as i32,
                    );
                }
                if !self.batch.solid_rods.is_empty() {
                    self.solid_rod_vbo.upload(gl, &self.batch.solid_rods);
                    gl.bind_vertex_array(Some(self.solid_rod.vao));
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        self.solid_rod.index_count,
                        glow::UNSIGNED_SHORT,
                        0,
                        self.batch.solid_rods.len() as i32,
                    );
                }
                if !self.batch.solid_spheres.is_empty() {
                    self.solid_sphere_vbo.upload(gl, &self.batch.solid_spheres);
                    gl.bind_vertex_array(Some(self.solid_sphere.vao));
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        self.solid_sphere.index_count,
                        glow::UNSIGNED_SHORT,
                        0,
                        self.batch.solid_spheres.len() as i32,
                    );
                }
            }

            // 3. Glyph-textured props (arches, boards, banners, front sign faces).
            let has_glyph =
                !self.batch.glyph_boxes.is_empty() || !self.batch.glyph_quads.is_empty();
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
                    gl.enable(glow::CULL_FACE);
                    self.glyph_box_vbo.upload(gl, &self.batch.glyph_boxes);
                    gl.bind_vertex_array(Some(self.glyph_box.vao));
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        self.glyph_box.index_count,
                        glow::UNSIGNED_SHORT,
                        0,
                        self.batch.glyph_boxes.len() as i32,
                    );
                }
                if !self.batch.glyph_quads.is_empty() {
                    gl.disable(glow::CULL_FACE);
                    self.glyph_quad_vbo.upload(gl, &self.batch.glyph_quads);
                    gl.bind_vertex_array(Some(self.glyph_quad.vao));
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        self.glyph_quad.index_count,
                        glow::UNSIGNED_SHORT,
                        0,
                        self.batch.glyph_quads.len() as i32,
                    );
                }
            }

            // 4. Street-facing building facades (single-sided CCW quads).
            if !self.batch.facades.is_empty() {
                gl.enable(glow::CULL_FACE);
                self.facade_vbo.upload(gl, &self.batch.facades);
                ops.use_program(res.prog_facade);
                bind_scene_uniforms(
                    ops,
                    res.prog_facade,
                    snapshot,
                    packed,
                    out_w,
                    out_h,
                    profile,
                    state_height,
                );
                ops.bind_sampler_2d(res.prog_facade, "uState", 0, handles.state_tex);
                ops.bind_sampler_2d(res.prog_facade, "uGlyphs", 1, res.glyphs_tex);
                ops.bind_sampler_2d(res.prog_facade, "uGlyphsA", 2, res.glyphs_a_tex);
                gl.bind_vertex_array(Some(self.facade_quad.vao));
                gl.draw_elements_instanced(
                    glow::TRIANGLES,
                    self.facade_quad.index_count,
                    glow::UNSIGNED_SHORT,
                    0,
                    self.batch.facades.len() as i32,
                );
            }

            // 5. Outer city walls and roofs (CCW outward-facing quads).
            if !self.batch.city_quads.is_empty() {
                gl.enable(glow::CULL_FACE);
                self.city_vbo.upload(gl, &self.batch.city_quads);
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
                gl.bind_vertex_array(Some(self.city_quad.vao));
                gl.draw_elements_instanced(
                    glow::TRIANGLES,
                    self.city_quad.index_count,
                    glow::UNSIGNED_SHORT,
                    0,
                    self.batch.city_quads.len() as i32,
                );
            }

            // 6. Rooftop billboards (closed CCW boxes).
            if !self.batch.billboards.is_empty() {
                gl.enable(glow::CULL_FACE);
                self.billboard_vbo.upload(gl, &self.batch.billboards);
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
                gl.bind_vertex_array(Some(self.billboard_box.vao));
                gl.draw_elements_instanced(
                    glow::TRIANGLES,
                    self.billboard_box.index_count,
                    glow::UNSIGNED_SHORT,
                    0,
                    self.batch.billboards.len() as i32,
                );
            }

            // 7. Alpha-tested cutout props (hero bike wheels, people, parked bikes).
            if !self.batch.cutouts.is_empty() {
                gl.disable(glow::CULL_FACE);
                self.cutout_vbo.upload(gl, &self.batch.cutouts);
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
                gl.bind_vertex_array(Some(self.cutout_quad.vao));
                gl.draw_elements_instanced(
                    glow::TRIANGLES,
                    self.cutout_quad.index_count,
                    glow::UNSIGNED_SHORT,
                    0,
                    self.batch.cutouts.len() as i32,
                );
            }

            // 8. Wet ground + sky fullscreen triangle at z_ndc = 1.0 (early-Z rejects covered pixels).
            gl.disable(glow::CULL_FACE);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(false);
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
            gl.bind_vertex_array(Some(handles.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // 9 & 10. Blended overlays (lantern strings & overhead wires).
            // Restrict draw_buffers to COLOR_ATTACHMENT0 so COLOR_ATTACHMENT1
            // (R8 log-depth) is preserved untouched for neon_street_compose.frag.
            let has_overlays = !self.batch.strings.is_empty()
                || (res.prog_wires.is_some() && !self.batch.wires.is_empty());
            if has_overlays {
                if res.has_mrt_depth {
                    gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
                }
                gl.depth_func(glow::LESS);
                gl.depth_mask(false);
                gl.enable(glow::BLEND);

                // 9. Lantern strings (far-to-near standard alpha blend).
                if !self.batch.strings.is_empty() {
                    gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                    self.string_vbo.upload(gl, &self.batch.strings);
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
                    gl.bind_vertex_array(Some(self.string_quad.vao));
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        self.string_quad.index_count,
                        glow::UNSIGNED_SHORT,
                        0,
                        self.batch.strings.len() as i32,
                    );
                }

                // 10. Overhead wires (T1-T3 only; multiplicative darkening).
                if let Some(prog_wires) = res.prog_wires
                    && profile.tier != DeviceTier::T0
                    && !self.batch.wires.is_empty()
                {
                    gl.blend_func(glow::ZERO, glow::ONE_MINUS_SRC_ALPHA);
                    self.wire_vbo.upload(gl, &self.batch.wires);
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
                    gl.bind_vertex_array(Some(self.wire_strip.vao));
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        self.wire_strip.index_count,
                        glow::UNSIGNED_SHORT,
                        0,
                        self.batch.wires.len() as i32,
                    );
                }

                gl.disable(glow::BLEND);
                if res.has_mrt_depth {
                    gl.draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]);
                }
            }

            // Restore GL state for downstream fullscreen post passes.
            gl.depth_mask(true);
            gl.depth_func(glow::LESS);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }
}

unsafe fn create_quad_mesh(
    gl: &glow::Context,
    verts: &[f32],
    indices: &[u16],
    instance_vbo: Buffer,
    instance_stride: i32,
    vec4_count: u32,
) -> Result<StaticMesh> {
    // SAFETY: Active GL context guaranteed by caller.
    unsafe {
        let vao = gl
            .create_vertex_array()
            .map_err(|e| anyhow::anyhow!("create neon_street quad VAO: {e}"))?;
        let vbo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create neon_street quad VBO: {e}"))?;
        let ibo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create neon_street quad IBO: {e}"))?;

        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        let v_bytes =
            std::slice::from_raw_parts(verts.as_ptr() as *const u8, std::mem::size_of_val(verts));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, v_bytes, glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);

        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
        let i_bytes = std::slice::from_raw_parts(
            indices.as_ptr() as *const u8,
            std::mem::size_of_val(indices),
        );
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, i_bytes, glow::STATIC_DRAW);

        gl.bind_buffer(glow::ARRAY_BUFFER, Some(instance_vbo));
        for k in 0..vec4_count {
            let loc = 1 + k;
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(
                loc,
                4,
                glow::FLOAT,
                false,
                instance_stride,
                (k * 16) as i32,
            );
            gl.vertex_attrib_divisor(loc, 1);
        }

        Ok(StaticMesh {
            vao,
            vbo,
            ibo,
            index_count: indices.len() as i32,
        })
    }
}

unsafe fn create_mesh_6f(
    gl: &glow::Context,
    verts: &[f32],
    indices: &[u16],
    instance_vbo: Buffer,
    instance_stride: i32,
    vec4_count: u32,
) -> Result<StaticMesh> {
    // SAFETY: Active GL context guaranteed by caller.
    unsafe {
        let vao = gl
            .create_vertex_array()
            .map_err(|e| anyhow::anyhow!("create neon_street 6f VAO: {e}"))?;
        let vbo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create neon_street 6f VBO: {e}"))?;
        let ibo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create neon_street 6f IBO: {e}"))?;

        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        let v_bytes =
            std::slice::from_raw_parts(verts.as_ptr() as *const u8, std::mem::size_of_val(verts));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, v_bytes, glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, 24, 12);

        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
        let i_bytes = std::slice::from_raw_parts(
            indices.as_ptr() as *const u8,
            std::mem::size_of_val(indices),
        );
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, i_bytes, glow::STATIC_DRAW);

        gl.bind_buffer(glow::ARRAY_BUFFER, Some(instance_vbo));
        for k in 0..vec4_count {
            let loc = 2 + k;
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(
                loc,
                4,
                glow::FLOAT,
                false,
                instance_stride,
                (k * 16) as i32,
            );
            gl.vertex_attrib_divisor(loc, 1);
        }

        Ok(StaticMesh {
            vao,
            vbo,
            ibo,
            index_count: indices.len() as i32,
        })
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
    // Side quads
    for i in 0..sides {
        let a0 = (i as f32) * TAU / (sides as f32);
        let a1 = ((i + 1) as f32) * TAU / (sides as f32);
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let base = (verts.len() / 6) as u16;
        // Outward CCW: (c0, -0.5, s0) -> (c1, -0.5, s1) -> (c1, 0.5, s1) -> (c0, 0.5, s0)
        // Check cross: (c1-c0, 0, s1-s0) x (0, 1, 0) = (-(s1-s0), 0, c1-c0) = inward!
        // So reverse order to get outward normal:
        verts.extend_from_slice(&[c0, -0.5, s0, c0, 0.0, s0]);
        verts.extend_from_slice(&[c0, 0.5, s0, c0, 0.0, s0]);
        verts.extend_from_slice(&[c1, 0.5, s1, c1, 0.0, s1]);
        verts.extend_from_slice(&[c1, -0.5, s1, c1, 0.0, s1]);
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    // Top cap (+Y)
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
    // Bottom cap (-Y)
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
            // Outward CCW: (i00, i10, i11) and (i00, i11, i01)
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
