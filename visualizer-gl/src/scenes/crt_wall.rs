//! CRT Wall scene pipeline:
//! - Pass 1 (`scope_buf`, 0.30x, persistent ping-pong on T1-T3, no trail on T0):
//!   `crt_wall_scope.frag`
//! - Pass 2 (`geom`, RGBA8 nearest-clamp, 0.75x on T0, 1.0x on T1-T3):
//!   `crt_wall_geom_t0.frag` (T0) or `crt_wall_geom.frag` (T1-T3)
//! - Pass 3 (`out`, 0.75x on T0, 1.0x on T1-T3):
//!   - T0: three mutually exclusive passes into the same `out` FBO (single TBDR
//!     tile pass, zero extra DRAM traffic) so register pressure stays below
//!     Mali-G52 spill thresholds:
//!     `crt_wall_sides_t0.frag` (miss, back wall, side/top/bottom faces),
//!     `crt_wall_front_t0.frag` (front cabinet/bezel/panel/grille/knobs), and
//!     `crt_wall_screen_t0.frag` (CRT screen pixels only)
//!   - T1: `crt_wall_view_lite.frag`
//!   - T2/T3: `crt_wall_view.frag`
//! - Followed by tier-aware bloom + composite (or SDR bypass on T0/T1).

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::{TextureFormat, TextureSampling};
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const SCOPE_BUF_KEY: &str = "crt_wall:scope_buf";
const GEOM_BUF_KEY: &str = "crt_wall:geom";

const T0_VIEW_SHADERS: &[&str] = &[
    "crt_wall_sides_t0.frag",
    "crt_wall_front_t0.frag",
    "crt_wall_screen_t0.frag",
];
const T1_VIEW_SHADERS: &[&str] = &["crt_wall_view_lite.frag"];
const FULL_VIEW_SHADERS: &[&str] = &["crt_wall_view.frag"];

pub(crate) fn geom_shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "crt_wall_geom_t0.frag",
        DeviceTier::T1 | DeviceTier::T2 | DeviceTier::T3 => "crt_wall_geom.frag",
    }
}

pub(crate) fn view_shaders_and_scale(tier: DeviceTier) -> (&'static [&'static str], f32) {
    match tier {
        DeviceTier::T0 => (T0_VIEW_SHADERS, 0.75),
        DeviceTier::T1 => (T1_VIEW_SHADERS, 1.0),
        DeviceTier::T2 | DeviceTier::T3 => (FULL_VIEW_SHADERS, 1.0),
    }
}

/// Render the CRT Wall scene followed by tier-aware post-processing.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "CRT Wall");
    let tier = prep.profile.tier;
    let geom_shader = geom_shader_for_tier(tier);
    let (view_shaders, view_scale) = view_shaders_and_scale(tier);

    let prog_scope = ctx.get_or_compile_program("crt_wall_scope.frag")?;
    let prog_geom = ctx.get_or_compile_program(geom_shader)?;
    let is_t0_split = view_shaders.len() == 3;
    let prog_view_primary = ctx.get_or_compile_program(view_shaders[0])?;
    let prog_view_front = if is_t0_split {
        Some(ctx.get_or_compile_program(view_shaders[1])?)
    } else {
        None
    };
    let prog_view_screen = if is_t0_split {
        Some(ctx.get_or_compile_program(view_shaders[2])?)
    } else {
        None
    };

    let plastic_tex =
        ctx.get_or_load_asset_texture("crt_wall/plastic.png", TextureSampling::linear_repeat());
    let plastic_tone_tex = ctx.get_or_load_asset_texture(
        "crt_wall/plastic_tone.png",
        TextureSampling::linear_repeat(),
    );

    let (scope_w, scope_h) = pass_size(width, height, 0.30);
    let (out_w, out_h) = pass_size(width, height, view_scale);

    let use_trails = prep.profile.enable_trail_passes;
    let (scope_fbo, scope_curr_tex, scope_prev_tex) = if use_trails {
        ctx.ensure_ping_pong_with_format(
            SCOPE_BUF_KEY,
            scope_w,
            scope_h,
            TextureFormat::R8,
            TextureSampling::linear_clamp(),
        )?
    } else {
        let (fbo, tex) = ctx.ensure_target_with_format(
            "crt_wall:scope_buf_notrail",
            scope_w,
            scope_h,
            TextureFormat::R8,
            TextureSampling::linear_clamp(),
        )?;
        (fbo, tex, ctx.gl_handles().fallback_tex)
    };
    let (geom_fbo, geom_tex) = ctx.ensure_target_with_format(
        GEOM_BUF_KEY,
        out_w,
        out_h,
        TextureFormat::Rgba8,
        TextureSampling::nearest_clamp(),
    )?;
    let (out_fbo, out_tex) = ctx.ensure_target("crt_wall:out", out_w, out_h)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: crt_wall_scope.frag -> scope_buf (0.30x, R8)
        ops.bind_framebuffer(Some(scope_fbo));
        if !use_trails {
            ops.invalidate_current_fbo(1);
        }
        ops.viewport(scope_w, scope_h);
        ops.use_program(prog_scope);
        bind_scene_uniforms(
            ops,
            prog_scope,
            &prep.snapshot,
            packed,
            scope_w,
            scope_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_scope, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_scope, "uPrevScopeBuf", 1, scope_prev_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 2: crt_wall_geom(_t0).frag -> geom (0.75x on T0, 1.0x on T1-T3, RGBA8 nearest)
        ops.bind_framebuffer(Some(geom_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);
        ops.use_program(prog_geom);
        bind_scene_uniforms(
            ops,
            prog_geom,
            &prep.snapshot,
            packed,
            out_w,
            out_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_geom, "uState", 0, handles.state_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 3: shade into out (0.75x on T0, 1.0x on T1-T3)
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);
        ops.use_program(prog_view_primary);
        bind_scene_uniforms(
            ops,
            prog_view_primary,
            &prep.snapshot,
            packed,
            out_w,
            out_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_view_primary, "uState", 0, handles.state_tex);
        if !is_t0_split {
            ops.bind_sampler_2d(prog_view_primary, "uScopeBuf", 1, scope_curr_tex);
            ops.bind_sampler_2d(prog_view_primary, "uCovers", 2, handles.covers_atlas_tex);
        }
        ops.bind_sampler_2d(prog_view_primary, "uPlastic", 3, plastic_tex);
        ops.bind_sampler_2d(prog_view_primary, "uPlasticTone", 4, plastic_tone_tex);
        ops.bind_sampler_2d(prog_view_primary, "uGeom", 5, geom_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 3b (T0 only): crt_wall_front_t0.frag -> same out FBO (no invalidate)
        if let Some(prog_front) = prog_view_front {
            ops.use_program(prog_front);
            bind_scene_uniforms(
                ops,
                prog_front,
                &prep.snapshot,
                packed,
                out_w,
                out_h,
                prep.profile,
                prep.state_height,
            );
            ops.bind_sampler_2d(prog_front, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(prog_front, "uCovers", 2, handles.covers_atlas_tex);
            ops.bind_sampler_2d(prog_front, "uPlastic", 3, plastic_tex);
            ops.bind_sampler_2d(prog_front, "uPlasticTone", 4, plastic_tone_tex);
            ops.bind_sampler_2d(prog_front, "uGeom", 5, geom_tex);
            ops.draw_fullscreen_triangle(handles.vao);
        }

        // Pass 3c (T0 only): crt_wall_screen_t0.frag -> same out FBO (no invalidate)
        if let Some(prog_screen) = prog_view_screen {
            ops.use_program(prog_screen);
            bind_scene_uniforms(
                ops,
                prog_screen,
                &prep.snapshot,
                packed,
                out_w,
                out_h,
                prep.profile,
                prep.state_height,
            );
            ops.bind_sampler_2d(prog_screen, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(prog_screen, "uScopeBuf", 1, scope_curr_tex);
            ops.bind_sampler_2d(prog_screen, "uCovers", 2, handles.covers_atlas_tex);
            ops.bind_sampler_2d(prog_screen, "uGeom", 5, geom_tex);
            ops.draw_fullscreen_triangle(handles.vao);
        }

        // Invalidate transient buffers after Pass 3 finishes reading them.
        ops.invalidate_fbo(geom_fbo, 1);
        if !use_trails {
            ops.invalidate_fbo(scope_fbo, 1);
        }
    }

    if use_trails {
        ctx.swap_ping_pong(SCOPE_BUF_KEY);
    }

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
