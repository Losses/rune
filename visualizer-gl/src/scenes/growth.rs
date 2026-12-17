//! Growth scene pipeline:
//! - T0: 2 passes (`growth_geom_lite.frag` -> `Rgba8` cell G-Buffer at 0.50x ->
//!   `growth_shade_lite.frag` at 0.50x, skipping depth + DoF)
//! - T1: 2 passes (`growth_geom_lite.frag` -> `Rgba8` cell G-Buffer at 0.67x ->
//!   `growth_shade_lite.frag` at 0.67x, skipping depth + DoF)
//! - T2/T3: 2 passes (`growth_view.frag` MRT at 0.67x -> `growth_dof.frag` at
//!   1.0x, eliminating the separate `growth_depth.frag` pass)
//! - Followed by tier-aware bloom + composite (or SDR bypass on T0/T1).

use anyhow::Result;
use visualizer::DeviceTier;

use crate::fbo::{TextureFormat, TextureSampling};
use crate::renderer::{RenderDestination, ScenePassContext};
use crate::scenes::{bind_scene_uniforms, pass_size};

pub(crate) fn view_shader_for_tier(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 | DeviceTier::T1 => "growth_shade_lite.frag",
        DeviceTier::T2 | DeviceTier::T3 => "growth_view.frag",
    }
}

pub(crate) fn view_scale_for_tier(tier: DeviceTier) -> f32 {
    match tier {
        DeviceTier::T0 => 0.50,
        DeviceTier::T1 | DeviceTier::T2 | DeviceTier::T3 => 0.67,
    }
}

/// Render the Growth scene followed by tier-aware bloom and composite.
pub(crate) fn render(
    ctx: &mut ScenePassContext<'_>,
    width: u32,
    height: u32,
    destination: RenderDestination,
) -> Result<u32> {
    let prep = ctx.prepare_scene_frame(width, height, "Growth");
    let use_dof = prep.profile.enable_dof;

    let prog_view = ctx.get_or_compile_program(view_shader_for_tier(prep.profile.tier))?;
    let surface_tex =
        ctx.get_or_load_asset_texture("growth/surface.png", TextureSampling::linear_repeat());
    let surface_tone_tex =
        ctx.get_or_load_asset_texture("growth/surface_tone.png", TextureSampling::linear_repeat());

    let (lit_w, lit_h) = pass_size(width, height, view_scale_for_tier(prep.profile.tier));

    if !use_dof {
        // T0/T1: 2-pass RGBA8 G-Buffer split (`growth_geom_lite.frag` ->
        // `growth_shade_lite.frag`, which finishes with `rvFinishScene`).
        let prog_geom = ctx.get_or_compile_program("growth_geom_lite.frag")?;
        let (geom_fbo, geom_tex) = ctx.ensure_target_with_format(
            "growth:geom",
            lit_w,
            lit_h,
            TextureFormat::Rgba8,
            TextureSampling::nearest_clamp(),
        )?;
        let (lit_fbo, lit_tex) = ctx.ensure_target("growth:lit", lit_w, lit_h)?;
        let handles = ctx.gl_handles();
        {
            let ops = ctx.ops();
            let packed = ctx.packed_frame();

            // Pass 1: growth_geom_lite.frag -> growth:geom (RGBA8 nearest cell G-Buffer)
            ops.bind_framebuffer(Some(geom_fbo));
            ops.invalidate_current_fbo(1);
            ops.viewport(lit_w, lit_h);
            ops.use_program(prog_geom);
            bind_scene_uniforms(
                ops,
                prog_geom,
                &prep.snapshot,
                packed,
                lit_w,
                lit_h,
                prep.profile,
                prep.state_height,
            );
            ops.bind_sampler_2d(prog_geom, "uState", 0, handles.state_tex);
            ops.draw_fullscreen_triangle(handles.vao);

            // Pass 2: growth_shade_lite.frag -> growth:lit (shadow + plate shading + haze/rod/dust)
            ops.bind_framebuffer(Some(lit_fbo));
            ops.invalidate_current_fbo(1);
            ops.viewport(lit_w, lit_h);
            ops.use_program(prog_view);
            bind_scene_uniforms(
                ops,
                prog_view,
                &prep.snapshot,
                packed,
                lit_w,
                lit_h,
                prep.profile,
                prep.state_height,
            );
            ops.bind_sampler_2d(prog_view, "uState", 0, handles.state_tex);
            ops.bind_sampler_2d(prog_view, "uSurface", 1, surface_tex);
            ops.bind_sampler_2d(prog_view, "uSurfaceTone", 2, surface_tone_tex);
            ops.bind_sampler_2d(prog_view, "uGeom", 3, geom_tex);
            ops.draw_fullscreen_triangle(handles.vao);

            // Invalidate transient G-Buffer after Pass 2 finishes reading it.
            ops.invalidate_fbo(geom_fbo, 1);
        }

        return ctx.finish_hdr_post(
            &prep.snapshot,
            prep.profile,
            lit_fbo,
            lit_tex,
            lit_w,
            lit_h,
            width,
            height,
            1.0,
            destination,
        );
    }

    let prog_dof = ctx.get_or_compile_program("growth_dof.frag")?;

    // Attachment 0: HDR lit color (RGBA8, LINEAR).
    // Attachment 1: R-only log-depth for DoF (R8, LINEAR).
    let (lit_fbo, lit_tex, depth_tex) = ctx.ensure_mrt_target_with_formats(
        "growth:lit_mrt",
        lit_w,
        lit_h,
        TextureFormat::Rgba8,
        TextureSampling::linear_clamp(),
        TextureFormat::R8,
        TextureSampling::linear_clamp(),
    )?;
    let (out_fbo, out_tex) = ctx.ensure_target("growth:out", width, height)?;

    let handles = ctx.gl_handles();
    {
        let ops = ctx.ops();
        let packed = ctx.packed_frame();

        // Pass 1: growth_view.frag -> lit_mrt (0.67x, color + R8 log-depth)
        ops.bind_framebuffer(Some(lit_fbo));
        ops.invalidate_current_fbo(2);
        ops.viewport(lit_w, lit_h);
        ops.use_program(prog_view);
        bind_scene_uniforms(
            ops,
            prog_view,
            &prep.snapshot,
            packed,
            lit_w,
            lit_h,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_view, "uState", 0, handles.state_tex);
        ops.bind_sampler_2d(prog_view, "uSurface", 1, surface_tex);
        ops.bind_sampler_2d(prog_view, "uSurfaceTone", 2, surface_tone_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Pass 2: growth_dof.frag -> out (1.0x)
        ops.bind_framebuffer(Some(out_fbo));
        ops.invalidate_current_fbo(1);
        ops.viewport(width, height);
        ops.use_program(prog_dof);
        bind_scene_uniforms(
            ops,
            prog_dof,
            &prep.snapshot,
            packed,
            width,
            height,
            prep.profile,
            prep.state_height,
        );
        ops.bind_sampler_2d(prog_dof, "uLit", 0, lit_tex);
        ops.bind_sampler_2d(prog_dof, "uDepth", 1, depth_tex);
        ops.draw_fullscreen_triangle(handles.vao);

        // Invalidate transient MRT FBO (color + R8 depth) after Pass 2 finishes reading it.
        ops.invalidate_fbo(lit_fbo, 2);
    }

    ctx.finish_hdr_post(
        &prep.snapshot,
        prep.profile,
        out_fbo,
        out_tex,
        width,
        height,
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
    fn growth_t0_uses_half_scale_lite_and_higher_tiers_keep_067() {
        assert_eq!(
            view_shader_for_tier(DeviceTier::T0),
            "growth_shade_lite.frag"
        );
        assert_eq!(
            view_shader_for_tier(DeviceTier::T1),
            "growth_shade_lite.frag"
        );
        assert_eq!(view_shader_for_tier(DeviceTier::T2), "growth_view.frag");
        assert_eq!(view_shader_for_tier(DeviceTier::T3), "growth_view.frag");

        assert_eq!(view_scale_for_tier(DeviceTier::T0), 0.50);
        assert_eq!(view_scale_for_tier(DeviceTier::T1), 0.67);
        assert_eq!(view_scale_for_tier(DeviceTier::T2), 0.67);
        assert_eq!(view_scale_for_tier(DeviceTier::T3), 0.67);
        assert_eq!(
            pass_size(224, 168, view_scale_for_tier(DeviceTier::T0)),
            (112, 84)
        );
    }
}
