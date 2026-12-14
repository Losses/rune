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
}

impl TextureSampling {
    pub const fn linear_clamp() -> Self {
        Self {
            min_filter: glow::LINEAR,
            mag_filter: glow::LINEAR,
            wrap_s: glow::CLAMP_TO_EDGE,
            wrap_t: glow::CLAMP_TO_EDGE,
        }
    }

    pub const fn linear_repeat() -> Self {
        Self {
            min_filter: glow::LINEAR,
            mag_filter: glow::LINEAR,
            wrap_s: glow::REPEAT,
            wrap_t: glow::REPEAT,
        }
    }

    pub const fn nearest_clamp() -> Self {
        Self {
            min_filter: glow::NEAREST,
            mag_filter: glow::NEAREST,
            wrap_s: glow::CLAMP_TO_EDGE,
            wrap_t: glow::CLAMP_TO_EDGE,
        }
    }
}

/// Allocate an `RGBA8` texture with the requested sampling parameters.
unsafe fn create_rgba8_texture(
    gl: &glow::Context,
    width: u32,
    height: u32,
    sampling: TextureSampling,
) -> Result<Texture> {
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
            glow::RGBA8 as i32,
            width as i32,
            height as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelUnpackData::Slice(None),
        );
    }
    Ok(texture)
}

/// Single offscreen RGBA8 framebuffer + color texture attachment.
pub struct RenderTarget {
    pub fbo: Framebuffer,
    pub texture: Texture,
    pub width: u32,
    pub height: u32,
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
        let texture = unsafe { create_rgba8_texture(gl, width, height, sampling) }?;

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
                bail!("Incomplete FBO ({width}x{height}): status=0x{status:x}");
            }
        }

        Ok(Self {
            fbo,
            texture,
            width,
            height,
            sampling,
        })
    }

    /// Clear this render target to transparent black `(0, 0, 0, 0)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn clear_transparent(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.width as i32, self.height as i32);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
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
}

impl PingPongTarget {
    /// Allocate both `prev` and `curr` buffers and clear them to `(0, 0, 0, 0)`.
    ///
    /// # Safety
    /// Must be called with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn create(
        gl: &glow::Context,
        width: u32,
        height: u32,
        sampling: TextureSampling,
    ) -> Result<Self> {
        let prev = unsafe { RenderTarget::create(gl, width, height, sampling) }?;
        let curr = match unsafe { RenderTarget::create(gl, width, height, sampling) } {
            Ok(target) => target,
            Err(err) => {
                unsafe { prev.destroy(gl) };
                return Err(err);
            }
        };
        let target = Self { prev, curr };
        unsafe { target.clear(gl) };
        Ok(target)
    }

    pub fn width(&self) -> u32 {
        self.curr.width
    }

    pub fn height(&self) -> u32 {
        self.curr.height
    }

    pub fn sampling(&self) -> TextureSampling {
        self.curr.sampling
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
    pub unsafe fn clear(&self, gl: &glow::Context) {
        unsafe {
            self.prev.clear_transparent(gl);
            self.curr.clear_transparent(gl);
        }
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

/// Dual-attachment (MRT) offscreen RGBA8 framebuffer (`COLOR_ATTACHMENT0` +
/// `COLOR_ATTACHMENT1`). Uses universally color-renderable `RGBA8` attachments
/// so it works identically on GL 3.3, GLES 3.0+, ANGLE D3D11, Panfrost, Mali,
/// and Apple GL without extensions.
pub struct MrtRenderTarget {
    pub fbo: Framebuffer,
    pub texture0: Texture,
    pub texture1: Texture,
    pub width: u32,
    pub height: u32,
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
        let texture0 = unsafe { create_rgba8_texture(gl, width, height, sampling0) }?;
        let texture1 = match unsafe { create_rgba8_texture(gl, width, height, sampling1) } {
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
                bail!("Incomplete MRT FBO ({width}x{height}): status=0x{status:x}");
            }
        }

        Ok(Self {
            fbo,
            texture0,
            texture1,
            width,
            height,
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

/// Shared pool of named single-frame, MRT, and persistent ping-pong offscreen FBOs.
#[derive(Default)]
pub struct FboPool {
    targets: HashMap<String, RenderTarget>,
    mrt_targets: HashMap<String, MrtRenderTarget>,
    ping_pong: HashMap<String, PingPongTarget>,
}

impl FboPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ensure a single-frame offscreen FBO exists at `width x height` with
    /// `sampling`, recreating it if dimensions or sampling parameters changed.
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
        if let Some(existing) = self.targets.get(key)
            && existing.width == width
            && existing.height == height
            && existing.sampling == sampling
        {
            return Ok((existing.fbo, existing.texture));
        }
        if let Some(old) = self.targets.remove(key) {
            unsafe { old.destroy(gl) };
        }
        let target = unsafe { RenderTarget::create(gl, width, height, sampling) }?;
        let pair = (target.fbo, target.texture);
        self.targets.insert(key.to_string(), target);
        Ok(pair)
    }

    /// Ensure a single-frame offscreen FBO exists with `LINEAR` + `CLAMP_TO_EDGE`.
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
            self.ensure_target_with_sampling(
                gl,
                key,
                width,
                height,
                TextureSampling::linear_clamp(),
            )
        }
    }

    /// Ensure a 2-attachment MRT offscreen FBO exists at `width x height` with
    /// per-attachment sampling parameters, recreating it if dimensions or
    /// sampling changed. Returns `(fbo, texture0, texture1)`.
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
        if let Some(existing) = self.mrt_targets.get(key)
            && existing.width == width
            && existing.height == height
            && existing.sampling0 == sampling0
            && existing.sampling1 == sampling1
        {
            return Ok((existing.fbo, existing.texture0, existing.texture1));
        }
        if let Some(old) = self.mrt_targets.remove(key) {
            unsafe { old.destroy(gl) };
        }
        let target = unsafe { MrtRenderTarget::create(gl, width, height, sampling0, sampling1) }?;
        let triple = (target.fbo, target.texture0, target.texture1);
        self.mrt_targets.insert(key.to_string(), target);
        Ok(triple)
    }

    /// Ensure a persistent ping-pong pair exists at `width x height` with
    /// `sampling`, clearing both buffers to `(0, 0, 0, 0)` on initial creation
    /// or resize. Returns `(curr_fbo, curr_texture, prev_texture)`.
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
    ) -> Result<(Framebuffer, Texture, Texture)> {
        let needs_create = match self.ping_pong.get(key) {
            Some(existing) => {
                existing.width() != width
                    || existing.height() != height
                    || existing.sampling() != sampling
            }
            None => true,
        };
        if needs_create {
            if let Some(old) = self.ping_pong.remove(key) {
                unsafe { old.destroy(gl) };
            }
            let created = unsafe { PingPongTarget::create(gl, width, height, sampling) }?;
            self.ping_pong.insert(key.to_string(), created);
        }
        let pp = self.ping_pong.get(key).expect("ping-pong target inserted");
        Ok((pp.curr_fbo(), pp.curr_texture(), pp.prev_texture()))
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
    pub unsafe fn clear_all_ping_pong(&self, gl: &glow::Context) {
        for pp in self.ping_pong.values() {
            unsafe { pp.clear(gl) };
        }
    }

    /// Destroy every single-frame, MRT, and ping-pong target in the pool.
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
        for pp in self.ping_pong.values() {
            unsafe { pp.destroy(gl) };
        }
        self.ping_pong.clear();
    }
}
