//! Paperclip scene pipeline:
//! - Pass 1 (`lo`, 0.25x, nearest): `paperclip_view.frag` with `uState`
//! - Pass 2 (`out`, 0.25x, nearest): `paperclip_pixel.frag` with `uLo`
//! - Followed by nearest SDR blit (or nearest bypass-tonemap composite during
//!   active transitions) so pixel-art cells stay sharp.

use anyhow::Result;

use crate::fbo::TextureSampling;
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

/// Render the 2-pass pixel-art Paperclip scene followed by nearest SDR output.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Paperclip");

    let prog_view = ctx.get_or_compile_program("paperclip_view.frag")?;
    let prog_pixel = ctx.get_or_compile_program("paperclip_pixel.frag")?;

    let (lo_w, lo_h) = pass_size(width, height, 0.25);
    let (lo_fbo, lo_tex) = ctx.ensure_target_with_sampling(
        "paperclip:lo",
        lo_w,
        lo_h,
        TextureSampling::nearest_clamp(),
    )?;
    let (out_fbo, out_tex) = ctx.ensure_target_with_sampling(
        "paperclip:out",
        lo_w,
        lo_h,
        TextureSampling::nearest_clamp(),
    )?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: paperclip_view.frag -> lo (0.25x, HDR)
        ops.bind_framebuffer(Some(lo_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(lo_w, lo_h);
        ops.use_program(prog_view);
        bind_scene_uniforms(
            ops,
            prog_view,
            &prep.snapshot,
            packed,
            lo_w,
            lo_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_view, "uState", 0, handles.state_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 2: paperclip_pixel.frag -> out (0.25x, dithered final sRGB)
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(lo_w, lo_h);
        ops.use_program(prog_pixel);
        bind_scene_uniforms(
            ops,
            prog_pixel,
            &prep.snapshot,
            packed,
            lo_w,
            lo_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_pixel, "uLo", 0, lo_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // `lo` is no longer needed after Pass 2 finishes consuming it.
        ops.invalidate_fbo(lo_fbo, 1);
    }

    ctx.finish_sdr_post(
        &prep.snapshot,
        prep.profile,
        out_fbo,
        out_tex,
        lo_w,
        lo_h,
        width,
        height,
        true,
        destination,
    )
}
