//! Growth scene pipeline (`growth_view.frag` -> `growth_depth.frag` -> `growth_dof.frag`).

use anyhow::Result;

use crate::fbo::TextureSampling;
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

/// Render the 3-pass Growth scene followed by Dual Kawase bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Growth");

    let prog_view = ctx.get_or_compile_program("growth_view.frag")?;
    let prog_depth = ctx.get_or_compile_program("growth_depth.frag")?;
    let prog_dof = ctx.get_or_compile_program("growth_dof.frag")?;

    let surface_tex =
        ctx.get_or_load_asset_texture("growth/surface.png", TextureSampling::linear_repeat());
    let surface_tone_tex =
        ctx.get_or_load_asset_texture("growth/surface_tone.png", TextureSampling::linear_repeat());

    let (lit_w, lit_h) = pass_size(width, height, 0.67);
    let (depth_w, depth_h) = pass_size(width, height, 0.35);

    let (lit_fbo, lit_tex) = ctx.ensure_target("growth:lit", lit_w, lit_h)?;
    let (depth_fbo, depth_tex) = ctx.ensure_target("growth:depth", depth_w, depth_h)?;
    let (out_fbo, out_tex) = ctx.ensure_target("growth:out", width, height)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: growth_view.frag -> lit (0.67x)
        ops.bind_framebuffer(Some(lit_fbo));
        ops.viewport(lit_w, lit_h);
        ops.use_program(prog_view);
        bind_scene_uniforms(
            ops,
            prog_view,
            &prep.snapshot,
            packed,
            lit_w,
            lit_h,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_view, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_view, "uSurface", 1, surface_tex);
        ops.bind_sampler_2d(prog_view, "uSurfaceTone", 2, surface_tone_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 2: growth_depth.frag -> depth (0.35x)
        ops.bind_framebuffer(Some(depth_fbo));
        ops.viewport(depth_w, depth_h);
        ops.use_program(prog_depth);
        bind_scene_uniforms(
            ops,
            prog_depth,
            &prep.snapshot,
            packed,
            depth_w,
            depth_h,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_depth, "uState", 0, handles.state_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 3: growth_dof.frag -> out (1.0x)
        ops.bind_framebuffer(Some(out_fbo));
        ops.viewport(width, height);
        ops.use_program(prog_dof);
        bind_scene_uniforms(
            ops,
            prog_dof,
            &prep.snapshot,
            packed,
            width,
            height,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_dof, "uLit", 0, lit_tex);
        ops.bind_sampler_2d(prog_dof, "uDepth", 1, depth_tex);
        ops.draw_fullscreen_triangle(handles.vao);
    }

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
