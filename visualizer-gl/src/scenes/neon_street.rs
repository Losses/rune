//! Neon Street scene pipeline:
//! - T0 (2 passes only):
//!   - Pass 1 (`street`, 0.75x): `neon_street_street_t0.frag`
//!   - Pass 2 (`out`, 0.75x): `neon_street_grade.frag` (reads `uStreet` directly
//!     when `uTierInfo.x < 0.5` and finishes with `rvFinishScene`)
//! - T1 (6 passes with lite street shader so `neon_street_grade.frag` runs
//!   `rvFinishScene` and produces graded display sRGB):
//!   - `ground` (0.75x) -> `arch` (0.75x) -> `neon_street_street_lite.frag` (0.75x)
//!     -> `depth` (0.50x) -> `trail` ping-pong (0.75x) -> `grade` (0.75x)
//! - T2/T3 (all 6 passes with `neon_street_street.frag`)
//! - Followed by tier-aware bloom + composite (or SDR bypass on T0/T1).

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::TextureSampling;
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const TRAIL_KEY: &str = "neon_street:trail";

pub(crate) fn street_shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "neon_street_street_t0.frag",
        DeviceTier::T1 => "neon_street_street_lite.frag",
        DeviceTier::T2 | DeviceTier::T3 => "neon_street_street.frag",
    }
}

/// Render the Neon Street scene followed by tier-aware bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Neon Street");
    let tier = prep.profile.tier;

    let prog_street = ctx.get_or_compile_program(street_shader_for_tier(tier))?;
    let prog_grade = ctx.get_or_compile_program("neon_street_grade.frag")?;

    let glyphs_tex =
        ctx.get_or_load_asset_texture("neon_street/glyphs.png", TextureSampling::linear_clamp());
    let glyphs_a_tex =
        ctx.get_or_load_asset_texture("neon_street/glyphs_a.png", TextureSampling::linear_clamp());

    let (street_w, street_h) = pass_size(width, height, 0.75);
    let (street_fbo, street_tex) = ctx.ensure_target("neon_street:street", street_w, street_h)?;
    let (out_fbo, out_tex) = ctx.ensure_target("neon_street:out", street_w, street_h)?;

    if tier == DeviceTier::T0 {
        // T0: 2 passes only (`neon_street_street_t0.frag` -> `neon_street_grade.frag`),
        // skipping `ground`, `arch`, `depth`, and `trail`.
        let handles = ctx.gl_handles();
        {
            let ops = ctx.ops();
            let packed = ctx.packed_frame();

            // Pass 1: neon_street_street_t0.frag -> street (0.75x)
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
                prep.profile,
                prep.state_height,
            );
            ops.bind_sampler_2d(prog_street, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(prog_street, "uGlyphs", 1, glyphs_tex);
            ops.bind_sampler_2d(prog_street, "uGlyphsA", 2, glyphs_a_tex);
            ops.bind_sampler_2d(prog_street, "uArch", 3, handles.fallback_tex);
            ops.draw_fullscreen_triangle(handles.vao);

            // Pass 2: neon_street_grade.frag -> out (0.75x, reads uStreet on T0)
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
                prep.profile,
                prep.state_height,
            );
            ops.bind_sampler_2d(prog_grade, "uTrail", 0, handles.fallback_tex);
            ops.bind_sampler_2d(prog_grade, "uStreet", 1, street_tex);
            ops.draw_fullscreen_triangle(handles.vao);
        }

        return ctx.finish_hdr_post(
            &prep.snapshot,
            prep.profile,
            out_fbo,
            out_tex,
            street_w,
            street_h,
            width,
            height,
            1.0,
            destination,
        );
    }

    let prog_ground = ctx.get_or_compile_program("neon_street_ground.frag")?;
    let prog_arch = ctx.get_or_compile_program("neon_street_arch.frag")?;
    let prog_depth = ctx.get_or_compile_program("neon_street_depth.frag")?;
    let prog_compose = ctx.get_or_compile_program("neon_street_compose.frag")?;

    let (depth_w, depth_h) = pass_size(width, height, 0.50);

    let (ground_fbo, ground_tex) =
        ctx.ensure_target("neon_street:street_ground", street_w, street_h)?;
    let (arch_fbo, arch_tex) = ctx.ensure_target("neon_street:street_arch", street_w, street_h)?;
    let (depth_fbo, depth_tex) = ctx.ensure_target("neon_street:depth", depth_w, depth_h)?;
    let (trail_fbo, trail_curr_tex, trail_prev_tex) = ctx.ensure_ping_pong(
        TRAIL_KEY,
        street_w,
        street_h,
        TextureSampling::linear_clamp(),
    )?;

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
            prep.profile,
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
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_arch, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_arch, "uGlyphs", 1, glyphs_tex);
        ops.bind_sampler_2d(prog_arch, "uGlyphsA", 2, glyphs_a_tex);
        ops.bind_sampler_2d(prog_arch, "uGround", 3, ground_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 3: neon_street_street(_lite).frag -> street (0.75x)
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
            prep.profile,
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
            prep.profile,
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
            prep.profile,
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
            prep.profile,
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
        prep.profile,
        out_fbo,
        out_tex,
        street_w,
        street_h,
        width,
        height,
        1.0,
        destination,
    )
}
