//! Armillary scene pipeline (`armillary_lite.frag` on T0/T1, `armillary.frag`
//! on T2/T3, at 0.75x -> bloom + composite or SDR bypass).

use anyhow::Result;
use visualizer::DeviceTier;

use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

pub(crate) fn shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 | DeviceTier::T1 => "armillary_lite.frag",
        DeviceTier::T2 | DeviceTier::T3 => "armillary.frag",
    }
}

/// Render the Armillary scene followed by tier-aware bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Armillary");

    let prog_out = ctx.get_or_compile_program(shader_for_tier(prep.profile.tier))?;
    let (out_w, out_h) = pass_size(width, height, 0.75);
    let (out_fbo, out_tex) = ctx.ensure_target("armillary:out", out_w, out_h)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: armillary(_lite).frag -> out (0.75x)
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(out_w, out_h);
        ops.use_program(prog_out);
        bind_scene_uniforms(
            ops,
            prog_out,
            &prep.snapshot,
            packed,
            out_w,
            out_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_out, "uState", 0, handles.state_tex);
        ops.draw_fullscreen_triangle(handles.vao);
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
