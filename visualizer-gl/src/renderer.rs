//! Multi-pass OpenGL / OpenGL ES 3.0 renderer for Rune visualizer scenes.
//!
//! Runs directly on Flutter's current GL context (`FlTextureGL::populate`),
//! preserving and restoring all touched GL state via an RAII guard so Skia's
//! command state is never corrupted.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glow::{
    Buffer, Framebuffer, HasContext, NativeBuffer, NativeFramebuffer, NativeProgram, NativeSampler,
    NativeTexture, NativeVertexArray, PixelUnpackData, Program, Sampler, Texture, VertexArray,
};
use log::{debug, info, warn};
use visualizer::{DeviceTier, FrameSnapshot, TransitionUniforms};

use crate::cache::{ProgramBinaryState, ProgramCache};
use crate::cover_wall::CoverWallGlRenderer;
use crate::covers::CoverAtlasGpu;
use crate::fbo::{
    FboPool, TextureFormat, TextureSampling, invalidate_color_attachments,
    invalidate_depth_attachment, supports_invalidate_framebuffer,
};
use crate::glsl::{
    DirShaderProvider, FallbackShaderProvider, GlslDialect, MemoryShaderProvider, ShaderWatch,
    fullscreen_vertex_shader, preprocess_fragment_shader_with_deps,
    preprocess_vertex_shader_with_deps,
};
use crate::lyrics::LyricsGlRenderer;
use crate::scenes;
pub use crate::scenes::ActiveScene;
use crate::state::{
    PackedFrameData, STATE_TEXTURE_WIDTH, latest_snapshot, pack_frame_snapshot_into,
};
use crate::upscale::{UpscaleAlgorithm, UpscalerPipeline, halfres_policy_for_scene};
use crate::warmup::{
    CompileProgressEstimator, WARMUP_RENDER_SIZE, WarmupBackend, WarmupManifest,
    WarmupManifestCheck, WarmupProgress, WarmupStep, build_warmup_plan,
};

const SAVED_TEXTURE_UNITS: usize = 9;
const HOT_RELOAD_INTERVAL: Duration = Duration::from_millis(500);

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
    bound_textures: [Option<Texture>; SAVED_TEXTURE_UNITS],
    bound_samplers: [Option<Sampler>; SAVED_TEXTURE_UNITS],
    array_buffer: Option<Buffer>,
    element_array_buffer: Option<Buffer>,
    uniform_buffer: Option<Buffer>,
    pixel_unpack_buffer: Option<Buffer>,
    unpack_alignment: i32,
    unpack_row_length: i32,
    unpack_skip_pixels: i32,
    unpack_skip_rows: i32,
    color_writemask: [bool; 4],
    depth_writemask: bool,
    depth_func: u32,
    cull_face_mode: u32,
    front_face: u32,
    blend: bool,
    scissor: bool,
    depth_test: bool,
    cull_face: bool,
    stencil_test: bool,
    framebuffer_srgb: Option<bool>,
}

impl<'a> GlStateGuard<'a> {
    /// Reset mutable GL state used by `visualizer-gl` passes to a clean
    /// baseline without issuing any `glGet*` or `glIsEnabled` queries.
    unsafe fn apply_clean_baseline(gl: &glow::Context, is_core_gl: bool) {
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_buffer(glow::UNIFORM_BUFFER, None);
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.pixel_store_i32(glow::UNPACK_SKIP_PIXELS, 0);
            gl.pixel_store_i32(glow::UNPACK_SKIP_ROWS, 0);
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            gl.depth_func(glow::LESS);
            gl.cull_face(glow::BACK);
            gl.front_face(glow::CCW);
            gl.disable(glow::BLEND);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::STENCIL_TEST);
            if is_core_gl {
                gl.disable(glow::FRAMEBUFFER_SRGB);
            }
        }
    }

    unsafe fn capture(gl: &'a glow::Context, is_core_gl: bool) -> Self {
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

        let mut bound_textures = [None; SAVED_TEXTURE_UNITS];
        let mut bound_samplers = [None; SAVED_TEXTURE_UNITS];
        for unit in 0..SAVED_TEXTURE_UNITS {
            unsafe { gl.active_texture(glow::TEXTURE0 + unit as u32) };
            let tex_id = unsafe { gl.get_parameter_i32(glow::TEXTURE_BINDING_2D) } as u32;
            bound_textures[unit] = NonZeroU32::new(tex_id).map(NativeTexture);

            let sampler_id = unsafe { gl.get_parameter_i32(glow::SAMPLER_BINDING) } as u32;
            bound_samplers[unit] = NonZeroU32::new(sampler_id).map(NativeSampler);

            // Clear any Skia sampler object so texture-local filters (such as
            // GL_NEAREST on RGBA32F uState) are never overridden.
            unsafe { gl.bind_sampler(unit as u32, None) };
        }
        // Keep GL_TEXTURE0 active so untargeted texture uploads can never
        // clobber an unsaved texture unit >= GL_TEXTURE8 (`Drop` restores
        // `self.active_texture`).
        unsafe { gl.active_texture(glow::TEXTURE0) };

        let ab_id = unsafe { gl.get_parameter_i32(glow::ARRAY_BUFFER_BINDING) } as u32;
        let array_buffer = NonZeroU32::new(ab_id).map(NativeBuffer);

        let eab_id = unsafe { gl.get_parameter_i32(glow::ELEMENT_ARRAY_BUFFER_BINDING) } as u32;
        let element_array_buffer = NonZeroU32::new(eab_id).map(NativeBuffer);

        let ubo_id = unsafe { gl.get_parameter_i32(glow::UNIFORM_BUFFER_BINDING) } as u32;
        let uniform_buffer = NonZeroU32::new(ubo_id).map(NativeBuffer);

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

        let depth_writemask = unsafe { gl.get_parameter_i32(glow::DEPTH_WRITEMASK) } != 0;
        let depth_func = unsafe { gl.get_parameter_i32(glow::DEPTH_FUNC) } as u32;
        let cull_face_mode = unsafe { gl.get_parameter_i32(glow::CULL_FACE_MODE) } as u32;
        let front_face = unsafe { gl.get_parameter_i32(glow::FRONT_FACE) } as u32;

        let blend = unsafe { gl.is_enabled(glow::BLEND) };
        let scissor = unsafe { gl.is_enabled(glow::SCISSOR_TEST) };
        let depth_test = unsafe { gl.is_enabled(glow::DEPTH_TEST) };
        let cull_face = unsafe { gl.is_enabled(glow::CULL_FACE) };
        let stencil_test = unsafe { gl.is_enabled(glow::STENCIL_TEST) };
        let framebuffer_srgb = is_core_gl.then(|| unsafe { gl.is_enabled(glow::FRAMEBUFFER_SRGB) });

        unsafe { Self::apply_clean_baseline(gl, is_core_gl) };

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
            array_buffer,
            element_array_buffer,
            uniform_buffer,
            pixel_unpack_buffer,
            unpack_alignment,
            unpack_row_length,
            unpack_skip_pixels,
            unpack_skip_rows,
            color_writemask,
            depth_writemask,
            depth_func,
            cull_face_mode,
            front_face,
            blend,
            scissor,
            depth_test,
            cull_face,
            stencil_test,
            framebuffer_srgb,
        }
    }
}

impl Drop for GlStateGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            for unit in 0..SAVED_TEXTURE_UNITS {
                self.gl.active_texture(glow::TEXTURE0 + unit as u32);
                self.gl
                    .bind_texture(glow::TEXTURE_2D, self.bound_textures[unit]);
                self.gl.bind_sampler(unit as u32, self.bound_samplers[unit]);
            }
            self.gl.active_texture(self.active_texture);
            self.gl.bind_buffer(glow::ARRAY_BUFFER, self.array_buffer);
            self.gl
                .bind_buffer(glow::UNIFORM_BUFFER, self.uniform_buffer);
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
            self.gl.depth_mask(self.depth_writemask);
            self.gl.depth_func(self.depth_func);
            self.gl.cull_face(self.cull_face_mode);
            self.gl.front_face(self.front_face);
            self.gl.bind_vertex_array(self.vao);
            self.gl
                .bind_buffer(glow::ELEMENT_ARRAY_BUFFER, self.element_array_buffer);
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
            set_cap(self.gl, glow::STENCIL_TEST, self.stencil_test);
            if let Some(srgb) = self.framebuffer_srgb {
                set_cap(self.gl, glow::FRAMEBUFFER_SRGB, srgb);
            }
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

struct StateTexture {
    texture: Texture,
    height: u32,
    last_uploaded_rows: u32,
    last_generation: u64,
}

impl StateTexture {
    unsafe fn create(gl: &glow::Context) -> Result<Self> {
        let texture = unsafe { gl.create_texture() }
            .map_err(|e| anyhow::anyhow!("glCreateTexture (uState) failed: {e}"))?;
        let initial_height = 32_u32;
        let init_bytes = vec![0_u8; STATE_TEXTURE_WIDTH * initial_height as usize * 16];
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
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_BASE_LEVEL, 0);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 0);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA32F as i32,
                STATE_TEXTURE_WIDTH as i32,
                initial_height as i32,
                0,
                glow::RGBA,
                glow::FLOAT,
                PixelUnpackData::Slice(Some(&init_bytes)),
            );
        }
        Ok(Self {
            texture,
            height: initial_height,
            last_uploaded_rows: 0,
            last_generation: 0,
        })
    }

    unsafe fn upload_if_changed(
        &mut self,
        gl: &glow::Context,
        generation: u64,
        packed: &PackedFrameData,
    ) {
        let height = packed.state_height as u32;
        let used_rows = packed.used_rows as u32;
        if generation != 0 && generation == self.last_generation && height == self.height {
            return;
        }
        let clamped_used_rows = used_rows.clamp(1, height);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            if height != self.height {
                let bytes = packed.state_bytes_for_rows(height as usize);
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA32F as i32,
                    STATE_TEXTURE_WIDTH as i32,
                    height as i32,
                    0,
                    glow::RGBA,
                    glow::FLOAT,
                    PixelUnpackData::Slice(Some(bytes)),
                );
                self.height = height;
                self.last_uploaded_rows = clamped_used_rows;
            } else {
                // Upload only the populated rows (and any previously populated
                // rows that shrank so stale state texels are overwritten with zero).
                let upload_rows = clamped_used_rows.max(self.last_uploaded_rows).min(height);
                let bytes = packed.state_bytes_for_rows(upload_rows as usize);
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    STATE_TEXTURE_WIDTH as i32,
                    upload_rows as i32,
                    glow::RGBA,
                    glow::FLOAT,
                    PixelUnpackData::Slice(Some(bytes)),
                );
                self.last_uploaded_rows = clamped_used_rows;
            }
        }
        self.last_generation = generation;
    }

    unsafe fn destroy(&self, gl: &glow::Context) {
        unsafe { gl.delete_texture(self.texture) };
    }
}

/// Compact O(1) index into `GlResources::programs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ProgramId(usize);

/// Pre-cached uniform locations for the standard scene uniforms so
/// `bind_scene_uniforms` does zero hash lookups or linear scans per frame.
#[derive(Clone, Copy, Debug)]
struct CommonUniforms {
    flip_y_height: Option<glow::UniformLocation>,
    size: Option<glow::UniformLocation>,
    time_info: Option<glow::UniformLocation>,
    audio: Option<glow::UniformLocation>,
    beat: Option<glow::UniformLocation>,
    tier_info: Option<glow::UniformLocation>,
    accent: Option<glow::UniformLocation>,
    frame: Option<glow::UniformLocation>,
    head: Option<glow::UniformLocation>,
}

impl CommonUniforms {
    unsafe fn query(gl: &glow::Context, program: Program) -> Self {
        unsafe {
            Self {
                flip_y_height: gl.get_uniform_location(program, "uFlipYHeight"),
                size: gl.get_uniform_location(program, "uSize"),
                time_info: gl.get_uniform_location(program, "uTimeInfo"),
                audio: gl.get_uniform_location(program, "uAudio"),
                beat: gl.get_uniform_location(program, "uBeat"),
                tier_info: gl.get_uniform_location(program, "uTierInfo"),
                accent: gl.get_uniform_location(program, "uAccent"),
                frame: gl.get_uniform_location(program, "uFrame"),
                head: gl.get_uniform_location(program, "uHead"),
            }
        }
    }
}

struct LoadedProgram {
    key: String,
    vert_key: Option<String>,
    frag_key: String,
    program: Program,
    watch: Option<ShaderWatch>,
    common_uniforms: CommonUniforms,
    uniform_locations: RefCell<HashMap<&'static str, Option<glow::UniformLocation>>>,
    sampler_units: RefCell<Vec<(&'static str, i32)>>,
    binary_state: RefCell<ProgramBinaryState>,
}

struct GlResources {
    dialect: GlslDialect,
    supports_invalidate: bool,
    parallel_shader_compile_supported: bool,
    cache: ProgramCache,
    empty_vao: VertexArray,
    fallback_tex: Texture,
    transparent_fallback_tex: Texture,
    state_tex: StateTexture,
    covers: CoverAtlasGpu,
    fbo_pool: FboPool,
    programs: Vec<LoadedProgram>,
    program_indices: HashMap<String, ProgramId>,
    active_program: Cell<Option<ProgramId>>,
    active_viewport: Cell<Option<(i32, i32)>>,
    vao_bound: Cell<bool>,
    assets: HashMap<String, Texture>,
    meadow: Option<scenes::meadow::MeadowScene>,
    crt_wall: Option<scenes::crt_wall::CrtWallMeshes>,
    neon_street: Option<scenes::neon_street::NeonStreetMeshes>,
    torii_sea: Option<scenes::torii_sea::ToriiSeaMeshes>,
    armillary: Option<scenes::armillary::ArmillaryMeshes>,
    growth: Option<scenes::growth::GrowthMeshes>,
    emoji_tunnel: Option<scenes::emoji_tunnel::EmojiTunnelMeshes>,
    /// Set after a failed emoji atlas load or upload; no retry before this instant.
    emoji_atlas_retry_after: Option<Instant>,
    bellamy_backdrop_key: Option<(u32, u32, [u32; 4])>,
}

impl GlResources {
    fn reset_frame_state(&self) {
        self.active_program.set(None);
        self.active_viewport.set(None);
        self.vao_bound.set(false);
    }
}

/// Shared GL handles exposed to scene modules for pass binding.
#[derive(Clone, Copy)]
pub(crate) struct GlHandles {
    pub vao: VertexArray,
    pub state_tex: Texture,
    pub fallback_tex: Texture,
    pub covers_atlas_tex: Texture,
    pub playing_cover_tex: Texture,
    pub has_playing_cover: bool,
}

/// Safe wrapper for per-pass OpenGL draw, uniform, and texture binding calls.
///
/// Can only be constructed inside `renderer.rs` while a valid GL context is
/// current on the calling thread and `GlStateGuard` is active.
#[derive(Clone, Copy)]
pub(crate) struct GlOps<'a> {
    gl: &'a glow::Context,
    supports_invalidate: bool,
    cache: &'a ProgramCache,
    programs: &'a [LoadedProgram],
    active_program: &'a Cell<Option<ProgramId>>,
    active_viewport: &'a Cell<Option<(i32, i32)>>,
    vao_bound: &'a Cell<bool>,
}

impl<'a> GlOps<'a> {
    /// # Safety
    /// Caller must guarantee that `gl` is bound to a valid, current OpenGL /
    /// OpenGL ES context on the calling thread and that `GlStateGuard` is held
    /// for the lifetime `'a`.
    unsafe fn new(gl: &'a glow::Context, res: &'a GlResources) -> Self {
        Self {
            gl,
            supports_invalidate: res.supports_invalidate,
            cache: &res.cache,
            programs: &res.programs,
            active_program: &res.active_program,
            active_viewport: &res.active_viewport,
            vao_bound: &res.vao_bound,
        }
    }

    fn uniform_location(
        &self,
        program_id: ProgramId,
        name: &'static str,
    ) -> Option<glow::UniformLocation> {
        let loaded = &self.programs[program_id.0];
        match name {
            "uFlipYHeight" => return loaded.common_uniforms.flip_y_height,
            "uSize" => return loaded.common_uniforms.size,
            "uTimeInfo" => return loaded.common_uniforms.time_info,
            "uAudio" => return loaded.common_uniforms.audio,
            "uBeat" => return loaded.common_uniforms.beat,
            "uTierInfo" => return loaded.common_uniforms.tier_info,
            "uAccent" => return loaded.common_uniforms.accent,
            "uFrame" => return loaded.common_uniforms.frame,
            "uHead" => return loaded.common_uniforms.head,
            _ => {}
        }
        let mut cache = loaded.uniform_locations.borrow_mut();
        *cache
            .entry(name)
            .or_insert_with(|| unsafe { self.gl.get_uniform_location(loaded.program, name) })
    }

    pub(crate) fn bind_framebuffer(&self, fbo: Option<Framebuffer>) {
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe { self.gl.bind_framebuffer(glow::FRAMEBUFFER, fbo) };
    }

    /// Invalidate `attachment_count` color attachments on the currently bound
    /// transient FBO when supported (GLES 3.0+ / GL 4.3+).
    pub(crate) fn invalidate_current_fbo(&self, attachment_count: usize) {
        if !self.supports_invalidate {
            return;
        }
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe { invalidate_color_attachments(self.gl, attachment_count) };
    }

    /// Invalidate `GL_DEPTH_ATTACHMENT` on the currently bound depth-buffered
    /// FBO so TBDR GPUs skip depth tile write-back to DRAM.
    pub(crate) fn invalidate_current_depth(&self) {
        if !self.supports_invalidate {
            return;
        }
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe { invalidate_depth_attachment(self.gl) };
    }

    /// Mark the fullscreen `empty_vao` binding cache dirty after custom mesh
    /// VAO draws so subsequent fullscreen passes re-bind `empty_vao`.
    pub(crate) fn mark_vao_dirty(&self) {
        self.vao_bound.set(false);
    }

    /// Trigger post-draw program binary cache refresh for the currently bound
    /// program after custom geometry draws.
    pub(crate) fn refresh_active_program_binary(&self) {
        if let Some(program_id) = self.active_program.get() {
            self.maybe_refresh_program_binary(program_id);
        }
    }

    pub(crate) fn mesh_ctx(&self) -> crate::mesh::GlMeshCtx<'a> {
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe { crate::mesh::GlMeshCtx::from_active(self.gl) }
    }

    /// Starts a depth-buffered 3D rasterization pass with RAII state restoration.
    pub(crate) fn begin_3d_pass(
        &self,
        mrt_color_attachments: usize,
    ) -> crate::mesh::RenderPass3d<'a> {
        crate::mesh::RenderPass3d::begin(*self, mrt_color_attachments)
    }

    /// Bind and invalidate `attachment_count` color attachments on a transient
    /// FBO after its final consumer pass finishes reading it (no-op when
    /// unsupported so we avoid redundant FBO binds on macOS GL 4.1 Core).
    pub(crate) fn invalidate_fbo(&self, fbo: Framebuffer, attachment_count: usize) {
        if !self.supports_invalidate {
            return;
        }
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            invalidate_color_attachments(self.gl, attachment_count);
        }
    }

    /// Bind and invalidate `GL_DEPTH_ATTACHMENT` on a transient depth-only FBO
    /// (e.g. shadow map) after its consumer pass finishes sampling it.
    pub(crate) fn invalidate_fbo_depth(&self, fbo: Framebuffer) {
        if !self.supports_invalidate {
            return;
        }
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            invalidate_depth_attachment(self.gl);
        }
    }

    pub(crate) fn viewport(&self, width: u32, height: u32) {
        let dims = (width as i32, height as i32);
        if self.active_viewport.get() == Some(dims) {
            return;
        }
        self.active_viewport.set(Some(dims));
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe { self.gl.viewport(0, 0, dims.0, dims.1) };
    }

    pub(crate) fn use_program(&self, program_id: ProgramId) {
        if self.active_program.get() == Some(program_id) {
            return;
        }
        self.active_program.set(Some(program_id));
        let program = self.programs[program_id.0].program;
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe { self.gl.use_program(Some(program)) };
    }

    /// Bind the 9 standard scene uniforms directly from pre-cached locations
    /// with zero hash lookups or string comparisons.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_common_scene_uniforms(
        &self,
        program_id: ProgramId,
        snapshot: &FrameSnapshot,
        packed: &PackedFrameData,
        pass_w: u32,
        pass_h: u32,
        profile: TierRenderProfile,
        state_height: u32,
    ) {
        let cu = self.programs[program_id.0].common_uniforms;
        let seed_norm = f32::from((snapshot.seed & 0xFFFF) as u16) / 65535.0;
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe {
            if let Some(loc) = cu.flip_y_height {
                self.gl.uniform_1_f32(Some(&loc), 0.0);
            }
            if let Some(loc) = cu.size {
                self.gl
                    .uniform_2_f32(Some(&loc), pass_w as f32, pass_h as f32);
            }
            if let Some(loc) = cu.time_info {
                self.gl.uniform_4_f32(
                    Some(&loc),
                    snapshot.time,
                    snapshot.dt,
                    snapshot.song_time,
                    seed_norm,
                );
            }
            if let Some(loc) = cu.audio {
                self.gl.uniform_4_f32(
                    Some(&loc),
                    snapshot.music.energy,
                    snapshot.music.bass,
                    snapshot.music.mids,
                    snapshot.music.treble,
                );
            }
            if let Some(loc) = cu.beat {
                self.gl.uniform_4_f32(
                    Some(&loc),
                    snapshot.music.pulse,
                    snapshot.music.beat,
                    snapshot.music.tempo,
                    snapshot.music.hit,
                );
            }
            if let Some(loc) = cu.tier_info {
                self.gl.uniform_4_f32(
                    Some(&loc),
                    profile.tier_number,
                    profile.max_raymarch_steps,
                    profile.render_scale,
                    state_height as f32,
                );
            }
            if let Some(loc) = cu.accent {
                self.gl.uniform_4_f32(
                    Some(&loc),
                    snapshot.accent[0],
                    snapshot.accent[1],
                    snapshot.accent[2],
                    if snapshot.has_accent { 1.0 } else { 0.0 },
                );
            }
            if let Some(loc) = cu.frame {
                self.gl.uniform_4_f32_slice(Some(&loc), &packed.u_frame);
            }
            if let Some(loc) = cu.head {
                self.gl.uniform_4_f32_slice(Some(&loc), &packed.u_head);
            }
        }
    }

    pub(crate) fn set_uniform_1f(&self, program_id: ProgramId, name: &'static str, v0: f32) {
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe {
            if let Some(loc) = self.uniform_location(program_id, name) {
                self.gl.uniform_1_f32(Some(&loc), v0);
            }
        }
    }

    pub(crate) fn set_uniform_2f(
        &self,
        program_id: ProgramId,
        name: &'static str,
        v0: f32,
        v1: f32,
    ) {
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe {
            if let Some(loc) = self.uniform_location(program_id, name) {
                self.gl.uniform_2_f32(Some(&loc), v0, v1);
            }
        }
    }

    pub(crate) fn set_uniform_4f(
        &self,
        program_id: ProgramId,
        name: &'static str,
        v0: f32,
        v1: f32,
        v2: f32,
        v3: f32,
    ) {
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe {
            if let Some(loc) = self.uniform_location(program_id, name) {
                self.gl.uniform_4_f32(Some(&loc), v0, v1, v2, v3);
            }
        }
    }

    pub(crate) fn bind_sampler_2d(
        &self,
        program_id: ProgramId,
        name: &'static str,
        unit: u32,
        texture: Texture,
    ) {
        debug_assert!(
            (unit as usize) < SAVED_TEXTURE_UNITS,
            "texture unit {unit} exceeds SAVED_TEXTURE_UNITS ({SAVED_TEXTURE_UNITS})"
        );
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe {
            self.gl.active_texture(glow::TEXTURE0 + unit);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        }

        let unit_i32 = unit as i32;
        let loaded = &self.programs[program_id.0];
        {
            let mut bound = loaded.sampler_units.borrow_mut();
            if let Some((_, prev_unit)) = bound.iter_mut().find(|(k, _)| *k == name) {
                if *prev_unit == unit_i32 {
                    return;
                }
                *prev_unit = unit_i32;
            } else {
                bound.push((name, unit_i32));
            }
        }

        if let Some(loc) = self.uniform_location(program_id, name) {
            // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
            unsafe { self.gl.uniform_1_i32(Some(&loc), unit_i32) };
        }
    }

    pub(crate) fn draw_fullscreen_triangle(&self, vao: VertexArray) {
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe {
            if !self.vao_bound.get() {
                self.gl.bind_vertex_array(Some(vao));
                self.vao_bound.set(true);
            }
            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
        if let Some(program_id) = self.active_program.get() {
            self.maybe_refresh_program_binary(program_id);
        }
    }

    fn maybe_refresh_program_binary(&self, program_id: ProgramId) {
        if !self.cache.is_enabled() {
            return;
        }
        let loaded = &self.programs[program_id.0];
        let mut state = loaded.binary_state.borrow_mut();
        if state.is_post_draw_checked() {
            return;
        }
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed at construction.
        unsafe {
            self.cache
                .refresh_program_binary_after_draw(self.gl, loaded.program, &mut state);
        }
    }
}

/// Safe per-frame scene execution context constructed only while a valid GL
/// context is current, `GlStateGuard` is active, and `GlResources` are
/// initialized.
pub(crate) struct ScenePassContext<'a> {
    renderer: &'a mut GlVisualizerRenderer,
    gl: &'a glow::Context,
    target_width: u32,
    target_height: u32,
}

impl<'a> ScenePassContext<'a> {
    /// # Safety
    /// Caller must guarantee that `gl` is bound to a valid, current OpenGL /
    /// OpenGL ES context, `GlStateGuard` is held, and `renderer.gl_res` is
    /// initialized for the lifetime `'a`.
    unsafe fn new(
        renderer: &'a mut GlVisualizerRenderer,
        gl: &'a glow::Context,
        target_width: u32,
        target_height: u32,
    ) -> Self {
        Self {
            renderer,
            gl,
            target_width,
            target_height,
        }
    }

    pub(crate) fn ops(&self) -> GlOps<'_> {
        let res = self.renderer.gl_res.as_ref().expect("gl_res");
        // SAFETY: Inherits active GL context & `GlStateGuard` invariant from `ScenePassContext`.
        unsafe { GlOps::new(self.gl, res) }
    }

    #[allow(dead_code)]
    pub(crate) fn gl(&self) -> &glow::Context {
        self.gl
    }

    #[allow(dead_code)]
    pub(crate) fn dialect(&self) -> GlslDialect {
        self.renderer.gl_res.as_ref().expect("gl_res").dialect
    }

    pub(crate) fn program_cache(&self) -> &ProgramCache {
        &self.renderer.gl_res.as_ref().expect("gl_res").cache
    }

    #[allow(dead_code)]
    pub(crate) fn tier_profile(&self) -> TierRenderProfile {
        if let Some(tier) = self.renderer.tier_override {
            return TierRenderProfile::from_tier(tier);
        }
        if let Some(snapshot) = self.renderer.current_snapshot.as_ref() {
            return TierRenderProfile::from_tier(snapshot.tier);
        }
        let tier = latest_snapshot()
            .map(|p| p.snapshot.tier)
            .unwrap_or(DeviceTier::T2);
        TierRenderProfile::from_tier(tier)
    }

    #[allow(dead_code)]
    pub(crate) fn snapshot(&self) -> Option<&Arc<FrameSnapshot>> {
        self.renderer.current_snapshot.as_ref()
    }

    pub(crate) fn prepare_scene_frame(
        &mut self,
        width: u32,
        height: u32,
        scene_display_name: &str,
    ) -> SceneFramePrep {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer.prepare_scene_frame(
                self.gl,
                width,
                height,
                self.target_width,
                scene_display_name,
            )
        }
    }

    pub(crate) fn packed_frame(&self) -> &PackedFrameData {
        self.renderer.packed_frame()
    }

    pub(crate) fn gl_handles(&self) -> GlHandles {
        self.renderer.gl_handles()
    }

    pub(crate) fn cover_slot_avg_linear(&self) -> &[[f32; 3]; 64] {
        self.renderer
            .gl_res
            .as_ref()
            .expect("gl_res")
            .covers
            .slot_avg_linear()
    }

    pub(crate) fn covers_playing(&self) -> bool {
        self.renderer
            .gl_res
            .as_ref()
            .expect("gl_res")
            .covers
            .covers_playing()
    }

    pub(crate) fn get_or_compile_program(&mut self, key: &str) -> Result<ProgramId> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe { self.renderer.get_or_compile_program(self.gl, key, None) }
    }

    pub(crate) fn get_or_compile_program_pair(
        &mut self,
        vert_key: &str,
        frag_key: &str,
    ) -> Result<ProgramId> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer
                .get_or_compile_program_pair(self.gl, vert_key, frag_key)
        }
    }

    pub(crate) fn ensure_depth_scene_target(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        let res = self.renderer.gl_res.as_mut().expect("gl_res initialized");
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            res.fbo_pool
                .ensure_depth_scene_target(self.gl, key, width, height)
        }
    }

    pub(crate) fn ensure_depth_scene_target_with_format(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        format: crate::fbo::TextureFormat,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        let res = self.renderer.gl_res.as_mut().expect("gl_res initialized");
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            res.fbo_pool
                .ensure_depth_scene_target_with_format(self.gl, key, width, height, format)
        }
    }

    pub(crate) fn ensure_depth_mrt_scene_target(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
    ) -> Result<(Framebuffer, Texture, Texture, Texture)> {
        let res = self.renderer.gl_res.as_mut().expect("gl_res initialized");
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            res.fbo_pool
                .ensure_depth_mrt_scene_target(self.gl, key, width, height)
        }
    }

    pub(crate) fn ensure_depth_mrt_scene_target_with_formats(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        color_format: crate::fbo::TextureFormat,
        aux_format: crate::fbo::TextureFormat,
    ) -> Result<(Framebuffer, Texture, Texture, Texture)> {
        let res = self.renderer.gl_res.as_mut().expect("gl_res initialized");
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            res.fbo_pool.ensure_depth_mrt_scene_target_with_formats(
                self.gl,
                key,
                width,
                height,
                color_format,
                aux_format,
            )
        }
    }

    pub(crate) fn ensure_depth_only_target(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
    ) -> Result<(Framebuffer, Texture)> {
        let res = self.renderer.gl_res.as_mut().expect("gl_res initialized");
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            res.fbo_pool
                .ensure_depth_only_target(self.gl, key, width, height)
        }
    }

    pub(crate) fn mesh_ctx(&self) -> crate::mesh::GlMeshCtx<'_> {
        // SAFETY: Active GL context and `GlStateGuard` invariant guaranteed by `ScenePassContext`.
        unsafe { crate::mesh::GlMeshCtx::from_active(self.gl) }
    }

    pub(crate) fn take_or_init_neon_street_meshes(
        &mut self,
    ) -> Result<scenes::neon_street::NeonStreetMeshes> {
        let existing = self
            .renderer
            .gl_res
            .as_mut()
            .expect("gl_res")
            .neon_street
            .take();
        match existing {
            Some(m) => Ok(m),
            None => scenes::neon_street::NeonStreetMeshes::new(self.mesh_ctx()),
        }
    }

    pub(crate) fn put_neon_street_meshes(&mut self, meshes: scenes::neon_street::NeonStreetMeshes) {
        if let Some(gl_res) = self.renderer.gl_res.as_mut() {
            gl_res.neon_street = Some(meshes);
        }
    }

    pub(crate) fn take_or_init_crt_wall_meshes(
        &mut self,
    ) -> Result<scenes::crt_wall::CrtWallMeshes> {
        let existing = self
            .renderer
            .gl_res
            .as_mut()
            .expect("gl_res")
            .crt_wall
            .take();
        match existing {
            Some(m) => Ok(m),
            None => scenes::crt_wall::CrtWallMeshes::new(self.mesh_ctx()),
        }
    }

    pub(crate) fn put_crt_wall_meshes(&mut self, meshes: scenes::crt_wall::CrtWallMeshes) {
        if let Some(gl_res) = self.renderer.gl_res.as_mut() {
            gl_res.crt_wall = Some(meshes);
        }
    }

    pub(crate) fn take_or_init_torii_sea_meshes(
        &mut self,
    ) -> Result<scenes::torii_sea::ToriiSeaMeshes> {
        let existing = self
            .renderer
            .gl_res
            .as_mut()
            .expect("gl_res")
            .torii_sea
            .take();
        match existing {
            Some(m) => Ok(m),
            None => scenes::torii_sea::ToriiSeaMeshes::new(self.mesh_ctx()),
        }
    }

    pub(crate) fn put_torii_sea_meshes(&mut self, meshes: scenes::torii_sea::ToriiSeaMeshes) {
        if let Some(gl_res) = self.renderer.gl_res.as_mut() {
            gl_res.torii_sea = Some(meshes);
        }
    }

    pub(crate) fn take_or_init_armillary_meshes(
        &mut self,
    ) -> Result<scenes::armillary::ArmillaryMeshes> {
        let existing = self
            .renderer
            .gl_res
            .as_mut()
            .expect("gl_res")
            .armillary
            .take();
        match existing {
            Some(m) => Ok(m),
            None => scenes::armillary::ArmillaryMeshes::new(self.mesh_ctx()),
        }
    }

    pub(crate) fn put_armillary_meshes(&mut self, meshes: scenes::armillary::ArmillaryMeshes) {
        if let Some(gl_res) = self.renderer.gl_res.as_mut() {
            gl_res.armillary = Some(meshes);
        }
    }

    pub(crate) fn take_or_init_emoji_tunnel_meshes(
        &mut self,
    ) -> Result<scenes::emoji_tunnel::EmojiTunnelMeshes> {
        let existing = self
            .renderer
            .gl_res
            .as_mut()
            .expect("gl_res")
            .emoji_tunnel
            .take();
        match existing {
            Some(m) => Ok(m),
            None => scenes::emoji_tunnel::EmojiTunnelMeshes::new(self.mesh_ctx()),
        }
    }

    pub(crate) fn put_emoji_tunnel_meshes(
        &mut self,
        meshes: scenes::emoji_tunnel::EmojiTunnelMeshes,
    ) {
        if let Some(gl_res) = self.renderer.gl_res.as_mut() {
            gl_res.emoji_tunnel = Some(meshes);
        }
    }

    pub(crate) fn take_or_init_growth_meshes(&mut self) -> Result<scenes::growth::GrowthMeshes> {
        let existing = self.renderer.gl_res.as_mut().expect("gl_res").growth.take();
        match existing {
            Some(m) => Ok(m),
            None => scenes::growth::GrowthMeshes::new(self.mesh_ctx()),
        }
    }

    pub(crate) fn put_growth_meshes(&mut self, meshes: scenes::growth::GrowthMeshes) {
        if let Some(gl_res) = self.renderer.gl_res.as_mut() {
            gl_res.growth = Some(meshes);
        }
    }

    pub(crate) fn ensure_target(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
    ) -> Result<(Framebuffer, Texture)> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe { self.renderer.ensure_target(self.gl, key, width, height) }
    }

    pub(crate) fn ensure_target_with_sampling(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture)> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer
                .ensure_target_with_sampling(self.gl, key, width, height, sampling)
        }
    }

    pub(crate) fn ensure_target_with_format(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        format: TextureFormat,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture)> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer
                .ensure_target_with_format(self.gl, key, width, height, format, sampling)
        }
    }

    #[allow(dead_code)]
    pub(crate) fn ensure_mrt_target(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        sampling0: TextureSampling,
        sampling1: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer
                .ensure_mrt_target(self.gl, key, width, height, sampling0, sampling1)
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(dead_code)]
    pub(crate) fn ensure_mrt_target_with_formats(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        format0: TextureFormat,
        sampling0: TextureSampling,
        format1: TextureFormat,
        sampling1: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer.ensure_mrt_target_with_formats(
                self.gl, key, width, height, format0, sampling0, format1, sampling1,
            )
        }
    }

    pub(crate) fn ensure_ping_pong(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer
                .ensure_ping_pong(self.gl, key, width, height, sampling)
        }
    }

    pub(crate) fn ensure_ping_pong_with_format(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        format: TextureFormat,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer
                .ensure_ping_pong_with_format(self.gl, key, width, height, format, sampling)
        }
    }

    pub(crate) fn mark_ping_pong_dirty(&mut self, key: &str) {
        self.renderer.mark_ping_pong_dirty(key);
    }

    pub(crate) fn swap_ping_pong(&mut self, key: &str) {
        self.renderer.swap_ping_pong(key);
    }

    pub(crate) fn bellamy_backdrop_key(&self) -> Option<(u32, u32, [u32; 4])> {
        self.renderer
            .gl_res
            .as_ref()
            .expect("gl_res")
            .bellamy_backdrop_key
    }

    pub(crate) fn set_bellamy_backdrop_key(&mut self, key: Option<(u32, u32, [u32; 4])>) {
        self.renderer
            .gl_res
            .as_mut()
            .expect("gl_res")
            .bellamy_backdrop_key = key;
    }

    pub(crate) fn get_or_load_asset_texture(
        &mut self,
        rel_path: &str,
        sampling: TextureSampling,
    ) -> Texture {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer
                .get_or_load_asset_texture(self.gl, rel_path, sampling)
        }
    }

    /// (emoji, sdf) atlas textures of Emoji Tunnel; they load together or not at all.
    pub(crate) fn get_or_load_emoji_atlas_pair(&mut self) -> (Texture, Texture) {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe { self.renderer.get_or_load_emoji_atlas_pair(self.gl) }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_hdr_post(
        &mut self,
        snapshot: &FrameSnapshot,
        profile: TierRenderProfile,
        out_fbo: Framebuffer,
        out_tex: Texture,
        out_w: u32,
        out_h: u32,
        _width: u32,
        _height: u32,
        bloom_scale: f32,
        destination: RenderDestination,
    ) -> Result<u32> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer.finish_post(
                self.gl,
                snapshot,
                profile,
                out_fbo,
                out_tex,
                out_w,
                out_h,
                self.target_width,
                self.target_height,
                bloom_scale,
                false,
                false,
                destination,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_sdr_post(
        &mut self,
        snapshot: &FrameSnapshot,
        profile: TierRenderProfile,
        out_fbo: Framebuffer,
        out_tex: Texture,
        out_w: u32,
        out_h: u32,
        _width: u32,
        _height: u32,
        nearest_blit: bool,
        destination: RenderDestination,
    ) -> Result<u32> {
        // SAFETY: Active GL context, `GlStateGuard`, and initialized `gl_res` guaranteed.
        unsafe {
            self.renderer.finish_post(
                self.gl,
                snapshot,
                profile,
                out_fbo,
                out_tex,
                out_w,
                out_h,
                self.target_width,
                self.target_height,
                0.0,
                true,
                nearest_blit,
                destination,
            )
        }
    }
}

/// Per-tier GPU rendering budget matching `TierProfile` in
/// `lib/providers/visualizer_tier.dart`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TierRenderProfile {
    pub tier: DeviceTier,
    pub tier_number: f32,
    pub max_raymarch_steps: f32,
    pub render_scale: f32,
    pub frame_quality: f32,
    pub enable_hdr: bool,
    pub bloom_levels: u32,
    pub rcas_strength: f32,
    pub enable_dof: bool,
    pub enable_trail_passes: bool,
}

impl TierRenderProfile {
    pub const fn from_tier(tier: DeviceTier) -> Self {
        match tier {
            DeviceTier::T0 => Self {
                tier,
                tier_number: 0.0,
                max_raymarch_steps: 16.0,
                render_scale: 0.50,
                frame_quality: 0.15,
                enable_hdr: false,
                bloom_levels: 0,
                rcas_strength: 0.25,
                enable_dof: false,
                enable_trail_passes: false,
            },
            DeviceTier::T1 => Self {
                tier,
                tier_number: 1.0,
                max_raymarch_steps: 28.0,
                render_scale: 0.50,
                frame_quality: 0.45,
                enable_hdr: false,
                bloom_levels: 0,
                rcas_strength: 0.20,
                enable_dof: false,
                enable_trail_passes: true,
            },
            DeviceTier::T2 => Self {
                tier,
                tier_number: 2.0,
                max_raymarch_steps: 48.0,
                render_scale: 0.85,
                frame_quality: 0.75,
                enable_hdr: true,
                bloom_levels: 2,
                rcas_strength: 0.15,
                enable_dof: true,
                enable_trail_passes: true,
            },
            DeviceTier::T3 => Self {
                tier,
                tier_number: 3.0,
                max_raymarch_steps: 64.0,
                render_scale: 1.00,
                frame_quality: 1.00,
                enable_hdr: true,
                bloom_levels: 3,
                rcas_strength: 0.0,
                enable_dof: true,
                enable_trail_passes: true,
            },
        }
    }
}

fn effective_frame_snapshot(
    snapshot: Arc<FrameSnapshot>,
    tier_override: Option<DeviceTier>,
    profile: TierRenderProfile,
) -> Arc<FrameSnapshot> {
    if tier_override.is_some() && (snapshot.quality - profile.frame_quality).abs() > f32::EPSILON {
        let mut overridden = (*snapshot).clone();
        overridden.quality = profile.frame_quality;
        Arc::new(overridden)
    } else {
        snapshot
    }
}

/// Transition kind for a plain fade (`KIND_FADE` in `visualizer/src/transition.rs`).
const TRANSITION_KIND_FADE: u32 = 0;

/// Returns whether `composite.frag` is needed for this frame, or whether the
/// scene's already-SDR output can bypass `composite.frag` directly.
///
/// Matches `compositePassNeeded` from `shader_graph_renderer.dart`: a fade with
/// `progress == 0.0` (`Plan::Keep` between cuts) changes nothing and does not
/// force `composite.frag`.
pub(crate) fn composite_pass_needed(
    scene_already_sdr: bool,
    transition: Option<&TransitionUniforms>,
) -> bool {
    if !scene_already_sdr {
        return true;
    }
    match transition {
        None => false,
        Some(t) => t.kind != TRANSITION_KIND_FADE || t.progress > 0.0,
    }
}

/// Prepared frame state for a scene render pass.
pub(crate) struct SceneFramePrep {
    pub snapshot: Arc<FrameSnapshot>,
    pub state_height: u32,
    pub profile: TierRenderProfile,
}

/// Output destination for the final render pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderDestination {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RenderDestinationKind {
    InternalTexture,
    BoundSurface,
    ExternalFbo,
}

impl RenderDestination {
    fn kind(self) -> RenderDestinationKind {
        match self {
            Self::InternalTexture => RenderDestinationKind::InternalTexture,
            Self::BoundSurface { .. } => RenderDestinationKind::BoundSurface,
            Self::ExternalFbo { .. } => RenderDestinationKind::ExternalFbo,
        }
    }

    fn flip_y(self) -> bool {
        match self {
            Self::InternalTexture => false,
            Self::BoundSurface { flip_y } | Self::ExternalFbo { flip_y, .. } => flip_y,
        }
    }
}

/// Outcome of a single [`GlVisualizerRenderer`] render tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderFrameOutcome {
    /// Full frame completed and written to the target texture/surface/FBO;
    /// host should present / swap (`markTextureFrameAvailable`).
    Presented { texture_id: u32 },
    /// T0 AB-frame Phase A completed: low-res scene rendered into the
    /// offscreen scene FBO and flushed, deferring upscale/post/present to
    /// Phase B on the next VSync. Host must NOT present or swap.
    DeferredPhaseA,
}

/// Cached offscreen scene state prepared during T0 AB-frame Phase A and
/// consumed by `finish_post_now` during Phase B on the following VSync.
#[derive(Clone, Debug)]
struct PendingAbFrame {
    scene: ActiveScene,
    tier: DeviceTier,
    width: u32,
    height: u32,
    destination_kind: RenderDestinationKind,
    flip_y: bool,
    out_fbo: Framebuffer,
    out_tex: Texture,
    out_w: u32,
    out_h: u32,
    snapshot: Arc<FrameSnapshot>,
    profile: TierRenderProfile,
    normalized_post: [f32; 16],
    bloom_scale: f32,
    bypass_tone_map: bool,
    nearest_blit: bool,
}

impl PendingAbFrame {
    fn matches(
        &self,
        scene: ActiveScene,
        tier: DeviceTier,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> bool {
        self.scene == scene
            && self.tier == tier
            && self.width == width
            && self.height == height
            && self.destination_kind == destination.kind()
            && self.flip_y == destination.flip_y()
    }
}

/// Compute the internal offscreen scene dimensions for `(scene, tier)`.
///
/// On `T0` and `T1`, non-pixel-art continuous 3D scenes render internally at
/// `0.5x` (`(width / 2).max(2) x (height / 2).max(2)`) so `finish_post`
/// upscales 2x via `SceneCnn` (and activates T0 AB-frame time-slicing).
/// Pixel-art scenes (`Paperclip`, `Meadow`) keep their own internal grids.
pub(crate) fn internal_scene_dimensions(
    scene: ActiveScene,
    tier: DeviceTier,
    width: u32,
    height: u32,
    halfres_enabled: bool,
) -> (u32, u32) {
    if halfres_enabled
        && matches!(tier, DeviceTier::T0 | DeviceTier::T1)
        && !matches!(
            scene,
            ActiveScene::Paperclip
                | ActiveScene::Meadow
                | ActiveScene::Validation
                | ActiveScene::Lyrics
                | ActiveScene::CoverWall
        )
    {
        ((width / 2).max(2), (height / 2).max(2))
    } else {
        (width, height)
    }
}

/// Compute the effective internal render scale uploaded in `uTierInfo.z` and
/// packed into `uFrame`, reflecting whether the current pass actually renders
/// at half-res (`< 0.75`) or native `1.0x`.
pub(crate) fn effective_render_scale(
    scene_w: u32,
    target_width: u32,
    internal_halfres_enabled: bool,
    render_scale_override: Option<f32>,
) -> f32 {
    if let Some(scale) = render_scale_override.filter(|s| s.is_finite()) {
        scale.clamp(0.0, 1.0)
    } else if !internal_halfres_enabled {
        1.0
    } else {
        (scene_w as f32 / target_width.max(1) as f32).clamp(0.0, 1.0)
    }
}

/// Returns whether `RenderDestination::InternalTexture` may return `<scene>:out`
/// directly when `out_w == width && out_h == height` and `composite.frag` is
/// bypassed.
///
/// Any scene that can resize `<scene>:out` on a same-resolution tier switch
/// (every scene other than `ActiveScene::Meadow`, such as `ActiveScene::Bellamy`
/// switching T2/T3 -> T0) must present via `"final"` instead so `"final"` is
/// never destroyed or recycled by Phase A at unchanged output dimensions.
pub(crate) fn can_present_scene_out_directly_in_internal_texture(scene: ActiveScene) -> bool {
    matches!(scene, ActiveScene::Meadow)
}

/// Returns whether a render tick should defer upscale/post/present to Phase B
/// of T0 AB-frame offscreen time-slicing.
///
/// Only activates on `DeviceTier::T0` when AB-slicing is enabled and the scene
/// rendered into a downscaled offscreen FBO (`out_w < width || out_h < height`).
/// T1/T2/T3 and full-resolution passes always run the single-tick path.
pub(crate) fn should_defer_ab_phase_a(
    tier: DeviceTier,
    out_w: u32,
    out_h: u32,
    width: u32,
    height: u32,
    ab_slicing_enabled: bool,
) -> bool {
    ab_slicing_enabled && tier == DeviceTier::T0 && (out_w < width || out_h < height)
}

fn should_enable_hot_reload_for_env(is_debug: bool, env_val: Option<&str>) -> bool {
    if is_debug {
        env_val != Some("0")
    } else {
        env_val == Some("1")
    }
}

fn should_enable_hot_reload(shader_dir: &Path) -> bool {
    if shader_dir.as_os_str().is_empty() || !shader_dir.is_dir() {
        return false;
    }
    should_enable_hot_reload_for_env(
        cfg!(debug_assertions),
        std::env::var("RUNE_GL_HOT_RELOAD").ok().as_deref(),
    )
}

struct WarmupSession {
    tier: DeviceTier,
    steps: Vec<WarmupStep>,
    next_step: usize,
    estimator: CompileProgressEstimator,
}

/// Multi-pass native OpenGL visualizer renderer.
pub struct GlVisualizerRenderer {
    shader_dir: PathBuf,
    asset_dir: PathBuf,
    cache_dir: Option<PathBuf>,
    hot_reload_enabled: bool,
    last_hot_reload_check: Instant,
    active_scene: ActiveScene,
    tier_override: Option<DeviceTier>,
    ab_slicing_enabled: bool,
    internal_halfres_enabled: bool,
    render_scale_override: Option<f32>,
    pending_ab_frame: Option<PendingAbFrame>,
    pending_ping_pong_clear: bool,
    start_instant: Instant,
    cached_packed_key: Option<(u64, u32, u32, DeviceTier, u32)>,
    packed_scratch: PackedFrameData,
    current_snapshot: Option<Arc<FrameSnapshot>>,
    warmup_snapshot_override: Option<Arc<FrameSnapshot>>,
    warmup_session: Option<WarmupSession>,
    upscaler: UpscalerPipeline,
    lyrics: LyricsGlRenderer,
    cover_wall: CoverWallGlRenderer,
    lyrics_overlay_enabled: bool,
    gl_res: Option<GlResources>,
}

impl GlVisualizerRenderer {
    pub fn new(shader_dir: PathBuf, asset_dir: PathBuf, cache_dir: Option<PathBuf>) -> Self {
        let hot_reload_enabled = should_enable_hot_reload(&shader_dir);
        let now = Instant::now();
        Self {
            shader_dir,
            asset_dir,
            cache_dir,
            hot_reload_enabled,
            last_hot_reload_check: now,
            active_scene: ActiveScene::Growth,
            tier_override: None,
            ab_slicing_enabled: true,
            internal_halfres_enabled: true,
            render_scale_override: None,
            pending_ab_frame: None,
            pending_ping_pong_clear: false,
            start_instant: now,
            cached_packed_key: None,
            packed_scratch: PackedFrameData::default(),
            current_snapshot: None,
            warmup_snapshot_override: None,
            warmup_session: None,
            upscaler: UpscalerPipeline::new(),
            lyrics: LyricsGlRenderer::new(),
            cover_wall: CoverWallGlRenderer::new(),
            lyrics_overlay_enabled: false,
            gl_res: None,
        }
    }

    /// Access the unified native GL lyrics renderer for queuing uploads or frames.
    pub fn lyrics_mut(&mut self) -> &mut LyricsGlRenderer {
        &mut self.lyrics
    }

    /// Access the unified native GL cover wall renderer for params or texture uploads.
    pub fn cover_wall_mut(&mut self) -> &mut CoverWallGlRenderer {
        &mut self.cover_wall
    }

    /// Read-only access to the cover wall renderer.
    pub fn cover_wall(&self) -> &CoverWallGlRenderer {
        &self.cover_wall
    }

    /// Enable or disable compositing the native GL lyrics overlay on top of
    /// any active background scene (including `ActiveScene::CoverWall` and any
    /// audio visualizer scene) inside the same FBO and EGL context.
    pub fn set_lyrics_overlay_enabled(&mut self, enabled: bool) {
        self.lyrics_overlay_enabled = enabled;
    }

    /// Returns whether the composited lyrics overlay pass is enabled.
    pub fn lyrics_overlay_enabled(&self) -> bool {
        self.lyrics_overlay_enabled
    }

    /// Returns `true` when the unified lyrics overlay pass should run on top
    /// of the active background scene for this frame.
    #[inline]
    pub fn should_render_lyrics_overlay(&self) -> bool {
        self.lyrics_overlay_enabled
            && self.active_scene != ActiveScene::Lyrics
            && self.lyrics.has_frame()
    }

    /// Enable or disable T0 AB-frame offscreen time-slicing. Disabling clears
    /// any pending Phase A frame so the next tick renders a full frame.
    pub fn set_ab_slicing_enabled(&mut self, enabled: bool) {
        self.ab_slicing_enabled = enabled;
        if !enabled {
            self.pending_ab_frame = None;
        }
    }

    /// Returns whether T0 AB-frame offscreen time-slicing is enabled.
    pub fn ab_slicing_enabled(&self) -> bool {
        self.ab_slicing_enabled
    }

    /// Enable or disable GL-side `0.5x` internal rendering for continuous 3D
    /// scenes on T0 and T1. Disabling renders scenes directly at target
    /// dimensions (used by offline dataset capture).
    pub fn set_internal_halfres_enabled(&mut self, enabled: bool) {
        self.internal_halfres_enabled = enabled;
        self.pending_ab_frame = None;
        self.cached_packed_key = None;
    }

    /// Returns whether GL-side `0.5x` internal rendering is enabled on T0/T1.
    pub fn internal_halfres_enabled(&self) -> bool {
        self.internal_halfres_enabled
    }

    /// Override the effective render scale uploaded in `uTierInfo.z` and
    /// packed into `uFrame`. When `Some(s)`, `effective_render_scale` uses
    /// `s.clamp(0.0, 1.0)` instead of `1.0` (used by offline LR capture so
    /// scenes like `torii-sea` match runtime `0.5x` half-res rendering).
    pub fn set_render_scale_override(&mut self, scale: Option<f32>) {
        if self.render_scale_override.map(f32::to_bits) != scale.map(f32::to_bits) {
            self.render_scale_override = scale;
            self.cached_packed_key = None;
            self.pending_ab_frame = None;
        }
    }

    /// Returns `true` when Phase A has rendered a low-res scene into the
    /// offscreen FBO and Phase B is pending on the next VSync.
    pub fn has_pending_ab_frame(&self) -> bool {
        self.pending_ab_frame.is_some()
    }

    /// Returns whether the active GL context advertises
    /// `GL_KHR_parallel_shader_compile` or `GL_ARB_parallel_shader_compile`.
    pub fn parallel_shader_compile_supported(&self) -> bool {
        self.gl_res
            .as_ref()
            .is_some_and(|res| res.parallel_shader_compile_supported)
    }

    /// Begin a stepped foreground shader warmup session covering all 9 GPU
    /// scenes for `tier`.
    pub fn begin_warmup(&mut self, tier: DeviceTier) -> WarmupProgress {
        let backend = self
            .gl_res
            .as_ref()
            .map(|res| {
                WarmupBackend::detect(
                    res.cache.gl_vendor(),
                    res.cache.gl_renderer(),
                    res.cache.gl_version(),
                )
            })
            .unwrap_or(WarmupBackend::MesaGles);
        let steps = build_warmup_plan(tier);
        let estimator = CompileProgressEstimator::from_plan(&steps, backend);
        let progress = estimator.snapshot();
        self.warmup_session = Some(WarmupSession {
            tier,
            steps,
            next_step: 0,
            estimator,
        });
        progress
    }

    /// Execute one foreground warmup step at `32x32` into an offscreen FBO so
    /// real FBO formats, VAO layouts, transform-feedback varyings, and
    /// post-draw `ProgramBinaryState` refreshes all run identically to live
    /// rendering.
    ///
    /// Updates [`CompileProgressEstimator`] and persists
    /// `<cache_dir>/warmup_manifest.json` upon completing the final step.
    ///
    /// # Safety
    /// Must be called on a thread with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn step_warmup(&mut self, gl: &glow::Context) -> Result<WarmupProgress> {
        unsafe { self.ensure_gl_initialized(gl) }?;

        // Reconcile the weight backend if `begin_warmup` was called before GL
        // initialization completed.
        if let (Some(res), Some(session)) = (self.gl_res.as_ref(), self.warmup_session.as_mut()) {
            let detected = WarmupBackend::detect(
                res.cache.gl_vendor(),
                res.cache.gl_renderer(),
                res.cache.gl_version(),
            );
            session
                .estimator
                .reconfigure_backend(&session.steps, detected);
        }

        let (tier, scene, snapshot) = {
            let Some(session) = self.warmup_session.as_ref() else {
                bail!("Warmup session has not been started; call begin_warmup first");
            };
            if session.next_step >= session.steps.len() {
                return Ok(session.estimator.snapshot());
            }
            let step = &session.steps[session.next_step];
            (session.tier, step.scene, Arc::new(step.snapshot.clone()))
        };

        let prev_scene = self.active_scene;
        let prev_tier_override = self.tier_override;
        let prev_snapshot = self.current_snapshot.take();

        self.active_scene = scene;
        self.tier_override = Some(tier);
        self.warmup_snapshot_override = Some(snapshot);
        self.pending_ab_frame = None;
        self.pending_ping_pong_clear = true;
        self.cached_packed_key = None;

        let started = Instant::now();
        let render_result = unsafe {
            self.render_with_destination_outcome(
                gl,
                WARMUP_RENDER_SIZE,
                WARMUP_RENDER_SIZE,
                RenderDestination::InternalTexture,
            )
        };
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

        self.warmup_snapshot_override = None;
        self.active_scene = prev_scene;
        self.tier_override = prev_tier_override;
        self.current_snapshot = prev_snapshot;
        self.pending_ab_frame = None;
        self.pending_ping_pong_clear = true;
        self.cached_packed_key = None;

        render_result?;

        let (progress, finished_tier) = {
            let session = self
                .warmup_session
                .as_mut()
                .expect("warmup_session active during step");
            session.next_step += 1;
            let progress = session.estimator.record_step(elapsed_ms);
            (progress, progress.is_complete.then_some(session.tier))
        };

        if let (Some(done_tier), Some(cache_dir), Some(res)) = (
            finished_tier,
            self.cache_dir.as_deref(),
            self.gl_res.as_ref(),
        ) {
            let manifest = WarmupManifest::new(
                res.cache.gl_vendor(),
                res.cache.gl_renderer(),
                res.cache.gl_version(),
                res.dialect,
                done_tier,
            );
            if let Err(err) = manifest.write_atomic(cache_dir) {
                warn!("Failed to persist warmup manifest: {err:#}");
            }
        }

        Ok(progress)
    }

    /// Return the current foreground warmup progress snapshot, if a warmup
    /// session has been started.
    pub fn warmup_progress(&self) -> Option<WarmupProgress> {
        self.warmup_session
            .as_ref()
            .map(|session| session.estimator.snapshot())
    }

    /// Dump measured normalized warmup weights as JSON for `--dump-weights`,
    /// if a warmup session has been started.
    pub fn warmup_weights_json(&self) -> Option<String> {
        self.warmup_session
            .as_ref()
            .map(|session| session.estimator.dump_weights_json())
    }

    /// Override the device tier used for shader routing and post-processing
    /// (primarily for tests and benchmarks). `None` follows `snapshot.tier`.
    pub fn set_tier_override(&mut self, tier: Option<DeviceTier>) {
        if self.tier_override != tier {
            self.tier_override = tier;
            self.pending_ab_frame = None;
            self.cached_packed_key = None;
        }
    }

    /// Returns the active manual tier override, if set.
    pub fn tier_override(&self) -> Option<DeviceTier> {
        self.tier_override
    }

    /// Check all loaded on-disk shaders (and their transitive `#include`
    /// dependencies) for modification timestamp changes, recompiling and
    /// swapping any modified program in place. Failed compiles keep the
    /// previous working program alive without crashing or blacking out.
    ///
    /// Returns the number of programs successfully hot-reloaded.
    ///
    /// # Safety
    /// Must be called on a thread with the owning OpenGL / OpenGL ES context current.
    pub unsafe fn reload_shaders(&mut self, gl: &glow::Context) -> usize {
        if self.gl_res.is_none() || self.shader_dir.as_os_str().is_empty() {
            return 0;
        }
        let is_core_gl = unsafe { self.is_core_gl(gl) };
        let _guard = unsafe { GlStateGuard::capture(gl, is_core_gl) };
        let reloaded = unsafe { self.reload_shaders_locked(gl) };
        if reloaded > 0 {
            self.pending_ab_frame = None;
        }
        reloaded
    }

    unsafe fn reload_shaders_locked(&mut self, gl: &glow::Context) -> usize {
        let Some(res) = self.gl_res.as_mut() else {
            return 0;
        };
        let changed_indices: Vec<(ProgramId, String, Option<String>, String)> = res
            .programs
            .iter()
            .enumerate()
            .filter(|(_, loaded)| loaded.watch.as_ref().is_some_and(ShaderWatch::has_changed))
            .map(|(idx, loaded)| {
                (
                    ProgramId(idx),
                    loaded.key.clone(),
                    loaded.vert_key.clone(),
                    loaded.frag_key.clone(),
                )
            })
            .collect();
        if changed_indices.is_empty() {
            return 0;
        }

        let dialect = res.dialect;
        let fullscreen_vert = fullscreen_vertex_shader(dialect);
        // Use DirShaderProvider (not FallbackShaderProvider) so a transiently
        // missing/empty file during an editor's atomic save fails cleanly and
        // keeps the previous working program alive instead of silently
        // reverting to the compile-time embedded shader.
        let provider = DirShaderProvider::new(&self.shader_dir);
        let mut reloaded = 0_usize;

        for (prog_id, key, vert_key, frag_key) in changed_indices {
            let result = (|| -> Result<_> {
                let (vert_src, mut deps) = if let Some(vk) = vert_key.as_deref() {
                    let vp = preprocess_vertex_shader_with_deps(&provider, vk, dialect)?;
                    (vp.source, vp.dependencies)
                } else {
                    (fullscreen_vert.to_string(), Vec::new())
                };
                let fp = preprocess_fragment_shader_with_deps(&provider, &frag_key, dialect)?;
                for d in fp.dependencies {
                    if !deps.contains(&d) {
                        deps.push(d);
                    }
                }
                let (prog, binary_state) = unsafe {
                    res.cache
                        .compile_or_load_program_with_state(gl, &vert_src, &fp.source)
                }
                .with_context(|| format!("Failed to compile hot-reloaded shader '{key}'"))?;
                Ok((prog, binary_state, deps))
            })();

            match result {
                Ok((new_prog, new_binary_state, deps)) => {
                    let loaded = &mut res.programs[prog_id.0];
                    let old_prog = loaded.program;
                    loaded.program = new_prog;
                    loaded.watch = Some(ShaderWatch::capture(&self.shader_dir, &deps));
                    loaded.common_uniforms = unsafe { CommonUniforms::query(gl, new_prog) };
                    loaded.uniform_locations.borrow_mut().clear();
                    loaded.sampler_units.borrow_mut().clear();
                    *loaded.binary_state.borrow_mut() = new_binary_state;
                    if res.active_program.get() == Some(prog_id) {
                        res.active_program.set(None);
                    }
                    if key == "bellamy_backdrop.frag" {
                        res.bellamy_backdrop_key = None;
                    }
                    unsafe { gl.delete_program(old_prog) };
                    reloaded += 1;
                    info!("Hot-reloaded GL shader '{key}'");
                }
                Err(err) => {
                    warn!(
                        "Shader hot-reload failed for '{key}' (keeping previous working program): {err:#}"
                    );
                    if let Some(watch) = res.programs[prog_id.0].watch.as_mut() {
                        watch.refresh();
                    }
                }
            }
        }

        reloaded
    }

    pub fn active_scene(&self) -> ActiveScene {
        self.active_scene
    }

    pub fn meadow_stats(&self) -> Option<scenes::meadow::MeadowDrawStats> {
        self.gl_res
            .as_ref()
            .and_then(|res| res.meadow.as_ref())
            .map(scenes::meadow::MeadowScene::last_stats)
    }

    pub fn set_scene(&mut self, scene_id: &str) -> Result<()> {
        let Some(scene) = ActiveScene::parse(scene_id) else {
            bail!("Unsupported native GL scene '{scene_id}'");
        };
        if self.active_scene != scene {
            self.active_scene = scene;
            self.pending_ab_frame = None;
            self.pending_ping_pong_clear = true;
            self.cached_packed_key = None;
        }
        Ok(())
    }

    /// Render the active scene at `width x height` and return the final GL `TEXTURE_2D` ID
    /// (`0` if T0 AB-frame Phase A deferred presentation to the next VSync).
    ///
    /// # Safety
    /// Must be called on a thread with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn render(&mut self, gl: &glow::Context, width: u32, height: u32) -> Result<u32> {
        match unsafe { self.render_outcome(gl, width, height) }? {
            RenderFrameOutcome::Presented { texture_id } => Ok(texture_id),
            RenderFrameOutcome::DeferredPhaseA => Ok(0),
        }
    }

    /// Render the active scene at `width x height` into an internal texture,
    /// returning whether the frame was presented or deferred as T0 Phase A.
    ///
    /// # Safety
    /// Must be called on a thread with a valid, current OpenGL / OpenGL ES context.
    pub unsafe fn render_outcome(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
    ) -> Result<RenderFrameOutcome> {
        unsafe {
            self.render_with_destination_outcome(
                gl,
                width,
                height,
                RenderDestination::InternalTexture,
            )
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
        let _ = unsafe { self.render_to_surface_outcome(gl, width, height, flip_y) }?;
        Ok(())
    }

    /// Render the active scene at `width x height` directly into the currently
    /// bound default framebuffer (`FBO 0`), returning whether the frame was
    /// presented or deferred as T0 Phase A.
    ///
    /// # Safety
    /// Must be called on a thread with a valid, current OpenGL / OpenGL ES context
    /// and a bound target surface on `FBO 0`.
    pub unsafe fn render_to_surface_outcome(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> Result<RenderFrameOutcome> {
        unsafe {
            self.render_with_destination_outcome(
                gl,
                width,
                height,
                RenderDestination::BoundSurface { flip_y },
            )
        }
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
        let _ = unsafe { self.render_to_fbo_outcome(gl, fbo_id, width, height, flip_y) }?;
        Ok(())
    }

    /// Render the active scene at `width x height` directly into a caller-owned
    /// framebuffer object (`fbo_id`, where `0` targets the default framebuffer),
    /// returning whether the frame was presented or deferred as T0 Phase A.
    ///
    /// # Safety
    /// Must be called on a thread with a valid, current OpenGL / OpenGL ES context
    /// and a complete framebuffer object `fbo_id` (or `0` for the default FBO).
    pub unsafe fn render_to_fbo_outcome(
        &mut self,
        gl: &glow::Context,
        fbo_id: u32,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> Result<RenderFrameOutcome> {
        let fbo = NonZeroU32::new(fbo_id).map(NativeFramebuffer);
        unsafe {
            self.render_with_destination_outcome(
                gl,
                width,
                height,
                RenderDestination::ExternalFbo { fbo, flip_y },
            )
        }
    }

    /// Render an explicit [`FrameSnapshot`] directly into a caller-owned
    /// framebuffer object (`fbo_id`) at `width x height` using `tier`, without
    /// touching global snapshot state.
    ///
    /// # Safety
    /// Must be called on a thread with a valid, current OpenGL / OpenGL ES context
    /// and a complete framebuffer object `fbo_id` (or `0` for the default FBO).
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn render_snapshot_to_fbo(
        &mut self,
        gl: &glow::Context,
        snapshot: Arc<FrameSnapshot>,
        tier: DeviceTier,
        fbo_id: u32,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> Result<()> {
        let prev_snapshot = self.warmup_snapshot_override.replace(snapshot);
        let prev_tier = self.tier_override;
        self.pending_ab_frame = None;
        self.set_tier_override(Some(tier));
        let res = unsafe { self.render_to_fbo(gl, fbo_id, width, height, flip_y) };
        self.warmup_snapshot_override = prev_snapshot;
        self.pending_ab_frame = None;
        self.set_tier_override(prev_tier);
        res
    }

    unsafe fn is_core_gl(&self, gl: &glow::Context) -> bool {
        if let Some(res) = self.gl_res.as_ref() {
            return res.dialect == GlslDialect::Core330;
        }
        let version = unsafe { gl.get_parameter_string(glow::VERSION) };
        !version.starts_with("OpenGL ES")
    }

    #[inline]
    pub(crate) fn should_capture_gl_state_guard(destination: RenderDestination) -> bool {
        !matches!(destination, RenderDestination::BoundSurface { .. })
    }

    unsafe fn render_with_destination_outcome(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> Result<RenderFrameOutcome> {
        let width = width.max(2);
        let height = height.max(2);

        let is_core_gl = unsafe { self.is_core_gl(gl) };
        let isolated_context = !Self::should_capture_gl_state_guard(destination);
        let _guard = if isolated_context {
            unsafe { GlStateGuard::apply_clean_baseline(gl, is_core_gl) };
            None
        } else {
            Some(unsafe { GlStateGuard::capture(gl, is_core_gl) })
        };
        unsafe { self.ensure_gl_initialized(gl) }?;

        if self.hot_reload_enabled && self.last_hot_reload_check.elapsed() >= HOT_RELOAD_INTERVAL {
            self.last_hot_reload_check = Instant::now();
            if unsafe { self.reload_shaders_locked(gl) } > 0 {
                self.pending_ab_frame = None;
            }
        }

        if self.pending_ping_pong_clear {
            if let Some(res) = self.gl_res.as_mut() {
                unsafe { res.fbo_pool.clear_all_ping_pong(gl) };
            }
            self.pending_ping_pong_clear = false;
            self.pending_ab_frame = None;
        }

        self.gl_res.as_ref().expect("gl_res").reset_frame_state();
        self.current_snapshot = self
            .warmup_snapshot_override
            .clone()
            .or_else(|| latest_snapshot().map(|p| p.snapshot));

        let effective_tier = self.tier_override.unwrap_or_else(|| {
            self.current_snapshot
                .as_ref()
                .map(|s| s.tier)
                .unwrap_or(DeviceTier::T2)
        });

        // T0 AB-frame Phase B: if Phase A prepared a matching offscreen scene
        // FBO on the previous VSync, skip scene rendering and finish upscale /
        // post / present directly from the cached offscreen FBO.
        if let Some(pending) = self.pending_ab_frame.take() {
            if self.ab_slicing_enabled
                && self.warmup_snapshot_override.is_none()
                && pending.matches(
                    self.active_scene,
                    effective_tier,
                    width,
                    height,
                    destination,
                )
            {
                self.packed_scratch.normalized_post = pending.normalized_post;
                let texture_id = unsafe {
                    self.finish_post_now(
                        gl,
                        &pending.snapshot,
                        pending.profile,
                        pending.out_fbo,
                        pending.out_tex,
                        pending.out_w,
                        pending.out_h,
                        pending.width,
                        pending.height,
                        pending.bloom_scale,
                        pending.bypass_tone_map,
                        pending.nearest_blit,
                        destination,
                    )
                }?;
                return Ok(RenderFrameOutcome::Presented { texture_id });
            }

            // State changed (resize, scene switch, tier change, flip_y change,
            // or AB-slicing disabled) before Phase B ran: discard the stale
            // offscreen scene FBO cleanly and fall through to a fresh render.
            if self.gl_res.as_ref().is_some_and(|r| r.supports_invalidate) {
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(pending.out_fbo));
                    invalidate_color_attachments(gl, 1);
                }
            }
        }

        let mut cover_wall_fbo: Option<Framebuffer> = None;
        let texture_id = match self.active_scene {
            ActiveScene::Validation => unsafe {
                self.render_validation(gl, width, height, destination)
            },
            ActiveScene::Lyrics => {
                let (dialect, empty_vao) = {
                    let res = self.gl_res.as_ref().expect("gl_res");
                    (res.dialect, res.empty_vao)
                };
                unsafe {
                    if isolated_context {
                        self.lyrics.render_isolated(
                            gl,
                            dialect,
                            empty_vao,
                            width,
                            height,
                            destination,
                        )
                    } else {
                        self.lyrics
                            .render(gl, dialect, empty_vao, width, height, destination)
                    }
                }
            }
            ActiveScene::CoverWall => {
                let (dialect, empty_vao) = {
                    let res = self.gl_res.as_ref().expect("gl_res");
                    (res.dialect, res.empty_vao)
                };
                let use_bg_cache = self.should_render_lyrics_overlay();
                unsafe {
                    self.cover_wall
                        .render_with_cache(
                            gl,
                            dialect,
                            empty_vao,
                            width,
                            height,
                            destination,
                            use_bg_cache,
                        )
                        .map(|(fbo, tex_id)| {
                            cover_wall_fbo = fbo;
                            tex_id
                        })
                }
            }
            scene => {
                let (scene_w, scene_h) = internal_scene_dimensions(
                    scene,
                    effective_tier,
                    width,
                    height,
                    self.internal_halfres_enabled,
                );
                // SAFETY: `gl` is current, `_guard` is active for this scope,
                // and `ensure_gl_initialized` succeeded above.
                let mut ctx = unsafe { ScenePassContext::new(self, gl, width, height) };
                match scene {
                    ActiveScene::Validation | ActiveScene::Lyrics | ActiveScene::CoverWall => {
                        unreachable!()
                    }
                    ActiveScene::Growth => {
                        scenes::growth::render(&mut ctx, scene_w, scene_h, destination)
                    }
                    ActiveScene::Armillary => {
                        scenes::armillary::render(&mut ctx, scene_w, scene_h, destination)
                    }
                    ActiveScene::Bellamy => {
                        scenes::bellamy::render(&mut ctx, scene_w, scene_h, destination)
                    }
                    ActiveScene::CrtWall => {
                        scenes::crt_wall::render(&mut ctx, scene_w, scene_h, destination)
                    }
                    ActiveScene::EmojiTunnel => {
                        scenes::emoji_tunnel::render(&mut ctx, scene_w, scene_h, destination)
                    }
                    ActiveScene::Meadow => {
                        let mut meadow =
                            match ctx.renderer.gl_res.as_mut().expect("gl_res").meadow.take() {
                                Some(meadow) => meadow,
                                None => {
                                    let seed = ctx.snapshot().map(|s| s.seed).unwrap_or(1);
                                    scenes::meadow::MeadowScene::new(&ctx, seed)?
                                }
                            };
                        let res = meadow.render(&mut ctx, scene_w, scene_h, destination);
                        if let Some(gl_res) = ctx.renderer.gl_res.as_mut() {
                            gl_res.meadow = Some(meadow);
                        }
                        res
                    }
                    ActiveScene::NeonStreet => {
                        scenes::neon_street::render(&mut ctx, scene_w, scene_h, destination)
                    }
                    ActiveScene::Paperclip => {
                        scenes::paperclip::render(&mut ctx, scene_w, scene_h, destination)
                    }
                    ActiveScene::ToriiSea => {
                        scenes::torii_sea::render(&mut ctx, scene_w, scene_h, destination)
                    }
                }
            }
        }?;

        if self.pending_ab_frame.is_some() {
            return Ok(RenderFrameOutcome::DeferredPhaseA);
        }

        // Single-context unified pass: composite lyrics directly onto the same
        // target FBO / EGL surface immediately after the background scene.
        if self.should_render_lyrics_overlay() {
            let (dialect, empty_vao) = {
                let res = self.gl_res.as_ref().expect("gl_res");
                (res.dialect, res.empty_vao)
            };
            let overlay_dest = match destination {
                RenderDestination::InternalTexture => {
                    cover_wall_fbo.map(|fbo| RenderDestination::ExternalFbo {
                        fbo: Some(fbo),
                        flip_y: false,
                    })
                }
                other => Some(other),
            };
            if let Some(dest) = overlay_dest {
                unsafe {
                    if isolated_context {
                        self.lyrics
                            .render_overlay_isolated(gl, dialect, empty_vao, width, height, dest)?;
                    } else {
                        self.lyrics
                            .render_overlay(gl, dialect, empty_vao, width, height, dest)?;
                    }
                }
            }
        }

        Ok(RenderFrameOutcome::Presented { texture_id })
    }

    /// Release all GPU resources owned by this renderer.
    ///
    /// # Safety
    /// Must be called on a thread with the owning GL context current.
    pub unsafe fn destroy(&mut self, gl: &glow::Context) {
        self.pending_ab_frame = None;
        let Some(mut res) = self.gl_res.take() else {
            return;
        };
        let _guard = unsafe { GlStateGuard::capture(gl, res.dialect == GlslDialect::Core330) };
        unsafe {
            if let Some(mut meadow) = res.meadow.take() {
                meadow.destroy(gl);
            }
            let mesh_ctx = crate::mesh::GlMeshCtx::from_active(gl);
            if let Some(mut crt_wall) = res.crt_wall.take() {
                crt_wall.destroy(mesh_ctx);
            }
            if let Some(mut neon_street) = res.neon_street.take() {
                neon_street.destroy(mesh_ctx);
            }
            if let Some(mut torii_sea) = res.torii_sea.take() {
                torii_sea.destroy(mesh_ctx);
            }
            if let Some(mut armillary) = res.armillary.take() {
                armillary.destroy(mesh_ctx);
            }
            if let Some(mut growth) = res.growth.take() {
                growth.destroy(mesh_ctx);
            }
            if let Some(mut emoji_tunnel) = res.emoji_tunnel.take() {
                emoji_tunnel.destroy(mesh_ctx);
            }
            self.upscaler.destroy(gl);
            self.lyrics.destroy(gl);
            self.cover_wall.destroy(gl);
            res.fbo_pool.destroy_all(gl);
            for loaded in &res.programs {
                gl.delete_program(loaded.program);
            }
            for &tex in res.assets.values() {
                gl.delete_texture(tex);
            }
            res.covers.destroy(gl);
            res.state_tex.destroy(gl);
            gl.delete_texture(res.fallback_tex);
            gl.delete_texture(res.transparent_fallback_tex);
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
        let supports_invalidate = supports_invalidate_framebuffer(gl);
        let exts = gl.supported_extensions();
        let parallel_shader_compile_supported = exts.contains("GL_KHR_parallel_shader_compile")
            || exts.contains("GL_ARB_parallel_shader_compile");
        if parallel_shader_compile_supported {
            unsafe { gl.max_shader_compiler_threads(0xFFFF_FFFF) };
            debug!(
                "Enabled parallel GL shader compilation (max_shader_compiler_threads = 0xFFFFFFFF)"
            );
        }
        debug!(
            "Initialized visualizer-gl with dialect={dialect:?} invalidate_fbo={supports_invalidate} parallel_compile={parallel_shader_compile_supported} (GL version: {version})"
        );

        let cache = unsafe { ProgramCache::from_gl(gl, self.cache_dir.clone()) };
        if let Some(ref cache_dir) = self.cache_dir {
            let fallback_tier = self.tier_override.unwrap_or(DeviceTier::T2);
            let _ = reconcile_warmup_manifest_on_init(
                cache_dir,
                cache.gl_vendor(),
                cache.gl_renderer(),
                cache.gl_version(),
                dialect,
                fallback_tier,
            );
        }
        let empty_vao = unsafe { gl.create_vertex_array() }
            .map_err(|e| anyhow::anyhow!("glCreateVertexArray failed: {e}"))?;
        let fallback_tex = unsafe { create_1x1_solid_texture(gl, [0, 0, 0, 255]) }?;
        let transparent_fallback_tex = unsafe { create_1x1_solid_texture(gl, [0, 0, 0, 0]) }?;
        let state_tex = unsafe { StateTexture::create(gl) }?;

        self.gl_res = Some(GlResources {
            dialect,
            supports_invalidate,
            parallel_shader_compile_supported,
            cache,
            empty_vao,
            fallback_tex,
            transparent_fallback_tex,
            state_tex,
            covers: CoverAtlasGpu::new(),
            fbo_pool: FboPool::new(),
            programs: Vec::new(),
            program_indices: HashMap::new(),
            active_program: Cell::new(None),
            active_viewport: Cell::new(None),
            vao_bound: Cell::new(false),
            assets: HashMap::new(),
            meadow: None,
            crt_wall: None,
            neon_street: None,
            torii_sea: None,
            armillary: None,
            growth: None,
            emoji_tunnel: None,
            emoji_atlas_retry_after: None,
            bellamy_backdrop_key: None,
        });
        Ok(())
    }

    pub(crate) unsafe fn prepare_scene_frame(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        target_width: u32,
        scene_display_name: &str,
    ) -> SceneFramePrep {
        let (generation, snapshot) =
            if let Some(override_snap) = self.warmup_snapshot_override.as_ref() {
                (0, Arc::clone(override_snap))
            } else {
                match latest_snapshot() {
                    Some(p) => (p.generation, p.snapshot),
                    None => (
                        0,
                        Arc::new(default_scene_snapshot(
                            scene_display_name,
                            self.start_instant.elapsed().as_secs_f32(),
                        )),
                    ),
                }
            };

        let effective_tier = self.tier_override.unwrap_or(snapshot.tier);
        let mut profile = TierRenderProfile::from_tier(effective_tier);
        profile.render_scale = effective_render_scale(
            width,
            target_width,
            self.internal_halfres_enabled,
            self.render_scale_override,
        );
        let snapshot = effective_frame_snapshot(snapshot, self.tier_override, profile);
        self.current_snapshot = Some(Arc::clone(&snapshot));
        let aspect = width as f32 / height.max(1) as f32;
        let scale_bits = profile.render_scale.to_bits();

        let need_repack = !matches!(
            self.cached_packed_key,
            Some((cached_gen, cached_w, cached_h, cached_tier, cached_scale_bits))
                if generation != 0
                    && cached_gen == generation
                    && cached_w == width
                    && cached_h == height
                    && cached_tier == effective_tier
                    && cached_scale_bits == scale_bits
        );
        if need_repack {
            pack_frame_snapshot_into(
                &snapshot,
                profile.tier_number,
                profile.max_raymarch_steps,
                profile.render_scale,
                aspect,
                &mut self.packed_scratch,
            );
            self.cached_packed_key = Some((generation, width, height, effective_tier, scale_bits));
        }

        let state_height = {
            let state_height = self.packed_scratch.state_height as u32;
            let res = self.gl_res.as_mut().expect("gl_res");
            unsafe {
                res.state_tex
                    .upload_if_changed(gl, generation, &self.packed_scratch);
                res.covers.sync_if_changed(gl);
            }
            state_height
        };

        SceneFramePrep {
            snapshot,
            state_height,
            profile,
        }
    }

    pub(crate) fn packed_frame(&self) -> &PackedFrameData {
        &self.packed_scratch
    }

    pub(crate) fn gl_handles(&self) -> GlHandles {
        let res = self.gl_res.as_ref().expect("gl_res");
        let covers_atlas_tex = res.covers.atlas_texture(res.transparent_fallback_tex);
        let (playing_cover_tex, has_playing_cover) = res.covers.playing_texture(res.fallback_tex);
        GlHandles {
            vao: res.empty_vao,
            state_tex: res.state_tex.texture,
            fallback_tex: res.fallback_tex,
            covers_atlas_tex,
            playing_cover_tex,
            has_playing_cover,
        }
    }

    pub(crate) unsafe fn get_or_compile_program(
        &mut self,
        gl: &glow::Context,
        key: &str,
        embedded_source: Option<&str>,
    ) -> Result<ProgramId> {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        if let Some(&prog_id) = res.program_indices.get(key) {
            return Ok(prog_id);
        }
        let dialect = res.dialect;
        let vert = fullscreen_vertex_shader(dialect);
        let (frag, watch) = if let Some(src) = embedded_source {
            let mut mem = MemoryShaderProvider::new();
            mem.insert(key, src);
            let preprocessed = preprocess_fragment_shader_with_deps(&mem, key, dialect)?;
            (preprocessed.source, None)
        } else {
            let provider = FallbackShaderProvider::new(&self.shader_dir);
            let preprocessed = preprocess_fragment_shader_with_deps(&provider, key, dialect)?;
            let watch = self
                .hot_reload_enabled
                .then(|| ShaderWatch::capture(&self.shader_dir, &preprocessed.dependencies));
            (preprocessed.source, watch)
        };
        let (prog, binary_state) = unsafe {
            res.cache
                .compile_or_load_program_with_state(gl, vert, &frag)
        }
        .with_context(|| format!("Failed to build program '{key}'"))?;
        let common_uniforms = unsafe { CommonUniforms::query(gl, prog) };
        let prog_id = ProgramId(res.programs.len());
        res.programs.push(LoadedProgram {
            key: key.to_string(),
            vert_key: None,
            frag_key: key.to_string(),
            program: prog,
            watch,
            common_uniforms,
            uniform_locations: RefCell::new(HashMap::new()),
            sampler_units: RefCell::new(Vec::new()),
            binary_state: RefCell::new(binary_state),
        });
        res.program_indices.insert(key.to_string(), prog_id);
        Ok(prog_id)
    }

    pub(crate) unsafe fn get_or_compile_program_pair(
        &mut self,
        gl: &glow::Context,
        vert_key: &str,
        frag_key: &str,
    ) -> Result<ProgramId> {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        let combined_key = format!("{vert_key}+{frag_key}");
        if let Some(&prog_id) = res.program_indices.get(&combined_key) {
            return Ok(prog_id);
        }
        let dialect = res.dialect;
        let provider = FallbackShaderProvider::new(&self.shader_dir);
        let vert_pre = preprocess_vertex_shader_with_deps(&provider, vert_key, dialect)?;
        let frag_pre = preprocess_fragment_shader_with_deps(&provider, frag_key, dialect)?;
        let watch = if self.hot_reload_enabled {
            let mut deps = vert_pre.dependencies;
            for d in frag_pre.dependencies {
                if !deps.contains(&d) {
                    deps.push(d);
                }
            }
            Some(ShaderWatch::capture(&self.shader_dir, &deps))
        } else {
            None
        };
        let (prog, binary_state) = unsafe {
            res.cache
                .compile_or_load_program_with_state(gl, &vert_pre.source, &frag_pre.source)
        }
        .with_context(|| format!("Failed to build program pair '{combined_key}'"))?;
        let common_uniforms = unsafe { CommonUniforms::query(gl, prog) };
        let prog_id = ProgramId(res.programs.len());
        res.programs.push(LoadedProgram {
            key: combined_key.clone(),
            vert_key: Some(vert_key.to_string()),
            frag_key: frag_key.to_string(),
            program: prog,
            watch,
            common_uniforms,
            uniform_locations: RefCell::new(HashMap::new()),
            sampler_units: RefCell::new(Vec::new()),
            binary_state: RefCell::new(binary_state),
        });
        res.program_indices.insert(combined_key, prog_id);
        Ok(prog_id)
    }

    pub(crate) unsafe fn ensure_target(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
    ) -> Result<(Framebuffer, Texture)> {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        unsafe { res.fbo_pool.ensure_target(gl, key, width, height) }
    }

    pub(crate) unsafe fn ensure_target_with_sampling(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture)> {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        unsafe {
            res.fbo_pool
                .ensure_target_with_sampling(gl, key, width, height, sampling)
        }
    }

    pub(crate) unsafe fn ensure_target_with_format(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        format: TextureFormat,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture)> {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        unsafe {
            res.fbo_pool
                .ensure_target_with_format(gl, key, width, height, format, sampling)
        }
    }

    #[allow(dead_code)]
    pub(crate) unsafe fn ensure_mrt_target(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        sampling0: TextureSampling,
        sampling1: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        unsafe {
            res.fbo_pool
                .ensure_mrt_target(gl, key, width, height, sampling0, sampling1)
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(dead_code)]
    pub(crate) unsafe fn ensure_mrt_target_with_formats(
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
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        unsafe {
            res.fbo_pool.ensure_mrt_target_with_formats(
                gl, key, width, height, format0, sampling0, format1, sampling1,
            )
        }
    }

    pub(crate) unsafe fn ensure_ping_pong(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture)> {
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

    pub(crate) unsafe fn ensure_ping_pong_with_format(
        &mut self,
        gl: &glow::Context,
        key: &str,
        width: u32,
        height: u32,
        format: TextureFormat,
        sampling: TextureSampling,
    ) -> Result<(Framebuffer, Texture, Texture)> {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        let (fbo, curr, prev, cleared) = unsafe {
            res.fbo_pool
                .ensure_ping_pong_with_format(gl, key, width, height, format, sampling)
        }?;
        if cleared {
            // `PingPongTarget::clear` mutates `glViewport`.
            res.active_viewport.set(None);
        }
        Ok((fbo, curr, prev))
    }

    pub(crate) fn mark_ping_pong_dirty(&mut self, key: &str) {
        if let Some(res) = self.gl_res.as_mut() {
            res.fbo_pool.mark_ping_pong_dirty(key);
        }
    }

    pub(crate) fn swap_ping_pong(&mut self, key: &str) {
        if let Some(res) = self.gl_res.as_mut() {
            res.fbo_pool.swap_ping_pong(key);
        }
    }

    pub(crate) unsafe fn get_or_load_asset_texture(
        &mut self,
        gl: &glow::Context,
        rel_path: &str,
        sampling: TextureSampling,
    ) -> Texture {
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        if let Some(&tex) = res.assets.get(rel_path) {
            return tex;
        }
        let disk_err = if !self.asset_dir.as_os_str().is_empty() {
            let full_path = self.asset_dir.join(rel_path);
            match unsafe { load_png_texture(gl, &full_path, sampling) } {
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
            match unsafe { load_png_texture_from_memory(gl, bytes, rel_path, sampling) } {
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

    /// (emoji, sdf). Cached under both relative paths, inserted together or not at all.
    pub(crate) unsafe fn get_or_load_emoji_atlas_pair(
        &mut self,
        gl: &glow::Context,
    ) -> (Texture, Texture) {
        {
            let res = self.gl_res.as_ref().expect("gl_res initialized");
            let emoji = res.assets.get(EMOJI_ATLAS_REL).copied();
            let sdf = res.assets.get(EMOJI_SDF_REL).copied();
            debug_assert_eq!(emoji.is_some(), sdf.is_some(), "atlas pair cached halfway");
            if let (Some(emoji), Some(sdf)) = (emoji, sdf) {
                return (emoji, sdf);
            }
        }
        let (transparent, retry_after) = {
            let res = self.gl_res.as_ref().expect("gl_res initialized");
            (res.transparent_fallback_tex, res.emoji_atlas_retry_after)
        };
        if !should_retry_after(retry_after, Instant::now()) {
            return (transparent, transparent);
        }
        let backoff = Instant::now() + EMOJI_ATLAS_RETRY_COOLDOWN;
        let pair = match load_emoji_atlas_pair(&self.asset_dir) {
            Ok((pair, _source)) => pair,
            Err(err) => {
                warn!("Could not load the Emoji Tunnel atlas pair: {err:#}");
                self.gl_res
                    .as_mut()
                    .expect("gl_res initialized")
                    .emoji_atlas_retry_after = Some(backoff);
                return (transparent, transparent);
            }
        };
        let emoji_sampling =
            TextureSampling::linear_mipmap_clamp(scenes::emoji_tunnel::EMOJI_ATLAS_MAX_LOD);
        let emoji = match unsafe { upload_rgba_texture(gl, &pair.emoji, emoji_sampling) } {
            Ok(tex) => tex,
            Err(err) => {
                warn!("Could not upload the emoji atlas: {err:#}");
                self.gl_res
                    .as_mut()
                    .expect("gl_res initialized")
                    .emoji_atlas_retry_after = Some(backoff);
                return (transparent, transparent);
            }
        };
        let sdf =
            match unsafe { upload_rgba_texture(gl, &pair.sdf, TextureSampling::linear_clamp()) } {
                Ok(tex) => tex,
                Err(err) => {
                    warn!("Could not upload the emoji distance-field atlas: {err:#}");
                    unsafe { gl.delete_texture(emoji) };
                    self.gl_res
                        .as_mut()
                        .expect("gl_res initialized")
                        .emoji_atlas_retry_after = Some(backoff);
                    // Transparent, not the opaque black `fallback_tex`: the cards vanish instead of
                    // turning into black squares. Not cached: `destroy` deletes every cached texture
                    // and the fallback is shared.
                    return (transparent, transparent);
                }
            };
        let res = self.gl_res.as_mut().expect("gl_res initialized");
        res.assets.insert(EMOJI_ATLAS_REL.to_string(), emoji);
        res.assets.insert(EMOJI_SDF_REL.to_string(), sdf);
        res.emoji_atlas_retry_after = None;
        (emoji, sdf)
    }

    /// Shared post-processing pipeline: optional Dual Kawase Bloom (0 levels on
    /// T0/T1, 2 levels on T2, 3 levels on T3) + `composite.frag` final pass,
    /// with a zero-shader SDR bypass when the scene already output display sRGB
    /// and no transition is active.
    ///
    /// On T0 with an offscreen downscale (`out_w < width || out_h < height`),
    /// Phase A caches the rendered offscreen scene FBO, calls `gl.flush()`,
    /// and defers [`Self::finish_post_now`] to Phase B on the following VSync.
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn finish_post(
        &mut self,
        gl: &glow::Context,
        snapshot: &FrameSnapshot,
        profile: TierRenderProfile,
        out_fbo: Framebuffer,
        out_tex: Texture,
        out_w: u32,
        out_h: u32,
        width: u32,
        height: u32,
        bloom_scale: f32,
        bypass_tone_map: bool,
        nearest_blit: bool,
        destination: RenderDestination,
    ) -> Result<u32> {
        let allow_ab_defer = self.ab_slicing_enabled && self.warmup_snapshot_override.is_none();
        if should_defer_ab_phase_a(profile.tier, out_w, out_h, width, height, allow_ab_defer) {
            let snapshot_arc = self
                .current_snapshot
                .as_ref()
                .cloned()
                .unwrap_or_else(|| Arc::new(snapshot.clone()));
            self.pending_ab_frame = Some(PendingAbFrame {
                scene: self.active_scene,
                tier: profile.tier,
                width,
                height,
                destination_kind: destination.kind(),
                flip_y: destination.flip_y(),
                out_fbo,
                out_tex,
                out_w,
                out_h,
                snapshot: snapshot_arc,
                profile,
                normalized_post: self.packed_scratch.normalized_post,
                bloom_scale,
                bypass_tone_map,
                nearest_blit,
            });
            // Flush the low-res scene pass to the GPU command queue so tile
            // work completes during VSync A while upscale/post/present runs on
            // VSync B. Skip `invalidate_fbo(out_fbo)` so Phase B can sample it.
            unsafe { gl.flush() };
            return Ok(0);
        }

        unsafe {
            self.finish_post_now(
                gl,
                snapshot,
                profile,
                out_fbo,
                out_tex,
                out_w,
                out_h,
                width,
                height,
                bloom_scale,
                bypass_tone_map,
                nearest_blit,
                destination,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn finish_post_now(
        &mut self,
        gl: &glow::Context,
        snapshot: &FrameSnapshot,
        profile: TierRenderProfile,
        out_fbo: Framebuffer,
        out_tex: Texture,
        out_w: u32,
        out_h: u32,
        width: u32,
        height: u32,
        bloom_scale: f32,
        bypass_tone_map: bool,
        nearest_blit: bool,
        destination: RenderDestination,
    ) -> Result<u32> {
        let scene_already_sdr = bypass_tone_map || !profile.enable_hdr;

        if !composite_pass_needed(scene_already_sdr, snapshot.transition.as_ref()) {
            let filter = if nearest_blit {
                glow::NEAREST
            } else {
                glow::LINEAR
            };
            let supports_invalidate = self.gl_res.as_ref().expect("gl_res").supports_invalidate;
            let upscale_policy = if !nearest_blit && (out_w < width || out_h < height) {
                let policy = halfres_policy_for_scene(self.active_scene.slug(), profile.tier);
                (policy.algorithm != UpscaleAlgorithm::Bilinear).then_some(policy)
            } else {
                None
            };
            return match destination {
                RenderDestination::InternalTexture => {
                    if out_w == width
                        && out_h == height
                        && can_present_scene_out_directly_in_internal_texture(self.active_scene)
                    {
                        // `out_tex` is returned directly as the final output texture; never invalidate.
                        Ok(out_tex.0.get())
                    } else {
                        let (final_fbo, final_tex) =
                            unsafe { self.ensure_target(gl, "final", width, height) }?;
                        if supports_invalidate {
                            unsafe {
                                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(final_fbo));
                                invalidate_color_attachments(gl, 1);
                            }
                        }
                        let upscaled = if let Some(policy) = upscale_policy {
                            let program_cache = self.gl_res.as_ref().map(|r| &r.cache);
                            let res = unsafe {
                                self.upscaler.draw_for_scene_with_cache(
                                    gl,
                                    program_cache,
                                    policy.algorithm,
                                    self.active_scene.slug(),
                                    profile.tier,
                                    out_tex,
                                    (out_w, out_h),
                                    (width, height),
                                    Some(final_fbo),
                                    false,
                                    policy.sharpness,
                                )
                            };
                            if let Some(gl_res) = self.gl_res.as_ref() {
                                gl_res.reset_frame_state();
                            }
                            if let Err(err) = res {
                                warn!(
                                    "Upscaler {:?} failed for scene '{}'; falling back to blit: {err}",
                                    policy.algorithm,
                                    self.active_scene.slug()
                                );
                                false
                            } else {
                                true
                            }
                        } else {
                            false
                        };
                        unsafe {
                            if !upscaled {
                                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(out_fbo));
                                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(final_fbo));
                                gl.blit_framebuffer(
                                    0,
                                    0,
                                    out_w as i32,
                                    out_h as i32,
                                    0,
                                    0,
                                    width as i32,
                                    height as i32,
                                    glow::COLOR_BUFFER_BIT,
                                    filter,
                                );
                            }
                            if supports_invalidate {
                                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(out_fbo));
                                invalidate_color_attachments(gl, 1);
                            }
                        }
                        Ok(final_tex.0.get())
                    }
                }
                RenderDestination::BoundSurface { flip_y } => {
                    let upscaled = if let Some(policy) = upscale_policy {
                        let program_cache = self.gl_res.as_ref().map(|r| &r.cache);
                        let res = unsafe {
                            self.upscaler.draw_for_scene_with_cache(
                                gl,
                                program_cache,
                                policy.algorithm,
                                self.active_scene.slug(),
                                profile.tier,
                                out_tex,
                                (out_w, out_h),
                                (width, height),
                                None,
                                flip_y,
                                policy.sharpness,
                            )
                        };
                        if let Some(gl_res) = self.gl_res.as_ref() {
                            gl_res.reset_frame_state();
                        }
                        if let Err(err) = res {
                            warn!(
                                "Upscaler {:?} failed for scene '{}'; falling back to blit: {err}",
                                policy.algorithm,
                                self.active_scene.slug()
                            );
                            false
                        } else {
                            true
                        }
                    } else {
                        false
                    };
                    let (dst_y0, dst_y1) = if flip_y {
                        (height as i32, 0)
                    } else {
                        (0, height as i32)
                    };
                    unsafe {
                        if !upscaled {
                            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(out_fbo));
                            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
                            gl.blit_framebuffer(
                                0,
                                0,
                                out_w as i32,
                                out_h as i32,
                                0,
                                dst_y0,
                                width as i32,
                                dst_y1,
                                glow::COLOR_BUFFER_BIT,
                                filter,
                            );
                        }
                        if supports_invalidate {
                            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(out_fbo));
                            invalidate_color_attachments(gl, 1);
                        }
                    }
                    Ok(0)
                }
                RenderDestination::ExternalFbo { fbo, flip_y } => {
                    let upscaled = if let Some(policy) = upscale_policy {
                        let program_cache = self.gl_res.as_ref().map(|r| &r.cache);
                        let res = unsafe {
                            self.upscaler.draw_for_scene_with_cache(
                                gl,
                                program_cache,
                                policy.algorithm,
                                self.active_scene.slug(),
                                profile.tier,
                                out_tex,
                                (out_w, out_h),
                                (width, height),
                                fbo,
                                flip_y,
                                policy.sharpness,
                            )
                        };
                        if let Some(gl_res) = self.gl_res.as_ref() {
                            gl_res.reset_frame_state();
                        }
                        if let Err(err) = res {
                            warn!(
                                "Upscaler {:?} failed for scene '{}'; falling back to blit: {err}",
                                policy.algorithm,
                                self.active_scene.slug()
                            );
                            false
                        } else {
                            true
                        }
                    } else {
                        false
                    };
                    let (dst_y0, dst_y1) = if flip_y {
                        (height as i32, 0)
                    } else {
                        (0, height as i32)
                    };
                    unsafe {
                        if !upscaled {
                            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(out_fbo));
                            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, fbo);
                            gl.blit_framebuffer(
                                0,
                                0,
                                out_w as i32,
                                out_h as i32,
                                0,
                                dst_y0,
                                width as i32,
                                dst_y1,
                                glow::COLOR_BUFFER_BIT,
                                filter,
                            );
                        }
                        if supports_invalidate {
                            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(out_fbo));
                            invalidate_color_attachments(gl, 1);
                        }
                    }
                    Ok(0)
                }
            };
        }

        let prog_composite = unsafe { self.get_or_compile_program(gl, "composite.frag", None) }?;

        let (final_fbo, final_tex_id, final_flip_y_height, final_is_internal) = match destination {
            RenderDestination::InternalTexture => {
                let (fbo, tex) = unsafe { self.ensure_target(gl, "final", width, height) }?;
                (Some(fbo), tex.0.get(), 0.0_f32, true)
            }
            RenderDestination::BoundSurface { flip_y } => (
                None,
                0_u32,
                if flip_y { height as f32 } else { 0.0_f32 },
                false,
            ),
            RenderDestination::ExternalFbo { fbo, flip_y } => (
                fbo,
                0_u32,
                if flip_y { height as f32 } else { 0.0_f32 },
                false,
            ),
        };

        let handles = self.gl_handles();
        let post = self.packed_frame().normalized_post;
        let exposure = post[0];
        let bloom_intensity = if scene_already_sdr {
            0.0
        } else {
            post[1] * bloom_scale
        };
        let bloom_threshold = post[2];
        let chromatic = if profile.enable_dof { post[4] } else { 0.0 };
        let vignette = post[5];
        let grain = post[6];
        let contrast = post[7];
        let saturation = post[8];
        let flare = post[9];
        let leak = post[12];
        let leak_x = post[13];
        let leak_y = post[14];

        let bloom_levels = if !scene_already_sdr && bloom_intensity > 0.01 {
            profile.bloom_levels
        } else {
            0
        };

        let mut transient_bloom_fbos: Vec<Framebuffer> = Vec::new();
        let bloom_tex = if bloom_levels > 0 {
            let prog_bloom_down =
                unsafe { self.get_or_compile_program(gl, "bloom_pass.frag", None) }?;
            let prog_bloom_up = if bloom_levels > 1 {
                Some(unsafe { self.get_or_compile_program(gl, "bloom_up.frag", None) }?)
            } else {
                None
            };
            let mut down_mips: Vec<(Framebuffer, Texture, u32, u32)> =
                Vec::with_capacity(bloom_levels as usize);
            let mut prev_tex = out_tex;
            let mut bw = (width / 4).clamp(32, 480);
            let mut bh = (height / 4).clamp(32, 270);

            for lvl in 0..bloom_levels {
                let key = format!("bloom:down:{lvl}");
                let (bfbo, btex) = unsafe { self.ensure_target(gl, &key, bw, bh) }?;
                let ops = unsafe { GlOps::new(gl, self.gl_res.as_ref().expect("gl_res")) };
                ops.bind_framebuffer(Some(bfbo));
                ops.invalidate_current_fbo(1);
                ops.viewport(bw, bh);
                ops.use_program(prog_bloom_down);
                ops.set_uniform_1f(prog_bloom_down, "uFlipYHeight", 0.0);
                ops.set_uniform_2f(prog_bloom_down, "uSize", bw as f32, bh as f32);
                ops.set_uniform_2f(
                    prog_bloom_down,
                    "uParams",
                    if lvl == 0 { bloom_threshold } else { 0.0 },
                    1.0 + lvl as f32 * 0.5,
                );
                ops.bind_sampler_2d(prog_bloom_down, "uSource", 0, prev_tex);
                ops.draw_fullscreen_triangle(handles.vao);
                down_mips.push((bfbo, btex, bw, bh));
                transient_bloom_fbos.push(bfbo);
                prev_tex = btex;
                bw = (bw / 2).clamp(16, 240);
                bh = (bh / 2).clamp(16, 135);
            }

            if let Some(prog_bloom_up) = prog_bloom_up
                && down_mips.len() > 1
            {
                let mut cur_higher = down_mips[down_mips.len() - 1].1;
                for lvl in (0..down_mips.len() - 1).rev() {
                    let (_lower_fbo, lower_tex, lw, lh) = down_mips[lvl];
                    let key = format!("bloom:up:{lvl}");
                    let (ufbo, utex) = unsafe { self.ensure_target(gl, &key, lw, lh) }?;
                    let ops = unsafe { GlOps::new(gl, self.gl_res.as_ref().expect("gl_res")) };
                    ops.bind_framebuffer(Some(ufbo));
                    ops.invalidate_current_fbo(1);
                    ops.viewport(lw, lh);
                    ops.use_program(prog_bloom_up);
                    ops.set_uniform_1f(prog_bloom_up, "uFlipYHeight", 0.0);
                    ops.set_uniform_2f(prog_bloom_up, "uSize", lw as f32, lh as f32);
                    ops.set_uniform_2f(prog_bloom_up, "uParams", 1.0, 0.85);
                    ops.bind_sampler_2d(prog_bloom_up, "uHigher", 0, cur_higher);
                    ops.bind_sampler_2d(prog_bloom_up, "uLower", 1, lower_tex);
                    ops.draw_fullscreen_triangle(handles.vao);
                    transient_bloom_fbos.push(ufbo);
                    cur_higher = utex;
                }
                cur_higher
            } else {
                down_mips[0].1
            }
        } else {
            handles.fallback_tex
        };

        let ops = unsafe { GlOps::new(gl, self.gl_res.as_ref().expect("gl_res")) };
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

        ops.bind_framebuffer(final_fbo);
        if final_is_internal {
            ops.invalidate_current_fbo(1);
        }
        ops.viewport(width, height);
        ops.use_program(prog_composite);
        ops.set_uniform_1f(prog_composite, "uFlipYHeight", final_flip_y_height);
        ops.set_uniform_2f(prog_composite, "uSize", width as f32, height as f32);
        ops.set_uniform_2f(prog_composite, "uSceneSize", out_w as f32, out_h as f32);
        ops.set_uniform_4f(
            prog_composite,
            "uPostA",
            exposure,
            if bloom_levels > 0 {
                bloom_intensity
            } else {
                0.0
            },
            vignette,
            saturation,
        );
        ops.set_uniform_4f(
            prog_composite,
            "uPostB",
            contrast,
            grain,
            profile.rcas_strength,
            chromatic,
        );
        ops.set_uniform_4f(
            prog_composite,
            "uTransA",
            trans_kind,
            trans_progress,
            trans_seed,
            if handles.has_playing_cover { 1.0 } else { 0.0 },
        );
        ops.set_uniform_4f(
            prog_composite,
            "uTransColor",
            trans_color[0],
            trans_color[1],
            trans_color[2],
            trans_color[3],
        );
        ops.set_uniform_4f(
            prog_composite,
            "uTransCutin",
            trans_cutin[0],
            trans_cutin[1],
            trans_cutin[2],
            trans_cutin[3],
        );
        ops.set_uniform_4f(
            prog_composite,
            "uTransExtra",
            trans_extra[0],
            trans_extra[1],
            trans_extra[2],
            trans_extra[3],
        );
        ops.set_uniform_4f(prog_composite, "uLensA", flare, leak, leak_x, leak_y);
        ops.set_uniform_1f(
            prog_composite,
            "uBypassToneMap",
            if scene_already_sdr { 1.0 } else { 0.0 },
        );

        ops.bind_sampler_2d(prog_composite, "uScene", 0, out_tex);
        ops.bind_sampler_2d(prog_composite, "uBloom", 1, bloom_tex);
        ops.bind_sampler_2d(prog_composite, "uHeld", 2, out_tex);
        ops.bind_sampler_2d(prog_composite, "uCover", 3, handles.playing_cover_tex);

        ops.draw_fullscreen_triangle(handles.vao);

        // Invalidate transient scene output and bloom intermediate FBOs after
        // `composite.frag` finishes consuming them.
        ops.invalidate_fbo(out_fbo, 1);
        for bfbo in transient_bloom_fbos {
            ops.invalidate_fbo(bfbo, 1);
        }

        Ok(final_tex_id)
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
        let (target_fbo, out_tex_id, flip_y_height, target_is_internal) = match destination {
            RenderDestination::InternalTexture => {
                let (fbo, out_tex) = unsafe { self.ensure_target(gl, "final", width, height) }?;
                (Some(fbo), out_tex.0.get(), 0.0_f32, true)
            }
            RenderDestination::BoundSurface { flip_y } => (
                None,
                0_u32,
                if flip_y { height as f32 } else { 0.0_f32 },
                false,
            ),
            RenderDestination::ExternalFbo { fbo, flip_y } => (
                fbo,
                0_u32,
                if flip_y { height as f32 } else { 0.0_f32 },
                false,
            ),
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

        let ops = unsafe { GlOps::new(gl, self.gl_res.as_ref().expect("gl_res")) };
        ops.bind_framebuffer(target_fbo);
        if target_is_internal {
            ops.invalidate_current_fbo(1);
        }
        ops.viewport(width, height);
        ops.use_program(prog);
        ops.set_uniform_1f(prog, "uFlipYHeight", flip_y_height);
        ops.set_uniform_2f(prog, "uSize", width as f32, height as f32);
        ops.set_uniform_4f(prog, "uTimeInfo", time, dt, song_time, 0.0);
        ops.set_uniform_4f(prog, "uAudio", energy, bass, mid, treble);
        ops.set_uniform_4f(prog, "uBeat", beat, phase, bpm, onset);
        ops.set_uniform_4f(
            prog,
            "uAccent",
            accent[0],
            accent[1],
            accent[2],
            if has_accent { 1.0 } else { 0.0 },
        );
        ops.draw_fullscreen_triangle(vao);

        Ok(out_tex_id)
    }
}

unsafe fn create_1x1_solid_texture(gl: &glow::Context, pixel: [u8; 4]) -> Result<Texture> {
    let texture = unsafe { gl.create_texture() }
        .map_err(|e| anyhow::anyhow!("glCreateTexture (fallback) failed: {e}"))?;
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

/// Emoji Tunnel's picture atlas and its distance-field atlas. They are made together by
/// `scripts/visualizer_emoji_atlas.py`, so they load, validate and fall back together.
pub(crate) const EMOJI_ATLAS_REL: &str = "emoji_tunnel/emoji.webp";
pub(crate) const EMOJI_SDF_REL: &str = "emoji_tunnel/emoji_sdf.webp";
pub(crate) const EMOJI_ATLAS_DIM: u32 = 2048;
pub(crate) const EMOJI_SDF_DIM: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EmojiAtlasSource {
    Disk,
    Embedded,
}

pub(crate) struct EmojiAtlasPair {
    pub emoji: image::RgbaImage,
    pub sdf: image::RgbaImage,
}

fn decode_emoji_atlas(name: &str, bytes: &[u8], dim: u32) -> Result<image::RgbaImage> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::WebP)
        .with_context(|| format!("{name}: not a decodable WebP image"))?
        .to_rgba8();
    if img.dimensions() != (dim, dim) {
        bail!(
            "{name}: expected {dim}x{dim} pixels, got {}x{}",
            img.width(),
            img.height()
        );
    }
    Ok(img)
}

/// Decodes both WebP images and checks their sizes; any failure fails the whole pair.
pub(crate) fn decode_emoji_atlas_pair(emoji: &[u8], sdf: &[u8]) -> Result<EmojiAtlasPair> {
    Ok(EmojiAtlasPair {
        emoji: decode_emoji_atlas(EMOJI_ATLAS_REL, emoji, EMOJI_ATLAS_DIM)?,
        sdf: decode_emoji_atlas(EMOJI_SDF_REL, sdf, EMOJI_SDF_DIM)?,
    })
}

/// The pair compiled into the binary.
pub(crate) fn embedded_emoji_atlas_pair() -> Result<EmojiAtlasPair> {
    let emoji = embedded_asset_bytes(EMOJI_ATLAS_REL)
        .context("the emoji atlas is not embedded in the binary")?;
    let sdf = embedded_asset_bytes(EMOJI_SDF_REL)
        .context("the emoji distance-field atlas is not embedded in the binary")?;
    decode_emoji_atlas_pair(emoji, sdf)
}

/// Both files from `asset_dir` when both read and decode, else both embedded.
pub(crate) fn load_emoji_atlas_pair(
    asset_dir: &Path,
) -> Result<(EmojiAtlasPair, EmojiAtlasSource)> {
    if !asset_dir.as_os_str().is_empty() {
        let read = |rel: &str| {
            let path = asset_dir.join(rel);
            std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))
        };
        let disk = read(EMOJI_ATLAS_REL)
            .and_then(|emoji| Ok((emoji, read(EMOJI_SDF_REL)?)))
            .and_then(|(emoji, sdf)| decode_emoji_atlas_pair(&emoji, &sdf));
        match disk {
            Ok(pair) => return Ok((pair, EmojiAtlasSource::Disk)),
            Err(err) => warn!("Using the embedded Emoji Tunnel atlas pair: {err:#}"),
        }
    }
    Ok((embedded_emoji_atlas_pair()?, EmojiAtlasSource::Embedded))
}

pub fn embedded_asset_bytes(rel_path: &str) -> Option<&'static [u8]> {
    let normalized = rel_path.replace('\\', "/");
    match normalized.trim_start_matches('/') {
        "growth/surface.png" => Some(include_bytes!("../../assets/visualizer/growth/surface.png")),
        "growth/surface_tone.png" => Some(include_bytes!(
            "../../assets/visualizer/growth/surface_tone.png"
        )),
        "crt_wall/plastic.png" => Some(include_bytes!(
            "../../assets/visualizer/crt_wall/plastic.png"
        )),
        "crt_wall/plastic_tone.png" => Some(include_bytes!(
            "../../assets/visualizer/crt_wall/plastic_tone.png"
        )),
        "emoji_tunnel/emoji.webp" => Some(include_bytes!(
            "../../assets/visualizer/emoji_tunnel/emoji.webp"
        )),
        "emoji_tunnel/emoji_sdf.webp" => Some(include_bytes!(
            "../../assets/visualizer/emoji_tunnel/emoji_sdf.webp"
        )),
        "emoji_tunnel/crests.png" => Some(include_bytes!(
            "../../assets/visualizer/emoji_tunnel/crests.png"
        )),
        "neon_street/glyphs.png" => Some(include_bytes!(
            "../../assets/visualizer/neon_street/glyphs.png"
        )),
        "neon_street/glyphs_a.png" => Some(include_bytes!(
            "../../assets/visualizer/neon_street/glyphs_a.png"
        )),
        "noise.png" => Some(include_bytes!("../../assets/visualizer/noise.png")),
        _ => None,
    }
}

/// How long a failed emoji atlas load or upload blocks the next attempt.
const EMOJI_ATLAS_RETRY_COOLDOWN: Duration = Duration::from_secs(5);

/// True when no cooldown is active at `now`.
fn should_retry_after(retry_after: Option<Instant>, now: Instant) -> bool {
    retry_after.is_none_or(|until| now >= until)
}

unsafe fn upload_rgba_texture(
    gl: &glow::Context,
    img: &image::RgbaImage,
    sampling: TextureSampling,
) -> Result<Texture> {
    let (w, h) = img.dimensions();
    let texture = unsafe { gl.create_texture() }
        .map_err(|e| anyhow::anyhow!("glCreateTexture (PNG) failed: {e}"))?;
    unsafe {
        // Drain stale errors (bounded: a lost context can report one forever).
        for _ in 0..16 {
            if gl.get_error() == glow::NO_ERROR {
                break;
            }
        }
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
            w as i32,
            h as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelUnpackData::Slice(Some(img.as_raw())),
        );
        if let Some(max_level) = sampling.max_mipmap_level {
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_BASE_LEVEL, 0);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, max_level);
            gl.generate_mipmap(glow::TEXTURE_2D);
        }
        let err = gl.get_error();
        if err != glow::NO_ERROR {
            gl.delete_texture(texture);
            return Err(anyhow::anyhow!(
                "texture upload failed ({w}x{h}) (GL error 0x{err:x})"
            ));
        }
    }
    Ok(texture)
}

unsafe fn load_png_texture(
    gl: &glow::Context,
    path: &Path,
    sampling: TextureSampling,
) -> Result<Texture> {
    let img = image::open(path)
        .with_context(|| format!("Failed to decode PNG {}", path.display()))?
        .to_rgba8();
    unsafe { upload_rgba_texture(gl, &img, sampling) }
}

unsafe fn load_png_texture_from_memory(
    gl: &glow::Context,
    bytes: &[u8],
    label: &str,
    sampling: TextureSampling,
) -> Result<Texture> {
    let img = image::load_from_memory(bytes)
        .with_context(|| format!("Failed to decode embedded PNG {label}"))?
        .to_rgba8();
    unsafe { upload_rgba_texture(gl, &img, sampling) }
}

/// Minimal fallback snapshot used only before the first engine snapshot arrives.
fn default_scene_snapshot(scene_name: &str, time: f32) -> FrameSnapshot {
    let mut snap = FrameSnapshot::cover_wall();
    snap.is_cover_wall = false;
    snap.scene_name = scene_name.to_string();
    snap.time = time;
    snap.dt = 1.0 / 60.0;
    snap.song_time = time;
    snap.quality = 0.75;
    snap
}

fn parse_manifest_tier(raw: &str) -> Option<DeviceTier> {
    match raw {
        "T0" => Some(DeviceTier::T0),
        "T1" => Some(DeviceTier::T1),
        "T2" => Some(DeviceTier::T2),
        "T3" => Some(DeviceTier::T3),
        _ => None,
    }
}

/// Verify `<cache_dir>/warmup_manifest.json` against the live GL context and,
/// when driver metadata drifts (e.g. `gl_version` after an OS update), rewrite
/// the manifest atomically so subsequent context creations match cleanly.
fn reconcile_warmup_manifest_on_init(
    cache_dir: &Path,
    gl_vendor: &str,
    gl_renderer: &str,
    gl_version: &str,
    dialect: GlslDialect,
    fallback_tier: DeviceTier,
) -> WarmupManifestCheck {
    let check =
        WarmupManifest::verify_against(cache_dir, gl_vendor, gl_renderer, gl_version, dialect);
    match &check {
        WarmupManifestCheck::Matched(manifest) => {
            debug!(
                "Warmup manifest matched active GL context (tier={}, completed_at={})",
                manifest.tier, manifest.completed_at_unix_secs
            );
        }
        WarmupManifestCheck::Missing => {
            debug!(
                "No warmup manifest found in {} (cold or un-warmed cache)",
                cache_dir.display()
            );
        }
        WarmupManifestCheck::Mismatch {
            manifest,
            mismatches,
        } => {
            let details = mismatches
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            warn!(
                "Warmup manifest in {} drifted from active GL context: {details}; updating manifest",
                cache_dir.display()
            );
            let tier = parse_manifest_tier(&manifest.tier).unwrap_or(fallback_tier);
            let refreshed = WarmupManifest::new(gl_vendor, gl_renderer, gl_version, dialect, tier);
            if let Err(err) = refreshed.write_atomic(cache_dir) {
                warn!(
                    "Failed to rewrite drifted warmup manifest in {}: {err:#}",
                    cache_dir.display()
                );
            }
        }
        WarmupManifestCheck::Corrupt(err) => {
            warn!(
                "Warmup manifest in {} is unreadable or corrupt: {err}",
                cache_dir.display()
            );
        }
    }
    check
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glsl::preprocess_fragment_shader;
    use crate::state::pack_frame_snapshot;
    use std::fs;
    use std::process::Command;

    #[test]
    fn emoji_atlas_retry_respects_cooldown() {
        let now = Instant::now();
        assert!(should_retry_after(None, now));
        assert!(!should_retry_after(
            Some(now + EMOJI_ATLAS_RETRY_COOLDOWN),
            now
        ));
        assert!(should_retry_after(Some(now), now));
        assert!(should_retry_after(Some(now), now + Duration::from_secs(1)));
    }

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
            "armillary.frag",
            "armillary_lite.frag",
            "armillary/resolve.frag",
            "armillary/resolve_lite.frag",
            "bellamy.frag",
            "bellamy_backdrop.frag",
            "crt_wall_geom.frag",
            "crt_wall_geom_t0.frag",
            "crt_wall_scope.frag",
            "crt_wall/scope_decay.frag",
            "crt_wall_view.frag",
            "crt_wall_view_lite.frag",
            "crt_wall_sides_t0.frag",
            "crt_wall_front_t0.frag",
            "crt_wall_screen_t0.frag",
            "emoji_tunnel.frag",
            "emoji_tunnel_lite.frag",
            "emoji_tunnel_t0.frag",
            "emoji_tunnel_t1.frag",
            "emoji_tunnel/resolve.frag",
            "emoji_tunnel/resolve_lite.frag",
            "growth_view.frag",
            "growth_view_lite.frag",
            "growth_geom_lite.frag",
            "growth_shade_lite.frag",
            "growth_depth.frag",
            "growth_dof.frag",
            "neon_street_ground.frag",
            "neon_street_ground_t0.frag",
            "neon_street_arch.frag",
            "neon_street_arch_t0.frag",
            "neon_street_street.frag",
            "neon_street_street_lite.frag",
            "neon_street_props_t0.frag",
            "neon_street_compose.frag",
            "neon_street_grade.frag",
            "neon_street_grade_p0.frag",
            "neon_street_grade_p0_lite.frag",
            "neon_street_grade_ink_p0.frag",
            "neon_street_grade_ink_p0_lite.frag",
            "paperclip_view.frag",
            "paperclip_pixel.frag",
            "torii_sea.frag",
            "torii_sea_lite.frag",
            "torii_sea_t0.frag",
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
                let safe_name = shader.replace('/', "_");
                let frag_path = tmp_dir.join(format!("{tag}_{safe_name}"));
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

            let crt_wall_rast_pairs = [
                ("crt_wall/screen_lite.vert", "crt_wall/screen_t0.frag"),
                ("crt_wall/screen_lite.vert", "crt_wall/screen_lite.frag"),
                ("crt_wall/screen.vert", "crt_wall/screen.frag"),
                ("crt_wall/front_lite.vert", "crt_wall/front_t0.frag"),
                ("crt_wall/front_lite.vert", "crt_wall/front_lite.frag"),
                ("crt_wall/front.vert", "crt_wall/front.frag"),
                ("crt_wall/sides_lite.vert", "crt_wall/sides_t0.frag"),
                ("crt_wall/sides_lite.vert", "crt_wall/sides_lite.frag"),
                ("crt_wall/sides.vert", "crt_wall/sides.frag"),
                ("crt_wall/back.vert", "crt_wall/back_t0.frag"),
                ("crt_wall/back.vert", "crt_wall/back_lite.frag"),
                ("crt_wall/back.vert", "crt_wall/back.frag"),
                ("crt_wall/scope_line.vert", "crt_wall/scope_line.frag"),
                (
                    "neon_street/facade_shop.vert",
                    "neon_street/facade_shop_lower_t0.frag",
                ),
                (
                    "neon_street/facade_shop.vert",
                    "neon_street/facade_shop_lower.frag",
                ),
                (
                    "neon_street/facade_shop.vert",
                    "neon_street/facade_shop_fascia_t0.frag",
                ),
                (
                    "neon_street/facade_shop.vert",
                    "neon_street/facade_shop_fascia.frag",
                ),
                (
                    "neon_street/facade_upper.vert",
                    "neon_street/facade_upper_t0.frag",
                ),
                (
                    "neon_street/facade_upper.vert",
                    "neon_street/facade_upper.frag",
                ),
                (
                    "neon_street/facade_upper.vert",
                    "neon_street/facade_upper_t1.frag",
                ),
                ("neon_street/wall_sign.vert", "neon_street/wall_sign.frag"),
                (
                    "neon_street/wall_sign.vert",
                    "neon_street/wall_sign_alpha.frag",
                ),
                ("neon_street/city.vert", "neon_street/city_t0.frag"),
                ("neon_street/city.vert", "neon_street/city.frag"),
                ("neon_street/city.vert", "neon_street/city_t1.frag"),
                (
                    "neon_street/billboard.vert",
                    "neon_street/billboard_t0.frag",
                ),
                ("neon_street/billboard.vert", "neon_street/billboard.frag"),
                ("neon_street/sign.vert", "neon_street/sign_t0.frag"),
                ("neon_street/sign.vert", "neon_street/sign.frag"),
                (
                    "neon_street/solid_prop.vert",
                    "neon_street/solid_prop_t0.frag",
                ),
                (
                    "neon_street/solid_prop.vert",
                    "neon_street/solid_prop_lite.frag",
                ),
                ("neon_street/solid_prop.vert", "neon_street/solid_prop.frag"),
                (
                    "neon_street/glyph_prop.vert",
                    "neon_street/glyph_prop_t0.frag",
                ),
                (
                    "neon_street/glyph_prop.vert",
                    "neon_street/glyph_prop_lite.frag",
                ),
                ("neon_street/glyph_prop.vert", "neon_street/glyph_prop.frag"),
                (
                    "neon_street/cutout_prop.vert",
                    "neon_street/cutout_prop_t0.frag",
                ),
                (
                    "neon_street/cutout_prop.vert",
                    "neon_street/cutout_prop.frag",
                ),
                (
                    "neon_street/cutout_prop.vert",
                    "neon_street/cutout_prop_t1.frag",
                ),
                ("neon_street/ground.vert", "neon_street/ground_t0.frag"),
                ("neon_street/ground.vert", "neon_street/ground_t1.frag"),
                (
                    "neon_street/ground.vert",
                    "neon_street/ground_t1_nomrt.frag",
                ),
                ("neon_street/ground.vert", "neon_street/ground.frag"),
                ("neon_street/ground.vert", "neon_street/ground_nomrt.frag"),
                ("neon_street/strings.vert", "neon_street/strings.frag"),
                ("neon_street/wires.vert", "neon_street/wires.frag"),
                ("neon_street/wires_lite.vert", "neon_street/wires_lite.frag"),
                (
                    "torii_sea/torii_box.vert",
                    "torii_sea/torii_marks_lite.frag",
                ),
                (
                    "torii_sea/torii_box.vert",
                    "torii_sea/torii_marks_lite_clip.frag",
                ),
                (
                    "torii_sea/torii_box.vert",
                    "torii_sea/torii_faceted_lite.frag",
                ),
                (
                    "torii_sea/torii_box.vert",
                    "torii_sea/torii_faceted_lite_clip.frag",
                ),
                ("torii_sea/torii_box.vert", "torii_sea/torii_marks.frag"),
                (
                    "torii_sea/torii_box.vert",
                    "torii_sea/torii_marks_clip.frag",
                ),
                ("torii_sea/torii_box.vert", "torii_sea/torii_faceted.frag"),
                (
                    "torii_sea/torii_box.vert",
                    "torii_sea/torii_faceted_clip.frag",
                ),
                ("torii_sea/pillar.vert", "torii_sea/torii_marks.frag"),
                ("torii_sea/pillar.vert", "torii_sea/torii_marks_clip.frag"),
                ("torii_sea/pillar.vert", "torii_sea/torii_faceted.frag"),
                ("torii_sea/pillar.vert", "torii_sea/torii_faceted_clip.frag"),
                ("torii_sea/lantern.vert", "torii_sea/lantern_lite.frag"),
                ("torii_sea/lantern.vert", "torii_sea/lantern.frag"),
                ("torii_sea/horizon.vert", "torii_sea/sky_t0.frag"),
                ("torii_sea/horizon.vert", "torii_sea/sky_lite.frag"),
                ("torii_sea/horizon.vert", "torii_sea/sky.frag"),
                ("torii_sea/horizon.vert", "torii_sea/sea_t0.frag"),
                ("torii_sea/horizon.vert", "torii_sea/sea_marks_lite.frag"),
                ("torii_sea/horizon.vert", "torii_sea/sea_faceted_lite.frag"),
                ("torii_sea/horizon.vert", "torii_sea/sea_marks.frag"),
                ("torii_sea/horizon.vert", "torii_sea/sea_faceted.frag"),
                (
                    "torii_sea/sea_mesh.vert",
                    "torii_sea/sea_mesh_faceted_lite.frag",
                ),
                ("torii_sea/sea_mesh.vert", "torii_sea/sea_mesh_faceted.frag"),
                (
                    "torii_sea/spirit_ribbon.vert",
                    "torii_sea/spirit_ribbon_lite.frag",
                ),
                (
                    "torii_sea/spirit_ribbon.vert",
                    "torii_sea/spirit_ribbon.frag",
                ),
                (
                    "torii_sea/spirit_flake.vert",
                    "torii_sea/spirit_flake_lite.frag",
                ),
                ("torii_sea/spirit_flake.vert", "torii_sea/spirit_flake.frag"),
                ("armillary/planet.vert", "armillary/planet.frag"),
                ("armillary/sky.vert", "armillary/sky.frag"),
                ("armillary/mark.vert", "armillary/mark.frag"),
                ("armillary/ring_line.vert", "armillary/ring_line_lite.frag"),
                ("armillary/ring_line.vert", "armillary/ring_line.frag"),
                ("armillary/shape.vert", "armillary/shape_lite.frag"),
                ("armillary/shape.vert", "armillary/shape.frag"),
                ("armillary/ascii_planet.vert", "armillary/ascii_planet.frag"),
                ("growth/shadow.vert", "growth/shadow.frag"),
                ("growth/plate.vert", "growth/plate_t0.frag"),
                ("growth/plate.vert", "growth/plate_lite.frag"),
                ("growth/plate.vert", "growth/plate.frag"),
                ("growth/rod.vert", "growth/rod_t0.frag"),
                ("growth/rod.vert", "growth/rod_lite.frag"),
                ("growth/rod.vert", "growth/rod.frag"),
                ("growth/sky.vert", "growth/sky_t0.frag"),
                ("growth/sky.vert", "growth/sky_lite.frag"),
                ("growth/sky.vert", "growth/sky.frag"),
                ("emoji_tunnel/badge.vert", "emoji_tunnel/badge.frag"),
                ("emoji_tunnel/flake.vert", "emoji_tunnel/flake.frag"),
                ("emoji_tunnel/backdrop.vert", "emoji_tunnel/backdrop.frag"),
                (
                    "emoji_tunnel/backdrop.vert",
                    "emoji_tunnel/backdrop_lite.frag",
                ),
                (
                    "emoji_tunnel/backdrop.vert",
                    "emoji_tunnel/backdrop_t0.frag",
                ),
                ("emoji_tunnel/emoji.vert", "emoji_tunnel/emoji.frag"),
                ("emoji_tunnel/emoji.vert", "emoji_tunnel/emoji_t1.frag"),
                ("emoji_tunnel/emoji.vert", "emoji_tunnel/emoji_t0.frag"),
                ("emoji_tunnel/fx.vert", "emoji_tunnel/fx.frag"),
            ];
            for (idx, (vert_key, frag_key)) in crt_wall_rast_pairs.iter().enumerate() {
                let vert_src = preprocess_vertex_shader_with_deps(&provider, vert_key, dialect)
                    .unwrap_or_else(|e| panic!("preprocess {vert_key} ({tag}): {e}"))
                    .source;
                let frag_src = preprocess_fragment_shader(&provider, frag_key, dialect)
                    .unwrap_or_else(|e| panic!("preprocess {frag_key} ({tag}): {e}"));
                let vp = tmp_dir.join(format!("{tag}_cw_{idx}.vert"));
                let fp = tmp_dir.join(format!("{tag}_cw_{idx}.frag"));
                fs::write(&vp, vert_src).expect("write cw vert");
                fs::write(&fp, frag_src).expect("write cw frag");
                let out = Command::new("glslangValidator")
                    .arg("-l")
                    .arg(&vp)
                    .arg(&fp)
                    .output()
                    .expect("run glslangValidator on crt_wall rast pair");
                assert!(
                    out.status.success(),
                    "glslangValidator link failed for ({vert_key}, {frag_key}) ({tag}):\nstdout: {}\nstderr: {}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr),
                );
            }
        }

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn embedded_scene_assets_decode_cleanly() {
        for rel in [
            "growth/surface.png",
            "growth/surface_tone.png",
            "crt_wall/plastic.png",
            "crt_wall/plastic_tone.png",
            "emoji_tunnel/emoji.webp",
            "emoji_tunnel/emoji_sdf.webp",
            "emoji_tunnel/crests.png",
            "neon_street/glyphs.png",
            "neon_street/glyphs_a.png",
            "noise.png",
        ] {
            let bytes =
                embedded_asset_bytes(rel).unwrap_or_else(|| panic!("missing embedded asset {rel}"));
            let img = image::load_from_memory(bytes)
                .unwrap_or_else(|e| panic!("failed to decode embedded asset {rel}: {e}"))
                .to_rgba8();
            assert!(img.width() > 0 && img.height() > 0);
        }
    }

    #[test]
    fn emoji_atlases_match_their_contract() {
        let atlas_bytes = embedded_asset_bytes(EMOJI_ATLAS_REL).unwrap();
        let sdf_bytes = embedded_asset_bytes(EMOJI_SDF_REL).unwrap();
        assert!(
            atlas_bytes.len() <= 524_288,
            "emoji.webp {}",
            atlas_bytes.len()
        );
        assert!(
            sdf_bytes.len() <= 131_072,
            "emoji_sdf.webp {}",
            sdf_bytes.len()
        );
        assert!(
            atlas_bytes.len() + sdf_bytes.len() <= 662_862,
            "the pair is larger than the PNG atlas it replaced"
        );
        let pair = decode_emoji_atlas_pair(atlas_bytes, sdf_bytes).unwrap();
        let (atlas, sdf) = (pair.emoji, pair.sdf);
        assert_eq!(atlas.dimensions(), (2048, 2048));
        assert_eq!(sdf.dimensions(), (256, 256));
        let px = |x: usize, y: usize| atlas.get_pixel(x as u32, y as u32).0;

        // Where the dome height is zero the rim normal stays neutral (~128, 128); a premultiplied
        // resize or a WebP encoder that rewrites the colour under a = 0 would turn it into 0, 0.
        let flat: Vec<_> = sdf.pixels().filter(|p| p.0[3] == 0).collect();
        assert!(!flat.is_empty());
        let neutral = flat
            .iter()
            .filter(|p| (110..=146).contains(&p.0[0]) && (110..=146).contains(&p.0[1]))
            .count();
        assert!(
            neutral * 100 >= flat.len() * 95,
            "only {neutral} of {} zero-height texels keep a neutral normal",
            flat.len()
        );

        // Every picture sits inside its cell with at least 16 px of padding. The threshold is
        // 8, not 0, to tolerate the faint noise of lossy alpha.
        for k in 0..64usize {
            let (ox, oy) = ((k % 8) * 256, (k / 8) * 256);
            let (mut x0, mut y0, mut x1, mut y1) = (256, 256, 0, 0);
            for y in 0..256 {
                for x in 0..256 {
                    if px(ox + x, oy + y)[3] > 8 {
                        x0 = x0.min(x);
                        y0 = y0.min(y);
                        x1 = x1.max(x);
                        y1 = y1.max(y);
                    }
                }
            }
            assert!(x0 <= x1, "cell {k} is empty");
            assert!(
                x0 >= 16 && y0 >= 16 && x1 < 240 && y1 < 240,
                "cell {k} box ({x0},{y0})-({x1},{y1}) leaves no padding"
            );
        }

        // The colour under transparent texels next to the picture is bled from it.
        let solid: Vec<bool> = atlas.pixels().map(|p| p.0[3] > 128).collect();
        let (mut near, mut bled) = (0usize, 0usize);
        for y in 2..2046usize {
            for x in 2..2046usize {
                let p = px(x, y);
                if p[3] > 2 {
                    continue;
                }
                let mut close = false;
                'scan: for dy in 0..5 {
                    for dx in 0..5 {
                        if solid[(y + dy - 2) * 2048 + x + dx - 2] {
                            close = true;
                            break 'scan;
                        }
                    }
                }
                if close {
                    near += 1;
                    bled += (p[0].max(p[1]).max(p[2]) > 0) as usize;
                }
            }
        }
        assert!(near > 1000, "{near}");
        assert!(bled * 100 >= near * 95, "bled {bled} of {near}");

        // The alpha is straight: where it is partial the colour is stronger than it.
        let (mut partial, mut straight) = (0usize, 0usize);
        for p in atlas.pixels() {
            let a = p.0[3];
            if a > 0 && a < 255 {
                partial += 1;
                straight += (p.0[0].max(p.0[1]).max(p.0[2]) > a) as usize;
            }
        }
        assert!(partial > 10_000);
        assert!(straight * 2 >= partial, "straight {straight} of {partial}");

        // The distance field's edge (B = 0.5) agrees with the picture's alpha, per 8x8 block.
        let (mut checked, mut agree) = (0usize, 0usize);
        for sy in 0..256usize {
            for sx in 0..256usize {
                let mut sum = 0u32;
                for dy in 0..8 {
                    for dx in 0..8 {
                        sum += px(sx * 8 + dx, sy * 8 + dy)[3] as u32;
                    }
                }
                let a = sum as f32 / (64.0 * 255.0);
                let b = sdf.get_pixel(sx as u32, sy as u32).0[2] as f32 / 255.0;
                if a > 0.75 {
                    checked += 1;
                    agree += (b >= 0.5) as usize;
                } else if a < 0.25 {
                    checked += 1;
                    agree += (b < 0.5) as usize;
                }
            }
        }
        assert!(agree * 100 >= checked * 97, "agree {agree} of {checked}");
    }

    #[test]
    fn emoji_atlas_pair_embedded_decodes() {
        let pair = embedded_emoji_atlas_pair().unwrap();
        assert_eq!(pair.emoji.dimensions(), (EMOJI_ATLAS_DIM, EMOJI_ATLAS_DIM));
        assert_eq!(pair.sdf.dimensions(), (EMOJI_SDF_DIM, EMOJI_SDF_DIM));
    }

    #[test]
    fn emoji_atlas_pair_rejects_bad_inputs() {
        let emoji = embedded_asset_bytes(EMOJI_ATLAS_REL).unwrap();
        let sdf = embedded_asset_bytes(EMOJI_SDF_REL).unwrap();
        let crests = embedded_asset_bytes("emoji_tunnel/crests.png").unwrap();
        assert!(decode_emoji_atlas_pair(emoji, sdf).is_ok());
        assert!(decode_emoji_atlas_pair(&emoji[..emoji.len() / 2], sdf).is_err());
        assert!(decode_emoji_atlas_pair(sdf, emoji).is_err());
        assert!(decode_emoji_atlas_pair(crests, sdf).is_err());
        assert!(decode_emoji_atlas_pair(&[], sdf).is_err());
        assert!(decode_emoji_atlas_pair(emoji, &[]).is_err());
    }

    fn write_atlas_file(dir: &Path, rel: &str, bytes: &[u8]) {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn emoji_atlas_pair_falls_back_together_when_one_file_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        write_atlas_file(
            dir.path(),
            EMOJI_ATLAS_REL,
            embedded_asset_bytes(EMOJI_ATLAS_REL).unwrap(),
        );
        let (_, source) = load_emoji_atlas_pair(dir.path()).unwrap();
        assert_eq!(source, EmojiAtlasSource::Embedded);
    }

    #[test]
    fn emoji_atlas_pair_falls_back_together_when_one_file_is_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        write_atlas_file(
            dir.path(),
            EMOJI_ATLAS_REL,
            embedded_asset_bytes(EMOJI_ATLAS_REL).unwrap(),
        );
        write_atlas_file(dir.path(), EMOJI_SDF_REL, &[0xA5; 16]);
        let (pair, source) = load_emoji_atlas_pair(dir.path()).unwrap();
        assert_eq!(source, EmojiAtlasSource::Embedded);
        let embedded = embedded_emoji_atlas_pair().unwrap();
        assert_eq!(pair.emoji.as_raw(), embedded.emoji.as_raw());
        assert_eq!(pair.sdf.as_raw(), embedded.sdf.as_raw());
    }

    #[test]
    fn emoji_atlas_pair_loads_from_disk_when_both_are_valid() {
        let dir = tempfile::tempdir().unwrap();
        for rel in [EMOJI_ATLAS_REL, EMOJI_SDF_REL] {
            write_atlas_file(dir.path(), rel, embedded_asset_bytes(rel).unwrap());
        }
        let (_, source) = load_emoji_atlas_pair(dir.path()).unwrap();
        assert_eq!(source, EmojiAtlasSource::Disk);
        let (_, source) = load_emoji_atlas_pair(Path::new("")).unwrap();
        assert_eq!(source, EmojiAtlasSource::Embedded);
    }

    #[test]
    fn set_scene_registers_all_eight_gpu_scenes_and_marks_ping_pong_clear() {
        let mut renderer = GlVisualizerRenderer::new(PathBuf::new(), PathBuf::new(), None);
        assert_eq!(renderer.active_scene(), ActiveScene::Growth);
        assert!(!renderer.pending_ping_pong_clear);
        assert!(!renderer.hot_reload_enabled);

        for (id, expected) in [
            ("armillary", ActiveScene::Armillary),
            ("bellamy", ActiveScene::Bellamy),
            ("crt_wall", ActiveScene::CrtWall),
            ("emoji_tunnel", ActiveScene::EmojiTunnel),
            ("meadow", ActiveScene::Meadow),
            ("neon_street", ActiveScene::NeonStreet),
            ("paperclip", ActiveScene::Paperclip),
            ("torii_sea", ActiveScene::ToriiSea),
            ("validation", ActiveScene::Validation),
            ("growth", ActiveScene::Growth),
        ] {
            renderer.pending_ping_pong_clear = false;
            renderer
                .set_scene(id)
                .unwrap_or_else(|e| panic!("set_scene({id}) failed: {e}"));
            assert_eq!(renderer.active_scene(), expected);
            assert!(renderer.pending_ping_pong_clear);
        }

        assert!(renderer.set_scene("nonexistent_scene").is_err());
    }

    #[test]
    fn tier_render_profiles_match_visualizer_tier_dart() {
        let t0 = TierRenderProfile::from_tier(DeviceTier::T0);
        assert_eq!(t0.tier_number, 0.0);
        assert_eq!(t0.max_raymarch_steps, 16.0);
        assert_eq!(t0.render_scale, 0.50);
        assert_eq!(t0.frame_quality, 0.15);
        assert!(!t0.enable_hdr);
        assert_eq!(t0.bloom_levels, 0);
        assert_eq!(t0.rcas_strength, 0.25);
        assert!(!t0.enable_dof);
        assert!(!t0.enable_trail_passes);

        let t1 = TierRenderProfile::from_tier(DeviceTier::T1);
        assert_eq!(t1.tier_number, 1.0);
        assert_eq!(t1.max_raymarch_steps, 28.0);
        assert_eq!(t1.render_scale, 0.50);
        assert_eq!(t1.frame_quality, 0.45);
        assert!(!t1.enable_hdr);
        assert_eq!(t1.bloom_levels, 0);
        assert_eq!(t1.rcas_strength, 0.20);
        assert!(!t1.enable_dof);
        assert!(t1.enable_trail_passes);

        let t2 = TierRenderProfile::from_tier(DeviceTier::T2);
        assert_eq!(t2.tier_number, 2.0);
        assert_eq!(t2.max_raymarch_steps, 48.0);
        assert_eq!(t2.render_scale, 0.85);
        assert_eq!(t2.frame_quality, 0.75);
        assert!(t2.enable_hdr);
        assert_eq!(t2.bloom_levels, 2);
        assert_eq!(t2.rcas_strength, 0.15);
        assert!(t2.enable_dof);
        assert!(t2.enable_trail_passes);

        let t3 = TierRenderProfile::from_tier(DeviceTier::T3);
        assert_eq!(t3.tier_number, 3.0);
        assert_eq!(t3.max_raymarch_steps, 64.0);
        assert_eq!(t3.render_scale, 1.00);
        assert_eq!(t3.frame_quality, 1.00);
        assert!(t3.enable_hdr);
        assert_eq!(t3.bloom_levels, 3);
        assert_eq!(t3.rcas_strength, 0.0);
        assert!(t3.enable_dof);
        assert!(t3.enable_trail_passes);
    }

    #[test]
    fn internal_scene_dimensions_halves_t0_t1_continuous_scenes() {
        for scene in [
            ActiveScene::Armillary,
            ActiveScene::Bellamy,
            ActiveScene::CrtWall,
            ActiveScene::EmojiTunnel,
            ActiveScene::Growth,
            ActiveScene::NeonStreet,
            ActiveScene::ToriiSea,
        ] {
            assert_eq!(
                internal_scene_dimensions(scene, DeviceTier::T0, 1024, 768, true),
                (512, 384)
            );
            assert_eq!(
                internal_scene_dimensions(scene, DeviceTier::T1, 1024, 768, true),
                (512, 384)
            );
            assert_eq!(
                internal_scene_dimensions(scene, DeviceTier::T2, 1024, 768, true),
                (1024, 768)
            );
            assert_eq!(
                internal_scene_dimensions(scene, DeviceTier::T3, 1024, 768, true),
                (1024, 768)
            );
            assert_eq!(
                internal_scene_dimensions(scene, DeviceTier::T0, 512, 384, false),
                (512, 384)
            );
        }

        for pixel_art in [
            ActiveScene::Paperclip,
            ActiveScene::Meadow,
            ActiveScene::Validation,
        ] {
            assert_eq!(
                internal_scene_dimensions(pixel_art, DeviceTier::T0, 1024, 768, true),
                (1024, 768)
            );
            assert_eq!(
                internal_scene_dimensions(pixel_art, DeviceTier::T1, 1024, 768, true),
                (1024, 768)
            );
        }
    }

    #[test]
    fn effective_render_scale_distinguishes_halfres_from_native() {
        let (t0_w, _) =
            internal_scene_dimensions(ActiveScene::ToriiSea, DeviceTier::T0, 1024, 768, true);
        assert!((effective_render_scale(t0_w, 1024, true, None) - 0.5).abs() < 1e-6);

        let (t1_w, _) =
            internal_scene_dimensions(ActiveScene::ToriiSea, DeviceTier::T1, 1920, 1080, true);
        assert!((effective_render_scale(t1_w, 1920, true, None) - 0.5).abs() < 1e-6);

        let (t2_w, _) =
            internal_scene_dimensions(ActiveScene::ToriiSea, DeviceTier::T2, 1600, 900, true);
        assert!((effective_render_scale(t2_w, 1600, true, None) - 1.0).abs() < 1e-6);

        let (t3_w, _) =
            internal_scene_dimensions(ActiveScene::ToriiSea, DeviceTier::T3, 1920, 1080, true);
        assert!((effective_render_scale(t3_w, 1920, true, None) - 1.0).abs() < 1e-6);

        // Native 1.0x capture on T0/T1 (internal_halfres_enabled == false) reports 1.0.
        assert!((effective_render_scale(512, 1024, false, None) - 1.0).abs() < 1e-6);
        assert!((effective_render_scale(1024, 1024, false, None) - 1.0).abs() < 1e-6);

        // Pixel-art scenes render 1:1 even when internal_halfres_enabled == true.
        let (meadow_w, _) =
            internal_scene_dimensions(ActiveScene::Meadow, DeviceTier::T0, 1024, 768, true);
        assert!((effective_render_scale(meadow_w, 1024, true, None) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn render_scale_override_takes_precedence_and_clears_packed_cache() {
        assert!((effective_render_scale(512, 512, false, Some(0.5)) - 0.5).abs() < 1e-6);
        assert!((effective_render_scale(1024, 1024, true, Some(0.5)) - 0.5).abs() < 1e-6);
        assert!((effective_render_scale(512, 512, false, Some(1.5)) - 1.0).abs() < 1e-6);
        assert!((effective_render_scale(512, 512, false, Some(-0.25)) - 0.0).abs() < 1e-6);
        // Non-finite overrides are ignored and fall back to computed render scale.
        assert!((effective_render_scale(512, 1024, true, Some(f32::NAN)) - 0.5).abs() < 1e-6);
        assert!((effective_render_scale(512, 1024, true, Some(f32::INFINITY)) - 0.5).abs() < 1e-6);
        assert!(
            (effective_render_scale(512, 1024, false, Some(f32::NEG_INFINITY)) - 1.0).abs() < 1e-6
        );

        let mut renderer = GlVisualizerRenderer::new(PathBuf::new(), PathBuf::new(), None);
        assert_eq!(renderer.render_scale_override, None);

        renderer.cached_packed_key = Some((1, 512, 384, DeviceTier::T0, 1.0f32.to_bits()));
        renderer.pending_ab_frame = Some(make_test_pending_ab_frame(
            ActiveScene::ToriiSea,
            DeviceTier::T0,
            1024,
            768,
            RenderDestination::InternalTexture,
        ));
        // Setting the same value (None) preserves cached_packed_key and pending_ab_frame.
        renderer.set_render_scale_override(None);
        assert!(renderer.cached_packed_key.is_some());
        assert!(renderer.has_pending_ab_frame());

        // Changing to Some(0.5) updates the override and clears cached_packed_key + pending_ab_frame.
        renderer.set_render_scale_override(Some(0.5));
        assert_eq!(renderer.render_scale_override, Some(0.5));
        assert_eq!(renderer.cached_packed_key, None);
        assert!(!renderer.has_pending_ab_frame());

        renderer.cached_packed_key = Some((1, 512, 384, DeviceTier::T0, 0.5f32.to_bits()));
        // Setting the same Some(0.5) preserves cached_packed_key.
        renderer.set_render_scale_override(Some(0.5));
        assert!(renderer.cached_packed_key.is_some());

        // Clearing back to None invalidates cached_packed_key.
        renderer.set_render_scale_override(None);
        assert_eq!(renderer.render_scale_override, None);
        assert_eq!(renderer.cached_packed_key, None);
    }

    #[test]
    fn can_present_scene_out_directly_only_for_meadow() {
        assert!(can_present_scene_out_directly_in_internal_texture(
            ActiveScene::Meadow
        ));
        for scene in [
            ActiveScene::Armillary,
            ActiveScene::Bellamy,
            ActiveScene::CrtWall,
            ActiveScene::EmojiTunnel,
            ActiveScene::Growth,
            ActiveScene::NeonStreet,
            ActiveScene::Paperclip,
            ActiveScene::ToriiSea,
            ActiveScene::Validation,
        ] {
            assert!(
                !can_present_scene_out_directly_in_internal_texture(scene),
                "{scene:?} must present via final in InternalTexture mode"
            );
        }
    }

    #[test]
    fn tier_override_syncs_frame_quality_in_packed_snapshot() {
        let base = Arc::new(default_scene_snapshot("Growth", 1.0));
        assert_eq!(base.quality, 0.75);

        let t0_profile = TierRenderProfile::from_tier(DeviceTier::T0);
        let synced = effective_frame_snapshot(Arc::clone(&base), Some(DeviceTier::T0), t0_profile);
        assert_eq!(synced.quality, 0.15);

        let packed = pack_frame_snapshot(
            &synced,
            t0_profile.tier_number,
            t0_profile.max_raymarch_steps,
            t0_profile.render_scale,
            16.0 / 9.0,
        );
        // `rvReadCore(24.0)` reads `u_frame[208 + 24]`.
        assert_eq!(packed.u_frame[208 + 24], 0.15);

        // Without an override, the snapshot's own quality is preserved.
        let unoverridden = effective_frame_snapshot(Arc::clone(&base), None, t0_profile);
        assert_eq!(unoverridden.quality, 0.75);
    }

    #[test]
    fn composite_pass_needed_bypasses_sdr_when_no_active_transition() {
        // HDR scenes always need composite.frag.
        assert!(composite_pass_needed(false, None));

        // SDR scenes skip composite.frag with no transition or zero-progress fade.
        assert!(!composite_pass_needed(true, None));
        let keep_fade = TransitionUniforms {
            kind: 0,
            progress: 0.0,
            seed: 0,
            color: [0.0; 4],
            cutin: [0.0; 4],
            extra: [0.0; 4],
        };
        assert!(!composite_pass_needed(true, Some(&keep_fade)));

        // Active fade or non-fade transitions still run composite.frag.
        let active_fade = TransitionUniforms {
            progress: 0.25,
            ..keep_fade
        };
        assert!(composite_pass_needed(true, Some(&active_fade)));

        let dissolve = TransitionUniforms {
            kind: 1,
            progress: 0.0,
            ..keep_fade
        };
        assert!(composite_pass_needed(true, Some(&dissolve)));
    }

    #[test]
    fn tier_override_updates_and_resets() {
        let mut renderer = GlVisualizerRenderer::new(PathBuf::new(), PathBuf::new(), None);
        assert_eq!(renderer.tier_override(), None);
        renderer.set_tier_override(Some(DeviceTier::T0));
        assert_eq!(renderer.tier_override(), Some(DeviceTier::T0));
        renderer.set_tier_override(None);
        assert_eq!(renderer.tier_override(), None);
    }

    #[test]
    fn hot_reload_defaults_off_in_release_and_respects_env_override() {
        // Empty or non-existent directories never enable hot reload.
        assert!(!should_enable_hot_reload(Path::new("")));
        assert!(!should_enable_hot_reload(Path::new(
            "/nonexistent/rune_shader_dir_test"
        )));

        // Debug builds enable hot reload unless RUNE_GL_HOT_RELOAD=0.
        assert!(should_enable_hot_reload_for_env(true, None));
        assert!(should_enable_hot_reload_for_env(true, Some("1")));
        assert!(should_enable_hot_reload_for_env(true, Some("true")));
        assert!(!should_enable_hot_reload_for_env(true, Some("0")));

        // Release builds disable hot reload unless RUNE_GL_HOT_RELOAD=1.
        assert!(!should_enable_hot_reload_for_env(false, None));
        assert!(!should_enable_hot_reload_for_env(false, Some("0")));
        assert!(!should_enable_hot_reload_for_env(false, Some("true")));
        assert!(should_enable_hot_reload_for_env(false, Some("1")));
    }

    fn make_test_pending_ab_frame(
        scene: ActiveScene,
        tier: DeviceTier,
        width: u32,
        height: u32,
        destination: RenderDestination,
    ) -> PendingAbFrame {
        PendingAbFrame {
            scene,
            tier,
            width,
            height,
            destination_kind: destination.kind(),
            flip_y: destination.flip_y(),
            out_fbo: NativeFramebuffer(NonZeroU32::new(7).unwrap()),
            out_tex: NativeTexture(NonZeroU32::new(9).unwrap()),
            out_w: width / 4,
            out_h: height / 4,
            snapshot: Arc::new(default_scene_snapshot("Paperclip", 1.0)),
            profile: TierRenderProfile::from_tier(tier),
            normalized_post: [0.0; 16],
            bloom_scale: 0.0,
            bypass_tone_map: true,
            nearest_blit: true,
        }
    }

    #[test]
    fn ab_slicing_activates_only_on_t0_with_offscreen_downscale() {
        // T0 with downscaled offscreen FBO activates Phase A deferral.
        assert!(should_defer_ab_phase_a(
            DeviceTier::T0,
            320,
            180,
            1280,
            720,
            true
        ));
        // Width-only or height-only downscale also activates on T0.
        assert!(should_defer_ab_phase_a(
            DeviceTier::T0,
            640,
            720,
            1280,
            720,
            true
        ));
        assert!(should_defer_ab_phase_a(
            DeviceTier::T0,
            1280,
            360,
            1280,
            720,
            true
        ));

        // No offscreen downscale (1:1 render) bypasses AB-slicing even on T0.
        assert!(!should_defer_ab_phase_a(
            DeviceTier::T0,
            640,
            360,
            640,
            360,
            true
        ));
        // Explicitly disabled bypasses AB-slicing on T0.
        assert!(!should_defer_ab_phase_a(
            DeviceTier::T0,
            320,
            180,
            1280,
            720,
            false
        ));

        // T1, T2, and T3 always bypass AB-slicing even when downscaled.
        for tier in [DeviceTier::T1, DeviceTier::T2, DeviceTier::T3] {
            assert!(!should_defer_ab_phase_a(tier, 320, 180, 1280, 720, true));
        }
    }

    #[test]
    fn pending_ab_frame_invalidates_on_resize_scene_tier_flip_or_destination_change() {
        let dest_internal = RenderDestination::InternalTexture;
        let pending = make_test_pending_ab_frame(
            ActiveScene::Paperclip,
            DeviceTier::T0,
            1280,
            720,
            dest_internal,
        );

        // Exact match succeeds.
        assert!(pending.matches(
            ActiveScene::Paperclip,
            DeviceTier::T0,
            1280,
            720,
            dest_internal
        ));

        // Resize invalidates.
        assert!(!pending.matches(
            ActiveScene::Paperclip,
            DeviceTier::T0,
            1024,
            720,
            dest_internal
        ));
        assert!(!pending.matches(
            ActiveScene::Paperclip,
            DeviceTier::T0,
            1280,
            600,
            dest_internal
        ));

        // Scene change invalidates.
        assert!(!pending.matches(
            ActiveScene::Growth,
            DeviceTier::T0,
            1280,
            720,
            dest_internal
        ));

        // Tier change invalidates.
        assert!(!pending.matches(
            ActiveScene::Paperclip,
            DeviceTier::T1,
            1280,
            720,
            dest_internal
        ));

        // Destination kind change invalidates.
        assert!(!pending.matches(
            ActiveScene::Paperclip,
            DeviceTier::T0,
            1280,
            720,
            RenderDestination::BoundSurface { flip_y: false }
        ));

        // ExternalFbo matches across double-buffered host FBO handles if flip_y matches,
        // and invalidates when flip_y changes.
        let ext_a = RenderDestination::ExternalFbo {
            fbo: NonZeroU32::new(1).map(NativeFramebuffer),
            flip_y: false,
        };
        let ext_b = RenderDestination::ExternalFbo {
            fbo: NonZeroU32::new(2).map(NativeFramebuffer),
            flip_y: false,
        };
        let ext_flipped = RenderDestination::ExternalFbo {
            fbo: NonZeroU32::new(2).map(NativeFramebuffer),
            flip_y: true,
        };
        let pending_ext =
            make_test_pending_ab_frame(ActiveScene::Paperclip, DeviceTier::T0, 1280, 720, ext_a);
        assert!(pending_ext.matches(ActiveScene::Paperclip, DeviceTier::T0, 1280, 720, ext_b));
        assert!(!pending_ext.matches(
            ActiveScene::Paperclip,
            DeviceTier::T0,
            1280,
            720,
            ext_flipped
        ));
    }

    #[test]
    fn renderer_clears_pending_ab_frame_on_scene_tier_and_toggle_changes() {
        let mut renderer = GlVisualizerRenderer::new(PathBuf::new(), PathBuf::new(), None);
        assert!(renderer.ab_slicing_enabled());
        assert!(!renderer.has_pending_ab_frame());

        renderer.set_scene("paperclip").unwrap();
        renderer.pending_ab_frame = Some(make_test_pending_ab_frame(
            ActiveScene::Paperclip,
            DeviceTier::T0,
            1280,
            720,
            RenderDestination::InternalTexture,
        ));
        assert!(renderer.has_pending_ab_frame());

        // Switching to the same scene keeps pending state; switching to another scene clears it.
        renderer.set_scene("paperclip").unwrap();
        assert!(renderer.has_pending_ab_frame());
        renderer.set_scene("growth").unwrap();
        assert!(!renderer.has_pending_ab_frame());

        // Changing tier override clears pending state.
        renderer.pending_ab_frame = Some(make_test_pending_ab_frame(
            ActiveScene::Growth,
            DeviceTier::T0,
            1280,
            720,
            RenderDestination::InternalTexture,
        ));
        renderer.set_tier_override(Some(DeviceTier::T1));
        assert!(!renderer.has_pending_ab_frame());

        // Disabling AB-slicing clears pending state.
        renderer.pending_ab_frame = Some(make_test_pending_ab_frame(
            ActiveScene::Growth,
            DeviceTier::T0,
            1280,
            720,
            RenderDestination::InternalTexture,
        ));
        renderer.set_ab_slicing_enabled(false);
        assert!(!renderer.ab_slicing_enabled());
        assert!(!renderer.has_pending_ab_frame());
    }

    #[test]
    fn odd_dimension_ab_frame_defers_and_routes_scene_cnn_to_fallback() {
        let (out_w, out_h) = (641u32, 481u32);
        let (in_w, in_h) =
            internal_scene_dimensions(ActiveScene::ToriiSea, DeviceTier::T0, out_w, out_h, true);
        assert_eq!((in_w, in_h), (320, 240));
        assert!(should_defer_ab_phase_a(
            DeviceTier::T0,
            in_w,
            in_h,
            out_w,
            out_h,
            true
        ));

        let pending = make_test_pending_ab_frame(
            ActiveScene::ToriiSea,
            DeviceTier::T0,
            out_w,
            out_h,
            RenderDestination::InternalTexture,
        );
        assert!(pending.matches(
            ActiveScene::ToriiSea,
            DeviceTier::T0,
            out_w,
            out_h,
            RenderDestination::InternalTexture
        ));

        // 320x240 -> 641x481 is not exact 2x, so SceneCnn must route to fallback_policy_for_scene.
        assert!(!crate::upscale::is_exact_2x((in_w, in_h), (out_w, out_h)));
        let policy = halfres_policy_for_scene(ActiveScene::ToriiSea.slug(), DeviceTier::T0);
        assert_eq!(policy.algorithm, UpscaleAlgorithm::SceneCnn);
        let resolved = crate::upscale::resolve_scene_policy_for_capabilities(
            policy.algorithm,
            ActiveScene::ToriiSea.slug(),
            DeviceTier::T0,
            (in_w, in_h),
            (out_w, out_h),
            policy.sharpness,
            true,
            true,
        );
        assert_eq!(
            resolved,
            crate::upscale::fallback_policy_for_scene(ActiveScene::ToriiSea.slug(), DeviceTier::T0)
        );
        assert_eq!(resolved.algorithm, UpscaleAlgorithm::Sgsr1);
    }

    #[test]
    fn cover_wall_stays_full_res_and_lyrics_overlay_transitions_cleanly() {
        for tier in [
            DeviceTier::T0,
            DeviceTier::T1,
            DeviceTier::T2,
            DeviceTier::T3,
        ] {
            assert_eq!(
                internal_scene_dimensions(ActiveScene::CoverWall, tier, 1080, 2400, true),
                (1080, 2400)
            );
        }

        let mut renderer = GlVisualizerRenderer::new(PathBuf::new(), PathBuf::new(), None);
        assert!(!renderer.lyrics_overlay_enabled());
        assert!(!renderer.should_render_lyrics_overlay());

        // Switching to cover_wall works cleanly.
        renderer.set_scene("cover_wall").unwrap();
        assert_eq!(renderer.active_scene(), ActiveScene::CoverWall);

        // Enabling overlay without a decoded lyric frame stays false.
        renderer.set_lyrics_overlay_enabled(true);
        assert!(renderer.lyrics_overlay_enabled());
        assert!(!renderer.should_render_lyrics_overlay());

        // Installing a minimal valid empty lyric frame enables the overlay pass.
        let mut frame = Vec::with_capacity(crate::lyrics::HEADER_BYTES);
        frame.extend_from_slice(&crate::lyrics::LYRICS_FRAME_VERSION.to_le_bytes());
        frame.extend_from_slice(&2.0_f32.to_le_bytes());
        frame.extend_from_slice(&0.30_f32.to_le_bytes());
        frame.extend_from_slice(&0_u32.to_le_bytes());
        frame.extend_from_slice(&0_u32.to_le_bytes());
        renderer.lyrics_mut().set_frame_bytes(&frame).unwrap();
        assert!(renderer.should_render_lyrics_overlay());

        // Overlay also runs on top of audio visualizer scenes.
        renderer.set_scene("growth").unwrap();
        assert!(renderer.should_render_lyrics_overlay());

        // Standalone ActiveScene::Lyrics suppresses the redundant overlay pass.
        renderer.set_scene("lyrics").unwrap();
        assert!(!renderer.should_render_lyrics_overlay());

        // Switching back to cover_wall re-enables overlay; disabling clears it.
        renderer.set_scene("cover_wall").unwrap();
        assert!(renderer.should_render_lyrics_overlay());
        renderer.set_lyrics_overlay_enabled(false);
        assert!(!renderer.should_render_lyrics_overlay());
    }

    #[test]
    fn warmup_manifest_drift_rewrites_manifest_and_next_check_matches() {
        let dir = std::env::temp_dir().join(format!(
            "rune_warmup_manifest_drift_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let initial = WarmupManifest::new(
            "ARM",
            "Immortalis-G715",
            "OpenGL ES 3.2 v1.r44",
            GlslDialect::Es300,
            DeviceTier::T2,
        );
        initial.write_atomic(&dir).unwrap();

        // Simulate driver / GL version drift.
        let first_check = reconcile_warmup_manifest_on_init(
            &dir,
            "ARM",
            "Immortalis-G715",
            "OpenGL ES 3.2 v1.r49",
            GlslDialect::Es300,
            DeviceTier::T3,
        );
        assert!(matches!(first_check, WarmupManifestCheck::Mismatch { .. }));

        // On-disk manifest is now updated to the new GL version while preserving tier T2.
        let persisted = WarmupManifest::read_from(&dir)
            .unwrap()
            .expect("manifest persisted");
        assert_eq!(persisted.gl_version, "OpenGL ES 3.2 v1.r49");
        assert_eq!(persisted.tier, "T2");

        // Subsequent context initialization matches cleanly with zero drift.
        let second_check = reconcile_warmup_manifest_on_init(
            &dir,
            "ARM",
            "Immortalis-G715",
            "OpenGL ES 3.2 v1.r49",
            GlslDialect::Es300,
            DeviceTier::T3,
        );
        assert!(matches!(second_check, WarmupManifestCheck::Matched(_)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gl_state_guard_dispatch_respects_context_isolation() {
        assert!(GlVisualizerRenderer::should_capture_gl_state_guard(
            RenderDestination::InternalTexture
        ));
        assert!(GlVisualizerRenderer::should_capture_gl_state_guard(
            RenderDestination::ExternalFbo {
                fbo: None,
                flip_y: false,
            }
        ));
        assert!(GlVisualizerRenderer::should_capture_gl_state_guard(
            RenderDestination::ExternalFbo {
                fbo: NonZeroU32::new(7).map(NativeFramebuffer),
                flip_y: true,
            }
        ));
        assert!(!GlVisualizerRenderer::should_capture_gl_state_guard(
            RenderDestination::BoundSurface { flip_y: false }
        ));
        assert!(!GlVisualizerRenderer::should_capture_gl_state_guard(
            RenderDestination::BoundSurface { flip_y: true }
        ));
    }
}
