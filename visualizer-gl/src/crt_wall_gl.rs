//! Unsafe OpenGL / OpenGL ES 3.0 mesh, instancing, and depth-buffered pass
//! helpers for the hardware-rasterized CRT Wall scene.
//!
//! Kept outside `scenes/` so `scenes/` remains `#![forbid(unsafe_code)]`.

use anyhow::Result;
use glow::{Buffer, HasContext, Texture, VertexArray};
use visualizer::FrameSnapshot;

use crate::renderer::{GlHandles, GlOps, ProgramId, TierRenderProfile};
use crate::scenes::bind_scene_uniforms;
use crate::scenes::crt_wall::{
    CabinetInstance, MODEL_COUNT, build_front_mesh, build_screen_mesh, build_sides_mesh,
};
use crate::state::PackedFrameData;

const INSTANCE_STRIDE_BYTES: i32 = std::mem::size_of::<CabinetInstance>() as i32;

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

/// GPU mesh and instancing buffers for hardware-rasterized CRT Wall rendering.
pub(crate) struct CrtWallMeshes {
    screens: [StaticMesh; MODEL_COUNT],
    fronts: [StaticMesh; MODEL_COUNT],
    sides: StaticMesh,
    instance_vbo: Buffer,
    instance_capacity: usize,
    pub(crate) buckets: [Vec<CabinetInstance>; MODEL_COUNT],
    pub(crate) upload_scratch: Vec<CabinetInstance>,
}

/// Programs and textures needed for the single depth-buffered CRT Wall pass.
pub(crate) struct CrtWallPassResources {
    pub prog_screen: ProgramId,
    pub prog_front: ProgramId,
    pub prog_sides: ProgramId,
    pub prog_back: ProgramId,
    pub scope_curr_tex: Texture,
    pub plastic_tex: Texture,
    pub plastic_tone_tex: Texture,
}

impl CrtWallMeshes {
    pub(crate) unsafe fn new(gl: &glow::Context) -> Result<Self> {
        // SAFETY: Active GL context guaranteed by caller.
        unsafe {
            let instance_vbo = gl
                .create_buffer()
                .map_err(|e| anyhow::anyhow!("create crt_wall instance VBO: {e}"))?;

            let mut screens_vec = Vec::with_capacity(MODEL_COUNT);
            let mut fronts_vec = Vec::with_capacity(MODEL_COUNT);
            for model in 0..MODEL_COUNT {
                let (s_verts, s_idx) = build_screen_mesh(model);
                screens_vec.push(create_static_mesh_2f(gl, &s_verts, &s_idx, instance_vbo)?);
                let (f_verts, f_idx) = build_front_mesh(model);
                fronts_vec.push(create_static_mesh_3f(gl, &f_verts, &f_idx, instance_vbo)?);
            }
            let (side_verts, side_idx) = build_sides_mesh();
            let sides = create_static_mesh_6f(gl, &side_verts, &side_idx, instance_vbo)?;

            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);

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
                instance_vbo,
                instance_capacity: 0,
                buckets: std::array::from_fn(|_| Vec::with_capacity(48)),
                upload_scratch: Vec::with_capacity(256),
            })
        }
    }

    pub(crate) unsafe fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: Active GL context guaranteed by caller.
        unsafe {
            for m in &self.screens {
                m.destroy(gl);
            }
            for m in &self.fronts {
                m.destroy(gl);
            }
            self.sides.destroy(gl);
            gl.delete_buffer(self.instance_vbo);
        }
    }

    unsafe fn upload_instances(&mut self, gl: &glow::Context, count: usize) {
        // SAFETY: Active GL context guaranteed by caller; `count <= upload_scratch.len()`.
        unsafe {
            let data = &self.upload_scratch[..count];
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.instance_vbo));
            let byte_len = std::mem::size_of_val(data);
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, byte_len);
            let needed = data.len().next_power_of_two().max(64);
            if needed > self.instance_capacity {
                self.instance_capacity = needed;
            }
            // Orphan the streaming buffer once per frame so tiled GPUs never stall
            // on in-flight frames from previous ticks.
            gl.buffer_data_size(
                glow::ARRAY_BUFFER,
                (self.instance_capacity * std::mem::size_of::<CabinetInstance>()) as i32,
                glow::STREAM_DRAW,
            );
            if !bytes.is_empty() {
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
            }
        }
    }

    /// Executes the single depth-buffered CRT Wall pass:
    /// screens -> front bezels -> cabinet sides -> back wall/miss at `z_ndc = 1.0`.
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
        model_ranges: &[(usize, usize); MODEL_COUNT],
        total_visible: usize,
        res: &CrtWallPassResources,
    ) {
        // SAFETY: Active GL context, bound depth-enabled FBO, and valid mesh VAOs.
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(true);
            gl.depth_func(glow::LESS);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.enable(glow::CULL_FACE);
            gl.front_face(glow::CCW);
            gl.cull_face(glow::BACK);

            if total_visible > 0 {
                self.upload_instances(gl, total_visible);

                // Pass 2a: CRT screens (instanced per model, 7 models)
                ops.use_program(res.prog_screen);
                bind_scene_uniforms(
                    ops,
                    res.prog_screen,
                    snapshot,
                    packed,
                    out_w,
                    out_h,
                    profile,
                    state_height,
                );
                ops.bind_sampler_2d(res.prog_screen, "uState", 0, handles.state_tex);
                ops.bind_sampler_2d(res.prog_screen, "uScopeBuf", 1, res.scope_curr_tex);
                ops.bind_sampler_2d(res.prog_screen, "uCovers", 2, handles.covers_atlas_tex);
                for (model, &(start, count)) in model_ranges.iter().enumerate() {
                    if count == 0 {
                        continue;
                    }
                    gl.bind_vertex_array(Some(self.screens[model].vao));
                    bind_instance_attribs_offset(gl, self.instance_vbo, start);
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        self.screens[model].index_count,
                        glow::UNSIGNED_SHORT,
                        0,
                        count as i32,
                    );
                }

                // Pass 2b: Front bezels/panels/grilles/knobs (instanced per model, 7 models)
                ops.use_program(res.prog_front);
                bind_scene_uniforms(
                    ops,
                    res.prog_front,
                    snapshot,
                    packed,
                    out_w,
                    out_h,
                    profile,
                    state_height,
                );
                ops.bind_sampler_2d(res.prog_front, "uState", 0, handles.state_tex);
                ops.bind_sampler_2d(res.prog_front, "uCovers", 2, handles.covers_atlas_tex);
                ops.bind_sampler_2d(res.prog_front, "uPlastic", 3, res.plastic_tex);
                ops.bind_sampler_2d(res.prog_front, "uPlasticTone", 4, res.plastic_tone_tex);
                for (model, &(start, count)) in model_ranges.iter().enumerate() {
                    if count == 0 {
                        continue;
                    }
                    gl.bind_vertex_array(Some(self.fronts[model].vao));
                    bind_instance_attribs_offset(gl, self.instance_vbo, start);
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        self.fronts[model].index_count,
                        glow::UNSIGNED_SHORT,
                        0,
                        count as i32,
                    );
                }

                // Pass 2c: Cabinet sides/top/bottom (single instanced draw for all visible cabinets)
                ops.use_program(res.prog_sides);
                bind_scene_uniforms(
                    ops,
                    res.prog_sides,
                    snapshot,
                    packed,
                    out_w,
                    out_h,
                    profile,
                    state_height,
                );
                ops.bind_sampler_2d(res.prog_sides, "uState", 0, handles.state_tex);
                ops.bind_sampler_2d(res.prog_sides, "uPlastic", 3, res.plastic_tex);
                ops.bind_sampler_2d(res.prog_sides, "uPlasticTone", 4, res.plastic_tone_tex);
                gl.bind_vertex_array(Some(self.sides.vao));
                gl.draw_elements_instanced(
                    glow::TRIANGLES,
                    self.sides.index_count,
                    glow::UNSIGNED_SHORT,
                    0,
                    total_visible as i32,
                );
            }

            // Pass 2d: Back wall + miss fullscreen triangle at z_ndc = 1.0
            gl.disable(glow::CULL_FACE);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(false);
            ops.use_program(res.prog_back);
            bind_scene_uniforms(
                ops,
                res.prog_back,
                snapshot,
                packed,
                out_w,
                out_h,
                profile,
                state_height,
            );
            ops.bind_sampler_2d(res.prog_back, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(res.prog_back, "uPlastic", 3, res.plastic_tex);
            ops.bind_sampler_2d(res.prog_back, "uPlasticTone", 4, res.plastic_tone_tex);
            gl.bind_vertex_array(Some(handles.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // Restore GL state for downstream fullscreen post passes.
            gl.depth_mask(true);
            gl.depth_func(glow::LESS);
            gl.disable(glow::DEPTH_TEST);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }
}

unsafe fn bind_instance_attribs_offset(
    gl: &glow::Context,
    instance_vbo: Buffer,
    base_instance: usize,
) {
    // SAFETY: Active GL context and bound VAO guaranteed by caller.
    unsafe {
        let base_bytes = (base_instance * std::mem::size_of::<CabinetInstance>()) as i32;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(instance_vbo));
        // loc 2: aInstCenterPlinth (vec4)
        gl.enable_vertex_attrib_array(2);
        gl.vertex_attrib_pointer_f32(2, 4, glow::FLOAT, false, INSTANCE_STRIDE_BYTES, base_bytes);
        gl.vertex_attrib_divisor(2, 1);
        // loc 3: aInstHalfModel (vec4)
        gl.enable_vertex_attrib_array(3);
        gl.vertex_attrib_pointer_f32(
            3,
            4,
            glow::FLOAT,
            false,
            INSTANCE_STRIDE_BYTES,
            base_bytes + 16,
        );
        gl.vertex_attrib_divisor(3, 1);
        // loc 4: aInstId (vec2)
        gl.enable_vertex_attrib_array(4);
        gl.vertex_attrib_pointer_f32(
            4,
            2,
            glow::FLOAT,
            false,
            INSTANCE_STRIDE_BYTES,
            base_bytes + 32,
        );
        gl.vertex_attrib_divisor(4, 1);
        // loc 5: aInstSlot (vec4)
        gl.enable_vertex_attrib_array(5);
        gl.vertex_attrib_pointer_f32(
            5,
            4,
            glow::FLOAT,
            false,
            INSTANCE_STRIDE_BYTES,
            base_bytes + 48,
        );
        gl.vertex_attrib_divisor(5, 1);
    }
}

unsafe fn create_static_mesh_2f(
    gl: &glow::Context,
    verts: &[f32],
    indices: &[u16],
    instance_vbo: Buffer,
) -> Result<StaticMesh> {
    // SAFETY: Active GL context guaranteed by caller.
    unsafe {
        let vao = gl
            .create_vertex_array()
            .map_err(|e| anyhow::anyhow!("create crt_wall screen VAO: {e}"))?;
        let vbo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create crt_wall screen VBO: {e}"))?;
        let ibo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create crt_wall screen IBO: {e}"))?;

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

        bind_instance_attribs_offset(gl, instance_vbo, 0);
        Ok(StaticMesh {
            vao,
            vbo,
            ibo,
            index_count: indices.len() as i32,
        })
    }
}

unsafe fn create_static_mesh_3f(
    gl: &glow::Context,
    verts: &[f32],
    indices: &[u16],
    instance_vbo: Buffer,
) -> Result<StaticMesh> {
    // SAFETY: Active GL context guaranteed by caller.
    unsafe {
        let vao = gl
            .create_vertex_array()
            .map_err(|e| anyhow::anyhow!("create crt_wall front VAO: {e}"))?;
        let vbo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create crt_wall front VBO: {e}"))?;
        let ibo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create crt_wall front IBO: {e}"))?;

        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        let v_bytes =
            std::slice::from_raw_parts(verts.as_ptr() as *const u8, std::mem::size_of_val(verts));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, v_bytes, glow::STATIC_DRAW);
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 12, 0);

        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
        let i_bytes = std::slice::from_raw_parts(
            indices.as_ptr() as *const u8,
            std::mem::size_of_val(indices),
        );
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, i_bytes, glow::STATIC_DRAW);

        bind_instance_attribs_offset(gl, instance_vbo, 0);
        Ok(StaticMesh {
            vao,
            vbo,
            ibo,
            index_count: indices.len() as i32,
        })
    }
}

unsafe fn create_static_mesh_6f(
    gl: &glow::Context,
    verts: &[f32],
    indices: &[u16],
    instance_vbo: Buffer,
) -> Result<StaticMesh> {
    // SAFETY: Active GL context guaranteed by caller.
    unsafe {
        let vao = gl
            .create_vertex_array()
            .map_err(|e| anyhow::anyhow!("create crt_wall sides VAO: {e}"))?;
        let vbo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create crt_wall sides VBO: {e}"))?;
        let ibo = gl
            .create_buffer()
            .map_err(|e| anyhow::anyhow!("create crt_wall sides IBO: {e}"))?;

        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        let v_bytes =
            std::slice::from_raw_parts(verts.as_ptr() as *const u8, std::mem::size_of_val(verts));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, v_bytes, glow::STATIC_DRAW);
        // loc 0: aLocalPos (vec3)
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
        // loc 1: aLocalNormal (vec3)
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, 24, 12);

        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
        let i_bytes = std::slice::from_raw_parts(
            indices.as_ptr() as *const u8,
            std::mem::size_of_val(indices),
        );
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, i_bytes, glow::STATIC_DRAW);

        bind_instance_attribs_offset(gl, instance_vbo, 0);
        Ok(StaticMesh {
            vao,
            vbo,
            ibo,
            index_count: indices.len() as i32,
        })
    }
}
