//! Armillary scene pipeline (`armillary.frag` at 0.75x -> bloom + composite).

use anyhow::Result;

use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

/// Render the Armillary scene followed by Dual Kawase bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Armillary");

    let prog_out = ctx.get_or_compile_program("armillary.frag")?;
    let (out_w, out_h) = pass_size(width, height, 0.75);
    let (out_fbo, out_tex) = ctx.ensure_target("armillary:out", out_w, out_h)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: armillary.frag -> out (0.75x)
        ops.bind_framebuffer(Some(out_fbo));
        ops.viewport(out_w, out_h);
        ops.use_program(prog_out);
        bind_scene_uniforms(
            ops,
            prog_out,
            &prep.snapshot,
            packed,
            out_w,
            out_h,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_out, "uState", 0, handles.state_tex);
        ops.draw_fullscreen_triangle(handles.vao);
    }

    ctx.finish_hdr_post(
        &prep.snapshot,
        out_tex,
        out_w,
        out_h,
        width,
        height,
        1.0,
        destination,
    )
}
