//! CRT Wall scene pipeline:
//! - Pass 1 (`scope_buf`, 0.3x, persistent ping-pong): `crt_wall_scope.frag`
//! - Pass 2 (`out`, 1.0x): `crt_wall_view.frag` with `uState`, `uScopeBuf`,
//!   `uCovers`, `uPlastic`, `uPlasticTone`
//! - Followed by Dual Kawase bloom and `composite.frag`.

use anyhow::Result;

use crate::fbo::TextureSampling;
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const SCOPE_BUF_KEY: &str = "crt_wall:scope_buf";

/// Render the 2-pass persistent CRT Wall scene followed by bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "CRT Wall");

    let prog_scope = ctx.get_or_compile_program("crt_wall_scope.frag")?;
    let prog_view = ctx.get_or_compile_program("crt_wall_view.frag")?;

    let plastic_tex =
        ctx.get_or_load_asset_texture("crt_wall/plastic.png", TextureSampling::linear_repeat());
    let plastic_tone_tex = ctx.get_or_load_asset_texture(
        "crt_wall/plastic_tone.png",
        TextureSampling::linear_repeat(),
    );

    let (scope_w, scope_h) = pass_size(width, height, 0.3);
    let (scope_fbo, scope_curr_tex, scope_prev_tex) = ctx.ensure_ping_pong(
        SCOPE_BUF_KEY,
        scope_w,
        scope_h,
        TextureSampling::linear_clamp(),
    )?;
    let (out_fbo, out_tex) = ctx.ensure_target("crt_wall:out", width, height)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: crt_wall_scope.frag -> persistent scope_buf.curr (0.3x)
        ops.bind_framebuffer(Some(scope_fbo));
        ops.viewport(scope_w, scope_h);
        ops.use_program(prog_scope);
        bind_scene_uniforms(
            ops,
            prog_scope,
            &prep.snapshot,
            packed,
            scope_w,
            scope_h,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_scope, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_scope, "uPrevScopeBuf", 1, scope_prev_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 2: crt_wall_view.frag -> out (1.0x)
        ops.bind_framebuffer(Some(out_fbo));
        ops.viewport(width, height);
        ops.use_program(prog_view);
        bind_scene_uniforms(
            ops,
            prog_view,
            &prep.snapshot,
            packed,
            width,
            height,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_view, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_view, "uScopeBuf", 1, scope_curr_tex);
        ops.bind_sampler_2d(prog_view, "uCovers", 2, handles.covers_atlas_tex);
        ops.bind_sampler_2d(prog_view, "uPlastic", 3, plastic_tex);
        ops.bind_sampler_2d(prog_view, "uPlasticTone", 4, plastic_tone_tex);
        ops.draw_fullscreen_triangle(handles.vao);
    }

    // Swap ping-pong buffers so the newly written scope buffer becomes `prev` next frame.
    ctx.swap_ping_pong(SCOPE_BUF_KEY);

    ctx.finish_hdr_post(
        &prep.snapshot,
        out_tex,
        width,
        height,
        width,
        height,
        1.0,
        destination,
    )
}
