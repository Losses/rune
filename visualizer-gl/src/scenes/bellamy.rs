//! Bellamy scene pipeline:
//! - Dirty-cached static backdrop (`bellamy_backdrop.frag` -> `bellamy:backdrop`,
//!   `Rgba8` nearest-clamp, redrawn only when `(width, height, uHead[BLK_CANVAS])`
//!   changes)
//! - Main dynamic pass (`bellamy.frag` at 1.0x sampling `uBackdrop` -> SDR
//!   bypass or bypass-tonemap composite during active transitions).

use anyhow::Result;

use crate::fbo::{TextureFormat, TextureSampling};
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::bind_scene_uniforms;

const BACKDROP_KEY: &str = "bellamy:backdrop";

/// Render the SDR Bellamy scene with a dirty-cached static backdrop FBO.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Bellamy");

    let head = ctx.packed_frame().u_head;
    let backdrop_key = (
        width,
        height,
        [
            head[0].to_bits(),
            head[1].to_bits(),
            head[2].to_bits(),
            head[3].to_bits(),
        ],
    );
    let backdrop_dirty = ctx.bellamy_backdrop_key() != Some(backdrop_key);

    let prog_backdrop = if backdrop_dirty {
        Some(ctx.get_or_compile_program("bellamy_backdrop.frag")?)
    } else {
        None
    };
    let prog_out = ctx.get_or_compile_program("bellamy.frag")?;
    let (backdrop_fbo, backdrop_tex) = ctx.ensure_target_with_format(
        BACKDROP_KEY,
        width,
        height,
        TextureFormat::Rgba8,
        TextureSampling::nearest_clamp(),
    )?;
    let (out_fbo, out_tex) = ctx.ensure_target("bellamy:out", width, height)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        if let Some(prog_bg) = prog_backdrop {
            // Cached static backdrop pass: sky gradient, grass + grain, far/near hills.
            ops.bind_framebuffer(Some(backdrop_fbo));
            ops.invalidate_current_fbo(1);
            ops.viewport(width, height);
            ops.use_program(prog_bg);
            bind_scene_uniforms(
                ops,
                prog_bg,
                &prep.snapshot,
                packed,
                width,
                height,
                prep.profile,
                prep.state_height,
            );
            ops.draw_fullscreen_triangle(handles.vao);
        }

        // Main pass: bellamy.frag -> out (1.0x, already final sRGB)
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(width, height);
        ops.use_program(prog_out);
        bind_scene_uniforms(
            ops,
            prog_out,
            &prep.snapshot,
            packed,
            width,
            height,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_out, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_out, "uBackdrop", 1, backdrop_tex);
        ops.draw_fullscreen_triangle(handles.vao);
    }

    if backdrop_dirty {
        ctx.set_bellamy_backdrop_key(Some(backdrop_key));
    }

    ctx.finish_sdr_post(
        &prep.snapshot,
        prep.profile,
        out_fbo,
        out_tex,
        width,
        height,
        width,
        height,
        false,
        destination,
    )
}
