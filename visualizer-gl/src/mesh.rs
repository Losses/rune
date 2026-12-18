//! Safe OpenGL / OpenGL ES 3.0 mesh, instancing, and 3D render-state wrappers.
//!
//! Consolidates all `unsafe` `glow` VAO/VBO/EBO creation, streaming instance
//! buffer uploads, instanced draws, and depth/cull/blend state transitions into
//! a single low-level module so `scenes/` stays 100% `#![forbid(unsafe_code)]`.

use std::marker::PhantomData;

use anyhow::Result;
use glow::{Buffer, HasContext, PixelUnpackData, Texture, VertexArray};

use crate::fbo::TextureSampling;
use crate::renderer::GlOps;

const MAX_INSTANCE_ATTRIBS: usize = 8;
const MIN_STREAMING_VBO_BYTES: usize = 1024;

/// Token proving an OpenGL / OpenGL ES context is current on the calling thread.
///
/// Can only be constructed inside `renderer.rs` while a valid GL context and
/// `GlStateGuard` are active, allowing `scenes/` to create, draw, and destroy
/// GPU meshes without any `unsafe` code.
#[derive(Clone, Copy)]
pub(crate) struct GlMeshCtx<'a> {
    gl: &'a glow::Context,
}

impl<'a> GlMeshCtx<'a> {
    /// # Safety
    /// Caller must guarantee that `gl` is bound to a valid, current OpenGL /
    /// OpenGL ES context on the calling thread for the lifetime `'a`.
    pub(crate) unsafe fn from_active(gl: &'a glow::Context) -> Self {
        Self { gl }
    }
}

/// Describes a single floating-point vertex or per-instance attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VertexAttrib {
    pub location: u32,
    pub components: i32,
    pub offset_bytes: i32,
}

impl VertexAttrib {
    pub(crate) const fn new(location: u32, components: i32, offset_bytes: i32) -> Self {
        Self {
            location,
            components,
            offset_bytes,
        }
    }
}

/// Per-vertex layout for 2-float (`vec2`) vertices at location 0 (stride = 8).
pub(crate) const VERTEX_2F: &[VertexAttrib] = &[VertexAttrib::new(0, 2, 0)];
pub(crate) const VERTEX_2F_STRIDE: i32 = 8;

/// Per-vertex layout for 3-float (`vec3`) vertices at location 0 (stride = 12).
pub(crate) const VERTEX_3F: &[VertexAttrib] = &[VertexAttrib::new(0, 3, 0)];
pub(crate) const VERTEX_3F_STRIDE: i32 = 12;

/// Per-vertex layout for position (`vec3`, loc 0) + normal (`vec3`, loc 1) (stride = 24).
pub(crate) const VERTEX_POS_NORMAL_6F: &[VertexAttrib] =
    &[VertexAttrib::new(0, 3, 0), VertexAttrib::new(1, 3, 12)];
pub(crate) const VERTEX_POS_NORMAL_6F_STRIDE: i32 = 24;

/// Builds `N` contiguous `vec4` per-instance attribute descriptors starting at
/// `start_location` (offsets `0, 16, 32, ...`).
pub(crate) const fn instance_vec4_attribs<const N: usize>(
    start_location: u32,
) -> [VertexAttrib; N] {
    let mut out = [VertexAttrib::new(0, 4, 0); N];
    let mut k = 0;
    while k < N {
        out[k] = VertexAttrib::new(start_location + k as u32, 4, (k * 16) as i32);
        k += 1;
    }
    out
}

#[inline]
fn next_streaming_capacity(current: usize, byte_len: usize) -> usize {
    let needed = byte_len.next_power_of_two().max(MIN_STREAMING_VBO_BYTES);
    current.max(needed)
}

struct StreamingBuffer {
    vbo: Buffer,
    capacity_bytes: usize,
}

impl StreamingBuffer {
    unsafe fn new(gl: &glow::Context) -> Result<Self> {
        let vbo = unsafe { gl.create_buffer() }
            .map_err(|e| anyhow::anyhow!("create streaming instance VBO: {e}"))?;
        Ok(Self {
            vbo,
            capacity_bytes: 0,
        })
    }

    unsafe fn upload<T: Copy>(&mut self, gl: &glow::Context, data: &[T]) {
        if data.is_empty() {
            return;
        }
        // SAFETY: Active GL context guaranteed by caller; `T: Copy` is plain instance data.
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            let byte_len = std::mem::size_of_val(data);
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, byte_len);
            self.capacity_bytes = next_streaming_capacity(self.capacity_bytes, byte_len);
            // Orphan once per upload so tiled GPUs never stall on in-flight frames.
            gl.buffer_data_size(
                glow::ARRAY_BUFFER,
                self.capacity_bytes as i32,
                glow::STREAM_DRAW,
            );
            gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
        }
    }

    unsafe fn destroy(&self, gl: &glow::Context) {
        // SAFETY: Active GL context guaranteed by caller.
        unsafe { gl.delete_buffer(self.vbo) };
    }
}

/// Reusable streaming GPU buffer (`GL_STREAM_DRAW`) for per-instance data that
/// can be shared across multiple [`StaticMesh`] VAOs (for example per-model
/// meshes sharing a single bucketed instance upload).
pub(crate) struct InstanceBuffer<T: Copy> {
    inner: StreamingBuffer,
    _marker: PhantomData<T>,
}

impl<T: Copy> InstanceBuffer<T> {
    pub(crate) fn new(ctx: GlMeshCtx<'_>) -> Result<Self> {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        let inner = unsafe { StreamingBuffer::new(ctx.gl)? };
        Ok(Self {
            inner,
            _marker: PhantomData,
        })
    }

    pub(crate) fn upload(&mut self, ctx: GlMeshCtx<'_>, data: &[T]) {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe { self.inner.upload(ctx.gl, data) };
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe { self.inner.destroy(ctx.gl) };
    }
}

/// Safe single-channel `GL_R8` 2D texture owned by a scene (for baked lookup
/// tables such as CRT Wall's light-pool field and tileable gradient noise).
pub(crate) struct TextureR8 {
    texture: Texture,
    width: i32,
    height: i32,
}

impl TextureR8 {
    pub(crate) fn new(
        ctx: GlMeshCtx<'_>,
        width: u32,
        height: u32,
        sampling: TextureSampling,
        initial_bytes: &[u8],
    ) -> Result<Self> {
        debug_assert_eq!(initial_bytes.len(), (width * height) as usize);
        debug_assert_eq!(width % 4, 0, "TextureR8 width must be a multiple of 4");
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            let texture = ctx
                .gl
                .create_texture()
                .map_err(|e| anyhow::anyhow!("create R8 texture: {e}"))?;
            ctx.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                sampling.min_filter as i32,
            );
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                sampling.mag_filter as i32,
            );
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                sampling.wrap_s as i32,
            );
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                sampling.wrap_t as i32,
            );
            ctx.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::R8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RED,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(Some(initial_bytes)),
            );
            ctx.gl.bind_texture(glow::TEXTURE_2D, None);
            Ok(Self {
                texture,
                width: width as i32,
                height: height as i32,
            })
        }
    }

    pub(crate) fn update(&self, ctx: GlMeshCtx<'_>, bytes: &[u8]) {
        debug_assert_eq!(bytes.len(), (self.width * self.height) as usize);
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            ctx.gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            ctx.gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                self.width,
                self.height,
                glow::RED,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(Some(bytes)),
            );
            ctx.gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    pub(crate) fn texture(&self) -> Texture {
        self.texture
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe { ctx.gl.delete_texture(self.texture) };
    }
}

/// Safe two-channel `GL_RG8` 2D texture owned by a scene (for packed dual-frequency
/// tileable noise lookup tables).
pub(crate) struct TextureRg8 {
    texture: Texture,
}

impl TextureRg8 {
    pub(crate) fn new(
        ctx: GlMeshCtx<'_>,
        width: u32,
        height: u32,
        sampling: TextureSampling,
        initial_bytes: &[u8],
    ) -> Result<Self> {
        debug_assert_eq!(initial_bytes.len(), (width * height * 2) as usize);
        debug_assert_eq!(
            (width * 2) % 4,
            0,
            "TextureRg8 row bytes must be a multiple of 4"
        );
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            let texture = ctx
                .gl
                .create_texture()
                .map_err(|e| anyhow::anyhow!("create RG8 texture: {e}"))?;
            ctx.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                sampling.min_filter as i32,
            );
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                sampling.mag_filter as i32,
            );
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                sampling.wrap_s as i32,
            );
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                sampling.wrap_t as i32,
            );
            ctx.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RG8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RG,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(Some(initial_bytes)),
            );
            ctx.gl.bind_texture(glow::TEXTURE_2D, None);
            Ok(Self { texture })
        }
    }

    pub(crate) fn texture(&self) -> Texture {
        self.texture
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe { ctx.gl.delete_texture(self.texture) };
    }
}

/// Safe `GL_RGBA32F` 2D nearest-clamped data texture owned by a scene (for
/// compact per-row lookup tables such as Torii Sea's precomputed pillar circles).
pub(crate) struct TextureRgba32f {
    texture: Texture,
    width: i32,
    height: i32,
}

impl TextureRgba32f {
    pub(crate) fn new(
        ctx: GlMeshCtx<'_>,
        width: u32,
        height: u32,
        initial_floats: &[f32],
    ) -> Result<Self> {
        debug_assert_eq!(initial_floats.len(), (width * height * 4) as usize);
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            let texture = ctx
                .gl
                .create_texture()
                .map_err(|e| anyhow::anyhow!("create RGBA32F texture: {e}"))?;
            ctx.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            ctx.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            let bytes = std::slice::from_raw_parts(
                initial_floats.as_ptr() as *const u8,
                std::mem::size_of_val(initial_floats),
            );
            ctx.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA32F as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::FLOAT,
                PixelUnpackData::Slice(Some(bytes)),
            );
            ctx.gl.bind_texture(glow::TEXTURE_2D, None);
            Ok(Self {
                texture,
                width: width as i32,
                height: height as i32,
            })
        }
    }

    pub(crate) fn update(&self, ctx: GlMeshCtx<'_>, floats: &[f32]) {
        debug_assert_eq!(floats.len(), (self.width * self.height * 4) as usize);
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            let bytes = std::slice::from_raw_parts(
                floats.as_ptr() as *const u8,
                std::mem::size_of_val(floats),
            );
            ctx.gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            ctx.gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                self.width,
                self.height,
                glow::RGBA,
                glow::FLOAT,
                PixelUnpackData::Slice(Some(bytes)),
            );
            ctx.gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    pub(crate) fn texture(&self) -> Texture {
        self.texture
    }

    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe { ctx.gl.delete_texture(self.texture) };
    }
}

/// Static indexed OpenGL mesh (VAO + VBO + EBO) with optional per-instance
/// streaming buffer and `glVertexAttribDivisor` attribute bindings.
pub(crate) struct StaticMesh {
    vao: VertexArray,
    vbo: Buffer,
    ibo: Buffer,
    index_count: i32,
    owned_instance_vbo: Option<StreamingBuffer>,
    instance_stride: i32,
    instance_attribs: [VertexAttrib; MAX_INSTANCE_ATTRIBS],
    instance_attrib_count: u8,
}

impl StaticMesh {
    /// Creates a static indexed mesh without per-instance attributes.
    #[allow(dead_code)]
    pub(crate) fn new(
        ctx: GlMeshCtx<'_>,
        vertices: &[f32],
        indices: &[u16],
        vertex_stride: i32,
        vertex_attribs: &[VertexAttrib],
    ) -> Result<Self> {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            Self::create_internal(
                ctx.gl,
                vertices,
                indices,
                vertex_stride,
                vertex_attribs,
                None,
                None,
                0,
                &[],
            )
        }
    }

    /// Creates a static indexed mesh that owns its own streaming instance VBO.
    pub(crate) fn new_instanced<T: Copy>(
        ctx: GlMeshCtx<'_>,
        vertices: &[f32],
        indices: &[u16],
        vertex_stride: i32,
        vertex_attribs: &[VertexAttrib],
        instance_attribs: &[VertexAttrib],
    ) -> Result<Self> {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            let owned = StreamingBuffer::new(ctx.gl)?;
            let vbo_handle = owned.vbo;
            Self::create_internal(
                ctx.gl,
                vertices,
                indices,
                vertex_stride,
                vertex_attribs,
                Some(owned),
                Some(vbo_handle),
                std::mem::size_of::<T>() as i32,
                instance_attribs,
            )
        }
    }

    /// Creates a static indexed mesh whose per-instance attributes read from a
    /// shared [`InstanceBuffer`].
    pub(crate) fn new_with_shared_instances<T: Copy>(
        ctx: GlMeshCtx<'_>,
        vertices: &[f32],
        indices: &[u16],
        vertex_stride: i32,
        vertex_attribs: &[VertexAttrib],
        shared: &InstanceBuffer<T>,
        instance_attribs: &[VertexAttrib],
    ) -> Result<Self> {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            Self::create_internal(
                ctx.gl,
                vertices,
                indices,
                vertex_stride,
                vertex_attribs,
                None,
                Some(shared.inner.vbo),
                std::mem::size_of::<T>() as i32,
                instance_attribs,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn create_internal(
        gl: &glow::Context,
        vertices: &[f32],
        indices: &[u16],
        vertex_stride: i32,
        vertex_attribs: &[VertexAttrib],
        owned_instance_vbo: Option<StreamingBuffer>,
        bound_instance_vbo: Option<Buffer>,
        instance_stride: i32,
        instance_attribs: &[VertexAttrib],
    ) -> Result<Self> {
        debug_assert!(
            instance_attribs.len() <= MAX_INSTANCE_ATTRIBS,
            "instance_attribs count {} exceeds MAX_INSTANCE_ATTRIBS ({MAX_INSTANCE_ATTRIBS})",
            instance_attribs.len()
        );
        // SAFETY: Active GL context guaranteed by caller.
        unsafe {
            let vao = gl
                .create_vertex_array()
                .map_err(|e| anyhow::anyhow!("create mesh VAO: {e}"))?;
            let vbo = gl
                .create_buffer()
                .map_err(|e| anyhow::anyhow!("create mesh VBO: {e}"))?;
            let ibo = gl
                .create_buffer()
                .map_err(|e| anyhow::anyhow!("create mesh IBO: {e}"))?;

            gl.bind_vertex_array(Some(vao));

            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            let v_bytes = std::slice::from_raw_parts(
                vertices.as_ptr() as *const u8,
                std::mem::size_of_val(vertices),
            );
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, v_bytes, glow::STATIC_DRAW);
            for attr in vertex_attribs {
                gl.enable_vertex_attrib_array(attr.location);
                gl.vertex_attrib_pointer_f32(
                    attr.location,
                    attr.components,
                    glow::FLOAT,
                    false,
                    vertex_stride,
                    attr.offset_bytes,
                );
            }

            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
            let i_bytes = std::slice::from_raw_parts(
                indices.as_ptr() as *const u8,
                std::mem::size_of_val(indices),
            );
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, i_bytes, glow::STATIC_DRAW);

            let mut stored_attribs = [VertexAttrib::new(0, 4, 0); MAX_INSTANCE_ATTRIBS];
            let attrib_count = instance_attribs.len().min(MAX_INSTANCE_ATTRIBS);
            stored_attribs[..attrib_count].copy_from_slice(&instance_attribs[..attrib_count]);

            if let Some(inst_vbo) = bound_instance_vbo {
                bind_instance_attribs(
                    gl,
                    inst_vbo,
                    instance_stride,
                    &stored_attribs[..attrib_count],
                    0,
                );
            }

            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);

            Ok(Self {
                vao,
                vbo,
                ibo,
                index_count: indices.len() as i32,
                owned_instance_vbo,
                instance_stride,
                instance_attribs: stored_attribs,
                instance_attrib_count: attrib_count as u8,
            })
        }
    }

    /// Uploads per-instance data to this mesh's owned streaming instance VBO.
    pub(crate) fn upload_instances<T: Copy>(&mut self, ctx: GlMeshCtx<'_>, data: &[T]) {
        debug_assert_eq!(
            std::mem::size_of::<T>() as i32,
            self.instance_stride,
            "instance element size mismatch"
        );
        if let Some(buf) = self.owned_instance_vbo.as_mut() {
            // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
            unsafe { buf.upload(ctx.gl, data) };
        }
    }

    /// Draws the static indexed mesh once (`glDrawElements`).
    #[allow(dead_code)]
    pub(crate) fn draw_indexed(&self, ctx: GlMeshCtx<'_>) {
        // SAFETY: Active GL context and valid VAO guaranteed by `GlMeshCtx`.
        unsafe {
            ctx.gl.bind_vertex_array(Some(self.vao));
            ctx.gl
                .draw_elements(glow::TRIANGLES, self.index_count, glow::UNSIGNED_SHORT, 0);
        }
    }

    /// Draws `instance_count` instances starting at instance 0.
    pub(crate) fn draw_instanced(&self, ctx: GlMeshCtx<'_>, instance_count: usize) {
        if instance_count == 0 {
            return;
        }
        // SAFETY: Active GL context and valid VAO guaranteed by `GlMeshCtx`.
        unsafe {
            ctx.gl.bind_vertex_array(Some(self.vao));
            ctx.gl.draw_elements_instanced(
                glow::TRIANGLES,
                self.index_count,
                glow::UNSIGNED_SHORT,
                0,
                instance_count as i32,
            );
        }
    }

    /// Draws `instance_count` instances starting at `base_instance` from a
    /// shared [`InstanceBuffer`] (portable across GLES 3.0 / GL 3.3 Core
    /// without requiring `glDrawElementsInstancedBaseInstance`).
    pub(crate) fn draw_instanced_from<T: Copy>(
        &self,
        ctx: GlMeshCtx<'_>,
        shared: &InstanceBuffer<T>,
        base_instance: usize,
        instance_count: usize,
    ) {
        if instance_count == 0 {
            return;
        }
        debug_assert_eq!(
            std::mem::size_of::<T>() as i32,
            self.instance_stride,
            "shared instance element size mismatch"
        );
        let base_bytes = (base_instance * std::mem::size_of::<T>()) as i32;
        let attribs = &self.instance_attribs[..self.instance_attrib_count as usize];
        // SAFETY: Active GL context and valid VAO/VBO guaranteed by `GlMeshCtx`.
        unsafe {
            ctx.gl.bind_vertex_array(Some(self.vao));
            bind_instance_attribs(
                ctx.gl,
                shared.inner.vbo,
                self.instance_stride,
                attribs,
                base_bytes,
            );
            ctx.gl.draw_elements_instanced(
                glow::TRIANGLES,
                self.index_count,
                glow::UNSIGNED_SHORT,
                0,
                instance_count as i32,
            );
        }
    }

    /// Releases all GL objects owned by this mesh.
    pub(crate) fn destroy(&mut self, ctx: GlMeshCtx<'_>) {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            ctx.gl.delete_vertex_array(self.vao);
            ctx.gl.delete_buffer(self.vbo);
            ctx.gl.delete_buffer(self.ibo);
            if let Some(buf) = self.owned_instance_vbo.take() {
                buf.destroy(ctx.gl);
            }
        }
    }
}

unsafe fn bind_instance_attribs(
    gl: &glow::Context,
    instance_vbo: Buffer,
    instance_stride: i32,
    attribs: &[VertexAttrib],
    base_bytes: i32,
) {
    // SAFETY: Active GL context and bound VAO guaranteed by caller.
    unsafe {
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(instance_vbo));
        for attr in attribs {
            gl.enable_vertex_attrib_array(attr.location);
            gl.vertex_attrib_pointer_f32(
                attr.location,
                attr.components,
                glow::FLOAT,
                false,
                instance_stride,
                base_bytes + attr.offset_bytes,
            );
            gl.vertex_attrib_divisor(attr.location, 1);
        }
    }
}

/// Depth comparison mode for a 3D render pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum DepthTest {
    Disabled,
    Less,
    LessEqual,
}

/// Depth buffer write mask for a 3D render pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DepthWrite {
    Disabled,
    Enabled,
}

/// Face culling mode (with CCW front faces) for a 3D render pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum CullFace {
    Disabled,
    Back,
    Front,
}

/// Alpha blending mode for a 3D render pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum BlendMode {
    Disabled,
    /// Standard non-premultiplied alpha (`SRC_ALPHA`, `ONE_MINUS_SRC_ALPHA`).
    Alpha,
    /// Additive (`SRC_ALPHA`, `ONE`).
    Additive,
    /// Component-wise maximum (`GL_MAX`, ignoring blend factors; shader outputs premultiplied color).
    Max,
    /// Multiplicative darkening (`ZERO`, `ONE_MINUS_SRC_ALPHA`).
    MultiplyInverseAlpha,
}

/// Combined 3D rasterization state applied via [`RenderPass3d`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RenderState {
    pub depth_test: DepthTest,
    pub depth_write: DepthWrite,
    pub cull_face: CullFace,
    pub blend: BlendMode,
}

/// RAII guard for a depth-buffered 3D rasterization pass.
///
/// Tracks and applies `DepthTest`, `DepthWrite`, `CullFace`, `BlendMode`, and
/// MRT `draw_buffers` state cleanly, and reliably restores GL state,
/// invalidates the transient depth attachment, and marks the fullscreen VAO
/// cache dirty on `Drop`.
pub(crate) struct RenderPass3d<'a> {
    ops: GlOps<'a>,
    ctx: GlMeshCtx<'a>,
    state: RenderState,
    mrt_color_attachments: usize,
    active_color_attachments: usize,
}

impl<'a> RenderPass3d<'a> {
    pub(crate) fn begin(ops: GlOps<'a>, mrt_color_attachments: usize) -> Self {
        let ctx = ops.mesh_ctx();
        let initial = RenderState {
            depth_test: DepthTest::Less,
            depth_write: DepthWrite::Enabled,
            cull_face: CullFace::Disabled,
            blend: BlendMode::Disabled,
        };
        // SAFETY: Active GL context and `GlStateGuard` guaranteed by `GlOps`.
        unsafe {
            if mrt_color_attachments == 0 {
                ctx.gl.color_mask(false, false, false, false);
            } else if mrt_color_attachments == 2 {
                ctx.gl
                    .draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]);
            }
            ctx.gl.enable(glow::DEPTH_TEST);
            ctx.gl.depth_mask(true);
            ctx.gl.depth_func(glow::LESS);
            ctx.gl.disable(glow::CULL_FACE);
            ctx.gl.front_face(glow::CCW);
            ctx.gl.cull_face(glow::BACK);
            ctx.gl.disable(glow::BLEND);
        }
        Self {
            ops,
            ctx,
            state: initial,
            mrt_color_attachments,
            active_color_attachments: mrt_color_attachments.max(1),
        }
    }

    pub(crate) fn clear_depth(&mut self, depth: f32) {
        let restore_mask = self.state.depth_write == DepthWrite::Disabled;
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            if restore_mask {
                self.ctx.gl.depth_mask(true);
            }
            self.ctx.gl.clear_depth_f32(depth);
            self.ctx.gl.clear(glow::DEPTH_BUFFER_BIT);
            if restore_mask {
                self.ctx.gl.depth_mask(false);
            }
        }
    }

    pub(crate) fn clear_color_zero(&mut self) {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            let mut prev = [0.0_f32; 4];
            self.ctx
                .gl
                .get_parameter_f32_slice(glow::COLOR_CLEAR_VALUE, &mut prev);
            self.ctx.gl.clear_color(0.0, 0.0, 0.0, 0.0);
            self.ctx.gl.clear(glow::COLOR_BUFFER_BIT);
            self.ctx.gl.clear_color(prev[0], prev[1], prev[2], prev[3]);
        }
    }

    pub(crate) fn set_depth_test(&mut self, mode: DepthTest) {
        if self.state.depth_test == mode {
            return;
        }
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            match mode {
                DepthTest::Disabled => self.ctx.gl.disable(glow::DEPTH_TEST),
                DepthTest::Less => {
                    if self.state.depth_test == DepthTest::Disabled {
                        self.ctx.gl.enable(glow::DEPTH_TEST);
                    }
                    self.ctx.gl.depth_func(glow::LESS);
                }
                DepthTest::LessEqual => {
                    if self.state.depth_test == DepthTest::Disabled {
                        self.ctx.gl.enable(glow::DEPTH_TEST);
                    }
                    self.ctx.gl.depth_func(glow::LEQUAL);
                }
            }
        }
        self.state.depth_test = mode;
    }

    pub(crate) fn set_depth_write(&mut self, write: DepthWrite) {
        if self.state.depth_write == write {
            return;
        }
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe { self.ctx.gl.depth_mask(write == DepthWrite::Enabled) };
        self.state.depth_write = write;
    }

    pub(crate) fn set_cull_face(&mut self, cull: CullFace) {
        if self.state.cull_face == cull {
            return;
        }
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            match cull {
                CullFace::Disabled => self.ctx.gl.disable(glow::CULL_FACE),
                CullFace::Back => {
                    if self.state.cull_face == CullFace::Disabled {
                        self.ctx.gl.enable(glow::CULL_FACE);
                    }
                    self.ctx.gl.cull_face(glow::BACK);
                }
                CullFace::Front => {
                    if self.state.cull_face == CullFace::Disabled {
                        self.ctx.gl.enable(glow::CULL_FACE);
                    }
                    self.ctx.gl.cull_face(glow::FRONT);
                }
            }
        }
        self.state.cull_face = cull;
    }

    pub(crate) fn set_blend(&mut self, blend: BlendMode) {
        if self.state.blend == blend {
            return;
        }
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            let was_max = self.state.blend == BlendMode::Max;
            match blend {
                BlendMode::Disabled => {
                    if was_max {
                        self.ctx.gl.blend_equation(glow::FUNC_ADD);
                    }
                    self.ctx.gl.disable(glow::BLEND);
                }
                BlendMode::Alpha => {
                    if self.state.blend == BlendMode::Disabled {
                        self.ctx.gl.enable(glow::BLEND);
                    }
                    if was_max {
                        self.ctx.gl.blend_equation(glow::FUNC_ADD);
                    }
                    self.ctx
                        .gl
                        .blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                }
                BlendMode::Additive => {
                    if self.state.blend == BlendMode::Disabled {
                        self.ctx.gl.enable(glow::BLEND);
                    }
                    if was_max {
                        self.ctx.gl.blend_equation(glow::FUNC_ADD);
                    }
                    self.ctx.gl.blend_func(glow::SRC_ALPHA, glow::ONE);
                }
                BlendMode::Max => {
                    if self.state.blend == BlendMode::Disabled {
                        self.ctx.gl.enable(glow::BLEND);
                    }
                    self.ctx.gl.blend_equation(glow::MAX);
                    self.ctx.gl.blend_func(glow::ONE, glow::ONE);
                }
                BlendMode::MultiplyInverseAlpha => {
                    if self.state.blend == BlendMode::Disabled {
                        self.ctx.gl.enable(glow::BLEND);
                    }
                    if was_max {
                        self.ctx.gl.blend_equation(glow::FUNC_ADD);
                    }
                    self.ctx
                        .gl
                        .blend_func(glow::ZERO, glow::ONE_MINUS_SRC_ALPHA);
                }
            }
        }
        self.state.blend = blend;
    }

    #[allow(dead_code)]
    pub(crate) fn set_state(&mut self, state: RenderState) {
        self.set_depth_test(state.depth_test);
        self.set_depth_write(state.depth_write);
        self.set_cull_face(state.cull_face);
        self.set_blend(state.blend);
    }

    /// Switches active MRT draw buffers (1 or 2 color attachments) within an
    /// MRT pass (no-op when the pass was started with a single color target).
    pub(crate) fn set_color_attachments(&mut self, count: usize) {
        if self.mrt_color_attachments <= 1 || count == self.active_color_attachments {
            return;
        }
        // SAFETY: Active GL context and MRT FBO guaranteed by caller.
        unsafe {
            match count {
                1 => self.ctx.gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]),
                _ => self
                    .ctx
                    .gl
                    .draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]),
            }
        }
        self.active_color_attachments = count;
    }

    #[allow(dead_code)]
    pub(crate) fn upload_instances<T: Copy>(&mut self, mesh: &mut StaticMesh, data: &[T]) {
        mesh.upload_instances(self.ctx, data);
    }

    pub(crate) fn upload_instance_buffer<T: Copy>(
        &mut self,
        buf: &mut InstanceBuffer<T>,
        data: &[T],
    ) {
        buf.upload(self.ctx, data);
    }

    #[allow(dead_code)]
    pub(crate) fn draw_indexed(&mut self, mesh: &StaticMesh) {
        mesh.draw_indexed(self.ctx);
        self.ops.refresh_active_program_binary();
    }

    pub(crate) fn draw_instanced(&mut self, mesh: &StaticMesh, instance_count: usize) {
        mesh.draw_instanced(self.ctx, instance_count);
        self.ops.refresh_active_program_binary();
    }

    pub(crate) fn upload_and_draw_instanced<T: Copy>(&mut self, mesh: &mut StaticMesh, data: &[T]) {
        if data.is_empty() {
            return;
        }
        mesh.upload_instances(self.ctx, data);
        mesh.draw_instanced(self.ctx, data.len());
        self.ops.refresh_active_program_binary();
    }

    pub(crate) fn draw_instanced_from<T: Copy>(
        &mut self,
        mesh: &StaticMesh,
        shared: &InstanceBuffer<T>,
        base_instance: usize,
        instance_count: usize,
    ) {
        mesh.draw_instanced_from(self.ctx, shared, base_instance, instance_count);
        self.ops.refresh_active_program_binary();
    }

    /// Draws non-indexed triangles using `vao` (for example a fullscreen
    /// background/ground triangle at `z_ndc = 1.0`).
    pub(crate) fn draw_arrays(&mut self, vao: VertexArray, first: i32, count: i32) {
        // SAFETY: Active GL context and valid VAO guaranteed by `GlMeshCtx`.
        unsafe {
            self.ctx.gl.bind_vertex_array(Some(vao));
            self.ctx.gl.draw_arrays(glow::TRIANGLES, first, count);
        }
        self.ops.refresh_active_program_binary();
    }
}

impl Drop for RenderPass3d<'_> {
    fn drop(&mut self) {
        // SAFETY: Active GL context guaranteed by `GlMeshCtx`.
        unsafe {
            if self.mrt_color_attachments == 0 {
                self.ctx.gl.color_mask(true, true, true, true);
            } else if self.mrt_color_attachments == 2 && self.active_color_attachments != 2 {
                self.ctx
                    .gl
                    .draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]);
            }
            self.ctx.gl.depth_mask(true);
            self.ctx.gl.depth_func(glow::LESS);
            self.ctx.gl.disable(glow::DEPTH_TEST);
            self.ctx.gl.disable(glow::CULL_FACE);
            if self.state.blend == BlendMode::Max {
                self.ctx.gl.blend_equation(glow::FUNC_ADD);
            }
            self.ctx.gl.disable(glow::BLEND);
            self.ctx.gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
        if self.mrt_color_attachments > 0 {
            self.ops.invalidate_current_depth();
        }
        self.ops.mark_vao_dirty();
        self.ops.refresh_active_program_binary();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_vec4_attribs_generates_contiguous_locations_and_offsets() {
        let a2 = instance_vec4_attribs::<2>(1);
        assert_eq!(
            a2,
            [VertexAttrib::new(1, 4, 0), VertexAttrib::new(2, 4, 16)]
        );

        let a4 = instance_vec4_attribs::<4>(2);
        assert_eq!(
            a4,
            [
                VertexAttrib::new(2, 4, 0),
                VertexAttrib::new(3, 4, 16),
                VertexAttrib::new(4, 4, 32),
                VertexAttrib::new(5, 4, 48),
            ]
        );
    }

    #[test]
    fn streaming_capacity_grows_by_power_of_two_with_floor() {
        assert_eq!(next_streaming_capacity(0, 64), MIN_STREAMING_VBO_BYTES);
        assert_eq!(next_streaming_capacity(1024, 1024), 1024);
        assert_eq!(next_streaming_capacity(1024, 1025), 2048);
        assert_eq!(next_streaming_capacity(4096, 512), 4096);
    }
}
