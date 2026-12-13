//! Multi-pass OpenGL / OpenGL ES 3.0 renderer for Rune visualizer scenes.
//!
//! Runs directly on Flutter's current GL context (`FlTextureGL::populate`),
//! preserving and restoring all touched GL state via an RAII guard so Skia's
//! command state is never corrupted.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use glow::{
    Buffer, Framebuffer, HasContext, NativeBuffer, NativeFramebuffer, NativeProgram, NativeSampler,
    NativeTexture, NativeVertexArray, PixelUnpackData, Program, Sampler, Texture, VertexArray,
};
use log::{debug, warn};
use visualizer::FrameSnapshot;

use crate::cache::ProgramCache;
use crate::glsl::{
    FallbackShaderProvider, GlslDialect, MemoryShaderProvider, fullscreen_vertex_shader,
    preprocess_fragment_shader,
};
use crate::state::{PackedFrameData, STATE_TEXTURE_WIDTH, latest_snapshot, pack_frame_snapshot};

const VALIDATION_FRAG_SRC: &str = r#"#version 460 core
#include <flutter/runtime_effect.glsl>

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uAccent;

void main() {
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  vec2 p = (uv - 0.5) * vec2(uSize.x / max(uSize.y, 1.0), 1.0);
  float r = length(p);
  float t = uTimeInfo.x;
  float energy = clamp(uAudio.x, 0.0, 2.0);
  float bass = clamp(uAudio.y, 0.0, 2.0);
  float beat = clamp(uBeat.x, 0.0, 1.0);

  vec3 accent = (uAccent.w > 0.5) ? uAccent.rgb : vec3(0.28, 0.62, 0.96);
  vec3 bg = mix(vec3(0.04, 0.05, 0.09), accent * 0.25, clamp(uv.y, 0.0, 1.0));

  float rings = 0.5 + 0.5 * sin(r * (22.0 + bass * 8.0) - t * 3.5);
  float pulse = exp(-abs(r - (0.22 + 0.14 * beat)) * 18.0);
  vec3 col = bg + accent * (rings * (0.18 + 0.32 * energy) + pulse * (0.55 + 0.45 * beat));
  fragColor = vec4(clamp(col, 0.0, 1.0), 1.0);
}
"#;

/// Active scene identifier supported by the native GL renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveScene {
    Validation,
    Growth,
}

impl ActiveScene {
    pub fn parse(id: &str) -> Option<Self> {
        let norm = id.trim().to_ascii_lowercase();
        match norm.as_str() {
            "validation" => Some(Self::Validation),
            "growth" | "builtin:growth" => Some(Self::Growth),
            _ => None,
        }
    }
}

/// RAII guard that captures and restores all GL state touched by a render pass
/// so Flutter/Skia's active GL context state remains completely undisturbed.
struct GlStateGuard<'a> {
    gl: &'a glow::Context,
    draw_fbo: Option<Framebuffer>,
    read_fbo: Option<Framebuffer>,
    viewport: [i32; 4],
    program: Option<Program>,
    vao: Option<VertexArray>,
    active_texture: u32,
    bound_textures: [Option<Texture>; 4],
    bound_samplers: [Option<Sampler>; 4],
    pixel_unpack_buffer: Option<Buffer>,
    unpack_alignment: i32,
    unpack_row_length: i32,
    unpack_skip_pixels: i32,
    unpack_skip_rows: i32,
    color_writemask: [bool; 4],
    blend: bool,
    scissor: bool,
    depth_test: bool,
    cull_face: bool,
}

impl<'a> GlStateGuard<'a> {
    unsafe fn capture(gl: &'a glow::Context) -> Self {
        let draw_fbo_id = unsafe { gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) } as u32;
        let draw_fbo = NonZeroU32::new(draw_fbo_id).map(NativeFramebuffer);

        let read_fbo_id = unsafe { gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING) } as u32;
        let read_fbo = NonZeroU32::new(read_fbo_id).map(NativeFramebuffer);

        let mut viewport = [0_i32; 4];
        unsafe { gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport) };

        let prog_id = unsafe { gl.get_parameter_i32(glow::CURRENT_PROGRAM) } as u32;
        let program = NonZeroU32::new(prog_id).map(NativeProgram);

        let vao_id = unsafe { gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING) } as u32;
        let vao = NonZeroU32::new(vao_id).map(NativeVertexArray);

        let active_texture = unsafe { gl.get_parameter_i32(glow::ACTIVE_TEXTURE) } as u32;

        let mut bound_textures = [None; 4];
        let mut bound_samplers = [None; 4];
        for unit in 0..4_usize {
            unsafe { gl.active_texture(glow::TEXTURE0 + unit as u32) };
            let tex_id = unsafe { gl.get_parameter_i32(glow::TEXTURE_BINDING_2D) } as u32;
            bound_textures[unit] = NonZeroU32::new(tex_id).map(NativeTexture);

            let sampler_id = unsafe { gl.get_parameter_i32(glow::SAMPLER_BINDING) } as u32;
            bound_samplers[unit] = NonZeroU32::new(sampler_id).map(NativeSampler);

            // Clear any Skia sampler object so texture-local filters (such as
            // GL_NEAREST on Float24 uState) are never overridden.
            unsafe { gl.bind_sampler(unit as u32, None) };
        }
        unsafe { gl.active_texture(active_texture) };

        let pbo_id = unsafe { gl.get_parameter_i32(glow::PIXEL_UNPACK_BUFFER_BINDING) } as u32;
        let pixel_unpack_buffer = NonZeroU32::new(pbo_id).map(NativeBuffer);

        let unpack_alignment = unsafe { gl.get_parameter_i32(glow::UNPACK_ALIGNMENT) };
        let unpack_row_length = unsafe { gl.get_parameter_i32(glow::UNPACK_ROW_LENGTH) };
        let unpack_skip_pixels = unsafe { gl.get_parameter_i32(glow::UNPACK_SKIP_PIXELS) };
        let unpack_skip_rows = unsafe { gl.get_parameter_i32(glow::UNPACK_SKIP_ROWS) };

        let mut raw_mask = [1_i32; 4];
        unsafe { gl.get_parameter_i32_slice(glow::COLOR_WRITEMASK, &mut raw_mask) };
        let color_writemask = [
            raw_mask[0] != 0,
            raw_mask[1] != 0,
            raw_mask[2] != 0,
            raw_mask[3] != 0,
        ];

        let blend = unsafe { gl.is_enabled(glow::BLEND) };
        let scissor = unsafe { gl.is_enabled(glow::SCISSOR_TEST) };
        let depth_test = unsafe { gl.is_enabled(glow::DEPTH_TEST) };
        let cull_face = unsafe { gl.is_enabled(glow::CULL_FACE) };

        // Ensure clean fullscreen pass & pixel upload state.
        unsafe {
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.pixel_store_i32(glow::UNPACK_SKIP_PIXELS, 0);
            gl.pixel_store_i32(glow::UNPACK_SKIP_ROWS, 0);
            gl.color_mask(true, true, true, true);
            gl.disable(glow::BLEND);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
        }

        Self {
            gl,
            draw_fbo,
            read_fbo,
            viewport,
            program,
            vao,
            active_texture,
            bound_textures,
            bound_samplers,
            pixel_unpack_buffer,
            unpack_alignment,
            unpack_row_length,
            unpack_skip_pixels,
            unpack_skip_rows,
            color_writemask,
            blend,
            scissor,
            depth_test,
            cull_face,
        }
    }
}

impl Drop for GlStateGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            for unit in 0..4_usize {
                self.gl.active_texture(glow::TEXTURE0 + unit as u32);
                self.gl
                    .bind_texture(glow::TEXTURE_2D, self.bound_textures[unit]);
                self.gl.bind_sampler(unit as u32, self.bound_samplers[unit]);
            }
            self.gl.active_texture(self.active_texture);
            self.gl
                .bind_buffer(glow::PIXEL_UNPACK_BUFFER, self.pixel_unpack_buffer);
            self.gl
                .pixel_store_i32(glow::UNPACK_ALIGNMENT, self.unpack_alignment);
            self.gl
                .pixel_store_i32(glow::UNPACK_ROW_LENGTH, self.unpack_row_length);
            self.gl
                .pixel_store_i32(glow::UNPACK_SKIP_PIXELS, self.unpack_skip_pixels);
            self.gl
                .pixel_store_i32(glow::UNPACK_SKIP_ROWS, self.unpack_skip_rows);
            self.gl.color_mask(
                self.color_writemask[0],
                self.color_writemask[1],
                self.color_writemask[2],
                self.color_writemask[3],
            );
            self.gl.bind_vertex_array(self.vao);
            self.gl.use_program(self.program);
            self.gl
                .bind_framebuffer(glow::DRAW_FRAMEBUFFER, self.draw_fbo);
            self.gl
                .bind_framebuffer(glow::READ_FRAMEBUFFER, self.read_fbo);
            self.gl.viewport(
                self.viewport[0],
                self.viewport[1],
                self.viewport[2],
                self.viewport[3],
            );
            set_cap(self.gl, glow::BLEND, self.blend);
            set_cap(self.gl, glow::SCISSOR_TEST, self.scissor);
            set_cap(self.gl, glow::DEPTH_TEST, self.depth_test);
            set_cap(self.gl, glow::CULL_FACE, self.cull_face);
        }
    }
}

unsafe fn set_cap(gl: &glow::Context, cap: u32, enabled: bool) {
    if enabled {
        unsafe { gl.enable(cap) };
    } else {
        unsafe { gl.disable(cap) };
    }
}

struct RenderTarget {
    fbo: Framebuffer,
    texture: Texture,
    width: u32,
    height: u32,
}

impl RenderTarget {
    unsafe fn create(gl: &glow::Context, width: u32, height: u32) -> Result<Self> {
        let texture = unsafe { gl.create_texture() }
            .map_err(|e| anyhow::anyhow!("glCreateTexture failed: {e}"))?;
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
                glow::RGBA8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(None),
            );
        }

        let fbo = unsafe { gl.create_framebuffer() }
            .map_err(|e| anyhow::anyhow!("glCreateFramebuffer failed: {e}"))?;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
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
        })
    }

    unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.texture);
        }
    }
}

struct StateTexture {
    texture: Texture,
    height: u32,
    last_generation: u64,
}

impl StateTexture {
    unsafe fn create(gl: &glow::Context) -> Result<Self> {
        let texture = unsafe { gl.create_texture() }
            .map_err(|e| anyhow::anyhow!("glCreateTexture (uState) failed: {e}"))?;
        let initial_height = 32_u32;
        let mut init_bytes = vec![0_u8; STATE_TEXTURE_WIDTH * initial_height as usize * 4];
        for px in init_bytes.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
                glow::RGBA8 as i32,
                STATE_TEXTURE_WIDTH as i32,
                initial_height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(Some(&init_bytes)),
            );
        }
        Ok(Self {
            texture,
            height: initial_height,
            last_generation: 0,
        })
    }

    unsafe fn upload_if_changed(
        &mut self,
        gl: &glow::Context,
        generation: u64,
        bytes: &[u8],
        height: u32,
    ) {
        if generation != 0 && generation == self.last_generation && height == self.height {
            return;
        }
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            if height != self.height {
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    STATE_TEXTURE_WIDTH as i32,
                    height as i32,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    PixelUnpackData::Slice(Some(bytes)),
                );
                self.height = height;
            } else {
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    STATE_TEXTURE_WIDTH as i32,
                    height as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    PixelUnpackData::Slice(Some(bytes)),
                );
            }
        }
        self.last_generation = generation;
    }

    unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe { gl.delete_texture(self.texture) };
    }
}

struct GlResources {
    dialect: GlslDialect,
    cache: ProgramCache,
    empty_vao: VertexArray,
    fallback_tex: Texture,
    state_tex: StateTexture,
    programs: HashMap<String, Program>,
    targets: HashMap<String, RenderTarget>,
    assets: HashMap<String, Texture>,
}

/// Output destination for the final render pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RenderDestination {
    /// Render into an internal `GL_RGBA8` FBO and return its `GL_TEXTURE_2D` ID.
    InternalTexture,
    /// Render directly into the currently bound default framebuffer (`FBO 0`).
    BoundSurface { flip_y: bool },
    /// Render directly into a caller-owned framebuffer object (such as a macOS
    /// CGL `IOSurface`-backed `GL_TEXTURE_RECTANGLE` FBO). `None` targets FBO 0.
    ExternalFbo {
        fbo: Option<Framebuffer>,
        flip_y: bool,
    },
}

/// Multi-pass native OpenGL visualizer renderer.
pub struct GlVisualizerRenderer {
    shader_dir: PathBuf,
    asset_dir: PathBuf,
    cache_dir: Option<PathBuf>,
    active_scene: ActiveScene,
    start_instant: Instant,
    cached_packed: Option<(u64, u32, u32, PackedFrameData)>,
    gl_res: Option<GlResources>,
}

impl GlVisualizerRenderer {
    pub fn new(shader_dir: PathBuf, asset_dir: PathBuf, cache_dir: Option<PathBuf>) -> Self {
        Self {
            shader_dir,
            asset_dir,
            cache_dir,
            active_scene: ActiveScene::Growth,
            start_instant: Instant::now(),
            cached_packed: None,
            gl_res: None,
        }
    }

    pub fn set_scene(&mut self, scene_id: &str) -> Result<()> {
        let Some(scene) = ActiveScene::parse(scene_id) else {
            bail!("Unsupported native GL scene '{scene_id}'");
        };
        self.active_scene = scene;
        Ok(())
    }

    /// Render the active scene at `width x height` and return the final GL `TEXTURE_2D` ID.
    ///
    /// # Safety
    /// Must be called on a thread with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn render(&mut self, gl: &glow::Context, width: u32, height: u32) -> Result<u32> {
        unsafe {
            self.render_with_destination(gl, width, height, RenderDestination::InternalTexture)
        }
    }

    /// Render the active scene at `width x height` directly into the currently
    /// bound default framebuffer (`FBO 0`, e.g. an ANGLE D3D11 shared-handle
    /// Pbuffer `EGLSurface`).
    ///
    /// When `flip_y` is `true`, the final pass flips `FlutterFragCoord().y` so
    /// row 0 of the surface matches top-left display coordinates.
    ///
    /// # Safety
    /// Must be called on a thread with a valid, current OpenGL / OpenGL ES context
    /// and a bound target surface on `FBO 0`.
    pub unsafe fn render_to_surface(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> Result<()> {
        unsafe {
            self.render_with_destination(
                gl,
                width,
                height,
                RenderDestination::BoundSurface { flip_y },
            )?;
        }
        Ok(())
    }

    /// Render the active scene at `width x height` directly into a caller-owned
    /// framebuffer object (`fbo_id`, where `0` targets the default framebuffer).
    ///
    /// # Safety
    /// Must be called on a thread with a valid, current OpenGL / OpenGL ES context
    /// and a complete framebuffer object `fbo_id` (or `0` for the default FBO).
    pub unsafe fn render_to_fbo(
        &mut self,
        gl: &glow::Context,
        fbo_id: u32,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> Result<()> {
        let fbo = NonZeroU32::new(fbo_id).map(NativeFramebuffer);
        unsafe {
            self.render_with_destination(
                gl,
                width,
                height,
                RenderDestination::ExternalFbo { fbo, flip_y },
            )?;
        }
        Ok(())
    }

    unsafe fn render_with_destination(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<u32> {
        let width = width.max(2);
        let height = height.max(2);

        let _guard = unsafe { GlStateGuard::capture(gl) };
        unsafe { self.ensure_gl_initialized(gl) }?;

        match self.active_scene {
            ActiveScene::Validation => unsafe {
                self.render_validation(gl, width, height, destination)
            },
            ActiveScene::Growth => unsafe { self.render_growth(gl, width, height, destination) },
        }
    }

    /// Release all GPU resources owned by this renderer.
    ///
    /// # Safety
    /// Must be called on a thread with the owning GL context current.
    pub unsafe fn destroy(&mut self, gl: &glow::Context) {
        let Some(res) = self.gl_res.take() else {
            return;
        };
        let _guard = unsafe { GlStateGuard::capture(gl) };
        unsafe {
            for target in res.targets.values() {
                target.destroy(gl);
            }
            for &program in res.programs.values() {
                gl.delete_program(program);
            }
            for &tex in res.assets.values() {
                gl.delete_texture(tex);
            }
            res.state_tex.destroy(gl);
            gl.delete_texture(res.fallback_tex);
            gl.delete_vertex_array(res.empty_vao);
        }
    }

    unsafe fn ensure_gl_initialized(&mut self, gl: &glow::Context) -> Result<()> {
        if self.gl_res.is_some() {
            return Ok(());
        }
        let version = unsafe { gl.get_parameter_string(glow::VERSION) };
        let dialect = if version.starts_with("OpenGL ES") {
            GlslDialect::Es300
        } else {
            GlslDialect::Core330
        };
        debug!("Initialized visualizer-gl with dialect={dialect:?} (GL version: {version})");

        let cache = unsafe { ProgramCache::from_gl(gl, self.cache_dir.clone()) };
        let empty_vao = unsafe { gl.create_vertex_array() }
            .map_err(|e| anyhow::anyhow!("glCreateVertexArray failed: {e}"))?;
        let fallback_tex = unsafe { create_1x1_black_texture(gl) }?;
        let state_tex = unsafe { StateTexture::create(gl) }?;

        self.gl_res = Some(GlResources {
            dialect,
            cache,
            empty_vao,
            fallback_tex,
            state_tex,
            programs: HashMap::new(),
            targets: HashMap::new(),
            assets: HashMap::new(),
        });
        Ok(())
    }

    unsafe fn get_or_compile_program(
        &mut self,
        gl: &glow::Context,
        key: &str,
        embedded_source: Option<&str>,
    ) -> Result<Program> {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        if let Some(&prog) = res.programs.get(key) {
            return Ok(prog);
        }
        let dialect = res.dialect;
        let vert = fullscreen_vertex_shader(dialect);
        let frag = if let Some(src) = embedded_source {
            let mut mem = MemoryShaderProvider::new();
            mem.insert(key, src);
            preprocess_fragment_shader(&mem, key, dialect)?
        } else {
            let provider = FallbackShaderProvider::new(&self.shader_dir);
            preprocess_fragment_shader(&provider, key, dialect)?
        };
        let prog = unsafe { res.cache.compile_or_load_program(gl, vert, &frag) }
            .with_context(|| format!("Failed to build program '{key}'"))?;
        res.programs.insert(key.to_string(), prog);
        Ok(prog)
    }

    unsafe fn ensure_target(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
    ) -> Result<(Framebuffer, Texture)> {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        if let Some(existing) = res.targets.get(key)
            && existing.width == width
            && existing.height == height
        {
            return Ok((existing.fbo, existing.texture));
        }
        if let Some(old) = res.targets.remove(key) {
            unsafe { old.destroy(gl) };
        }
        let target = unsafe { RenderTarget::create(gl, width, height) }?;
        let pair = (target.fbo, target.texture);
        res.targets.insert(key.to_string(), target);
        Ok(pair)
    }

    unsafe fn get_or_load_asset_texture(&mut self, gl: &glow::Context, rel_path: &str) -> Texture {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        if let Some(&tex) = res.assets.get(rel_path) {
            return tex;
        }
        let disk_err = if !self.asset_dir.as_os_str().is_empty() {
            let full_path = self.asset_dir.join(rel_path);
            match unsafe { load_png_texture(gl, &full_path) } {
                Ok(tex) => {
                    res.assets.insert(rel_path.to_string(), tex);
                    return tex;
                }
                Err(err) => Some((full_path, err)),
            }
        } else {
            None
        };

        if let Some(bytes) = embedded_asset_bytes(rel_path) {
            match unsafe { load_png_texture_from_memory(gl, bytes, rel_path) } {
                Ok(tex) => {
                    res.assets.insert(rel_path.to_string(), tex);
                    return tex;
                }
                Err(err) => {
                    warn!("Could not decode embedded asset texture {rel_path}: {err}");
                }
            }
        } else if let Some((full_path, err)) = disk_err {
            warn!(
                "Could not load asset texture {}: {err}",
                full_path.display()
            );
        } else {
            warn!("Could not load asset texture {rel_path}: no disk path or embedded fallback");
        }
        res.fallback_tex
    }

    unsafe fn render_validation(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<u32> {
        let prog = unsafe {
            self.get_or_compile_program(gl, "__validation.frag", Some(VALIDATION_FRAG_SRC))
        }?;
        let (target_fbo, out_tex_id, flip_y_height) = match destination {
            RenderDestination::InternalTexture => {
                let (fbo, out_tex) = unsafe { self.ensure_target(gl, "final", width, height) }?;
                (Some(fbo), out_tex.0.get(), 0.0_f32)
            }
            RenderDestination::BoundSurface { flip_y } => {
                (None, 0_u32, if flip_y { height as f32 } else { 0.0_f32 })
            }
            RenderDestination::ExternalFbo { fbo, flip_y } => {
                (fbo, 0_u32, if flip_y { height as f32 } else { 0.0_f32 })
            }
        };
        let vao = self.gl_res.as_ref().expect("gl_res").empty_vao;

        let elapsed = self.start_instant.elapsed().as_secs_f32();
        let published = latest_snapshot();
        let (
            time,
            dt,
            song_time,
            energy,
            bass,
            mid,
            treble,
            beat,
            phase,
            bpm,
            onset,
            accent,
            has_accent,
        ) = if let Some(pub_snap) = published.as_ref() {
            let s = &pub_snap.snapshot;
            (
                s.time,
                s.dt,
                s.song_time,
                s.music.energy,
                s.music.bass,
                s.music.mids,
                s.music.treble,
                s.music.pulse,
                s.music.beat,
                s.music.tempo,
                s.music.hit,
                s.accent,
                s.has_accent,
            )
        } else {
            (
                elapsed,
                1.0 / 60.0,
                elapsed,
                0.35 + 0.2 * (elapsed * 1.5).sin(),
                0.4,
                0.3,
                0.25,
                (elapsed * 2.0).fract(),
                elapsed * 2.0,
                120.0,
                0.0,
                [0.28, 0.62, 0.96],
                true,
            )
        };

        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
            gl.viewport(0, 0, width as i32, height as i32);
            gl.use_program(Some(prog));
            set_uniform_1f(gl, prog, "uFlipYHeight", flip_y_height);
            set_uniform_2f(gl, prog, "uSize", width as f32, height as f32);
            set_uniform_4f(gl, prog, "uTimeInfo", time, dt, song_time, 0.0);
            set_uniform_4f(gl, prog, "uAudio", energy, bass, mid, treble);
            set_uniform_4f(gl, prog, "uBeat", beat, phase, bpm, onset);
            set_uniform_4f(
                gl,
                prog,
                "uAccent",
                accent[0],
                accent[1],
                accent[2],
                if has_accent { 1.0 } else { 0.0 },
            );
            gl.bind_vertex_array(Some(vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }

        Ok(out_tex_id)
    }

    unsafe fn render_growth(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<u32> {
        let published = latest_snapshot();
        let (generation, snapshot) = match published {
            Some(p) => (p.generation, p.snapshot),
            None => (
                0,
                Arc::new(default_growth_snapshot(
                    self.start_instant.elapsed().as_secs_f32(),
                )),
            ),
        };

        let tier_number = 2.0_f32;
        let max_raymarch_steps = 90.0_f32;
        let render_scale = 1.0_f32;
        let aspect = width as f32 / height.max(1) as f32;

        let need_repack = !matches!(
            &self.cached_packed,
            Some((cached_gen, cached_w, cached_h, _))
                if generation != 0
                    && *cached_gen == generation
                    && *cached_w == width
                    && *cached_h == height
        );
        if need_repack {
            let packed = pack_frame_snapshot(
                &snapshot,
                tier_number,
                max_raymarch_steps,
                render_scale,
                aspect,
            );
            self.cached_packed = Some((generation, width, height, packed));
        }
        let state_height = {
            let packed = &self.cached_packed.as_ref().expect("packed").3;
            let state_height = packed.state_height as u32;
            let res = self.gl_res.as_mut().expect("gl_res");
            unsafe {
                res.state_tex
                    .upload_if_changed(gl, generation, &packed.state_bytes, state_height);
            }
            state_height
        };

        // Compile/retrieve all Growth + Bloom + Composite programs.
        let prog_view = unsafe { self.get_or_compile_program(gl, "growth_view.frag", None) }?;
        let prog_depth = unsafe { self.get_or_compile_program(gl, "growth_depth.frag", None) }?;
        let prog_dof = unsafe { self.get_or_compile_program(gl, "growth_dof.frag", None) }?;
        let prog_bloom_down = unsafe { self.get_or_compile_program(gl, "bloom_pass.frag", None) }?;
        let prog_bloom_up = unsafe { self.get_or_compile_program(gl, "bloom_up.frag", None) }?;
        let prog_composite = unsafe { self.get_or_compile_program(gl, "composite.frag", None) }?;

        // Load persistent PNG textures for Growth.
        let surface_tex = unsafe { self.get_or_load_asset_texture(gl, "growth/surface.png") };
        let surface_tone_tex =
            unsafe { self.get_or_load_asset_texture(gl, "growth/surface_tone.png") };

        let lit_w = ((width as f32 * 0.67).round() as u32).max(2);
        let lit_h = ((height as f32 * 0.67).round() as u32).max(2);
        let depth_w = ((width as f32 * 0.35).round() as u32).max(2);
        let depth_h = ((height as f32 * 0.35).round() as u32).max(2);

        let (lit_fbo, lit_tex) = unsafe { self.ensure_target(gl, "growth:lit", lit_w, lit_h) }?;
        let (depth_fbo, depth_tex) =
            unsafe { self.ensure_target(gl, "growth:depth", depth_w, depth_h) }?;
        let (out_fbo, out_tex) = unsafe { self.ensure_target(gl, "growth:out", width, height) }?;
        let (final_fbo, final_tex_id, final_flip_y_height) = match destination {
            RenderDestination::InternalTexture => {
                let (fbo, tex) = unsafe { self.ensure_target(gl, "final", width, height) }?;
                (Some(fbo), tex.0.get(), 0.0_f32)
            }
            RenderDestination::BoundSurface { flip_y } => {
                (None, 0_u32, if flip_y { height as f32 } else { 0.0_f32 })
            }
            RenderDestination::ExternalFbo { fbo, flip_y } => {
                (fbo, 0_u32, if flip_y { height as f32 } else { 0.0_f32 })
            }
        };

        let (vao, state_tex, fallback_tex) = {
            let res = self.gl_res.as_ref().expect("gl_res");
            (res.empty_vao, res.state_tex.texture, res.fallback_tex)
        };
        let post = {
            let packed = &self.cached_packed.as_ref().expect("packed").3;

            // Pass 1: growth_view.frag -> lit (0.67x)
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(lit_fbo));
                gl.viewport(0, 0, lit_w as i32, lit_h as i32);
                gl.use_program(Some(prog_view));
                bind_scene_uniforms(
                    gl,
                    prog_view,
                    &snapshot,
                    packed,
                    lit_w,
                    lit_h,
                    tier_number,
                    max_raymarch_steps,
                    render_scale,
                    state_height,
                );
                bind_sampler_2d(gl, prog_view, "uState", 0, state_tex);
                bind_sampler_2d(gl, prog_view, "uSurface", 1, surface_tex);
                bind_sampler_2d(gl, prog_view, "uSurfaceTone", 2, surface_tone_tex);
                gl.bind_vertex_array(Some(vao));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }

            // Pass 2: growth_depth.frag -> depth (0.35x)
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(depth_fbo));
                gl.viewport(0, 0, depth_w as i32, depth_h as i32);
                gl.use_program(Some(prog_depth));
                bind_scene_uniforms(
                    gl,
                    prog_depth,
                    &snapshot,
                    packed,
                    depth_w,
                    depth_h,
                    tier_number,
                    max_raymarch_steps,
                    render_scale,
                    state_height,
                );
                bind_sampler_2d(gl, prog_depth, "uState", 0, state_tex);
                gl.bind_vertex_array(Some(vao));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }

            // Pass 3: growth_dof.frag -> out (1.0x)
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(out_fbo));
                gl.viewport(0, 0, width as i32, height as i32);
                gl.use_program(Some(prog_dof));
                bind_scene_uniforms(
                    gl,
                    prog_dof,
                    &snapshot,
                    packed,
                    width,
                    height,
                    tier_number,
                    max_raymarch_steps,
                    render_scale,
                    state_height,
                );
                bind_sampler_2d(gl, prog_dof, "uLit", 0, lit_tex);
                bind_sampler_2d(gl, prog_dof, "uDepth", 1, depth_tex);
                gl.bind_vertex_array(Some(vao));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }

            packed.normalized_post
        };

        // Pass 4: Dual Kawase Bloom (3 levels, starting at quarter resolution).
        let exposure = post[0];
        let bloom_intensity = post[1];
        let bloom_threshold = post[2];
        let chromatic = post[4];
        let vignette = post[5];
        let grain = post[6];
        let contrast = post[7];
        let saturation = post[8];
        let flare = post[9];
        let leak = post[12];
        let leak_x = post[13];
        let leak_y = post[14];

        let bloom_tex = if bloom_intensity > 0.01 {
            let mut down_mips: Vec<(Texture, u32, u32)> = Vec::with_capacity(3);
            let mut prev_tex = out_tex;
            let mut bw = (width / 4).clamp(32, 480);
            let mut bh = (height / 4).clamp(32, 270);

            for lvl in 0..3_u32 {
                let key = format!("bloom:down:{lvl}");
                let (bfbo, btex) = unsafe { self.ensure_target(gl, &key, bw, bh) }?;
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(bfbo));
                    gl.viewport(0, 0, bw as i32, bh as i32);
                    gl.use_program(Some(prog_bloom_down));
                    set_uniform_2f(gl, prog_bloom_down, "uSize", bw as f32, bh as f32);
                    set_uniform_2f(
                        gl,
                        prog_bloom_down,
                        "uParams",
                        if lvl == 0 { bloom_threshold } else { 0.0 },
                        1.0 + lvl as f32 * 0.5,
                    );
                    bind_sampler_2d(gl, prog_bloom_down, "uSource", 0, prev_tex);
                    gl.bind_vertex_array(Some(vao));
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
                down_mips.push((btex, bw, bh));
                prev_tex = btex;
                bw = (bw / 2).clamp(16, 240);
                bh = (bh / 2).clamp(16, 135);
            }

            let mut cur_higher = down_mips[2].0;
            for lvl in (0..2).rev() {
                let (lower_tex, lw, lh) = down_mips[lvl];
                let key = format!("bloom:up:{lvl}");
                let (ufbo, utex) = unsafe { self.ensure_target(gl, &key, lw, lh) }?;
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(ufbo));
                    gl.viewport(0, 0, lw as i32, lh as i32);
                    gl.use_program(Some(prog_bloom_up));
                    set_uniform_2f(gl, prog_bloom_up, "uSize", lw as f32, lh as f32);
                    set_uniform_2f(gl, prog_bloom_up, "uParams", 1.0, 0.85);
                    bind_sampler_2d(gl, prog_bloom_up, "uHigher", 0, cur_higher);
                    bind_sampler_2d(gl, prog_bloom_up, "uLower", 1, lower_tex);
                    gl.bind_vertex_array(Some(vao));
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
                cur_higher = utex;
            }
            cur_higher
        } else {
            fallback_tex
        };

        // Pass 5: composite.frag -> final GL_RGBA8 output texture.
        let (trans_kind, trans_progress, trans_seed, trans_color, trans_cutin, trans_extra) =
            match &snapshot.transition {
                Some(t) => (
                    t.kind as f32,
                    t.progress,
                    f32::from((t.seed & 0xFFFF) as u16),
                    t.color,
                    t.cutin,
                    t.extra,
                ),
                None => (-1.0, 0.0, 0.0, [0.0, 0.0, 0.0, 1.0], [0.0; 4], [0.0; 4]),
            };

        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, final_fbo);
            gl.viewport(0, 0, width as i32, height as i32);
            gl.use_program(Some(prog_composite));
            set_uniform_1f(gl, prog_composite, "uFlipYHeight", final_flip_y_height);
            set_uniform_2f(gl, prog_composite, "uSize", width as f32, height as f32);
            set_uniform_2f(
                gl,
                prog_composite,
                "uSceneSize",
                width as f32,
                height as f32,
            );
            set_uniform_4f(
                gl,
                prog_composite,
                "uPostA",
                exposure,
                if bloom_intensity > 0.01 {
                    bloom_intensity
                } else {
                    0.0
                },
                vignette,
                saturation,
            );
            set_uniform_4f(
                gl,
                prog_composite,
                "uPostB",
                contrast,
                grain,
                0.2,
                chromatic,
            );
            set_uniform_4f(
                gl,
                prog_composite,
                "uTransA",
                trans_kind,
                trans_progress,
                trans_seed,
                0.0,
            );
            set_uniform_4f(
                gl,
                prog_composite,
                "uTransColor",
                trans_color[0],
                trans_color[1],
                trans_color[2],
                trans_color[3],
            );
            set_uniform_4f(
                gl,
                prog_composite,
                "uTransCutin",
                trans_cutin[0],
                trans_cutin[1],
                trans_cutin[2],
                trans_cutin[3],
            );
            set_uniform_4f(
                gl,
                prog_composite,
                "uTransExtra",
                trans_extra[0],
                trans_extra[1],
                trans_extra[2],
                trans_extra[3],
            );
            set_uniform_4f(gl, prog_composite, "uLensA", flare, leak, leak_x, leak_y);
            set_uniform_1f(gl, prog_composite, "uBypassToneMap", 0.0);

            bind_sampler_2d(gl, prog_composite, "uScene", 0, out_tex);
            bind_sampler_2d(gl, prog_composite, "uBloom", 1, bloom_tex);
            bind_sampler_2d(gl, prog_composite, "uHeld", 2, out_tex);
            bind_sampler_2d(gl, prog_composite, "uCover", 3, fallback_tex);

            gl.bind_vertex_array(Some(vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }

        Ok(final_tex_id)
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn bind_scene_uniforms(
    gl: &glow::Context,
    prog: Program,
    snapshot: &FrameSnapshot,
    packed: &PackedFrameData,
    pass_w: u32,
    pass_h: u32,
    tier_number: f32,
    max_raymarch_steps: f32,
    render_scale: f32,
    state_height: u32,
) {
    let seed_norm = f32::from((snapshot.seed & 0xFFFF) as u16) / 65535.0;
    unsafe {
        set_uniform_2f(gl, prog, "uSize", pass_w as f32, pass_h as f32);
        set_uniform_4f(
            gl,
            prog,
            "uTimeInfo",
            snapshot.time,
            snapshot.dt,
            snapshot.song_time,
            seed_norm,
        );
        set_uniform_4f(
            gl,
            prog,
            "uAudio",
            snapshot.music.energy,
            snapshot.music.bass,
            snapshot.music.mids,
            snapshot.music.treble,
        );
        set_uniform_4f(
            gl,
            prog,
            "uBeat",
            snapshot.music.pulse,
            snapshot.music.beat,
            snapshot.music.tempo,
            snapshot.music.hit,
        );
        set_uniform_4f(
            gl,
            prog,
            "uTierInfo",
            tier_number,
            max_raymarch_steps,
            render_scale,
            state_height as f32,
        );
        set_uniform_4f(
            gl,
            prog,
            "uAccent",
            snapshot.accent[0],
            snapshot.accent[1],
            snapshot.accent[2],
            if snapshot.has_accent { 1.0 } else { 0.0 },
        );
        if let Some(loc) = gl.get_uniform_location(prog, "uFrame") {
            gl.uniform_4_f32_slice(Some(&loc), &packed.u_frame);
        }
        if let Some(loc) = gl.get_uniform_location(prog, "uHead") {
            gl.uniform_4_f32_slice(Some(&loc), &packed.u_head);
        }
    }
}

unsafe fn set_uniform_1f(gl: &glow::Context, prog: Program, name: &str, v0: f32) {
    if let Some(loc) = unsafe { gl.get_uniform_location(prog, name) } {
        unsafe { gl.uniform_1_f32(Some(&loc), v0) };
    }
}

unsafe fn set_uniform_2f(gl: &glow::Context, prog: Program, name: &str, v0: f32, v1: f32) {
    if let Some(loc) = unsafe { gl.get_uniform_location(prog, name) } {
        unsafe { gl.uniform_2_f32(Some(&loc), v0, v1) };
    }
}

unsafe fn set_uniform_4f(
    gl: &glow::Context,
    prog: Program,
    name: &str,
    v0: f32,
    v1: f32,
    v2: f32,
    v3: f32,
) {
    if let Some(loc) = unsafe { gl.get_uniform_location(prog, name) } {
        unsafe { gl.uniform_4_f32(Some(&loc), v0, v1, v2, v3) };
    }
}

unsafe fn bind_sampler_2d(
    gl: &glow::Context,
    prog: Program,
    name: &str,
    unit: u32,
    texture: Texture,
) {
    unsafe {
        gl.active_texture(glow::TEXTURE0 + unit);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        if let Some(loc) = gl.get_uniform_location(prog, name) {
            gl.uniform_1_i32(Some(&loc), unit as i32);
        }
    }
}

unsafe fn create_1x1_black_texture(gl: &glow::Context) -> Result<Texture> {
    let texture = unsafe { gl.create_texture() }
        .map_err(|e| anyhow::anyhow!("glCreateTexture (fallback) failed: {e}"))?;
    let pixel = [0_u8, 0, 0, 255];
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
            glow::RGBA8 as i32,
            1,
            1,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelUnpackData::Slice(Some(&pixel)),
        );
    }
    Ok(texture)
}

fn embedded_asset_bytes(rel_path: &str) -> Option<&'static [u8]> {
    let normalized = rel_path.replace('\\', "/");
    match normalized.trim_start_matches('/') {
        "growth/surface.png" => Some(include_bytes!("../../assets/visualizer/growth/surface.png")),
        "growth/surface_tone.png" => Some(include_bytes!(
            "../../assets/visualizer/growth/surface_tone.png"
        )),
        _ => None,
    }
}

unsafe fn upload_rgba_texture(gl: &glow::Context, img: &image::RgbaImage) -> Result<Texture> {
    let (w, h) = img.dimensions();
    let texture = unsafe { gl.create_texture() }
        .map_err(|e| anyhow::anyhow!("glCreateTexture (PNG) failed: {e}"))?;
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
            glow::RGBA8 as i32,
            w as i32,
            h as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelUnpackData::Slice(Some(img.as_raw())),
        );
    }
    Ok(texture)
}

unsafe fn load_png_texture(gl: &glow::Context, path: &Path) -> Result<Texture> {
    let img = image::open(path)
        .with_context(|| format!("Failed to decode PNG {}", path.display()))?
        .to_rgba8();
    unsafe { upload_rgba_texture(gl, &img) }
}

unsafe fn load_png_texture_from_memory(
    gl: &glow::Context,
    bytes: &[u8],
    label: &str,
) -> Result<Texture> {
    let img = image::load_from_memory(bytes)
        .with_context(|| format!("Failed to decode embedded PNG {label}"))?
        .to_rgba8();
    unsafe { upload_rgba_texture(gl, &img) }
}

/// Minimal fallback snapshot used only before the first engine snapshot arrives.
fn default_growth_snapshot(time: f32) -> FrameSnapshot {
    let mut snap = FrameSnapshot::cover_wall();
    snap.is_cover_wall = false;
    snap.scene_name = "Growth".to_string();
    snap.time = time;
    snap.dt = 1.0 / 60.0;
    snap.song_time = time;
    snap.quality = 0.75;
    snap
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    #[test]
    fn glslang_validates_all_production_validation_and_vertex_shaders() {
        let has_glslang = Command::new("glslangValidator")
            .arg("--version")
            .output()
            .is_ok();
        if !has_glslang {
            if std::env::var_os("RUNE_REQUIRE_GLSLANG").is_some() {
                panic!("glslangValidator not found in PATH");
            }
            return;
        }

        let tmp_dir =
            std::env::temp_dir().join(format!("visualizer_gl_glslang_{}", std::process::id()));
        fs::create_dir_all(&tmp_dir).expect("create temp dir");

        let provider = FallbackShaderProvider::new(PathBuf::new());
        let prod_shaders = [
            "growth_view.frag",
            "growth_depth.frag",
            "growth_dof.frag",
            "bloom_pass.frag",
            "bloom_up.frag",
            "composite.frag",
        ];

        for dialect in [GlslDialect::Es300, GlslDialect::Core330] {
            let tag = match dialect {
                GlslDialect::Es300 => "es300",
                GlslDialect::Core330 => "core330",
            };

            let vert_path = tmp_dir.join(format!("fullscreen_{tag}.vert"));
            fs::write(&vert_path, fullscreen_vertex_shader(dialect)).expect("write vert");
            let vert_out = Command::new("glslangValidator")
                .arg(&vert_path)
                .output()
                .expect("run glslangValidator on vert");
            assert!(
                vert_out.status.success(),
                "glslangValidator failed for vertex ({tag}):\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&vert_out.stdout),
                String::from_utf8_lossy(&vert_out.stderr),
            );

            let mut val_mem = MemoryShaderProvider::new();
            val_mem.insert("__validation.frag", VALIDATION_FRAG_SRC);
            let val_src = preprocess_fragment_shader(&val_mem, "__validation.frag", dialect)
                .expect("preprocess validation");
            let val_path = tmp_dir.join(format!("validation_{tag}.frag"));
            fs::write(&val_path, val_src).expect("write validation frag");
            let val_out = Command::new("glslangValidator")
                .arg(&val_path)
                .output()
                .expect("run glslangValidator on validation");
            assert!(
                val_out.status.success(),
                "glslangValidator failed for __validation.frag ({tag}):\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&val_out.stdout),
                String::from_utf8_lossy(&val_out.stderr),
            );

            for shader in prod_shaders {
                let src = preprocess_fragment_shader(&provider, shader, dialect)
                    .unwrap_or_else(|e| panic!("preprocess {shader} ({tag}): {e}"));
                let frag_path = tmp_dir.join(format!("{tag}_{shader}"));
                fs::write(&frag_path, src).expect("write prod frag");
                let out = Command::new("glslangValidator")
                    .arg(&frag_path)
                    .output()
                    .expect("run glslangValidator on prod frag");
                assert!(
                    out.status.success(),
                    "glslangValidator failed for {shader} ({tag}):\nstdout: {}\nstderr: {}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr),
                );
            }
        }

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn embedded_growth_assets_decode_cleanly() {
        for rel in ["growth/surface.png", "growth/surface_tone.png"] {
            let bytes =
                embedded_asset_bytes(rel).unwrap_or_else(|| panic!("missing embedded asset {rel}"));
            let img = image::load_from_memory(bytes)
                .unwrap_or_else(|e| panic!("failed to decode embedded asset {rel}: {e}"))
                .to_rgba8();
            assert!(img.width() > 0 && img.height() > 0);
        }
    }
}
