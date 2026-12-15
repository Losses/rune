//! Neon Street scene pipeline (`arch` -> `props` -> `ground_final`):
//! - T0 (4 passes, skipping `compose`/trail):
//!   - Pass 1 (`arch`, 0.75x MRT): `neon_street_arch_t0.frag` (HDR color + packed `archHit.t` + win mask)
//!   - Pass 2 (`props`, 0.75x MRT): `neon_street_props_t0.frag` (opaque props over `uArch` + packed `t` + win mask)
//!   - Pass 3 (`street`, 0.75x single target): `neon_street_ground_t0.frag` (ground/sky only where uncovered + strings)
//!   - Pass 4 (`out`, 0.75x): `neon_street_grade.frag` (reads `uStreet` directly when `uTierInfo.x < 0.5`)
//! - T1 (5 passes with `neon_street_street_lite.frag`):
//!   - `neon_street_arch.frag` MRT (0.75x) -> `neon_street_street_lite.frag` MRT (0.75x) ->
//!     `neon_street_ground.frag` MRT (0.75x, color + R8 log-depth) ->
//!     `neon_street_compose.frag` ping-pong (0.75x, bypassed when `inkP <= 0 && blurP <= 0`) ->
//!     `neon_street_grade.frag` (0.75x)
//! - T2/T3 (same 5-pass MRT graph with `neon_street_street.frag`)
//! - Followed by tier-aware bloom + composite (or SDR bypass on T0/T1).

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::{TextureFormat, TextureSampling};
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

const TRAIL_KEY: &str = "neon_street:trail";
/// `rvReadParam(33.0)` (`blurP`) in `neon_street_compose.frag`.
const PARAM_BLUR_P: usize = 33;
/// `rvReadParam(45.0)` (`inkP`) in `neon_street_compose.frag`.
const PARAM_INK_P: usize = 45;

#[cfg(test)]
const SINGLE_DRAW_BUFFER: [u32; 1] = [glow::COLOR_ATTACHMENT0];
#[cfg(test)]
const MRT_DRAW_BUFFERS: [u32; 2] = [glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1];

/// Returns `true` when `neon_street_compose.frag` is a pure identity pass
/// (`inkP <= 0.0` and `blurP <= 0.0`) so Pass 4 can be skipped and `street_tex`
/// bound directly to `uTrail` in `neon_street_grade.frag`.
pub(crate) fn can_bypass_compose(u_frame: &[f32]) -> bool {
    let ink_p = u_frame.get(PARAM_INK_P).copied().unwrap_or(0.0);
    let blur_p = u_frame.get(PARAM_BLUR_P).copied().unwrap_or(0.0);
    ink_p <= 0.0 && blur_p <= 0.0
}

/// Static pass descriptor verified by unit tests against the runtime pass graph.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NeonStreetPassSpec {
    pub shader: &'static str,
    pub draw_buffers: &'static [u32],
}

pub(crate) fn arch_shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "neon_street_arch_t0.frag",
        DeviceTier::T1 | DeviceTier::T2 | DeviceTier::T3 => "neon_street_arch.frag",
    }
}

pub(crate) fn street_shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "neon_street_props_t0.frag",
        DeviceTier::T1 => "neon_street_street_lite.frag",
        DeviceTier::T2 | DeviceTier::T3 => "neon_street_street.frag",
    }
}

pub(crate) fn ground_shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "neon_street_ground_t0.frag",
        DeviceTier::T1 | DeviceTier::T2 | DeviceTier::T3 => "neon_street_ground.frag",
    }
}

/// Ordered pass list and draw-buffer layout for Neon Street on `tier`.
#[cfg(test)]
pub(crate) fn pass_graph_for_tier(tier: DeviceTier) -> Vec<NeonStreetPassSpec> {
    if tier == DeviceTier::T0 {
        return vec![
            NeonStreetPassSpec {
                shader: arch_shader_for_tier(tier),
                draw_buffers: &MRT_DRAW_BUFFERS,
            },
            NeonStreetPassSpec {
                shader: street_shader_for_tier(tier),
                draw_buffers: &MRT_DRAW_BUFFERS,
            },
            NeonStreetPassSpec {
                shader: ground_shader_for_tier(tier),
                draw_buffers: &SINGLE_DRAW_BUFFER,
            },
            NeonStreetPassSpec {
                shader: "neon_street_grade.frag",
                draw_buffers: &SINGLE_DRAW_BUFFER,
            },
        ];
    }

    vec![
        NeonStreetPassSpec {
            shader: arch_shader_for_tier(tier),
            draw_buffers: &MRT_DRAW_BUFFERS,
        },
        NeonStreetPassSpec {
            shader: street_shader_for_tier(tier),
            draw_buffers: &MRT_DRAW_BUFFERS,
        },
        NeonStreetPassSpec {
            shader: ground_shader_for_tier(tier),
            draw_buffers: &MRT_DRAW_BUFFERS,
        },
        NeonStreetPassSpec {
            shader: "neon_street_compose.frag",
            draw_buffers: &SINGLE_DRAW_BUFFER,
        },
        NeonStreetPassSpec {
            shader: "neon_street_grade.frag",
            draw_buffers: &SINGLE_DRAW_BUFFER,
        },
    ]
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

    let prog_arch = ctx.get_or_compile_program(arch_shader_for_tier(tier))?;
    let prog_props = ctx.get_or_compile_program(street_shader_for_tier(tier))?;
    let prog_ground = ctx.get_or_compile_program(ground_shader_for_tier(tier))?;
    let prog_grade = ctx.get_or_compile_program("neon_street_grade.frag")?;

    let glyphs_tex =
        ctx.get_or_load_asset_texture("neon_street/glyphs.png", TextureSampling::linear_clamp());
    let glyphs_a_tex =
        ctx.get_or_load_asset_texture("neon_street/glyphs_a.png", TextureSampling::linear_clamp());

    let (street_w, street_h) = pass_size(width, height, 0.75);
    let (out_fbo, out_tex) = ctx.ensure_target("neon_street:out", street_w, street_h)?;

    // Attachment 0: HDR arch color (RGBA8, LINEAR).
    // Attachment 1: 24-bit packed archHit.t + archWon mask in alpha (RGBA8, NEAREST).
    let (arch_fbo, arch_tex, arch_depth_tex) = ctx.ensure_mrt_target(
        "neon_street:street_arch_mrt",
        street_w,
        street_h,
        TextureSampling::linear_clamp(),
        TextureSampling::nearest_clamp(),
    )?;
    // Attachment 0: HDR props/arch color (RGBA8, LINEAR).
    // Attachment 1: 24-bit packed hit t + coverage mask in alpha (RGBA8, NEAREST).
    let (props_fbo, props_tex, props_depth_tex) = ctx.ensure_mrt_target(
        "neon_street:street_props_mrt",
        street_w,
        street_h,
        TextureSampling::linear_clamp(),
        TextureSampling::nearest_clamp(),
    )?;

    if tier == DeviceTier::T0 {
        // T0: 3-pass split (`arch_t0` -> `props_t0` -> `ground_t0`) -> `grade`,
        // skipping `compose`/trail and log-depth output.
        let (street_fbo, street_tex) =
            ctx.ensure_target("neon_street:street", street_w, street_h)?;
        let handles = ctx.gl_handles();
        {
            let ops = ctx.ops();
            let packed = ctx.packed_frame();

            // Pass 1: neon_street_arch_t0.frag -> street_arch_mrt (0.75x)
            ops.bind_framebuffer(Some(arch_fbo));
            ops.invalidate_current_fbo(2);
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
            ops.draw_fullscreen_triangle(handles.vao);

            // Pass 2: neon_street_props_t0.frag -> street_props_mrt (0.75x)
            ops.bind_framebuffer(Some(props_fbo));
            ops.invalidate_current_fbo(2);
            ops.viewport(street_w, street_h);
            ops.use_program(prog_props);
            bind_scene_uniforms(
                ops,
                prog_props,
                &prep.snapshot,
                packed,
                street_w,
                street_h,
                prep.profile,
                prep.state_height,
            );
            ops.bind_sampler_2d(prog_props, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(prog_props, "uGlyphs", 1, glyphs_tex);
            ops.bind_sampler_2d(prog_props, "uGlyphsA", 2, glyphs_a_tex);
            ops.bind_sampler_2d(prog_props, "uArch", 3, arch_tex);
            ops.bind_sampler_2d(prog_props, "uArchDepth", 4, arch_depth_tex);
            ops.draw_fullscreen_triangle(handles.vao);

            ops.invalidate_fbo(arch_fbo, 2);

            // Pass 3: neon_street_ground_t0.frag -> street (0.75x, single attachment)
            ops.bind_framebuffer(Some(street_fbo));
            ops.invalidate_current_fbo(1);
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
            ops.bind_sampler_2d(prog_ground, "uProps", 1, props_tex);
            ops.bind_sampler_2d(prog_ground, "uPropsDepth", 2, props_depth_tex);
            ops.draw_fullscreen_triangle(handles.vao);

            ops.invalidate_fbo(props_fbo, 2);

            // Pass 4: neon_street_grade.frag -> out (0.75x, reads uStreet on T0)
            ops.bind_framebuffer(Some(out_fbo));
            ops.invalidate_current_fbo(1);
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

            ops.invalidate_fbo(street_fbo, 1);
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

    let bypass_compose = can_bypass_compose(&ctx.packed_frame().u_frame);

    // Attachment 0: HDR street color (RGBA8, LINEAR).
    // Attachment 1: R-only log-depth for compose ink outlines (R8, LINEAR).
    let (street_fbo, street_tex, street_depth_tex) = ctx.ensure_mrt_target_with_formats(
        "neon_street:street_mrt",
        street_w,
        street_h,
        TextureFormat::Rgba8,
        TextureSampling::linear_clamp(),
        TextureFormat::R8,
        TextureSampling::linear_clamp(),
    )?;

    let compose_pass = if bypass_compose {
        // Mark the persistent trail buffer dirty so if `blurP` later becomes > 0,
        // stale history from before the bypass is cleared before blending.
        ctx.mark_ping_pong_dirty(TRAIL_KEY);
        None
    } else {
        let prog_compose = ctx.get_or_compile_program("neon_street_compose.frag")?;
        let (trail_fbo, trail_curr_tex, trail_prev_tex) = ctx.ensure_ping_pong(
            TRAIL_KEY,
            street_w,
            street_h,
            TextureSampling::linear_clamp(),
        )?;
        Some((prog_compose, trail_fbo, trail_curr_tex, trail_prev_tex))
    };

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: neon_street_arch.frag -> street_arch_mrt (0.75x, color + packed archHit.t)
        ops.bind_framebuffer(Some(arch_fbo));
        ops.invalidate_current_fbo(2);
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
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 2: neon_street_street(_lite).frag -> street_props_mrt (0.75x, color + packed t)
        ops.bind_framebuffer(Some(props_fbo));
        ops.invalidate_current_fbo(2);
        ops.viewport(street_w, street_h);
        ops.use_program(prog_props);
        bind_scene_uniforms(
            ops,
            prog_props,
            &prep.snapshot,
            packed,
            street_w,
            street_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_props, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_props, "uGlyphs", 1, glyphs_tex);
        ops.bind_sampler_2d(prog_props, "uGlyphsA", 2, glyphs_a_tex);
        ops.bind_sampler_2d(prog_props, "uArch", 3, arch_tex);
        ops.bind_sampler_2d(prog_props, "uArchDepth", 4, arch_depth_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // `arch_mrt` is consumed only by Pass 2.
        ops.invalidate_fbo(arch_fbo, 2);

        // Pass 3: neon_street_ground.frag -> street_mrt (0.75x, final color + R8 log-depth)
        ops.bind_framebuffer(Some(street_fbo));
        ops.invalidate_current_fbo(2);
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
        ops.bind_sampler_2d(prog_ground, "uProps", 1, props_tex);
        ops.bind_sampler_2d(prog_ground, "uPropsDepth", 2, props_depth_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // `props_mrt` is consumed only by Pass 3.
        ops.invalidate_fbo(props_fbo, 2);

        // Pass 4 (optional): neon_street_compose.frag -> persistent trail.curr (0.75x)
        let grade_trail_tex =
            if let Some((prog_compose, trail_fbo, trail_curr_tex, trail_prev_tex)) = compose_pass {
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
                ops.bind_sampler_2d(prog_compose, "uDepth", 1, street_depth_tex);
                ops.bind_sampler_2d(prog_compose, "uPrevTrail", 2, trail_prev_tex);
                ops.draw_fullscreen_triangle(handles.vao);
                trail_curr_tex
            } else {
                street_tex
            };

        // Pass 5: neon_street_grade.frag -> out (0.75x)
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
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
        ops.bind_sampler_2d(prog_grade, "uTrail", 0, grade_trail_tex);
        ops.bind_sampler_2d(prog_grade, "uStreet", 1, street_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // `street_mrt` (color + R8 depth) is no longer needed after Pass 5.
        ops.invalidate_fbo(street_fbo, 2);
    }

    // Swap ping-pong buffers after Pass 5 finishes reading `trail_curr_tex`.
    if !bypass_compose {
        ctx.swap_ping_pong(TRAIL_KEY);
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t0_pass_graph_uses_three_pass_split_and_single_target_ground() {
        let passes = pass_graph_for_tier(DeviceTier::T0);
        assert_eq!(passes.len(), 4);
        assert_eq!(passes[0].shader, "neon_street_arch_t0.frag");
        assert_eq!(
            passes[0].draw_buffers,
            &[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]
        );
        assert_eq!(passes[1].shader, "neon_street_props_t0.frag");
        assert_eq!(
            passes[1].draw_buffers,
            &[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]
        );
        assert_eq!(passes[2].shader, "neon_street_ground_t0.frag");
        assert_eq!(passes[2].draw_buffers, &[glow::COLOR_ATTACHMENT0]);
        assert_eq!(passes[3].shader, "neon_street_grade.frag");
        assert_eq!(passes[3].draw_buffers, &[glow::COLOR_ATTACHMENT0]);
    }

    #[test]
    fn t1_to_t3_pass_graph_orders_arch_props_ground_with_mrt_draw_buffers() {
        for (tier, expected_props) in [
            (DeviceTier::T1, "neon_street_street_lite.frag"),
            (DeviceTier::T2, "neon_street_street.frag"),
            (DeviceTier::T3, "neon_street_street.frag"),
        ] {
            let passes = pass_graph_for_tier(tier);
            assert_eq!(passes.len(), 5, "tier {tier:?} should run 5 passes");
            assert!(
                passes.iter().all(|p| p.shader != "neon_street_depth.frag"),
                "neon_street_depth.frag must be eliminated on {tier:?}"
            );

            assert_eq!(passes[0].shader, "neon_street_arch.frag");
            assert_eq!(
                passes[0].draw_buffers,
                &[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]
            );

            assert_eq!(passes[1].shader, expected_props);
            assert_eq!(
                passes[1].draw_buffers,
                &[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]
            );

            assert_eq!(passes[2].shader, "neon_street_ground.frag");
            assert_eq!(
                passes[2].draw_buffers,
                &[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]
            );

            assert_eq!(passes[3].shader, "neon_street_compose.frag");
            assert_eq!(passes[3].draw_buffers, &[glow::COLOR_ATTACHMENT0]);

            assert_eq!(passes[4].shader, "neon_street_grade.frag");
            assert_eq!(passes[4].draw_buffers, &[glow::COLOR_ATTACHMENT0]);
        }
    }

    #[test]
    fn compose_bypass_triggers_only_when_ink_and_blur_are_disabled() {
        let mut u_frame = [0.0_f32; 64];
        assert!(can_bypass_compose(&u_frame));

        u_frame[PARAM_INK_P] = -0.1;
        u_frame[PARAM_BLUR_P] = -0.1;
        assert!(can_bypass_compose(&u_frame));

        u_frame[PARAM_INK_P] = 0.25;
        u_frame[PARAM_BLUR_P] = 0.0;
        assert!(!can_bypass_compose(&u_frame));

        u_frame[PARAM_INK_P] = 0.0;
        u_frame[PARAM_BLUR_P] = 0.5;
        assert!(!can_bypass_compose(&u_frame));

        u_frame[PARAM_INK_P] = 0.5;
        u_frame[PARAM_BLUR_P] = 0.5;
        assert!(!can_bypass_compose(&u_frame));
    }
}
