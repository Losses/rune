//! Emoji Tunnel scene pipeline (`emoji_tunnel_t0.frag` at 0.75x on T0,
//! `emoji_tunnel_t1.frag` at 1.0x on T1, `emoji_tunnel.frag` at 1.0x on T2/T3
//! -> tier-aware post).

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::TextureSampling;
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

pub(crate) fn shader_and_scale(tier: DeviceTier) -> (&'static str, f32) {
    match tier {
        DeviceTier::T0 => ("emoji_tunnel_t0.frag", 0.75),
        DeviceTier::T1 => ("emoji_tunnel_t1.frag", 1.0),
        DeviceTier::T2 | DeviceTier::T3 => ("emoji_tunnel.frag", 1.0),
    }
}

/// Render the Emoji Tunnel scene followed by tier-aware bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Emoji Tunnel");
    let (shader, scale) = shader_and_scale(prep.profile.tier);

    let prog_out = ctx.get_or_compile_program(shader)?;

    // 2048x2048 8x8 atlas (256x256 per cell): cap mip chain at level 3 (32x32
    // per cell) so hardware mipmaps never bleed across emoji cell boundaries.
    // T2/T3 sample level 0 explicitly via textureLod(..., 0.0), so mipmaps are
    // 100% lossless on higher tiers while enabling 1-tap filtering on T0/T1.
    let emoji_tex = ctx.get_or_load_asset_texture(
        "emoji_tunnel/emoji.png",
        TextureSampling::linear_mipmap_clamp(3),
    );
    let crests_tex =
        ctx.get_or_load_asset_texture("emoji_tunnel/crests.png", TextureSampling::linear_clamp());
    let noise_tex = ctx.get_or_load_asset_texture("noise.png", TextureSampling::linear_clamp());

    let (out_w, out_h) = pass_size(width, height, scale);
    let (out_fbo, out_tex) = ctx.ensure_target("emoji_tunnel:out", out_w, out_h)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: emoji_tunnel(_lite).frag -> out (0.75x on T0, 1.0x on T1-T3)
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
        ops.bind_sampler_2d(prog_out, "uEmoji", 1, emoji_tex);
        ops.bind_sampler_2d(prog_out, "uCrests", 2, crests_tex);
        ops.bind_sampler_2d(prog_out, "uNoise", 3, noise_tex);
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
