//! Emoji Tunnel scene pipeline (`emoji_tunnel.frag` at 1.0x -> bloom + composite).

use anyhow::Result;

use crate::fbo::TextureSampling;
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::bind_scene_uniforms;

/// Render the Emoji Tunnel scene followed by Dual Kawase bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Emoji Tunnel");

    let prog_out = ctx.get_or_compile_program("emoji_tunnel.frag")?;

    let emoji_tex =
        ctx.get_or_load_asset_texture("emoji_tunnel/emoji.png", TextureSampling::linear_clamp());
    let crests_tex =
        ctx.get_or_load_asset_texture("emoji_tunnel/crests.png", TextureSampling::linear_clamp());
    let noise_tex = ctx.get_or_load_asset_texture("noise.png", TextureSampling::linear_clamp());

    let (out_fbo, out_tex) = ctx.ensure_target("emoji_tunnel:out", width, height)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: emoji_tunnel.frag -> out (1.0x)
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
        ops.bind_sampler_2d(prog_out, "uEmoji", 1, emoji_tex);
        ops.bind_sampler_2d(prog_out, "uCrests", 2, crests_tex);
        ops.bind_sampler_2d(prog_out, "uNoise", 3, noise_tex);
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
