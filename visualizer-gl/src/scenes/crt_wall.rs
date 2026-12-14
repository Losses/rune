//! CRT Wall scene pipeline:
//! - Pass 1 (`scope_buf`, 0.30x, persistent ping-pong on T1-T3, no trail on T0):
//!   `crt_wall_scope.frag`
//! - Pass 2 (`out`): `crt_wall_view_t0.frag` (0.75x on T0),
//!   `crt_wall_view_lite.frag` (1.0x on T1), or `crt_wall_view.frag` (0.75x on T2, 1.0x on T3)
//! - Followed by tier-aware bloom + composite (or SDR bypass on T0/T1).

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::{TextureFormat, TextureSampling};
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const SCOPE_BUF_KEY: &str = "crt_wall:scope_buf";

pub(crate) fn view_shader_and_scale(tier: DeviceTier) -> (&'static str, f32) {
    match tier {
        DeviceTier::T0 => ("crt_wall_view_t0.frag", 0.75),
        DeviceTier::T1 => ("crt_wall_view_lite.frag", 1.0),
        DeviceTier::T2 => ("crt_wall_view.frag", 0.75),
        DeviceTier::T3 => ("crt_wall_view.frag", 1.0),
    }
}

/// Render the 2-pass CRT Wall scene followed by tier-aware post-processing.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "CRT Wall");
    let (view_shader, view_scale) = view_shader_and_scale(prep.profile.tier);

    let prog_scope = ctx.get_or_compile_program("crt_wall_scope.frag")?;
    let prog_view = ctx.get_or_compile_program(view_shader)?;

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

        // Pass 2: crt_wall_view(_t0|_lite).frag -> out (0.75x on T0/T2, 1.0x on T1/T3)
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);
        ops.use_program(prog_view);
        bind_scene_uniforms(
            ops,
            prog_view,
            &prep.snapshot,
            packed,
            out_w,
            out_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_view, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_view, "uScopeBuf", 1, scope_curr_tex);
        ops.bind_sampler_2d(prog_view, "uCovers", 2, handles.covers_atlas_tex);
        ops.bind_sampler_2d(prog_view, "uPlastic", 3, plastic_tex);
        ops.bind_sampler_2d(prog_view, "uPlasticTone", 4, plastic_tone_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Invalidate transient non-trail scope buffer after Pass 2 reads it.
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
