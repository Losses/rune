//! Bellamy scene pipeline (`bellamy.frag` at 1.0x -> SDR composite with
//! `uBypassToneMap = 1.0` and zero bloom).

use anyhow::Result;

use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::bind_scene_uniforms;

/// Render the single-pass SDR Bellamy scene followed by bypass-tonemap composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Bellamy");

    let prog_out = ctx.get_or_compile_program("bellamy.frag")?;
    let (out_fbo, out_tex) = ctx.ensure_target("bellamy:out", width, height)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: bellamy.frag -> out (1.0x, already final sRGB)
        ops.bind_framebuffer(Some(out_fbo));
        ops.viewport(width, height);
        ops.use_program(prog_out);
        bind_scene_uniforms(
            ops,
            prog_out,
            &prep.snapshot,
            packed,
            width,
            height,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_out, "uState", 0, handles.state_tex);
        ops.draw_fullscreen_triangle(handles.vao);
    }

    ctx.finish_sdr_post(
        &prep.snapshot,
        out_tex,
        width,
        height,
        width,
        height,
        destination,
    )
}
