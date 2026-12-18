//! Offscreen FBO pool and persistent ping-pong framebuffer targets.

use std::collections::HashMap;

use anyhow::{Result, bail};
use glow::{Framebuffer, HasContext, PixelUnpackData, Texture};

/// Texture filter and wrap parameters for FBO attachments and static assets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureSampling {
    pub min_filter: u32,
    pub mag_filter: u32,
    pub wrap_s: u32,
    pub wrap_t: u32,
    /// Optional mipmap level cap (`GL_TEXTURE_MAX_LEVEL`). When `Some(max)`,
    /// static asset uploads call `glGenerateMipmap` and clamp mip sampling to
    /// `0..=max` so texture atlases never bleed across cell boundaries.
    pub max_mipmap_level: Option<i32>,
}

impl TextureSampling {
    pub const fn linear_clamp() -> Self {
        Self {
            min_filter: glow::LINEAR,
            mag_filter: glow::LINEAR,
            wrap_s: glow::CLAMP_TO_EDGE,
            wrap_t: glow::CLAMP_TO_EDGE,
            max_mipmap_level: None,
        }
    }

    pub const fn linear_mipmap_clamp(max_level: i32) -> Self {
        Self {
            min_filter: glow::LINEAR_MIPMAP_LINEAR,
            mag_filter: glow::LINEAR,
            wrap_s: glow::CLAMP_TO_EDGE,
            wrap_t: glow::CLAMP_TO_EDGE,
            max_mipmap_level: Some(max_level),
        }
    }

    pub const fn linear_repeat() -> Self {
        Self {
            min_filter: glow::LINEAR,
            mag_filter: glow::LINEAR,
            wrap_s: glow::REPEAT,
            wrap_t: glow::REPEAT,
            max_mipmap_level: None,
        }
    }

    pub const fn nearest_clamp() -> Self {
        Self {
            min_filter: glow::NEAREST,
            mag_filter: glow::NEAREST,
            wrap_s: glow::CLAMP_TO_EDGE,
            wrap_t: glow::CLAMP_TO_EDGE,
            max_mipmap_level: None,
        }
    }
}

/// Pixel storage format for offscreen FBO color attachments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    /// 4-channel unsigned normalized RGBA (`GL_RGBA8`).
    Rgba8,
    /// Single-channel unsigned normalized red (`GL_R8`). Color-renderable and
    /// linearly filterable in OpenGL 3.3 Core, macOS OpenGL 4.1 Core,
    /// OpenGL ES 3.0+, and ANGLE D3D11.
    R8,
    /// 4-channel 16-bit half-float RGBA (`GL_RGBA16F`) for linear HDR
    /// accumulation passes.
    Rgba16f,
    /// Packed 3-channel unsigned float RGB (`GL_R11F_G11F_B10F`) at 4 bytes/px.
    /// Useful for non-negative color intermediate targets when renderable.
    R11g11b10f,
}

impl TextureFormat {
    pub const fn gl_params(self) -> (i32, u32, u32) {
        match self {
            Self::Rgba8 => (glow::RGBA8 as i32, glow::RGBA, glow::UNSIGNED_BYTE),
            Self::R8 => (glow::R8 as i32, glow::RED, glow::UNSIGNED_BYTE),
            Self::Rgba16f => (glow::RGBA16F as i32, glow::RGBA, glow::HALF_FLOAT),
            Self::R11g11b10f => (
                glow::R11F_G11F_B10F as i32,
                glow::RGB,
                glow::UNSIGNED_INT_10F_11F_11F_REV,
            ),
        }
    }
}

/// Returns `true` when `glInvalidateFramebuffer` is guaranteed to be supported
/// by the given GL / GLES version (OpenGL ES 3.0+ or Desktop OpenGL 4.3+).
///
/// Explicitly returns `false` on macOS OpenGL 4.1 Core and Desktop OpenGL
/// 3.3–4.2 where `glInvalidateFramebuffer` may be unsupported or null.
pub const fn supports_invalidate_framebuffer_version(
    is_embedded: bool,
    major: u32,
    minor: u32,
) -> bool {
    if is_embedded {
        major >= 3
    } else {
        major > 4 || (major == 4 && minor >= 3)
    }
}

/// Returns `true` when the active GL / GLES context supports
/// `glInvalidateFramebuffer`.
pub fn supports_invalidate_framebuffer(gl: &glow::Context) -> bool {
    let v = gl.version();
    supports_invalidate_framebuffer_version(v.is_embedded, v.major, v.minor)
}

const COLOR_ATTACHMENTS_1: [u32; 1] = [glow::COLOR_ATTACHMENT0];
const COLOR_ATTACHMENTS_2: [u32; 2] = [glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1];
const DEPTH_ATTACHMENT_1: [u32; 1] = [glow::DEPTH_ATTACHMENT];

/// Invalidate `count` color attachments (`1` or `2`) on the currently bound
/// `GL_FRAMEBUFFER` if supported by the active GL / GLES context.
///
/// On tile-based GPUs (Mali, Adreno, Apple, Panfrost), calling this on
/// transient intermediate FBOs right before rendering avoids tile loads from
/// DRAM, and calling it after the final consumer pass avoids tile stores back
/// to DRAM.
///
/// # Safety
/// Must be called with a valid, current OpenGL / OpenGL ES context and a
/// non-default offscreen FBO bound to `GL_FRAMEBUFFER`.
pub unsafe fn invalidate_color_attachments(gl: &glow::Context, count: usize) {
    if !supports_invalidate_framebuffer(gl) {
        return;
    }
    let attachments: &[u32] = match count {
        1 => &COLOR_ATTACHMENTS_1,
        2 => &COLOR_ATTACHMENTS_2,
        _ => return,
    };
    unsafe { gl.invalidate_framebuffer(glow::FRAMEBUFFER, attachments) };
}

/// Invalidate `GL_DEPTH_ATTACHMENT` on the currently bound `GL_FRAMEBUFFER` if
/// supported by the active GL / GLES context so tile-based GPUs skip depth
/// tile write-back to DRAM.
///
/// # Safety
/// Must be called with a valid, current OpenGL / OpenGL ES context and a
/// non-default offscreen FBO with a depth attachment bound to `GL_FRAMEBUFFER`.
pub unsafe fn invalidate_depth_attachment(gl: &glow::Context) {
    if !supports_invalidate_framebuffer(gl) {
        return;
    }
    unsafe { gl.invalidate_framebuffer(glow::FRAMEBUFFER, &DEPTH_ATTACHMENT_1) };
}

/// Allocate a 2D color attachment texture with the requested format and
/// sampling parameters.
unsafe fn create_texture(
    gl: &glow::Context,
    width: u32,
    height: u32,
    format: TextureFormat,
    sampling: TextureSampling,
) -> Result<Texture> {
    let (internal_format, pixel_format, pixel_type) = format.gl_params();
    let texture = unsafe { gl.create_texture() }
        .map_err(|e| anyhow::anyhow!("glCreateTexture failed: {e}"))?;
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
            internal_format,
            width as i32,
            height as i32,
            0,
            pixel_format,
            pixel_type,
            PixelUnpackData::Slice(None),
        );
    }
    Ok(texture)
}

/// Single offscreen framebuffer + color texture attachment (`RGBA8` or `R8`).
pub struct RenderTarget {
    pub fbo: Framebuffer,
    pub texture: Texture,
    pub width: u32,
    pub height: u32,
    pub format: TextureFormat,
    pub sampling: TextureSampling,
}

impl RenderTarget {
    /// Allocate an `RGBA8` texture and attach it to a new FBO.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create(
        gl: &glow::Context,
        width: u32,
        height: u32,
        sampling: TextureSampling,
    ) -> Result<Self> {
        unsafe { Self::create_with_format(gl, width, height, TextureFormat::Rgba8, sampling) }
    }

    /// Allocate a texture with `format` and attach it to a new FBO.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create_with_format(
        gl: &glow::Context,
        width: u32,
        height: u32,
        format: TextureFormat,
        sampling: TextureSampling,
    ) -> Result<Self> {
        let texture = unsafe { create_texture(gl, width, height, format, sampling) }?;

        let fbo = match unsafe { gl.create_framebuffer() } {
            Ok(fbo) => fbo,
            Err(e) => {
                unsafe { gl.delete_texture(texture) };
                bail!("glCreateFramebuffer failed: {e}");
            }
        };
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(texture);
                bail!("Incomplete FBO ({width}x{height}, {format:?}): status=0x{status:x}");
            }
        }

        Ok(Self {
            fbo,
            texture,
            width,
            height,
            format,
            sampling,
        })
    }

    /// Clear this render target to transparent black `(0, 0, 0, 0)`, lazily
    /// preserving and restoring the caller's `GL_COLOR_CLEAR_VALUE`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn clear_transparent(&self, gl: &glow::Context) {
        let mut prev_clear = [0.0_f32; 4];
        unsafe {
            gl.get_parameter_f32_slice(glow::COLOR_CLEAR_VALUE, &mut prev_clear);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.width as i32, self.height as i32);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.clear_color(prev_clear[0], prev_clear[1], prev_clear[2], prev_clear[3]);
        }
    }

    /// Release the underlying framebuffer and texture.
    ///
    /// # Safety
    /// Must be called with the owning OpenGL / OpenGL ES context current.
    pub unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.texture);
        }
    }
}

/// Pair of persistent `RenderTarget`s (`prev` / `curr`) for temporal feedback
/// passes such as CRT Wall's phosphor scope buffer and Neon Street's trails.
pub struct PingPongTarget {
    prev: RenderTarget,
    curr: RenderTarget,
    dirty: bool,
}

impl PingPongTarget {
    /// Allocate both `prev` and `curr` `RGBA8` buffers and clear them to `(0, 0, 0, 0)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create(
        gl: &glow::Context,
        width: u32,
        height: u32,
        sampling: TextureSampling,
    ) -> Result<Self> {
        unsafe { Self::create_with_format(gl, width, height, TextureFormat::Rgba8, sampling) }
    }

    /// Allocate both `prev` and `curr` buffers with `format` and clear them to `(0, 0, 0, 0)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create_with_format(
        gl: &glow::Context,
        width: u32,
        height: u32,
        format: TextureFormat,
        sampling: TextureSampling,
    ) -> Result<Self> {
        let prev =
            unsafe { RenderTarget::create_with_format(gl, width, height, format, sampling) }?;
        let curr = match unsafe {
            RenderTarget::create_with_format(gl, width, height, format, sampling)
        } {
            Ok(target) => target,
            Err(err) => {
                unsafe { prev.destroy(gl) };
                return Err(err);
            }
        };
        let mut target = Self {
            prev,
            curr,
            dirty: false,
        };
        unsafe { target.clear(gl) };
        Ok(target)
    }

    pub fn width(&self) -> u32 {
        self.curr.width
    }

    pub fn height(&self) -> u32 {
        self.curr.height
    }

    pub fn format(&self) -> TextureFormat {
        self.curr.format
    }

    pub fn sampling(&self) -> TextureSampling {
        self.curr.sampling
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Texture holding the previous frame's output (bound as `uPrev...`).
    pub fn prev_texture(&self) -> Texture {
        self.prev.texture
    }

    /// Framebuffer to render the current frame's pass into.
    pub fn curr_fbo(&self) -> Framebuffer {
        self.curr.fbo
    }

    /// Texture holding the current frame's newly rendered output.
    pub fn curr_texture(&self) -> Texture {
        self.curr.texture
    }

    /// Swap `prev` and `curr` after the frame finishes reading `curr`.
    pub fn swap(&mut self) {
        std::mem::swap(&mut self.prev, &mut self.curr);
    }

    /// Clear both `prev` and `curr` to transparent black `(0, 0, 0, 0)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn clear(&mut self, gl: &glow::Context) {
        unsafe {
            self.prev.clear_transparent(gl);
            self.curr.clear_transparent(gl);
        }
        self.dirty = false;
    }

    /// Release both underlying targets.
    ///
    /// # Safety
    /// Must be called with the owning OpenGL / OpenGL ES context current.
    pub unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            self.prev.destroy(gl);
            self.curr.destroy(gl);
        }
    }
}

/// Dual-attachment (MRT) offscreen framebuffer (`COLOR_ATTACHMENT0` +
/// `COLOR_ATTACHMENT1`). Uses universally color-renderable `RGBA8` / `R8`
/// attachments so it works identically on GL 3.3, macOS GL 4.1 Core, GLES 3.0+,
/// ANGLE D3D11, Panfrost, Mali, and Apple GL without extensions.
pub struct MrtRenderTarget {
    pub fbo: Framebuffer,
    pub texture0: Texture,
    pub texture1: Texture,
    pub width: u32,
    pub height: u32,
    pub format0: TextureFormat,
    pub format1: TextureFormat,
    pub sampling0: TextureSampling,
    pub sampling1: TextureSampling,
}

impl MrtRenderTarget {
    /// Allocate two `RGBA8` textures and attach them to `COLOR_ATTACHMENT0`
    /// and `COLOR_ATTACHMENT1` of a new FBO with both draw buffers enabled.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create(
        gl: &glow::Context,
        width: u32,
        height: u32,
        sampling0: TextureSampling,
        sampling1: TextureSampling,
    ) -> Result<Self> {
        unsafe {
            Self::create_with_formats(
                gl,
                width,
                height,
                TextureFormat::Rgba8,
                sampling0,
                TextureFormat::Rgba8,
                sampling1,
            )
        }
    }

    /// Allocate two textures with per-attachment formats and sampling, and
    /// attach them to `COLOR_ATTACHMENT0` and `COLOR_ATTACHMENT1` of a new FBO
    /// with both draw buffers enabled once at creation time.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn create_with_formats(
        gl: &glow::Context,
        width: u32,
        height: u32,
        format0: TextureFormat,
        sampling0: TextureSampling,
        format1: TextureFormat,
        sampling1: TextureSampling,
    ) -> Result<Self> {
        let texture0 = unsafe { create_texture(gl, width, height, format0, sampling0) }?;
        let texture1 = match unsafe { create_texture(gl, width, height, format1, sampling1) } {
            Ok(tex) => tex,
            Err(err) => {
                unsafe { gl.delete_texture(texture0) };
                return Err(err);
            }
        };

        let fbo = match unsafe { gl.create_framebuffer() } {
            Ok(fbo) => fbo,
            Err(e) => {
                unsafe {
                    gl.delete_texture(texture0);
                    gl.delete_texture(texture1);
                }
                bail!("glCreateFramebuffer (MRT) failed: {e}");
            }
        };

        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture0),
                0,
            );
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT1,
                glow::TEXTURE_2D,
                Some(texture1),
                0,
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(texture0);
                gl.delete_texture(texture1);
                bail!(
                    "Incomplete MRT FBO ({width}x{height}, {format0:?}/{format1:?}): status=0x{status:x}"
                );
            }
        }

        Ok(Self {
            fbo,
            texture0,
            texture1,
            width,
            height,
            format0,
            format1,
            sampling0,
            sampling1,
        })
    }

    /// Release the underlying framebuffer and both color attachment textures.
    ///
    /// # Safety
    /// Must be called with the owning OpenGL / OpenGL ES context current.
    pub unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.texture0);
            gl.delete_texture(self.texture1);
        }
    }
}

/// Offscreen framebuffer with an `RGBA8` color attachment (`COLOR_ATTACHMENT0`)
/// and a `DEPTH_COMPONENT24` depth attachment (`DEPTH_ATTACHMENT`) for 3D
/// geometry passes.
pub struct DepthSceneTarget {
    pub fbo: Framebuffer,
    pub color_texture: Texture,
    pub depth_texture: Texture,
    pub width: u32,
    pub height: u32,
    pub format: TextureFormat,
}

impl DepthSceneTarget {
    /// Allocate an `RGBA8` color texture (`LINEAR`, `CLAMP_TO_EDGE`) and a
    /// `DEPTH_COMPONENT24` depth texture (`NEAREST`, `CLAMP_TO_EDGE`), attach
    /// them to `COLOR_ATTACHMENT0` and `DEPTH_ATTACHMENT` of a new FBO, and
    /// verify `FRAMEBUFFER_COMPLETE`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create(gl: &glow::Context, width: u32, height: u32) -> Result<Self> {
        unsafe { Self::create_with_format(gl, width, height, TextureFormat::Rgba8) }
    }

    /// Allocate a color texture with `format` (`LINEAR`, `CLAMP_TO_EDGE`) and
    /// a `DEPTH_COMPONENT24` depth texture (`NEAREST`, `CLAMP_TO_EDGE`), attach
    /// them to `COLOR_ATTACHMENT0` and `DEPTH_ATTACHMENT` of a new FBO, and
    /// verify `FRAMEBUFFER_COMPLETE`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create_with_format(
        gl: &glow::Context,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Self> {
        let color_texture =
            unsafe { create_texture(gl, width, height, format, TextureSampling::linear_clamp()) }?;

        let depth_texture = match unsafe { gl.create_texture() } {
            Ok(tex) => tex,
            Err(e) => {
                unsafe { gl.delete_texture(color_texture) };
                bail!("glCreateTexture (depth) failed: {e}");
            }
        };

        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(depth_texture));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::DEPTH_COMPONENT24 as i32,
                width as i32,
                height as i32,
                0,
                glow::DEPTH_COMPONENT,
                glow::UNSIGNED_INT,
                PixelUnpackData::Slice(None),
            );
        }

        let fbo = match unsafe { gl.create_framebuffer() } {
            Ok(fbo) => fbo,
            Err(e) => {
                unsafe {
                    gl.delete_texture(color_texture);
                    gl.delete_texture(depth_texture);
                }
                bail!("glCreateFramebuffer (depth scene) failed: {e}");
            }
        };

        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(color_texture),
                0,
            );
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::DEPTH_ATTACHMENT,
                glow::TEXTURE_2D,
                Some(depth_texture),
                0,
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(color_texture);
                gl.delete_texture(depth_texture);
                bail!("Incomplete depth scene FBO ({width}x{height}): status=0x{status:x}");
            }
        }

        Ok(Self {
            fbo,
            color_texture,
            depth_texture,
            width,
            height,
            format,
        })
    }

    /// Release the underlying framebuffer, color texture, and depth texture.
    ///
    /// # Safety
    /// Must be called with the owning OpenGL / OpenGL ES context current.
    pub unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.color_texture);
            gl.delete_texture(self.depth_texture);
        }
    }
}

/// Offscreen framebuffer with an `RGBA8` HDR color attachment
/// (`COLOR_ATTACHMENT0`), an `R8` log-depth attachment (`COLOR_ATTACHMENT1`),
/// and a `DEPTH_COMPONENT24` depth attachment (`DEPTH_ATTACHMENT`) for 3D
/// hardware-rasterized scenes that also emit log-depth for post-process ink.
pub struct DepthMrtSceneTarget {
    pub fbo: Framebuffer,
    pub color_texture: Texture,
    pub aux_texture: Texture,
    pub depth_texture: Texture,
    pub width: u32,
    pub height: u32,
    pub color_format: TextureFormat,
    pub aux_format: TextureFormat,
}

impl DepthMrtSceneTarget {
    /// Allocate an `RGBA8` color texture (`LINEAR`, `CLAMP_TO_EDGE`), an `R8`
    /// log-depth texture (`LINEAR`, `CLAMP_TO_EDGE`), and a `DEPTH_COMPONENT24`
    /// depth texture (`NEAREST`, `CLAMP_TO_EDGE`), attach them to a new FBO,
    /// enable both color draw buffers, and verify `FRAMEBUFFER_COMPLETE`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create(gl: &glow::Context, width: u32, height: u32) -> Result<Self> {
        unsafe {
            Self::create_with_formats(gl, width, height, TextureFormat::Rgba8, TextureFormat::R8)
        }
    }

    /// Allocate a 2-attachment MRT scene target with explicit per-attachment
    /// formats (`LINEAR`, `CLAMP_TO_EDGE`) and a `DEPTH_COMPONENT24` depth
    /// texture (`NEAREST`, `CLAMP_TO_EDGE`).
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create_with_formats(
        gl: &glow::Context,
        width: u32,
        height: u32,
        color_format: TextureFormat,
        aux_format: TextureFormat,
    ) -> Result<Self> {
        let color_texture = unsafe {
            create_texture(
                gl,
                width,
                height,
                color_format,
                TextureSampling::linear_clamp(),
            )
        }?;

        let aux_texture = match unsafe {
            create_texture(
                gl,
                width,
                height,
                aux_format,
                TextureSampling::linear_clamp(),
            )
        } {
            Ok(tex) => tex,
            Err(err) => {
                unsafe { gl.delete_texture(color_texture) };
                return Err(err);
            }
        };

        let depth_texture = match unsafe { gl.create_texture() } {
            Ok(tex) => tex,
            Err(e) => {
                unsafe {
                    gl.delete_texture(color_texture);
                    gl.delete_texture(aux_texture);
                }
                bail!("glCreateTexture (depth MRT) failed: {e}");
            }
        };

        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(depth_texture));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::DEPTH_COMPONENT24 as i32,
                width as i32,
                height as i32,
                0,
                glow::DEPTH_COMPONENT,
                glow::UNSIGNED_INT,
                PixelUnpackData::Slice(None),
            );
        }

        let fbo = match unsafe { gl.create_framebuffer() } {
            Ok(fbo) => fbo,
            Err(e) => {
                unsafe {
                    gl.delete_texture(color_texture);
                    gl.delete_texture(aux_texture);
                    gl.delete_texture(depth_texture);
                }
                bail!("glCreateFramebuffer (depth MRT scene) failed: {e}");
            }
        };

        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(color_texture),
                0,
            );
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT1,
                glow::TEXTURE_2D,
                Some(aux_texture),
                0,
            );
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::DEPTH_ATTACHMENT,
                glow::TEXTURE_2D,
                Some(depth_texture),
                0,
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(color_texture);
                gl.delete_texture(aux_texture);
                gl.delete_texture(depth_texture);
                bail!("Incomplete depth MRT scene FBO ({width}x{height}): status=0x{status:x}");
            }
        }

        Ok(Self {
            fbo,
            color_texture,
            aux_texture,
            depth_texture,
            width,
            height,
            color_format,
            aux_format,
        })
    }

    /// Release the underlying framebuffer, color, aux, and depth textures.
    ///
    /// # Safety
    /// Must be called with the owning OpenGL / OpenGL ES context current.
    pub unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.color_texture);
            gl.delete_texture(self.aux_texture);
            gl.delete_texture(self.depth_texture);
        }
    }
}

/// Offscreen framebuffer with only a `DEPTH_COMPONENT24` depth texture
/// (`DEPTH_ATTACHMENT`, `draw_buffers = [NONE]`) for hardware shadow maps.
pub struct DepthOnlyTarget {
    pub fbo: Framebuffer,
    pub depth_texture: Texture,
    pub width: u32,
    pub height: u32,
}

impl DepthOnlyTarget {
    /// Allocate a `DEPTH_COMPONENT24` depth texture (`NEAREST`, `CLAMP_TO_EDGE`),
    /// attach it to `DEPTH_ATTACHMENT` of a new FBO with no color draw buffers,
    /// and verify `FRAMEBUFFER_COMPLETE`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create(gl: &glow::Context, width: u32, height: u32) -> Result<Self> {
        let depth_texture = unsafe { gl.create_texture() }
            .map_err(|e| anyhow::anyhow!("glCreateTexture (depth only) failed: {e}"))?;

        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(depth_texture));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::DEPTH_COMPONENT24 as i32,
                width as i32,
                height as i32,
                0,
                glow::DEPTH_COMPONENT,
                glow::UNSIGNED_INT,
                PixelUnpackData::Slice(None),
            );
        }

        let fbo = match unsafe { gl.create_framebuffer() } {
            Ok(fbo) => fbo,
            Err(e) => {
                unsafe { gl.delete_texture(depth_texture) };
                bail!("glCreateFramebuffer (depth only) failed: {e}");
            }
        };

        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::DEPTH_ATTACHMENT,
                glow::TEXTURE_2D,
                Some(depth_texture),
                0,
            );
            gl.draw_buffers(&[glow::NONE]);
            gl.read_buffer(glow::NONE);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(depth_texture);
                bail!("Depth-only FBO incomplete ({width}x{height}): status=0x{status:x}");
            }
        }

        Ok(Self {
            fbo,
            depth_texture,
            width,
            height,
        })
    }

    /// Release the framebuffer and depth texture.
    ///
    /// # Safety
    /// Must be called with the owning OpenGL / OpenGL ES context current.
    pub unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.depth_texture);
        }
    }
}

/// Shared pool of named single-frame, MRT, depth-scene, depth-MRT, depth-only, and persistent ping-pong offscreen FBOs.
#[derive(Default)]
pub struct FboPool {
    targets: HashMap<String, RenderTarget>,
    mrt_targets: HashMap<String, MrtRenderTarget>,
    depth_targets: HashMap<String, DepthSceneTarget>,
    depth_mrt_targets: HashMap<String, DepthMrtSceneTarget>,
    depth_only_targets: HashMap<String, DepthOnlyTarget>,
    ping_pong: HashMap<String, PingPongTarget>,
}

impl FboPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ensure a single-frame offscreen FBO exists at `width x height` with
    /// `format` and `sampling`, recreating it if dimensions, format, or
    /// sampling parameters changed.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_target_with_format(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        format: TextureFormat,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture)> {
        if let Some(existing) = self.targets.get(key)
            && existing.width == width
            && existing.height == height
            && existing.format == format
            && existing.sampling == sampling
        {
            return Ok((existing.fbo, existing.texture));
        }
        if let Some(old) = self.targets.remove(key) {
            unsafe { old.destroy(gl) };
        }
        let target =
            unsafe { RenderTarget::create_with_format(gl, width, height, format, sampling) }?;
        let pair = (target.fbo, target.texture);
        self.targets.insert(key.to_string(), target);
        Ok(pair)
    }

    /// Ensure a single-frame `RGBA8` offscreen FBO exists at `width x height`
    /// with `sampling`, recreating it if dimensions or sampling parameters changed.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_target_with_sampling(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture)> {
        unsafe {
            self.ensure_target_with_format(gl, key, width, height, TextureFormat::Rgba8, sampling)
        }
    }

    /// Ensure a single-frame `RGBA8` offscreen FBO exists with `LINEAR` + `CLAMP_TO_EDGE`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_target(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
    ) -> Result<(Framebuffer, Texture)> {
        unsafe {
            self.ensure_target_with_format(
                gl,
                key,
                width,
                height,
                TextureFormat::Rgba8,
                TextureSampling::linear_clamp(),
            )
        }
    }

    /// Ensure a 2-attachment MRT offscreen FBO exists at `width x height` with
    /// per-attachment formats and sampling parameters, recreating it if
    /// dimensions, formats, or sampling changed. Returns `(fbo, texture0, texture1)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn ensure_mrt_target_with_formats(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        format0: TextureFormat,
        sampling0: TextureSampling,
        format1: TextureFormat,
        sampling1: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        if let Some(existing) = self.mrt_targets.get(key)
            && existing.width == width
            && existing.height == height
            && existing.format0 == format0
            && existing.format1 == format1
            && existing.sampling0 == sampling0
            && existing.sampling1 == sampling1
        {
            return Ok((existing.fbo, existing.texture0, existing.texture1));
        }
        if let Some(old) = self.mrt_targets.remove(key) {
            unsafe { old.destroy(gl) };
        }
        let target = unsafe {
            MrtRenderTarget::create_with_formats(
                gl, width, height, format0, sampling0, format1, sampling1,
            )
        }?;
        let triple = (target.fbo, target.texture0, target.texture1);
        self.mrt_targets.insert(key.to_string(), target);
        Ok(triple)
    }

    /// Ensure a 2-attachment `RGBA8` MRT offscreen FBO exists at `width x height`
    /// with per-attachment sampling parameters.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_mrt_target(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        sampling0: TextureSampling,
        sampling1: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        unsafe {
            self.ensure_mrt_target_with_formats(
                gl,
                key,
                width,
                height,
                TextureFormat::Rgba8,
                sampling0,
                TextureFormat::Rgba8,
                sampling1,
            )
        }
    }

    /// Ensure a persistent ping-pong pair exists at `width x height` with
    /// `format` and `sampling`, clearing both buffers to `(0, 0, 0, 0)` on
    /// initial creation, resize, or when previously marked dirty.
    /// Returns `(curr_fbo, curr_texture, prev_texture, cleared)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_ping_pong_with_format(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        format: TextureFormat,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture, bool)> {
        let needs_create = match self.ping_pong.get(key) {
            Some(existing) => {
                existing.width() != width
                    || existing.height() != height
                    || existing.format() != format
                    || existing.sampling() != sampling
            }
            None => true,
        };
        let mut cleared = false;
        if needs_create {
            if let Some(old) = self.ping_pong.remove(key) {
                unsafe { old.destroy(gl) };
            }
            let created =
                unsafe { PingPongTarget::create_with_format(gl, width, height, format, sampling) }?;
            self.ping_pong.insert(key.to_string(), created);
            cleared = true;
        } else if let Some(existing) = self.ping_pong.get_mut(key)
            && existing.is_dirty()
        {
            unsafe { existing.clear(gl) };
            cleared = true;
        }
        let pp = self.ping_pong.get(key).expect("ping-pong target inserted");
        Ok((pp.curr_fbo(), pp.curr_texture(), pp.prev_texture(), cleared))
    }

    /// Ensure a persistent `RGBA8` ping-pong pair exists at `width x height`
    /// with `sampling`. Returns `(curr_fbo, curr_texture, prev_texture, cleared)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_ping_pong(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture, bool)> {
        unsafe {
            self.ensure_ping_pong_with_format(
                gl,
                key,
                width,
                height,
                TextureFormat::Rgba8,
                sampling,
            )
        }
    }

    /// Mark a named persistent ping-pong buffer as dirty so it is cleared to
    /// `(0, 0, 0, 0)` before its next use.
    pub fn mark_ping_pong_dirty(&mut self, key: &str) {
        if let Some(pp) = self.ping_pong.get_mut(key) {
            pp.mark_dirty();
        }
    }

    /// Swap `prev` and `curr` for a named persistent ping-pong buffer.
    pub fn swap_ping_pong(&mut self, key: &str) {
        if let Some(pp) = self.ping_pong.get_mut(key) {
            pp.swap();
        }
    }

    /// Clear all allocated persistent ping-pong buffers to `(0, 0, 0, 0)`
    /// (called on scene switch so stale trails never bleed across scenes).
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn clear_all_ping_pong(&mut self, gl: &glow::Context) {
        for pp in self.ping_pong.values_mut() {
            unsafe { pp.clear(gl) };
        }
    }

    /// Ensure an `RGBA8` + `DEPTH_COMPONENT24` depth-buffered scene FBO
    /// exists at `width x height`, recreating it if dimensions changed.
    /// Returns `(fbo, color_tex, depth_tex)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_depth_scene_target(
        &mut self,
        gl: &glow::Context,
        name: &str,
        width: u32,
        height: u32,
    ) -> Result<(glow::Framebuffer, glow::Texture, glow::Texture)> {
        unsafe {
            self.ensure_depth_scene_target_with_format(
                gl,
                name,
                width,
                height,
                TextureFormat::Rgba8,
            )
        }
    }

    /// Ensure a `format` + `DEPTH_COMPONENT24` depth-buffered scene FBO exists
    /// at `width x height`, recreating it if dimensions or format changed.
    /// Returns `(fbo, color_tex, depth_tex)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_depth_scene_target_with_format(
        &mut self,
        gl: &glow::Context,
        name: &str,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<(glow::Framebuffer, glow::Texture, glow::Texture)> {
        if let Some(existing) = self.depth_targets.get(name)
            && existing.width == width
            && existing.height == height
            && existing.format == format
        {
            return Ok((existing.fbo, existing.color_texture, existing.depth_texture));
        }
        if let Some(old) = self.depth_targets.remove(name) {
            unsafe { old.destroy(gl) };
        }
        let target = unsafe { DepthSceneTarget::create_with_format(gl, width, height, format) }?;
        let triple = (target.fbo, target.color_texture, target.depth_texture);
        self.depth_targets.insert(name.to_string(), target);
        Ok(triple)
    }

    /// Ensure an `RGBA8` + `R8` log-depth + `DEPTH_COMPONENT24` depth-buffered
    /// MRT scene FBO exists at `width x height`, recreating it if dimensions
    /// changed. Returns `(fbo, color_tex, aux_tex, depth_tex)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_depth_mrt_scene_target(
        &mut self,
        gl: &glow::Context,
        name: &str,
        width: u32,
        height: u32,
    ) -> Result<(
        glow::Framebuffer,
        glow::Texture,
        glow::Texture,
        glow::Texture,
    )> {
        unsafe {
            self.ensure_depth_mrt_scene_target_with_formats(
                gl,
                name,
                width,
                height,
                TextureFormat::Rgba8,
                TextureFormat::R8,
            )
        }
    }

    /// Ensure a 2-attachment MRT + `DEPTH_COMPONENT24` scene FBO exists at
    /// `width x height` with explicit per-attachment formats.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_depth_mrt_scene_target_with_formats(
        &mut self,
        gl: &glow::Context,
        name: &str,
        width: u32,
        height: u32,
        color_format: TextureFormat,
        aux_format: TextureFormat,
    ) -> Result<(
        glow::Framebuffer,
        glow::Texture,
        glow::Texture,
        glow::Texture,
    )> {
        if let Some(existing) = self.depth_mrt_targets.get(name)
            && existing.width == width
            && existing.height == height
            && existing.color_format == color_format
            && existing.aux_format == aux_format
        {
            return Ok((
                existing.fbo,
                existing.color_texture,
                existing.aux_texture,
                existing.depth_texture,
            ));
        }
        if let Some(old) = self.depth_mrt_targets.remove(name) {
            unsafe { old.destroy(gl) };
        }
        let target = unsafe {
            DepthMrtSceneTarget::create_with_formats(gl, width, height, color_format, aux_format)
        }?;
        let quad = (
            target.fbo,
            target.color_texture,
            target.aux_texture,
            target.depth_texture,
        );
        self.depth_mrt_targets.insert(name.to_string(), target);
        Ok(quad)
    }

    /// Ensure a `DEPTH_COMPONENT24` depth-only FBO (e.g. shadow map) exists at
    /// `width x height`, recreating it if dimensions changed.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn ensure_depth_only_target(
        &mut self,
        gl: &glow::Context,
        name: &str,
        width: u32,
        height: u32,
    ) -> Result<(glow::Framebuffer, glow::Texture)> {
        if let Some(existing) = self.depth_only_targets.get(name)
            && existing.width == width
            && existing.height == height
        {
            return Ok((existing.fbo, existing.depth_texture));
        }
        if let Some(old) = self.depth_only_targets.remove(name) {
            unsafe { old.destroy(gl) };
        }
        let target = unsafe { DepthOnlyTarget::create(gl, width, height) }?;
        let pair = (target.fbo, target.depth_texture);
        self.depth_only_targets.insert(name.to_string(), target);
        Ok(pair)
    }

    /// Destroy every single-frame, MRT, depth-scene, depth-MRT, depth-only, and ping-pong target in the pool.
    ///
    /// # Safety
    /// Must be called with the owning OpenGL / OpenGL ES context current.
    pub unsafe fn destroy_all(&mut self, gl: &glow::Context) {
        for target in self.targets.values() {
            unsafe { target.destroy(gl) };
        }
        self.targets.clear();
        for target in self.mrt_targets.values() {
            unsafe { target.destroy(gl) };
        }
        self.mrt_targets.clear();
        for target in self.depth_targets.values() {
            unsafe { target.destroy(gl) };
        }
        self.depth_targets.clear();
        for target in self.depth_mrt_targets.values() {
            unsafe { target.destroy(gl) };
        }
        self.depth_mrt_targets.clear();
        for target in self.depth_only_targets.values() {
            unsafe { target.destroy(gl) };
        }
        self.depth_only_targets.clear();
        for pp in self.ping_pong.values() {
            unsafe { pp.destroy(gl) };
        }
        self.ping_pong.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalidate_framebuffer_support_excludes_macos_gl41_and_allows_gles3_and_gl43() {
        assert!(!supports_invalidate_framebuffer_version(true, 2, 0));
        assert!(supports_invalidate_framebuffer_version(true, 3, 0));
        assert!(supports_invalidate_framebuffer_version(true, 3, 2));

        assert!(!supports_invalidate_framebuffer_version(false, 3, 3));
        assert!(!supports_invalidate_framebuffer_version(false, 4, 1));
        assert!(!supports_invalidate_framebuffer_version(false, 4, 2));
        assert!(supports_invalidate_framebuffer_version(false, 4, 3));
        assert!(supports_invalidate_framebuffer_version(false, 4, 6));
    }

    #[test]
    fn texture_format_gl_params_match_expected_enums() {
        assert_eq!(
            TextureFormat::Rgba8.gl_params(),
            (glow::RGBA8 as i32, glow::RGBA, glow::UNSIGNED_BYTE)
        );
        assert_eq!(
            TextureFormat::R8.gl_params(),
            (glow::R8 as i32, glow::RED, glow::UNSIGNED_BYTE)
        );
        assert_eq!(
            TextureFormat::Rgba16f.gl_params(),
            (glow::RGBA16F as i32, glow::RGBA, glow::HALF_FLOAT)
        );
        assert_eq!(
            TextureFormat::R11g11b10f.gl_params(),
            (
                glow::R11F_G11F_B10F as i32,
                glow::RGB,
                glow::UNSIGNED_INT_10F_11F_11F_REV,
            )
        );
    }
}
