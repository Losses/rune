//! Neon Street scene pipeline:
//! - Pass 1 (`street_ground`, 0.75x): `neon_street_ground.frag` with `uState`
//! - Pass 2 (`street_arch`, 0.75x): `neon_street_arch.frag` with `uState`,
//!   `uGlyphs`, `uGlyphsA`, `uGround`
//! - Pass 3 (`street`, 0.75x): `neon_street_street.frag` with `uState`,
//!   `uGlyphs`, `uGlyphsA`, `uArch`
//! - Pass 4 (`depth`, 0.50x): `neon_street_depth.frag` with `uState`
//! - Pass 5 (`trail`, 0.75x, persistent ping-pong): `neon_street_compose.frag`
//!   with `uStreet`, `uDepth`, `uPrevTrail`
//! - Pass 6 (`out`, 0.75x): `neon_street_grade.frag` with `uTrail`, `uStreet`
//! - Followed by Dual Kawase bloom and `composite.frag`.

use anyhow::Result;

use crate::fbo::TextureSampling;
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const TRAIL_KEY: &str = "neon_street:trail";

/// Render the 6-pass persistent Neon Street scene followed by bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Neon Street");

    let prog_ground = ctx.get_or_compile_program("neon_street_ground.frag")?;
    let prog_arch = ctx.get_or_compile_program("neon_street_arch.frag")?;
    let prog_street = ctx.get_or_compile_program("neon_street_street.frag")?;
    let prog_depth = ctx.get_or_compile_program("neon_street_depth.frag")?;
    let prog_compose = ctx.get_or_compile_program("neon_street_compose.frag")?;
    let prog_grade = ctx.get_or_compile_program("neon_street_grade.frag")?;

    let glyphs_tex =
        ctx.get_or_load_asset_texture("neon_street/glyphs.png", TextureSampling::linear_clamp());
    let glyphs_a_tex =
        ctx.get_or_load_asset_texture("neon_street/glyphs_a.png", TextureSampling::linear_clamp());

    let (street_w, street_h) = pass_size(width, height, 0.75);
    let (depth_w, depth_h) = pass_size(width, height, 0.50);

    let (ground_fbo, ground_tex) =
        ctx.ensure_target("neon_street:street_ground", street_w, street_h)?;
    let (arch_fbo, arch_tex) = ctx.ensure_target("neon_street:street_arch", street_w, street_h)?;
    let (street_fbo, street_tex) = ctx.ensure_target("neon_street:street", street_w, street_h)?;
    let (depth_fbo, depth_tex) = ctx.ensure_target("neon_street:depth", depth_w, depth_h)?;
    let (trail_fbo, trail_curr_tex, trail_prev_tex) = ctx.ensure_ping_pong(
        TRAIL_KEY,
        street_w,
        street_h,
        TextureSampling::linear_clamp(),
    )?;
    let (out_fbo, out_tex) = ctx.ensure_target("neon_street:out", street_w, street_h)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: neon_street_ground.frag -> street_ground (0.75x)
        ops.bind_framebuffer(Some(ground_fbo));
        ops.viewport(street_w, street_h);
        ops.use_program(prog_ground);
        bind_scene_uniforms(
            ops,
            prog_ground,
            &prep.snapshot,
            packed,
            street_w,
            street_h,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_ground, "uState", 0, handles.state_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 2: neon_street_arch.frag -> street_arch (0.75x)
        ops.bind_framebuffer(Some(arch_fbo));
        ops.viewport(street_w, street_h);
        ops.use_program(prog_arch);
        bind_scene_uniforms(
            ops,
            prog_arch,
            &prep.snapshot,
            packed,
            street_w,
            street_h,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_arch, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_arch, "uGlyphs", 1, glyphs_tex);
        ops.bind_sampler_2d(prog_arch, "uGlyphsA", 2, glyphs_a_tex);
        ops.bind_sampler_2d(prog_arch, "uGround", 3, ground_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 3: neon_street_street.frag -> street (0.75x)
        ops.bind_framebuffer(Some(street_fbo));
        ops.viewport(street_w, street_h);
        ops.use_program(prog_street);
        bind_scene_uniforms(
            ops,
            prog_street,
            &prep.snapshot,
            packed,
            street_w,
            street_h,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_street, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_street, "uGlyphs", 1, glyphs_tex);
        ops.bind_sampler_2d(prog_street, "uGlyphsA", 2, glyphs_a_tex);
        ops.bind_sampler_2d(prog_street, "uArch", 3, arch_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 4: neon_street_depth.frag -> depth (0.50x)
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

        // Pass 5: neon_street_compose.frag -> persistent trail.curr (0.75x)
        ops.bind_framebuffer(Some(trail_fbo));
        ops.viewport(street_w, street_h);
        ops.use_program(prog_compose);
        bind_scene_uniforms(
            ops,
            prog_compose,
            &prep.snapshot,
            packed,
            street_w,
            street_h,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_compose, "uStreet", 0, street_tex);
        ops.bind_sampler_2d(prog_compose, "uDepth", 1, depth_tex);
        ops.bind_sampler_2d(prog_compose, "uPrevTrail", 2, trail_prev_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 6: neon_street_grade.frag -> out (0.75x)
        ops.bind_framebuffer(Some(out_fbo));
        ops.viewport(street_w, street_h);
        ops.use_program(prog_grade);
        bind_scene_uniforms(
            ops,
            prog_grade,
            &prep.snapshot,
            packed,
            street_w,
            street_h,
            prep.tier_number,
            prep.max_raymarch_steps,
            prep.render_scale,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_grade, "uTrail", 0, trail_curr_tex);
        ops.bind_sampler_2d(prog_grade, "uStreet", 1, street_tex);
        ops.draw_fullscreen_triangle(handles.vao);
    }

    // Swap ping-pong buffers after Pass 6 finishes reading `trail_curr_tex`.
    ctx.swap_ping_pong(TRAIL_KEY);

    ctx.finish_hdr_post(
        &prep.snapshot,
        out_tex,
        street_w,
        street_h,
        width,
        height,
        1.0,
        destination,
    )
}
