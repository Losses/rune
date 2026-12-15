//! Low-level OpenGL / OpenGL ES 3.0 resource and draw helpers for Meadow.

use std::collections::HashMap;

use anyhow::{Result, bail};
use glow::{
    Buffer, Framebuffer, HasContext, PixelUnpackData, Program, Texture, UniformLocation,
    VertexArray,
};

use crate::fbo::{DepthSceneTarget, RenderTarget, TextureFormat, TextureSampling};
use crate::glsl::{GlslDialect, compile_program_pair, meadow_shader_sources};

pub(crate) mod tu {
    pub const NOISE: u32 = 0;
    pub const HM: u32 = 1;
    pub const SHADOW: u32 = 2;
    pub const SCENE: u32 = 3;
    pub const BLOOM: u32 = 4;
    pub const WATER: u32 = 5;
    pub const RAYS: u32 = 6;
    pub const DEPTH: u32 = 7;
    pub const FIELD: u32 = 8;
}

const NUM_PROGRAMS: usize = 13;
pub(crate) const PROG_HM: usize = 0;
pub(crate) const PROG_GROUND: usize = 1;
pub(crate) const PROG_GRASS: usize = 2;
pub(crate) const PROG_TREE: usize = 3;
pub(crate) const PROG_FLOWER: usize = 4;
pub(crate) const PROG_BLOB: usize = 5;
pub(crate) const PROG_SHADOW: usize = 6;
pub(crate) const PROG_PART: usize = 7;
pub(crate) const PROG_SKY: usize = 8;
pub(crate) const PROG_BRIGHT: usize = 9;
pub(crate) const PROG_BLUR: usize = 10;
pub(crate) const PROG_RAYS: usize = 11;
pub(crate) const PROG_POST: usize = 12;

pub(crate) const MESH_STRIDE: usize = 15;
pub(crate) const BLOB_STRIDE: usize = 17;

pub(crate) struct StaticMesh {
    pub vao: VertexArray,
    pub vbo: Buffer,
    pub ibo: Buffer,
    pub index_count: i32,
    pub index_type: u32,
}

impl StaticMesh {
    unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.vbo);
            gl.delete_buffer(self.ibo);
        }
    }
}

pub(crate) struct ChunkGpuBuffers {
    pub mesh_vao: Option<VertexArray>,
    pub mesh_vbo: Option<Buffer>,
    pub mesh_ibo: Option<Buffer>,
    pub mesh_count: i32,
    pub blob_vao: Option<VertexArray>,
    pub blob_vbo: Option<Buffer>,
    pub blob_ibo: Option<Buffer>,
    pub blob_count: i32,
    pub far_vao: Option<VertexArray>,
    pub far_vbo: Option<Buffer>,
    pub far_ibo: Option<Buffer>,
    pub far_count: i32,
}

impl ChunkGpuBuffers {
    pub(crate) unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            if let Some(v) = self.mesh_vao {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.mesh_vbo {
                gl.delete_buffer(b);
            }
            if let Some(b) = self.mesh_ibo {
                gl.delete_buffer(b);
            }
            if let Some(v) = self.blob_vao {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.blob_vbo {
                gl.delete_buffer(b);
            }
            if let Some(b) = self.blob_ibo {
                gl.delete_buffer(b);
            }
            if let Some(v) = self.far_vao {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.far_vbo {
                gl.delete_buffer(b);
            }
            if let Some(b) = self.far_ibo {
                gl.delete_buffer(b);
            }
        }
    }
}

pub(crate) struct ProgramEntry {
    pub program: Program,
    pub uniforms: HashMap<&'static str, Option<UniformLocation>>,
}

impl ProgramEntry {
    pub(crate) unsafe fn loc(
        &mut self,
        gl: &glow::Context,
        name: &'static str,
    ) -> Option<UniformLocation> {
        *self
            .uniforms
            .entry(name)
            .or_insert_with(|| unsafe { gl.get_uniform_location(self.program, name) })
    }
}

pub(crate) struct MeadowGl {
    pub programs: Vec<ProgramEntry>,
    pub th_ubo: Buffer,
    pub tri_vao: VertexArray,
    pub tri_vbo: Buffer,
    pub ground_mesh: StaticMesh,
    pub blade_near: StaticMesh,
    pub grass_card: StaticMesh,
    pub flower_mesh: StaticMesh,
    pub flower_near_mesh: StaticMesh,
    pub part_mesh: StaticMesh,
    pub cell_vbo: Buffer,
    pub noise_tex: Texture,
    pub field_tex: Texture,
    pub hm_fbo: Framebuffer,
    pub hm_tex: Texture,
    pub water_tex: Texture,
    pub sh_fbo: Framebuffer,
    pub sh_tex: Texture,
    pub sh_size: u32,
    pub scene_target: Option<DepthSceneTarget>,
    pub bloom_targets: [Option<RenderTarget>; 2],
    pub rays_target: Option<RenderTarget>,
    pub post_target: Option<RenderTarget>,
}

fn f32_as_bytes(data: &[f32]) -> &[u8] {
    let ptr = data.as_ptr() as *const u8;
    let len = std::mem::size_of_val(data);
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

fn u32_as_bytes(data: &[u32]) -> &[u8] {
    let ptr = data.as_ptr() as *const u8;
    let len = std::mem::size_of_val(data);
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

fn u16_as_bytes(data: &[u16]) -> &[u8] {
    let ptr = data.as_ptr() as *const u8;
    let len = std::mem::size_of_val(data);
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

unsafe fn bind_sampler_once(gl: &glow::Context, prog: Program, name: &str, unit: i32) {
    if let Some(loc) = unsafe { gl.get_uniform_location(prog, name) } {
        unsafe { gl.uniform_1_i32(Some(&loc), unit) };
    }
}

unsafe fn create_indexed_mesh_f32(
    gl: &glow::Context,
    verts: &[f32],
    indices_u32: Option<&[u32]>,
    indices_u16: Option<&[u16]>,
    attribs: &[(u32, i32, i32, i32)],
) -> Result<StaticMesh> {
    let vao = unsafe { gl.create_vertex_array() }
        .map_err(|e| anyhow::anyhow!("glCreateVertexArray failed: {e}"))?;
    let vbo = unsafe { gl.create_buffer() }
        .map_err(|e| anyhow::anyhow!("glCreateBuffer (VBO) failed: {e}"))?;
    let ibo = unsafe { gl.create_buffer() }
        .map_err(|e| anyhow::anyhow!("glCreateBuffer (IBO) failed: {e}"))?;

    unsafe {
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, f32_as_bytes(verts), glow::STATIC_DRAW);

        for &(loc, size, stride_bytes, offset_bytes) in attribs {
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(loc, size, glow::FLOAT, false, stride_bytes, offset_bytes);
        }

        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
        let (index_count, index_type) = if let Some(idx32) = indices_u32 {
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                u32_as_bytes(idx32),
                glow::STATIC_DRAW,
            );
            (idx32.len() as i32, glow::UNSIGNED_INT)
        } else if let Some(idx16) = indices_u16 {
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                u16_as_bytes(idx16),
                glow::STATIC_DRAW,
            );
            (idx16.len() as i32, glow::UNSIGNED_SHORT)
        } else {
            (0, glow::UNSIGNED_SHORT)
        };
        gl.bind_vertex_array(None);

        Ok(StaticMesh {
            vao,
            vbo,
            ibo,
            index_count,
            index_type,
        })
    }
}

fn build_ground_geometry() -> (Vec<f32>, Vec<u32>) {
    const N: i32 = 150;
    const GROUND_R: f32 = 236.0;
    let mut coords = Vec::with_capacity((N * 2 + 1) as usize);
    for i in -N..=N {
        let t = i as f32 / N as f32;
        let raw = t.signum() * t * t * GROUND_R;
        let a = raw.abs();
        let q = if a <= 16.0 {
            0.5
        } else if a <= 48.0 {
            2.0
        } else if a <= 112.0 {
            4.0
        } else {
            8.0
        };
        let snapped = (raw / q).round() * q;
        coords.push(snapped);
    }
    coords.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    coords.dedup_by(|a, b| (*a - *b).abs() < 1e-4);

    let w = coords.len();
    let mut verts = Vec::with_capacity(w * w * 2);
    for &z in &coords {
        for &x in &coords {
            verts.push(x);
            verts.push(z);
        }
    }

    let mut indices = Vec::with_capacity((w - 1) * (w - 1) * 6);
    for iz in 0..(w - 1) {
        for ix in 0..(w - 1) {
            let a = (iz * w + ix) as u32;
            let b = a + 1;
            let c = ((iz + 1) * w + ix) as u32;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    (verts, indices)
}

fn build_blade_near_geometry() -> (Vec<f32>, Vec<u16>) {
    const BLADES: usize = 16;
    let mut verts = Vec::with_capacity(BLADES * 7 * 3);
    let mut indices = Vec::with_capacity(BLADES * 15);
    for b in 0..BLADES {
        let bf = b as f32;
        let base = (b * 7) as u16;
        for &(x, y) in &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (-1.0, 1.0 / 3.0),
            (1.0, 1.0 / 3.0),
            (-1.0, 2.0 / 3.0),
            (1.0, 2.0 / 3.0),
            (0.0, 1.0),
        ] {
            verts.extend_from_slice(&[x, y, bf]);
        }
        indices.extend_from_slice(&[
            base,
            base + 1,
            base + 2,
            base + 1,
            base + 3,
            base + 2,
            base + 2,
            base + 3,
            base + 4,
            base + 3,
            base + 5,
            base + 4,
            base + 4,
            base + 5,
            base + 6,
        ]);
    }
    (verts, indices)
}

fn build_grass_card_geometry() -> (Vec<f32>, Vec<u16>) {
    const CARDS: usize = 12;
    let mut verts = Vec::with_capacity(CARDS * 6 * 3);
    let mut indices = Vec::with_capacity(CARDS * 12);
    for c in 0..CARDS {
        let cf = c as f32;
        let base = (c * 6) as u16;
        for &(x, y) in &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (-1.0, 0.5),
            (1.0, 0.5),
            (-1.0, 1.0),
            (1.0, 1.0),
        ] {
            verts.extend_from_slice(&[x, y, cf]);
        }
        indices.extend_from_slice(&[
            base,
            base + 1,
            base + 2,
            base + 1,
            base + 3,
            base + 2,
            base + 2,
            base + 3,
            base + 4,
            base + 3,
            base + 5,
            base + 4,
        ]);
    }
    (verts, indices)
}

fn push_quad_3d(
    verts: &mut Vec<f32>,
    indices: &mut Vec<u16>,
    z_tag: f32,
    bl: f32,
    y0: f32,
    y1: f32,
) {
    let base = (verts.len() / 4) as u16;
    for &(x, y) in &[(-1.0, y0), (1.0, y0), (-1.0, y1), (1.0, y1)] {
        verts.extend_from_slice(&[x, y, z_tag, bl]);
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
}

fn build_flower_geometry(include_petals: bool) -> (Vec<f32>, Vec<u16>) {
    const FLOWERS: usize = 8;
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    for f in 0..FLOWERS {
        let bl = f as f32;
        // Stem (2-segment strip, z = 0.0)
        let stem_base = (verts.len() / 4) as u16;
        for &(x, y) in &[
            (-1.0, 0.0),
            (1.0, 0.0),
            (-1.0, 0.5),
            (1.0, 0.5),
            (-1.0, 1.0),
            (1.0, 1.0),
        ] {
            verts.extend_from_slice(&[x, y, 0.0, bl]);
        }
        indices.extend_from_slice(&[
            stem_base,
            stem_base + 1,
            stem_base + 2,
            stem_base + 1,
            stem_base + 3,
            stem_base + 2,
            stem_base + 2,
            stem_base + 3,
            stem_base + 4,
            stem_base + 3,
            stem_base + 5,
            stem_base + 4,
        ]);
        // 2 head cards (z = 1.0, z = 1.2)
        push_quad_3d(&mut verts, &mut indices, 1.0, bl, -1.0, 1.0);
        push_quad_3d(&mut verts, &mut indices, 1.2, bl, -1.0, 1.0);
        // 4 leaves (z = 2.0, 2.1, 2.2, 2.3)
        for li in 0..4 {
            push_quad_3d(
                &mut verts,
                &mut indices,
                2.0 + li as f32 * 0.1,
                bl,
                0.0,
                1.0,
            );
        }
        // 8 petal strips (z = 3.0..10.0) for near pass
        if include_petals {
            for pi in 0..8 {
                push_quad_3d(&mut verts, &mut indices, 3.0 + pi as f32, bl, 0.0, 1.0);
            }
        }
    }
    (verts, indices)
}

impl MeadowGl {
    pub(crate) unsafe fn new(gl: &glow::Context, dialect: GlslDialect) -> Result<Self> {
        let sources = meadow_shader_sources();
        let all = sources.all();
        let mut programs: Vec<ProgramEntry> = Vec::with_capacity(NUM_PROGRAMS);

        for (i, &(name, vs_raw, fs_raw)) in all.iter().enumerate() {
            let attrib_zero = match i {
                PROG_HM | PROG_GROUND | PROG_SKY | PROG_BRIGHT | PROG_BLUR | PROG_RAYS
                | PROG_POST => Some("aP"),
                PROG_GRASS | PROG_FLOWER => Some("aV"),
                PROG_TREE | PROG_BLOB | PROG_SHADOW => Some("aC"),
                PROG_PART => Some("aQ"),
                _ => None,
            };
            let prog = match compile_program_pair(
                gl,
                dialect,
                &format!("meadow/{name}"),
                vs_raw,
                fs_raw,
                attrib_zero,
            ) {
                Ok(p) => p,
                Err(err) => {
                    for entry in &programs {
                        unsafe { gl.delete_program(entry.program) };
                    }
                    return Err(err);
                }
            };

            unsafe {
                gl.use_program(Some(prog));
                if let Some(bi) = gl.get_uniform_block_index(prog, "Themes") {
                    gl.uniform_block_binding(prog, bi, 0);
                }
                match i {
                    PROG_HM | PROG_GROUND | PROG_GRASS | PROG_FLOWER | PROG_TREE | PROG_BLOB
                    | PROG_SHADOW | PROG_PART | PROG_SKY => {
                        bind_sampler_once(gl, prog, "uNoise", tu::NOISE as i32);
                        bind_sampler_once(gl, prog, "uHM", tu::HM as i32);
                        bind_sampler_once(gl, prog, "uShadow", tu::SHADOW as i32);
                        bind_sampler_once(gl, prog, "uWater", tu::WATER as i32);
                        bind_sampler_once(gl, prog, "uField", tu::FIELD as i32);
                    }
                    PROG_BRIGHT => {
                        bind_sampler_once(gl, prog, "uSrc", tu::SCENE as i32);
                    }
                    PROG_BLUR => {
                        bind_sampler_once(gl, prog, "uSrc", tu::BLOOM as i32);
                    }
                    PROG_RAYS => {
                        bind_sampler_once(gl, prog, "uSrc", tu::SCENE as i32);
                        bind_sampler_once(gl, prog, "uDepth", tu::DEPTH as i32);
                    }
                    PROG_POST => {
                        bind_sampler_once(gl, prog, "uScene", tu::SCENE as i32);
                        bind_sampler_once(gl, prog, "uB", tu::BLOOM as i32);
                        bind_sampler_once(gl, prog, "uR", tu::RAYS as i32);
                    }
                    _ => {}
                }
            }

            programs.push(ProgramEntry {
                program: prog,
                uniforms: HashMap::new(),
            });
        }

        // Themes UBO (168 * 16 bytes)
        let th_ubo = unsafe { gl.create_buffer() }
            .map_err(|e| anyhow::anyhow!("glCreateBuffer (Themes UBO) failed: {e}"))?;
        unsafe {
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(th_ubo));
            gl.buffer_data_size(glow::UNIFORM_BUFFER, 168 * 16, glow::DYNAMIC_DRAW);
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, 0, Some(th_ubo));
        }

        // Fullscreen triangle VAO
        let tri_verts: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
        let tri_vao = unsafe { gl.create_vertex_array() }
            .map_err(|e| anyhow::anyhow!("glCreateVertexArray (tri) failed: {e}"))?;
        let tri_vbo = unsafe { gl.create_buffer() }
            .map_err(|e| anyhow::anyhow!("glCreateBuffer (tri) failed: {e}"))?;
        unsafe {
            gl.bind_vertex_array(Some(tri_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(tri_vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                f32_as_bytes(&tri_verts),
                glow::STATIC_DRAW,
            );
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
            gl.bind_vertex_array(None);
        }

        // Ground mesh
        let (gv, gi) = build_ground_geometry();
        let ground_mesh =
            unsafe { create_indexed_mesh_f32(gl, &gv, Some(&gi), None, &[(0, 2, 8, 0)]) }?;

        // Grass meshes (`aV` at loc 0, `aBl` at loc 1)
        let (bn_v, bn_i) = build_blade_near_geometry();
        let blade_near = unsafe {
            create_indexed_mesh_f32(
                gl,
                &bn_v,
                None,
                Some(&bn_i),
                &[(0, 2, 12, 0), (1, 1, 12, 8)],
            )
        }?;
        let (gc_v, gc_i) = build_grass_card_geometry();
        let grass_card = unsafe {
            create_indexed_mesh_f32(
                gl,
                &gc_v,
                None,
                Some(&gc_i),
                &[(0, 2, 12, 0), (1, 1, 12, 8)],
            )
        }?;

        // Flower meshes (`aV` at loc 0, `aBl` at loc 1)
        let (fl_v, fl_i) = build_flower_geometry(false);
        let flower_mesh = unsafe {
            create_indexed_mesh_f32(
                gl,
                &fl_v,
                None,
                Some(&fl_i),
                &[(0, 3, 16, 0), (1, 1, 16, 12)],
            )
        }?;
        let (fln_v, fln_i) = build_flower_geometry(true);
        let flower_near_mesh = unsafe {
            create_indexed_mesh_f32(
                gl,
                &fln_v,
                None,
                Some(&fln_i),
                &[(0, 3, 16, 0), (1, 1, 16, 12)],
            )
        }?;

        // Reusable per-instance visible cell coordinate VBO (`aCell` at loc 2, divisor = 1)
        let cell_vbo = unsafe { gl.create_buffer() }
            .map_err(|e| anyhow::anyhow!("glCreateBuffer (cell_vbo) failed: {e}"))?;
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(cell_vbo));
            gl.buffer_data_size(glow::ARRAY_BUFFER, 4096, glow::STREAM_DRAW);
            for vao in [
                blade_near.vao,
                grass_card.vao,
                flower_mesh.vao,
                flower_near_mesh.vao,
            ] {
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(cell_vbo));
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 8, 0);
                gl.vertex_attrib_divisor(2, 1);
            }
            gl.bind_vertex_array(None);
        }

        // Particle butterfly quad
        let part_verts: [f32; 12] = [
            -1.0, -1.0, 0.0, -1.0, 1.0, -1.0, -1.0, 1.0, 0.0, 1.0, 1.0, 1.0,
        ];
        let part_indices: [u16; 12] = [0, 1, 3, 1, 4, 3, 1, 2, 4, 2, 5, 4];
        let part_mesh = unsafe {
            create_indexed_mesh_f32(gl, &part_verts, None, Some(&part_indices), &[(0, 2, 8, 0)])
        }?;

        // 256x256 R8 LINEAR REPEAT noise texture
        let noise_tex = unsafe { gl.create_texture() }
            .map_err(|e| anyhow::anyhow!("glCreateTexture (noise) failed: {e}"))?;
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(noise_tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::R8 as i32,
                256,
                256,
                0,
                glow::RED,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(None),
            );
        }

        // 128x128 RGBA8 LINEAR CLAMP_TO_EDGE CPU-baked wind/lean/tall field texture
        let field_tex = unsafe {
            create_2d_tex(
                gl,
                128,
                128,
                TextureFormat::Rgba8,
                TextureSampling::linear_clamp(),
            )
        }?;

        // 256x256 HM + Water MRT FBO
        let hm_tex = unsafe {
            create_2d_tex(
                gl,
                256,
                256,
                TextureFormat::Rgba8,
                TextureSampling::linear_clamp(),
            )
        }?;
        let water_tex = unsafe {
            create_2d_tex(
                gl,
                256,
                256,
                TextureFormat::Rgba8,
                TextureSampling::nearest_clamp(),
            )
        }?;
        let hm_fbo = unsafe { gl.create_framebuffer() }
            .map_err(|e| anyhow::anyhow!("glCreateFramebuffer (hm) failed: {e}"))?;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(hm_fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(hm_tex),
                0,
            );
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT1,
                glow::TEXTURE_2D,
                Some(water_tex),
                0,
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]);
            let st = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if st != glow::FRAMEBUFFER_COMPLETE {
                bail!("Incomplete hm_fbo: 0x{st:x}");
            }
        }

        // 512x512 R8 shadow FBO
        let sh_tex = unsafe {
            create_2d_tex(
                gl,
                512,
                512,
                TextureFormat::R8,
                TextureSampling::linear_clamp(),
            )
        }?;
        let sh_fbo = unsafe { gl.create_framebuffer() }
            .map_err(|e| anyhow::anyhow!("glCreateFramebuffer (sh) failed: {e}"))?;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(sh_fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(sh_tex),
                0,
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
            let st = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if st != glow::FRAMEBUFFER_COMPLETE {
                bail!("Incomplete sh_fbo: 0x{st:x}");
            }
        }

        Ok(Self {
            programs,
            th_ubo,
            tri_vao,
            tri_vbo,
            ground_mesh,
            blade_near,
            grass_card,
            flower_mesh,
            flower_near_mesh,
            part_mesh,
            cell_vbo,
            noise_tex,
            field_tex,
            hm_fbo,
            hm_tex,
            water_tex,
            sh_fbo,
            sh_tex,
            sh_size: 512,
            scene_target: None,
            bloom_targets: [None, None],
            rays_target: None,
            post_target: None,
        })
    }

    pub(crate) unsafe fn upload_noise(&self, gl: &glow::Context, noise: &[u8]) {
        if noise.len() < 256 * 256 {
            return;
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::NOISE);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.noise_tex));
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                256,
                256,
                glow::RED,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(Some(&noise[..256 * 256])),
            );
        }
    }

    pub(crate) unsafe fn upload_themes_ubo(&self, gl: &glow::Context, bytes_672_f32: &[f32]) {
        if bytes_672_f32.len() < 672 {
            return;
        }
        unsafe {
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(self.th_ubo));
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, 0, Some(self.th_ubo));
            gl.buffer_sub_data_u8_slice(
                glow::UNIFORM_BUFFER,
                0,
                f32_as_bytes(&bytes_672_f32[..672]),
            );
        }
    }

    pub(crate) unsafe fn ensure_resize_targets(
        &mut self,
        gl: &glow::Context,
        art_w: u32,
        art_h: u32,
        post_w: u32,
        post_h: u32,
    ) -> Result<()> {
        let need_scene = self
            .scene_target
            .as_ref()
            .is_none_or(|t| t.width != art_w || t.height != art_h);
        if need_scene {
            if let Some(old) = self.scene_target.take() {
                unsafe { old.destroy(gl) };
            }
            self.scene_target = Some(unsafe { DepthSceneTarget::create(gl, art_w, art_h) }?);
        }

        let bw = (art_w >> 1).max(1);
        let bh = (art_h >> 1).max(1);
        for slot in &mut self.bloom_targets {
            let need = slot
                .as_ref()
                .is_none_or(|t| t.width != bw || t.height != bh);
            if need {
                if let Some(old) = slot.take() {
                    unsafe { old.destroy(gl) };
                }
                *slot = Some(unsafe {
                    RenderTarget::create(gl, bw, bh, TextureSampling::linear_clamp())
                }?);
            }
        }

        let need_rays = self
            .rays_target
            .as_ref()
            .is_none_or(|t| t.width != bw || t.height != bh);
        if need_rays {
            if let Some(old) = self.rays_target.take() {
                unsafe { old.destroy(gl) };
            }
            self.rays_target =
                Some(unsafe { RenderTarget::create(gl, bw, bh, TextureSampling::linear_clamp()) }?);
        }

        let need_post = self
            .post_target
            .as_ref()
            .is_none_or(|t| t.width != post_w || t.height != post_h);
        if need_post {
            if let Some(old) = self.post_target.take() {
                unsafe { old.destroy(gl) };
            }
            self.post_target = Some(unsafe {
                RenderTarget::create(gl, post_w, post_h, TextureSampling::nearest_clamp())
            }?);
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn upload_chunk(
        &self,
        gl: &glow::Context,
        mv: &[f32],
        mi: &[u32],
        bv: &[f32],
        bi: &[u32],
        fv: &[f32],
        fi: &[u32],
    ) -> Result<ChunkGpuBuffers> {
        let (mesh_vao, mesh_vbo, mesh_ibo, mesh_count) = if !mi.is_empty() {
            let stride = (MESH_STRIDE * 4) as i32;
            let m = unsafe {
                create_indexed_mesh_f32(
                    gl,
                    mv,
                    Some(mi),
                    None,
                    &[
                        (0, 3, stride, 0),
                        (1, 3, stride, 12),
                        (2, 3, stride, 24),
                        (3, 2, stride, 36),
                        (4, 4, stride, 44),
                    ],
                )
            }?;
            (Some(m.vao), Some(m.vbo), Some(m.ibo), m.index_count)
        } else {
            (None, None, None, 0)
        };

        let (blob_vao, blob_vbo, blob_ibo, blob_count) = if !bi.is_empty() {
            let stride = (BLOB_STRIDE * 4) as i32;
            let m = unsafe {
                create_indexed_mesh_f32(
                    gl,
                    bv,
                    Some(bi),
                    None,
                    &[
                        (0, 3, stride, 0),
                        (1, 2, stride, 12),
                        (2, 4, stride, 20),
                        (3, 4, stride, 36),
                        (4, 4, stride, 52),
                    ],
                )
            }?;
            (Some(m.vao), Some(m.vbo), Some(m.ibo), m.index_count)
        } else {
            (None, None, None, 0)
        };

        let (far_vao, far_vbo, far_ibo, far_count) = if !fi.is_empty() {
            let stride = (BLOB_STRIDE * 4) as i32;
            let m = unsafe {
                create_indexed_mesh_f32(
                    gl,
                    fv,
                    Some(fi),
                    None,
                    &[
                        (0, 3, stride, 0),
                        (1, 2, stride, 12),
                        (2, 4, stride, 20),
                        (3, 4, stride, 36),
                        (4, 4, stride, 52),
                    ],
                )
            }?;
            (Some(m.vao), Some(m.vbo), Some(m.ibo), m.index_count)
        } else {
            (None, None, None, 0)
        };

        Ok(ChunkGpuBuffers {
            mesh_vao,
            mesh_vbo,
            mesh_ibo,
            mesh_count,
            blob_vao,
            blob_vbo,
            blob_ibo,
            blob_count,
            far_vao,
            far_vbo,
            far_ibo,
            far_count,
        })
    }

    pub(crate) unsafe fn destroy(&mut self, gl: &glow::Context) {
        unsafe {
            for entry in &self.programs {
                gl.delete_program(entry.program);
            }
            self.programs.clear();
            gl.delete_buffer(self.th_ubo);
            gl.delete_vertex_array(self.tri_vao);
            gl.delete_buffer(self.tri_vbo);
            self.ground_mesh.destroy(gl);
            self.blade_near.destroy(gl);
            self.grass_card.destroy(gl);
            self.flower_mesh.destroy(gl);
            self.flower_near_mesh.destroy(gl);
            self.part_mesh.destroy(gl);
            gl.delete_buffer(self.cell_vbo);
            gl.delete_texture(self.noise_tex);
            gl.delete_texture(self.field_tex);
            gl.delete_framebuffer(self.hm_fbo);
            gl.delete_texture(self.hm_tex);
            gl.delete_texture(self.water_tex);
            gl.delete_framebuffer(self.sh_fbo);
            gl.delete_texture(self.sh_tex);
            if let Some(t) = self.scene_target.take() {
                t.destroy(gl);
            }
            for slot in &mut self.bloom_targets {
                if let Some(t) = slot.take() {
                    t.destroy(gl);
                }
            }
            if let Some(t) = self.rays_target.take() {
                t.destroy(gl);
            }
            if let Some(t) = self.post_target.take() {
                t.destroy(gl);
            }
        }
    }
}

unsafe fn create_2d_tex(
    gl: &glow::Context,
    w: u32,
    h: u32,
    fmt: TextureFormat,
    sampling: TextureSampling,
) -> Result<Texture> {
    let (internal_fmt, pixel_fmt, pixel_type) = fmt.gl_params();
    let tex = unsafe { gl.create_texture() }
        .map_err(|e| anyhow::anyhow!("glCreateTexture failed: {e}"))?;
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            sampling.min_filter as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            sampling.mag_filter as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            sampling.wrap_s as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            sampling.wrap_t as i32,
        );
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            internal_fmt,
            w as i32,
            h as i32,
            0,
            pixel_fmt,
            pixel_type,
            PixelUnpackData::Slice(None),
        );
    }
    Ok(tex)
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum StaticMeshId {
    Ground,
    BladeNear,
    GrassCard,
    Flower,
    FlowerNear,
    Part,
}

impl MeadowGl {
    pub(crate) fn create(gl: &glow::Context, dialect: GlslDialect) -> Result<Self> {
        unsafe { Self::new(gl, dialect) }
    }

    pub(crate) fn upload_noise_safe(&self, gl: &glow::Context, noise: &[u8]) {
        unsafe { self.upload_noise(gl, noise) };
    }

    pub(crate) fn upload_field_safe(&self, gl: &glow::Context, data: &[u8]) {
        if data.len() < 128 * 128 * 4 {
            return;
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::FIELD);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.field_tex));
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                128,
                128,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(Some(&data[..128 * 128 * 4])),
            );
        }
    }

    pub(crate) fn upload_cells_safe(&self, gl: &glow::Context, cells: &[[f32; 2]]) {
        if cells.is_empty() {
            return;
        }
        let bytes = unsafe {
            std::slice::from_raw_parts(cells.as_ptr() as *const u8, std::mem::size_of_val(cells))
        };
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.cell_vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
        }
    }

    pub(crate) fn ensure_shadow_size_safe(&mut self, gl: &glow::Context, size: u32) -> bool {
        let size = size.clamp(128, 1024);
        if self.sh_size == size {
            return false;
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::SHADOW);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.sh_tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::R8 as i32,
                size as i32,
                size as i32,
                0,
                glow::RED,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(None),
            );
        }
        self.sh_size = size;
        true
    }

    pub(crate) fn invalidate_depth_attachment(&self, gl: &glow::Context, fbo: Framebuffer) {
        #[cfg(not(target_os = "macos"))]
        {
            if crate::fbo::supports_invalidate_framebuffer(gl) {
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                    gl.invalidate_framebuffer(glow::FRAMEBUFFER, &[glow::DEPTH_ATTACHMENT]);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = (gl, fbo);
        }
    }

    pub(crate) fn upload_themes_ubo_safe(&self, gl: &glow::Context, data: &[f32]) {
        unsafe { self.upload_themes_ubo(gl, data) };
    }

    pub(crate) fn ensure_resize_targets_safe(
        &mut self,
        gl: &glow::Context,
        art_w: u32,
        art_h: u32,
        post_w: u32,
        post_h: u32,
    ) -> Result<()> {
        unsafe { self.ensure_resize_targets(gl, art_w, art_h, post_w, post_h) }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upload_chunk_safe(
        &self,
        gl: &glow::Context,
        mv: &[f32],
        mi: &[u32],
        bv: &[f32],
        bi: &[u32],
        fv: &[f32],
        fi: &[u32],
    ) -> Result<ChunkGpuBuffers> {
        unsafe { self.upload_chunk(gl, mv, mi, bv, bi, fv, fi) }
    }

    pub(crate) fn destroy_chunk_safe(&self, gl: &glow::Context, buf: &ChunkGpuBuffers) {
        unsafe { buf.destroy(gl) };
    }

    pub(crate) fn destroy_safe(&mut self, gl: &glow::Context) {
        unsafe { self.destroy(gl) };
    }

    pub(crate) fn use_program(&self, gl: &glow::Context, prog_idx: usize) {
        unsafe { gl.use_program(Some(self.programs[prog_idx].program)) };
    }

    pub(crate) fn set_f32(
        &mut self,
        gl: &glow::Context,
        prog_idx: usize,
        name: &'static str,
        v: f32,
    ) {
        if let Some(loc) = unsafe { self.programs[prog_idx].loc(gl, name) } {
            unsafe { gl.uniform_1_f32(Some(&loc), v) };
        }
    }

    pub(crate) fn set_i32(
        &mut self,
        gl: &glow::Context,
        prog_idx: usize,
        name: &'static str,
        v: i32,
    ) {
        if let Some(loc) = unsafe { self.programs[prog_idx].loc(gl, name) } {
            unsafe { gl.uniform_1_i32(Some(&loc), v) };
        }
    }

    pub(crate) fn set_vec2(
        &mut self,
        gl: &glow::Context,
        prog_idx: usize,
        name: &'static str,
        v: [f32; 2],
    ) {
        if let Some(loc) = unsafe { self.programs[prog_idx].loc(gl, name) } {
            unsafe { gl.uniform_2_f32(Some(&loc), v[0], v[1]) };
        }
    }

    pub(crate) fn set_vec3(
        &mut self,
        gl: &glow::Context,
        prog_idx: usize,
        name: &'static str,
        v: [f32; 3],
    ) {
        if let Some(loc) = unsafe { self.programs[prog_idx].loc(gl, name) } {
            unsafe { gl.uniform_3_f32(Some(&loc), v[0], v[1], v[2]) };
        }
    }

    pub(crate) fn set_vec4(
        &mut self,
        gl: &glow::Context,
        prog_idx: usize,
        name: &'static str,
        v: [f32; 4],
    ) {
        if let Some(loc) = unsafe { self.programs[prog_idx].loc(gl, name) } {
            unsafe { gl.uniform_4_f32(Some(&loc), v[0], v[1], v[2], v[3]) };
        }
    }

    pub(crate) fn set_mat4(
        &mut self,
        gl: &glow::Context,
        prog_idx: usize,
        name: &'static str,
        m: &[f32; 16],
    ) {
        if let Some(loc) = unsafe { self.programs[prog_idx].loc(gl, name) } {
            unsafe { gl.uniform_matrix_4_f32_slice(Some(&loc), false, m) };
        }
    }

    pub(crate) fn set_f32_slice(
        &mut self,
        gl: &glow::Context,
        prog_idx: usize,
        name: &'static str,
        v: &[f32],
    ) {
        if let Some(loc) = unsafe { self.programs[prog_idx].loc(gl, name) } {
            unsafe { gl.uniform_1_f32_slice(Some(&loc), v) };
        }
    }

    pub(crate) fn set_vec3_slice(
        &mut self,
        gl: &glow::Context,
        prog_idx: usize,
        name: &'static str,
        v: &[f32],
    ) {
        if let Some(loc) = unsafe { self.programs[prog_idx].loc(gl, name) } {
            unsafe { gl.uniform_3_f32_slice(Some(&loc), v) };
        }
    }

    pub(crate) fn set_vec4_slice(
        &mut self,
        gl: &glow::Context,
        prog_idx: usize,
        name: &'static str,
        v: &[f32],
    ) {
        if let Some(loc) = unsafe { self.programs[prog_idx].loc(gl, name) } {
            unsafe { gl.uniform_4_f32_slice(Some(&loc), v) };
        }
    }

    pub(crate) fn bind_textures_hm(&self, gl: &glow::Context) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::NOISE);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.noise_tex));
            gl.active_texture(glow::TEXTURE0 + tu::HM);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0 + tu::WATER);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    pub(crate) fn bind_textures_3d(&self, gl: &glow::Context, bind_shadow: bool) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + tu::NOISE);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.noise_tex));
            gl.active_texture(glow::TEXTURE0 + tu::HM);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.hm_tex));
            gl.active_texture(glow::TEXTURE0 + tu::SHADOW);
            gl.bind_texture(
                glow::TEXTURE_2D,
                if bind_shadow { Some(self.sh_tex) } else { None },
            );
            gl.active_texture(glow::TEXTURE0 + tu::WATER);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.water_tex));
            gl.active_texture(glow::TEXTURE0 + tu::FIELD);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.field_tex));
        }
    }

    pub(crate) fn bind_tex(&self, gl: &glow::Context, unit: u32, tex: Option<Texture>) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, tex);
        }
    }

    pub(crate) fn bind_fbo(&self, gl: &glow::Context, fbo: Option<Framebuffer>, w: u32, h: u32) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            gl.viewport(0, 0, w as i32, h as i32);
        }
    }

    pub(crate) fn clear_buffers(
        &self,
        gl: &glow::Context,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
        clear_depth: bool,
    ) {
        unsafe {
            gl.clear_color(r, g, b, a);
            let mask = if clear_depth {
                gl.clear_depth_f32(1.0);
                glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT
            } else {
                glow::COLOR_BUFFER_BIT
            };
            gl.clear(mask);
        }
    }

    pub(crate) fn set_depth_test(&self, gl: &glow::Context, enabled: bool, func: u32, mask: bool) {
        unsafe {
            if enabled {
                gl.enable(glow::DEPTH_TEST);
            } else {
                gl.disable(glow::DEPTH_TEST);
            }
            gl.depth_func(func);
            gl.depth_mask(mask);
        }
    }

    pub(crate) fn set_cull_face(&self, gl: &glow::Context, enabled: bool) {
        unsafe {
            if enabled {
                gl.enable(glow::CULL_FACE);
                gl.cull_face(glow::BACK);
                gl.front_face(glow::CCW);
            } else {
                gl.disable(glow::CULL_FACE);
            }
        }
    }

    pub(crate) fn set_blend_dither(&self, gl: &glow::Context, blend: bool, dither: bool) {
        unsafe {
            if blend {
                gl.enable(glow::BLEND);
            } else {
                gl.disable(glow::BLEND);
            }
            if dither {
                gl.enable(glow::DITHER);
            } else {
                gl.disable(glow::DITHER);
            }
        }
    }

    pub(crate) fn draw_tri(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_vertex_array(Some(self.tri_vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    }

    pub(crate) fn draw_static(
        &self,
        gl: &glow::Context,
        mesh_id: StaticMeshId,
        instances: Option<i32>,
    ) {
        let mesh = match mesh_id {
            StaticMeshId::Ground => &self.ground_mesh,
            StaticMeshId::BladeNear => &self.blade_near,
            StaticMeshId::GrassCard => &self.grass_card,
            StaticMeshId::Flower => &self.flower_mesh,
            StaticMeshId::FlowerNear => &self.flower_near_mesh,
            StaticMeshId::Part => &self.part_mesh,
        };
        if mesh.index_count <= 0 {
            return;
        }
        unsafe {
            gl.bind_vertex_array(Some(mesh.vao));
            if let Some(count) = instances {
                if count > 0 {
                    gl.draw_elements_instanced(
                        glow::TRIANGLES,
                        mesh.index_count,
                        mesh.index_type,
                        0,
                        count,
                    );
                }
            } else {
                gl.draw_elements(glow::TRIANGLES, mesh.index_count, mesh.index_type, 0);
            }
        }
    }

    pub(crate) fn draw_static_cells(
        &self,
        gl: &glow::Context,
        mesh_id: StaticMeshId,
        cell_offset: usize,
        instances: i32,
    ) {
        if instances <= 0 {
            return;
        }
        let mesh = match mesh_id {
            StaticMeshId::BladeNear => &self.blade_near,
            StaticMeshId::GrassCard => &self.grass_card,
            StaticMeshId::Flower => &self.flower_mesh,
            StaticMeshId::FlowerNear => &self.flower_near_mesh,
            _ => return,
        };
        if mesh.index_count <= 0 {
            return;
        }
        unsafe {
            gl.bind_vertex_array(Some(mesh.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.cell_vbo));
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 8, (cell_offset * 8) as i32);
            gl.draw_elements_instanced(
                glow::TRIANGLES,
                mesh.index_count,
                mesh.index_type,
                0,
                instances,
            );
        }
    }

    pub(crate) fn draw_chunk_mesh(&self, gl: &glow::Context, buf: &ChunkGpuBuffers) {
        if let Some(vao) = buf.mesh_vao
            && buf.mesh_count > 0
        {
            unsafe {
                gl.bind_vertex_array(Some(vao));
                gl.draw_elements(glow::TRIANGLES, buf.mesh_count, glow::UNSIGNED_INT, 0);
            }
        }
    }

    pub(crate) fn draw_chunk_blobs(&self, gl: &glow::Context, buf: &ChunkGpuBuffers, far: bool) {
        let (vao_opt, count) = if far {
            (buf.far_vao, buf.far_count)
        } else {
            (buf.blob_vao, buf.blob_count)
        };
        if let Some(vao) = vao_opt
            && count > 0
        {
            unsafe {
                gl.bind_vertex_array(Some(vao));
                gl.draw_elements(glow::TRIANGLES, count, glow::UNSIGNED_INT, 0);
            }
        }
    }
}
