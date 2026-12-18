//! GLSL preprocessor shim translating Flutter `FragmentProgram` shaders
//! (`#version 460 core`, `#include "..."`, `#include <flutter/runtime_effect.glsl>`)
//! into standard OpenGL ES 3.00 (`#version 300 es`) or OpenGL 3.30 Core
//! (`#version 330 core`) fragment shaders.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use glow::HasContext;

/// Target GLSL shading language dialect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlslDialect {
    /// OpenGL ES 3.00 (`#version 300 es` with explicit `highp` defaults).
    Es300,
    /// Desktop OpenGL 3.30 Core (`#version 330 core`).
    Core330,
}

/// Source loader used by the recursive `#include` resolver.
pub trait ShaderSourceProvider {
    fn load(&self, relative_path: &str) -> Result<String>;
}

/// Loads shader sources from a directory on disk.
#[derive(Clone, Debug)]
pub struct DirShaderProvider {
    root: PathBuf,
}

impl DirShaderProvider {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl ShaderSourceProvider for DirShaderProvider {
    fn load(&self, relative_path: &str) -> Result<String> {
        let full = self.root.join(relative_path);
        fs::read_to_string(&full)
            .with_context(|| format!("Failed to read shader file {}", full.display()))
    }
}

/// In-memory shader map, primarily for unit tests and embedded shaders.
#[derive(Clone, Debug, Default)]
pub struct MemoryShaderProvider {
    files: HashMap<String, String>,
}

impl MemoryShaderProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, path: impl Into<String>, source: impl Into<String>) {
        self.files.insert(path.into(), source.into());
    }
}

impl ShaderSourceProvider for MemoryShaderProvider {
    fn load(&self, relative_path: &str) -> Result<String> {
        self.files
            .get(relative_path)
            .cloned()
            .with_context(|| format!("Missing in-memory shader '{relative_path}'"))
    }
}

/// Look up a built-in GLSL shader source embedded at compile time.
pub fn embedded_shader_source(relative_path: &str) -> Option<&'static str> {
    match normalize_rel_path(relative_path).as_str() {
        "prelude.glsl" => Some(include_str!("../../lib/shaders/visualizer/prelude.glsl")),
        "prelude_vert.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/prelude_vert.glsl"
        )),
        "prelude_min.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/prelude_min.glsl"
        )),
        "state_uniforms.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/state_uniforms.glsl"
        )),
        "state_finish.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/state_finish.glsl"
        )),
        "state_helpers.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/state_helpers.glsl"
        )),
        "noise_tex.glsl" => Some(include_str!("../../lib/shaders/visualizer/noise_tex.glsl")),
        "armillary.frag" => Some(include_str!("../../lib/shaders/visualizer/armillary.frag")),
        "armillary_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary_lite.frag"
        )),
        "armillary_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary_body.glsl"
        )),
        "armillary/rast_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/rast_common.glsl"
        )),
        "armillary/planet.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/planet.vert"
        )),
        "armillary/planet.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/planet.frag"
        )),
        "armillary/sky.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/sky.vert"
        )),
        "armillary/sky.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/sky.frag"
        )),
        "armillary/mark.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/mark.vert"
        )),
        "armillary/mark.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/mark.frag"
        )),
        "armillary/ring_line.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/ring_line.vert"
        )),
        "armillary/ring_line_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/ring_line_frag_body.glsl"
        )),
        "armillary/ring_line.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/ring_line.frag"
        )),
        "armillary/ring_line_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/ring_line_lite.frag"
        )),
        "armillary/shape.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/shape.vert"
        )),
        "armillary/shape_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/shape_frag_body.glsl"
        )),
        "armillary/shape.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/shape.frag"
        )),
        "armillary/shape_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/shape_lite.frag"
        )),
        "armillary/ascii_planet.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/ascii_planet.vert"
        )),
        "armillary/ascii_planet.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/ascii_planet.frag"
        )),
        "armillary/resolve_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/resolve_body.glsl"
        )),
        "armillary/resolve.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/resolve.frag"
        )),
        "armillary/resolve_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/armillary/resolve_lite.frag"
        )),
        "bellamy.frag" => Some(include_str!("../../lib/shaders/visualizer/bellamy.frag")),
        "bellamy_backdrop.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/bellamy_backdrop.frag"
        )),
        "bellamy_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/bellamy_body.glsl"
        )),
        "bellamy_blocks.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/bellamy_blocks.glsl"
        )),
        "bellamy_shapes.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/bellamy_shapes.glsl"
        )),
        "bellamy_sheep.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/bellamy_sheep.glsl"
        )),
        "crt_wall_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_common.glsl"
        )),
        "crt_wall_geom.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_geom.frag"
        )),
        "crt_wall_geom_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_geom_t0.frag"
        )),
        "crt_wall_geom_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_geom_body.glsl"
        )),
        "crt_wall_scope.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_scope.frag"
        )),
        "crt_wall_view.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_view.frag"
        )),
        "crt_wall_view_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_view_lite.frag"
        )),
        "crt_wall_sides_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_sides_t0.frag"
        )),
        "crt_wall_front_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_front_t0.frag"
        )),
        "crt_wall_screen_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_screen_t0.frag"
        )),
        "crt_wall_view_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall_view_body.glsl"
        )),
        "crt_wall/vert_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/vert_common.glsl"
        )),
        "crt_wall/lit_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/lit_common.glsl"
        )),
        "crt_wall/back_lite_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/back_lite_body.glsl"
        )),
        "crt_wall/rast_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/rast_common.glsl"
        )),
        "crt_wall/cabinet_skin.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/cabinet_skin.glsl"
        )),
        "crt_wall/screen_vert_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/screen_vert_body.glsl"
        )),
        "crt_wall/screen_lite.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/screen_lite.vert"
        )),
        "crt_wall/screen.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/screen.vert"
        )),
        "crt_wall/front_vert_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/front_vert_body.glsl"
        )),
        "crt_wall/front_lite.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/front_lite.vert"
        )),
        "crt_wall/front.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/front.vert"
        )),
        "crt_wall/sides_vert_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/sides_vert_body.glsl"
        )),
        "crt_wall/sides_lite.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/sides_lite.vert"
        )),
        "crt_wall/sides.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/sides.vert"
        )),
        "crt_wall/back.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/back.vert"
        )),
        "crt_wall/screen_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/screen_frag_body.glsl"
        )),
        "crt_wall/screen_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/screen_t0.frag"
        )),
        "crt_wall/screen_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/screen_lite.frag"
        )),
        "crt_wall/screen.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/screen.frag"
        )),
        "crt_wall/front_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/front_frag_body.glsl"
        )),
        "crt_wall/front_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/front_t0.frag"
        )),
        "crt_wall/front_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/front_lite.frag"
        )),
        "crt_wall/front.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/front.frag"
        )),
        "crt_wall/sides_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/sides_frag_body.glsl"
        )),
        "crt_wall/sides_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/sides_t0.frag"
        )),
        "crt_wall/sides_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/sides_lite.frag"
        )),
        "crt_wall/sides.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/sides.frag"
        )),
        "crt_wall/back_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/back_frag_body.glsl"
        )),
        "crt_wall/back_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/back_t0.frag"
        )),
        "crt_wall/back_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/back_lite.frag"
        )),
        "crt_wall/back.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/back.frag"
        )),
        "crt_wall/scope_decay.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/scope_decay.frag"
        )),
        "crt_wall/scope_line.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/scope_line.vert"
        )),
        "crt_wall/scope_line.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/crt_wall/scope_line.frag"
        )),
        "emoji_tunnel.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel.frag"
        )),
        "emoji_tunnel_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel_lite.frag"
        )),
        "emoji_tunnel_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel_t0.frag"
        )),
        "emoji_tunnel_t1.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel_t1.frag"
        )),
        "emoji_tunnel_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel_body.glsl"
        )),
        "emoji_tunnel/rast_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/rast_common.glsl"
        )),
        "emoji_tunnel/material_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/material_common.glsl"
        )),
        "emoji_tunnel/badge.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/badge.vert"
        )),
        "emoji_tunnel/badge.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/badge.frag"
        )),
        "emoji_tunnel/flake.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/flake.vert"
        )),
        "emoji_tunnel/flake.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/flake.frag"
        )),
        "emoji_tunnel/backdrop.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/backdrop.vert"
        )),
        "emoji_tunnel/backdrop_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/backdrop_body.glsl"
        )),
        "emoji_tunnel/backdrop.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/backdrop.frag"
        )),
        "emoji_tunnel/backdrop_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/backdrop_lite.frag"
        )),
        "emoji_tunnel/backdrop_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/backdrop_t0.frag"
        )),
        "emoji_tunnel/fx.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/fx.vert"
        )),
        "emoji_tunnel/fx.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/fx.frag"
        )),
        "emoji_tunnel/emoji.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/emoji.vert"
        )),
        "emoji_tunnel/emoji_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/emoji_body.glsl"
        )),
        "emoji_tunnel/emoji.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/emoji.frag"
        )),
        "emoji_tunnel/emoji_t1.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/emoji_t1.frag"
        )),
        "emoji_tunnel/emoji_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/emoji_t0.frag"
        )),
        "emoji_tunnel/resolve_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/resolve_body.glsl"
        )),
        "emoji_tunnel/resolve.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/resolve.frag"
        )),
        "emoji_tunnel/resolve_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/emoji_tunnel/resolve_lite.frag"
        )),
        "growth_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/growth_common.glsl"
        )),
        "growth_view_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/growth_view_body.glsl"
        )),
        "growth_view.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth_view.frag"
        )),
        "growth_view_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth_view_lite.frag"
        )),
        "growth_geom_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth_geom_lite.frag"
        )),
        "growth_shade_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth_shade_lite.frag"
        )),
        "growth_depth.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth_depth.frag"
        )),
        "growth_dof.frag" => Some(include_str!("../../lib/shaders/visualizer/growth_dof.frag")),
        "growth/rast_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/rast_common.glsl"
        )),
        "growth/shadow.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/shadow.vert"
        )),
        "growth/shadow.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/shadow.frag"
        )),
        "growth/plate.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/plate.vert"
        )),
        "growth/plate_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/plate_frag_body.glsl"
        )),
        "growth/plate.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/plate.frag"
        )),
        "growth/plate_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/plate_lite.frag"
        )),
        "growth/plate_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/plate_t0.frag"
        )),
        "growth/rod.vert" => Some(include_str!("../../lib/shaders/visualizer/growth/rod.vert")),
        "growth/rod_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/rod_frag_body.glsl"
        )),
        "growth/rod.frag" => Some(include_str!("../../lib/shaders/visualizer/growth/rod.frag")),
        "growth/rod_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/rod_lite.frag"
        )),
        "growth/rod_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/rod_t0.frag"
        )),
        "growth/sky.vert" => Some(include_str!("../../lib/shaders/visualizer/growth/sky.vert")),
        "growth/sky_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/sky_frag_body.glsl"
        )),
        "growth/sky.frag" => Some(include_str!("../../lib/shaders/visualizer/growth/sky.frag")),
        "growth/sky_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/sky_lite.frag"
        )),
        "growth/sky_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/growth/sky_t0.frag"
        )),
        "neon_street_ground.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_ground.frag"
        )),
        "neon_street_ground_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_ground_t0.frag"
        )),
        "neon_street_arch.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_arch.frag"
        )),
        "neon_street_arch_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_arch_t0.frag"
        )),
        "neon_street_street.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_street.frag"
        )),
        "neon_street_street_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_street_lite.frag"
        )),
        "neon_street_props_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_props_t0.frag"
        )),
        "neon_street_street_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_street_body.glsl"
        )),
        "neon_street_hit.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_hit.glsl"
        )),
        "neon_street_compose.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_compose.frag"
        )),
        "neon_street_grade.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_grade.frag"
        )),
        "neon_street_grade_p0_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_grade_p0_body.glsl"
        )),
        "neon_street_grade_p0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_grade_p0.frag"
        )),
        "neon_street_grade_p0_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_grade_p0_lite.frag"
        )),
        "neon_street_grade_ink_p0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_grade_ink_p0.frag"
        )),
        "neon_street_grade_ink_p0_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street_grade_ink_p0_lite.frag"
        )),
        "neon_street/vert_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/vert_common.glsl"
        )),
        "neon_street/rast_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/rast_common.glsl"
        )),
        "neon_street/glyphs.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/glyphs.glsl"
        )),
        "neon_street/facade_shop.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_shop.vert"
        )),
        "neon_street/facade_shop_lower_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_shop_lower_frag_body.glsl"
        )),
        "neon_street/facade_shop_lower.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_shop_lower.frag"
        )),
        "neon_street/facade_shop_lower_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_shop_lower_t0.frag"
        )),
        "neon_street/facade_shop_fascia_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_shop_fascia_frag_body.glsl"
        )),
        "neon_street/facade_shop_fascia.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_shop_fascia.frag"
        )),
        "neon_street/facade_shop_fascia_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_shop_fascia_t0.frag"
        )),
        "neon_street/facade_upper.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_upper.vert"
        )),
        "neon_street/facade_upper_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_upper_frag_body.glsl"
        )),
        "neon_street/facade_upper.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_upper.frag"
        )),
        "neon_street/facade_upper_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_upper_t0.frag"
        )),
        "neon_street/facade_upper_t1.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/facade_upper_t1.frag"
        )),
        "neon_street/wall_sign.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/wall_sign.vert"
        )),
        "neon_street/wall_sign_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/wall_sign_frag_body.glsl"
        )),
        "neon_street/wall_sign.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/wall_sign.frag"
        )),
        "neon_street/wall_sign_alpha.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/wall_sign_alpha.frag"
        )),
        "neon_street/city.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/city.vert"
        )),
        "neon_street/city_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/city_frag_body.glsl"
        )),
        "neon_street/city.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/city.frag"
        )),
        "neon_street/city_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/city_t0.frag"
        )),
        "neon_street/city_t1.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/city_t1.frag"
        )),
        "neon_street/billboard.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/billboard.vert"
        )),
        "neon_street/billboard_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/billboard_frag_body.glsl"
        )),
        "neon_street/billboard.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/billboard.frag"
        )),
        "neon_street/billboard_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/billboard_t0.frag"
        )),
        "neon_street/sign.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/sign.vert"
        )),
        "neon_street/sign_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/sign_frag_body.glsl"
        )),
        "neon_street/sign.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/sign.frag"
        )),
        "neon_street/sign_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/sign_t0.frag"
        )),
        "neon_street/solid_prop.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/solid_prop.vert"
        )),
        "neon_street/solid_prop_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/solid_prop_frag_body.glsl"
        )),
        "neon_street/solid_prop.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/solid_prop.frag"
        )),
        "neon_street/solid_prop_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/solid_prop_lite.frag"
        )),
        "neon_street/solid_prop_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/solid_prop_t0.frag"
        )),
        "neon_street/glyph_prop.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/glyph_prop.vert"
        )),
        "neon_street/glyph_prop_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/glyph_prop_frag_body.glsl"
        )),
        "neon_street/glyph_prop.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/glyph_prop.frag"
        )),
        "neon_street/glyph_prop_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/glyph_prop_lite.frag"
        )),
        "neon_street/glyph_prop_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/glyph_prop_t0.frag"
        )),
        "neon_street/cutout_prop.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/cutout_prop.vert"
        )),
        "neon_street/cutout_prop_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/cutout_prop_frag_body.glsl"
        )),
        "neon_street/cutout_prop.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/cutout_prop.frag"
        )),
        "neon_street/cutout_prop_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/cutout_prop_t0.frag"
        )),
        "neon_street/cutout_prop_t1.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/cutout_prop_t1.frag"
        )),
        "neon_street/ground.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/ground.vert"
        )),
        "neon_street/ground_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/ground_frag_body.glsl"
        )),
        "neon_street/ground.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/ground.frag"
        )),
        "neon_street/ground_nomrt.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/ground_nomrt.frag"
        )),
        "neon_street/ground_t1.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/ground_t1.frag"
        )),
        "neon_street/ground_t1_nomrt.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/ground_t1_nomrt.frag"
        )),
        "neon_street/ground_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/ground_t0.frag"
        )),
        "neon_street/strings.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/strings.vert"
        )),
        "neon_street/strings.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/strings.frag"
        )),
        "neon_street/wires.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/wires.vert"
        )),
        "neon_street/wires.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/wires.frag"
        )),
        "neon_street/wires_lite.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/wires_lite.vert"
        )),
        "neon_street/wires_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/neon_street/wires_lite.frag"
        )),
        "paperclip_view.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/paperclip_view.frag"
        )),
        "paperclip_pixel.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/paperclip_pixel.frag"
        )),
        "torii_sea.frag" => Some(include_str!("../../lib/shaders/visualizer/torii_sea.frag")),
        "torii_sea_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea_lite.frag"
        )),
        "torii_sea_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea_t0.frag"
        )),
        "torii_sea_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea_body.glsl"
        )),
        "torii_sea/vert_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/vert_common.glsl"
        )),
        "torii_sea/light_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/light_common.glsl"
        )),
        "torii_sea/rast_common.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/rast_common.glsl"
        )),
        "torii_sea/torii_box.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_box.vert"
        )),
        "torii_sea/pillar.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/pillar.vert"
        )),
        "torii_sea/torii_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_frag_body.glsl"
        )),
        "torii_sea/torii_marks_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_marks_lite.frag"
        )),
        "torii_sea/torii_marks_lite_clip.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_marks_lite_clip.frag"
        )),
        "torii_sea/torii_faceted_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_faceted_lite.frag"
        )),
        "torii_sea/torii_faceted_lite_clip.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_faceted_lite_clip.frag"
        )),
        "torii_sea/torii_marks.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_marks.frag"
        )),
        "torii_sea/torii_marks_clip.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_marks_clip.frag"
        )),
        "torii_sea/torii_faceted.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_faceted.frag"
        )),
        "torii_sea/torii_faceted_clip.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/torii_faceted_clip.frag"
        )),
        "torii_sea/lantern.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/lantern.vert"
        )),
        "torii_sea/lantern_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/lantern_frag_body.glsl"
        )),
        "torii_sea/lantern_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/lantern_lite.frag"
        )),
        "torii_sea/lantern.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/lantern.frag"
        )),
        "torii_sea/sea.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea.vert"
        )),
        "torii_sea/horizon.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/horizon.vert"
        )),
        "torii_sea/sky_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sky_frag_body.glsl"
        )),
        "torii_sea/sky_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sky_t0.frag"
        )),
        "torii_sea/sky_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sky_lite.frag"
        )),
        "torii_sea/sky.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sky.frag"
        )),
        "torii_sea/sea_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea_frag_body.glsl"
        )),
        "torii_sea/sea_t0.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea_t0.frag"
        )),
        "torii_sea/sea_marks_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea_marks_lite.frag"
        )),
        "torii_sea/sea_faceted_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea_faceted_lite.frag"
        )),
        "torii_sea/sea_marks.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea_marks.frag"
        )),
        "torii_sea/sea_faceted.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea_faceted.frag"
        )),
        "torii_sea/sea_mesh.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea_mesh.vert"
        )),
        "torii_sea/sea_mesh_faceted.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea_mesh_faceted.frag"
        )),
        "torii_sea/sea_mesh_faceted_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/sea_mesh_faceted_lite.frag"
        )),
        "torii_sea/spirit_ribbon.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/spirit_ribbon.vert"
        )),
        "torii_sea/spirit_ribbon_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/spirit_ribbon_frag_body.glsl"
        )),
        "torii_sea/spirit_ribbon_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/spirit_ribbon_lite.frag"
        )),
        "torii_sea/spirit_ribbon.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/spirit_ribbon.frag"
        )),
        "torii_sea/spirit_flake.vert" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/spirit_flake.vert"
        )),
        "torii_sea/spirit_flake_frag_body.glsl" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/spirit_flake_frag_body.glsl"
        )),
        "torii_sea/spirit_flake_lite.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/spirit_flake_lite.frag"
        )),
        "torii_sea/spirit_flake.frag" => Some(include_str!(
            "../../lib/shaders/visualizer/torii_sea/spirit_flake.frag"
        )),
        "bloom_pass.frag" => Some(include_str!("../../lib/shaders/visualizer/bloom_pass.frag")),
        "bloom_up.frag" => Some(include_str!("../../lib/shaders/visualizer/bloom_up.frag")),
        "composite.frag" => Some(include_str!("../../lib/shaders/visualizer/composite.frag")),
        _ => None,
    }
}

/// Loads built-in shader sources embedded into the binary at compile time.
#[derive(Clone, Copy, Debug, Default)]
pub struct EmbeddedShaderProvider;

impl ShaderSourceProvider for EmbeddedShaderProvider {
    fn load(&self, relative_path: &str) -> Result<String> {
        embedded_shader_source(relative_path)
            .map(str::to_owned)
            .with_context(|| format!("Missing embedded shader '{relative_path}'"))
    }
}

/// Loads raw GLSL text from `root` when present and valid UTF-8 GLSL (not a
/// compiled Impeller IPLR or SPIR-V binary), falling back cleanly to
/// [`EmbeddedShaderProvider`] for packaged builds.
#[derive(Clone, Debug)]
pub struct FallbackShaderProvider {
    root: PathBuf,
}

impl FallbackShaderProvider {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

fn is_raw_glsl_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.contains(&0) {
        return false;
    }
    // Reject compiled shader binaries (Impeller IPLR flatbuffers, SPIR-V).
    if bytes.starts_with(b"IPLR")
        || bytes.starts_with(b"FLTR")
        || bytes.starts_with(&[0x03, 0x02, 0x23, 0x07])
        || bytes.starts_with(&[0x07, 0x23, 0x02, 0x03])
    {
        return false;
    }
    std::str::from_utf8(bytes).is_ok()
}

impl ShaderSourceProvider for FallbackShaderProvider {
    fn load(&self, relative_path: &str) -> Result<String> {
        if !self.root.as_os_str().is_empty() {
            let full = self.root.join(relative_path);
            if let Ok(bytes) = fs::read(&full)
                && is_raw_glsl_text(&bytes)
                && let Ok(text) = String::from_utf8(bytes)
            {
                return Ok(text);
            }
        }
        EmbeddedShaderProvider.load(relative_path)
    }
}

/// Fullscreen triangle vertex shader using `gl_VertexID` (zero VBOs required).
pub fn fullscreen_vertex_shader(dialect: GlslDialect) -> &'static str {
    match dialect {
        GlslDialect::Es300 => {
            "#version 300 es\n\
             precision highp float;\n\
             void main() {\n\
               vec2 pos = vec2(\n\
                 (gl_VertexID == 1) ? 3.0 : -1.0,\n\
                 (gl_VertexID == 2) ? 3.0 : -1.0\n\
               );\n\
               gl_Position = vec4(pos, 0.0, 1.0);\n\
             }\n"
        }
        GlslDialect::Core330 => {
            "#version 330 core\n\
             void main() {\n\
               vec2 pos = vec2(\n\
                 (gl_VertexID == 1) ? 3.0 : -1.0,\n\
                 (gl_VertexID == 2) ? 3.0 : -1.0\n\
               );\n\
               gl_Position = vec4(pos, 0.0, 1.0);\n\
             }\n"
        }
    }
}

/// Adapt a raw GLSL ES 3.00 (`#version 300 es`) shader source to `dialect`.
///
/// For `GlslDialect::Es300`, `#version 300 es` and precision qualifiers are kept
/// intact. For `GlslDialect::Core330`, `#version 300 es` is replaced with
/// `#version 330 core` and standalone `precision ...;` lines are stripped.
pub fn preprocess_raw_glsl_es300(source: &str, dialect: GlslDialect) -> String {
    match dialect {
        GlslDialect::Es300 => {
            if source.contains('\r') {
                source.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                source.to_string()
            }
        }
        GlslDialect::Core330 => {
            let mut out = String::with_capacity(source.len());
            for line in source.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("#version 300 es") {
                    out.push_str("#version 330 core\n");
                    continue;
                }
                if is_precision_statement(trimmed) {
                    continue;
                }
                out.push_str(line);
                out.push('\n');
            }
            if !source.ends_with('\n') && out.ends_with('\n') {
                out.pop();
            }
            out
        }
    }
}

unsafe fn compile_shader_stage(
    gl: &glow::Context,
    stage: u32,
    stage_label: &str,
    name: &str,
    source: &str,
) -> Result<glow::Shader> {
    let shader = unsafe { gl.create_shader(stage) }
        .map_err(|e| anyhow::anyhow!("glCreateShader ({name} {stage_label}) failed: {e}"))?;
    unsafe {
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
    }
    if !unsafe { gl.get_shader_compile_status(shader) } {
        let log = unsafe { gl.get_shader_info_log(shader) };
        unsafe { gl.delete_shader(shader) };
        bail!("GLSL compile error in {name} ({stage_label}): {log}");
    }
    Ok(shader)
}

/// Compile and link a custom vertex/fragment shader pair written in GLSL ES 3.00
/// (`#version 300 es`), adapting both stages to `dialect` and optionally
/// binding `attrib_zero_name` to attribute location `0` before linking.
pub fn compile_program_pair(
    gl: &glow::Context,
    dialect: GlslDialect,
    name: &str,
    vs_source: &str,
    fs_source: &str,
    attrib_zero_name: Option<&str>,
) -> Result<glow::Program> {
    compile_program_pair_with_tf(
        gl,
        dialect,
        name,
        vs_source,
        fs_source,
        attrib_zero_name,
        &[],
    )
}

pub fn compile_program_pair_with_tf(
    gl: &glow::Context,
    dialect: GlslDialect,
    name: &str,
    vs_source: &str,
    fs_source: &str,
    attrib_zero_name: Option<&str>,
    tf_varyings: &[&str],
) -> Result<glow::Program> {
    let vs_src = preprocess_raw_glsl_es300(vs_source, dialect);
    let fs_src = preprocess_raw_glsl_es300(fs_source, dialect);

    let vs = unsafe { compile_shader_stage(gl, glow::VERTEX_SHADER, "vertex", name, &vs_src) }?;
    let fs =
        match unsafe { compile_shader_stage(gl, glow::FRAGMENT_SHADER, "fragment", name, &fs_src) }
        {
            Ok(shader) => shader,
            Err(err) => {
                unsafe { gl.delete_shader(vs) };
                return Err(err);
            }
        };

    let program = match unsafe { gl.create_program() } {
        Ok(prog) => prog,
        Err(e) => {
            unsafe {
                gl.delete_shader(vs);
                gl.delete_shader(fs);
            }
            bail!("glCreateProgram ({name}) failed: {e}");
        }
    };

    unsafe {
        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        if let Some(attr_name) = attrib_zero_name {
            gl.bind_attrib_location(program, 0, attr_name);
        }
        if !tf_varyings.is_empty() {
            gl.transform_feedback_varyings(program, tf_varyings, glow::INTERLEAVED_ATTRIBS);
        }
        gl.link_program(program);
        gl.detach_shader(program, vs);
        gl.detach_shader(program, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
    }

    if !unsafe { gl.get_program_link_status(program) } {
        let log = unsafe { gl.get_program_info_log(program) };
        unsafe { gl.delete_program(program) };
        bail!("GLSL link error in {name}: {log}");
    }

    Ok(program)
}

macro_rules! meadow_file {
    ($file:literal) => {
        include_str!(concat!("../../lib/shaders/visualizer/meadow/", $file))
    };
}

macro_rules! meadow_assemble {
    ($($file:literal),+ $(,)?) => {
        concat!($(meadow_file!($file), "\n"),+)
    };
}

/// Assembled `(vert_raw, frag_raw)` GLSL ES 3.00 source pairs for all 13
/// Meadow rendering passes, ready for [`compile_program_pair`] or
/// [`preprocess_raw_glsl_es300`].
#[derive(Clone, Copy, Debug)]
pub struct MeadowShaders {
    pub hm: (&'static str, &'static str),
    pub ground: (&'static str, &'static str),
    pub grass: (&'static str, &'static str),
    pub tree: (&'static str, &'static str),
    pub flower: (&'static str, &'static str),
    pub blob: (&'static str, &'static str),
    pub shadow: (&'static str, &'static str),
    pub part: (&'static str, &'static str),
    pub sky: (&'static str, &'static str),
    pub bright: (&'static str, &'static str),
    pub blur: (&'static str, &'static str),
    pub rays: (&'static str, &'static str),
    pub post: (&'static str, &'static str),
}

impl MeadowShaders {
    /// Returns all 13 `(name, vert_raw, frag_raw)` program entries in pipeline order.
    pub const fn all(&self) -> [(&'static str, &'static str, &'static str); 13] {
        [
            ("hm", self.hm.0, self.hm.1),
            ("ground", self.ground.0, self.ground.1),
            ("grass", self.grass.0, self.grass.1),
            ("tree", self.tree.0, self.tree.1),
            ("flower", self.flower.0, self.flower.1),
            ("blob", self.blob.0, self.blob.1),
            ("shadow", self.shadow.0, self.shadow.1),
            ("part", self.part.0, self.part.1),
            ("sky", self.sky.0, self.sky.1),
            ("bright", self.bright.0, self.bright.1),
            ("blur", self.blur.0, self.blur.1),
            ("rays", self.rays.0, self.rays.1),
            ("post", self.post.0, self.post.1),
        ]
    }
}

/// Returns the compile-time embedded `(vert_raw, frag_raw)` shader pairs for
/// all 13 Meadow programs.
pub const fn meadow_shader_sources() -> MeadowShaders {
    MeadowShaders {
        hm: (
            meadow_assemble!("glsl_head.glsl", "hm.vert"),
            meadow_assemble!("glsl_head.glsl", "common.glsl", "hm.frag"),
        ),
        ground: (
            meadow_assemble!("glsl_head.glsl", "common.glsl", "ground.vert"),
            meadow_assemble!("glsl_head.glsl", "common.glsl", "ground.frag"),
        ),
        grass: (
            meadow_assemble!(
                "glsl_head.glsl",
                "common.glsl",
                "grass_common.glsl",
                "grass.vert"
            ),
            meadow_assemble!("glsl_head.glsl", "common.glsl", "grass.frag"),
        ),
        tree: (
            meadow_assemble!("glsl_head.glsl", "common.glsl", "tree.vert"),
            meadow_assemble!("glsl_head.glsl", "common.glsl", "tree.frag"),
        ),
        flower: (
            meadow_assemble!("glsl_head.glsl", "common.glsl", "flower.vert"),
            meadow_assemble!("glsl_head.glsl", "common.glsl", "flower.frag"),
        ),
        blob: (
            meadow_assemble!("glsl_head.glsl", "common.glsl", "blob.vert"),
            meadow_assemble!("glsl_head.glsl", "common.glsl", "blob.frag"),
        ),
        shadow: (
            meadow_assemble!("glsl_head.glsl", "common.glsl", "shadow.vert"),
            meadow_assemble!("glsl_head.glsl", "common.glsl", "shadow.frag"),
        ),
        part: (
            meadow_assemble!("glsl_head.glsl", "common.glsl", "part.vert"),
            meadow_assemble!("glsl_head.glsl", "common.glsl", "part.frag"),
        ),
        sky: (
            meadow_assemble!("glsl_head.glsl", "fs.vert"),
            meadow_assemble!("glsl_head.glsl", "common.glsl", "sky.frag"),
        ),
        bright: (
            meadow_assemble!("glsl_head.glsl", "fs.vert"),
            meadow_assemble!("glsl_head.glsl", "bright.frag"),
        ),
        blur: (
            meadow_assemble!("glsl_head.glsl", "fs.vert"),
            meadow_assemble!("glsl_head.glsl", "blur.frag"),
        ),
        rays: (
            meadow_assemble!("glsl_head.glsl", "fs.vert"),
            meadow_assemble!("glsl_head.glsl", "rays.frag"),
        ),
        post: (
            meadow_assemble!("glsl_head.glsl", "fs.vert"),
            meadow_assemble!("glsl_head.glsl", "post.frag"),
        ),
    }
}

/// Coordinate shim injected in place of `#include <flutter/runtime_effect.glsl>`.
///
/// Orientation note:
/// - `FlTextureGL` wraps the returned `GL_TEXTURE_2D` with top-left origin
///   (`v = 0.0` at the top of the Flutter `Texture` widget).
/// - In OpenGL, `gl_FragCoord.y = 0.5` writes to row 0 (`v = 0.0`) of an FBO.
/// - `growth_view_body.glsl` computes `uv = FlutterFragCoord().xy / uSize` and
///   `pxP.y = 0.5 - uv.y`, expecting `uv.y = 0.0` at the top of the image.
/// - Subsequent passes (`growth_dof.frag`, `bloom_pass.frag`, `bloom_up.frag`,
///   `composite.frag`) sample intermediate FBOs at `uv = FlutterFragCoord().xy / uSize`.
///
/// Returning `gl_FragCoord.xy` keeps every intermediate FBO and the final
/// `FlTextureGL` output aligned with row 0 (`v = 0.0`) at the top with zero
/// vertical flips across any number of passes.
///
/// When rendering the final pass directly into an externally bound default
/// framebuffer (`FBO 0`) whose host expects top-left row 0 (such as ANGLE D3D11
/// `EGL_D3D_TEXTURE_2D_SHARE_HANDLE_ANGLE` sampled by Flutter's DXGI shared
/// handle texture), the renderer sets `uFlipYHeight = float(height)` on the
/// final pass so `FlutterFragCoord().y` flips cleanly from bottom-up to
/// top-down. For all other passes `uFlipYHeight` remains `0.0`.
const FLUTTER_FRAG_COORD_SHIM: &str = "\
uniform float uFlipYHeight;\n\
vec2 FlutterFragCoord() {\n\
  return vec2(\n\
    gl_FragCoord.x,\n\
    (uFlipYHeight > 0.5) ? (uFlipYHeight - gl_FragCoord.y) : gl_FragCoord.y\n\
  );\n\
}\n";

/// Preprocessed GLSL fragment shader source along with every relative file path
/// (the entry shader plus all transitive `#include` dependencies) read during
/// expansion.
#[derive(Clone, Debug)]
pub struct PreprocessedShader {
    pub source: String,
    pub dependencies: Vec<String>,
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

/// Tracks on-disk modification timestamps (`mtime`) for a loaded shader and all
/// of its transitive `#include` dependencies so hot-reload can detect edits to
/// either the entry `.frag` or any included `.glsl` file.
#[derive(Clone, Debug)]
pub struct ShaderWatch {
    dependencies: Vec<(PathBuf, Option<SystemTime>)>,
}

impl ShaderWatch {
    /// Snapshot the current on-disk `mtime` for every dependency under `shader_dir`.
    pub fn capture(shader_dir: &Path, dep_rel_paths: &[String]) -> Self {
        let dependencies = dep_rel_paths
            .iter()
            .map(|rel| {
                let full = shader_dir.join(rel);
                let mtime = file_mtime(&full);
                (full, mtime)
            })
            .collect();
        Self { dependencies }
    }

    /// Returns `true` if any tracked dependency file has a different `mtime` on
    /// disk than when this watch was captured (or appeared / disappeared).
    pub fn has_changed(&self) -> bool {
        self.dependencies
            .iter()
            .any(|(path, prev_mtime)| file_mtime(path) != *prev_mtime)
    }

    /// Refresh all recorded `mtime` snapshots to match current disk state (used
    /// after a failed hot-reload compile so broken edits are not re-attempted
    /// every poll interval until the file is saved again).
    pub fn refresh(&mut self) {
        for (path, mtime) in &mut self.dependencies {
            *mtime = file_mtime(path);
        }
    }

    /// Tracked filesystem paths (entry shader + transitive `#include`s).
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.dependencies.iter().map(|(p, _)| p.as_path())
    }
}

/// Preprocess a Flutter fragment shader into standard GLES 3.00 or GL 3.30 Core,
/// returning both the expanded GLSL source and the list of transitive `#include`
/// dependency paths.
pub fn preprocess_fragment_shader_with_deps(
    provider: &impl ShaderSourceProvider,
    entry_path: &str,
    dialect: GlslDialect,
) -> Result<PreprocessedShader> {
    let mut stack = Vec::new();
    let mut dependencies = Vec::new();
    let mut injected_frag_coord = false;
    let body = expand_file(
        provider,
        entry_path,
        &mut stack,
        &mut dependencies,
        &mut injected_frag_coord,
    )?;

    let mut out = String::with_capacity(body.len() + 256);
    match dialect {
        GlslDialect::Es300 => {
            out.push_str("#version 300 es\n");
            out.push_str("precision highp float;\n");
            out.push_str("precision highp int;\n");
            out.push_str("precision highp sampler2D;\n");
        }
        GlslDialect::Core330 => {
            out.push_str("#version 330 core\n");
            // Avoid colliding with GLSL 3.30's deprecated built-in `vec2 noise2(genType)`.
            out.push_str("#define noise2 rv_noise2_fn\n");
        }
    }

    if !injected_frag_coord {
        out.push_str(FLUTTER_FRAG_COORD_SHIM);
    }

    out.push_str(&body);
    Ok(PreprocessedShader {
        source: out,
        dependencies,
    })
}

/// Preprocess a Flutter fragment shader into standard GLES 3.00 or GL 3.30 Core.
pub fn preprocess_fragment_shader(
    provider: &impl ShaderSourceProvider,
    entry_path: &str,
    dialect: GlslDialect,
) -> Result<String> {
    preprocess_fragment_shader_with_deps(provider, entry_path, dialect).map(|p| p.source)
}

/// Preprocess a vertex shader with `#include` expansion into standard GLES 3.00
/// (`highp` float/int/sampler2D) or GL 3.30 Core, skipping fragment-only shims.
pub fn preprocess_vertex_shader_with_deps(
    provider: &impl ShaderSourceProvider,
    entry_path: &str,
    dialect: GlslDialect,
) -> Result<PreprocessedShader> {
    let mut stack = Vec::new();
    let mut dependencies = Vec::new();
    // Mark frag-coord shim already handled so vertex shaders never receive
    // `FlutterFragCoord()` (which references `gl_FragCoord`).
    let mut skip_frag_coord = true;
    let body = expand_file(
        provider,
        entry_path,
        &mut stack,
        &mut dependencies,
        &mut skip_frag_coord,
    )?;

    let mut out = String::with_capacity(body.len() + 256);
    match dialect {
        GlslDialect::Es300 => {
            out.push_str("#version 300 es\n");
            out.push_str("precision highp float;\n");
            out.push_str("precision highp int;\n");
            out.push_str("precision highp sampler2D;\n");
        }
        GlslDialect::Core330 => {
            out.push_str("#version 330 core\n");
            out.push_str("#define noise2 rv_noise2_fn\n");
        }
    }

    out.push_str(&body);
    Ok(PreprocessedShader {
        source: out,
        dependencies,
    })
}

/// Preprocess a vertex shader into standard GLES 3.00 or GL 3.30 Core.
pub fn preprocess_vertex_shader(
    provider: &impl ShaderSourceProvider,
    entry_path: &str,
    dialect: GlslDialect,
) -> Result<String> {
    preprocess_vertex_shader_with_deps(provider, entry_path, dialect).map(|p| p.source)
}

fn expand_file(
    provider: &impl ShaderSourceProvider,
    current_path: &str,
    stack: &mut Vec<String>,
    dependencies: &mut Vec<String>,
    injected_frag_coord: &mut bool,
) -> Result<String> {
    let normalized = normalize_rel_path(current_path);
    if stack.iter().any(|p| p == &normalized) {
        let mut cycle = stack.clone();
        cycle.push(normalized);
        bail!("Circular #include detected: {}", cycle.join(" -> "));
    }

    let source = provider.load(&normalized)?;
    if !dependencies.iter().any(|p| p == &normalized) {
        dependencies.push(normalized.clone());
    }
    stack.push(normalized.clone());

    let parent_dir = Path::new(&normalized)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut out = String::with_capacity(source.len());
    for raw_line in source.lines() {
        let trimmed = raw_line.trim();

        // Strip `#version ...` directives; the target version header is emitted once at the top.
        if trimmed.starts_with("#version") {
            continue;
        }

        // Strip standalone `precision highp ...;` statements because they are emitted in the
        // Es300 header and are unnecessary in Core330.
        if is_precision_statement(trimmed) {
            continue;
        }

        // Replace Flutter's runtime effect header with our FlutterFragCoord shim.
        if let Some(angle_inc) = parse_angle_include(trimmed) {
            if angle_inc == "flutter/runtime_effect.glsl" {
                if !*injected_frag_coord {
                    out.push_str(FLUTTER_FRAG_COORD_SHIM);
                    *injected_frag_coord = true;
                }
                continue;
            }
            bail!("Unsupported system include <{angle_inc}> in {normalized}");
        }

        // Recursively expand local `#include "..."`.
        if let Some(quoted_inc) = parse_quoted_include(trimmed) {
            let candidate = if parent_dir.is_empty() {
                normalize_rel_path(quoted_inc)
            } else {
                normalize_rel_path(&format!("{parent_dir}/{quoted_inc}"))
            };
            let resolved = match provider.load(&candidate) {
                Ok(_) => candidate,
                Err(_) if !parent_dir.is_empty() => normalize_rel_path(quoted_inc),
                Err(err) => return Err(err),
            };
            let included = expand_file(
                provider,
                &resolved,
                stack,
                dependencies,
                injected_frag_coord,
            )?;
            out.push_str(&included);
            if !included.ends_with('\n') {
                out.push('\n');
            }
            continue;
        }

        // Strip `layout(location = N)` qualifiers on uniform declarations if present,
        // while keeping `layout(location = 0) out vec4 fragColor;` intact.
        let cleaned = strip_uniform_layout_location(raw_line);
        out.push_str(&cleaned);
        out.push('\n');
    }

    stack.pop();
    Ok(out)
}

fn is_precision_statement(trimmed: &str) -> bool {
    trimmed.starts_with("precision ") && trimmed.ends_with(';')
}

fn parse_angle_include(trimmed: &str) -> Option<&str> {
    let rest = trimmed.strip_prefix("#include")?.trim();
    let inner = rest.strip_prefix('<')?.strip_suffix('>')?;
    Some(inner.trim())
}

fn parse_quoted_include(trimmed: &str) -> Option<&str> {
    let rest = trimmed.strip_prefix("#include")?.trim();
    let inner = rest.strip_prefix('"')?.strip_suffix('"')?;
    Some(inner.trim())
}

fn normalize_rel_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Removes `layout(location = N)` prefixes from `uniform` lines (not `out` or `in`).
fn strip_uniform_layout_location(line: &str) -> String {
    let trimmed = line.trim_start();
    if !trimmed.starts_with("layout") {
        return line.to_string();
    }
    let Some(close_paren) = trimmed.find(')') else {
        return line.to_string();
    };
    let after_layout = trimmed[close_paren + 1..].trim_start();
    if after_layout.starts_with("uniform ") {
        let indent_len = line.len() - trimmed.len();
        let mut result = String::with_capacity(line.len());
        result.push_str(&line[..indent_len]);
        result.push_str(after_layout);
        result
    } else {
        line.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_shader_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("lib")
            .join("shaders")
            .join("visualizer")
    }

    const ALL_PRODUCTION_SHADERS: &[&str] = &[
        "armillary.frag",
        "armillary_lite.frag",
        "bellamy.frag",
        "bellamy_backdrop.frag",
        "crt_wall_geom.frag",
        "crt_wall_geom_t0.frag",
        "crt_wall_scope.frag",
        "crt_wall_view.frag",
        "crt_wall_view_lite.frag",
        "crt_wall_sides_t0.frag",
        "crt_wall_front_t0.frag",
        "crt_wall_screen_t0.frag",
        "emoji_tunnel.frag",
        "emoji_tunnel_lite.frag",
        "emoji_tunnel_t0.frag",
        "emoji_tunnel_t1.frag",
        "growth_view.frag",
        "growth_view_lite.frag",
        "growth_geom_lite.frag",
        "growth_shade_lite.frag",
        "growth_depth.frag",
        "growth_dof.frag",
        "neon_street_ground.frag",
        "neon_street_ground_t0.frag",
        "neon_street_arch.frag",
        "neon_street_arch_t0.frag",
        "neon_street_street.frag",
        "neon_street_street_lite.frag",
        "neon_street_props_t0.frag",
        "neon_street_compose.frag",
        "neon_street_grade.frag",
        "neon_street_grade_p0.frag",
        "neon_street_grade_p0_lite.frag",
        "neon_street_grade_ink_p0.frag",
        "neon_street_grade_ink_p0_lite.frag",
        "paperclip_view.frag",
        "paperclip_pixel.frag",
        "torii_sea.frag",
        "torii_sea_lite.frag",
        "torii_sea_t0.frag",
        "bloom_pass.frag",
        "bloom_up.frag",
        "composite.frag",
    ];

    const FLUTTER_ONLY_SHADERS: &[&str] = &["bellamy_assistant.frag", "pixel_surface_post.frag"];

    #[test]
    fn all_workspace_visualizer_frag_shaders_are_registered_or_allowlisted() {
        let dir = workspace_shader_dir();
        let mut disk_frags: Vec<String> = fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("Failed to read {}: {e}", dir.display()))
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                if path.extension().and_then(|s| s.to_str()) == Some("frag") {
                    path.file_name()?.to_str().map(str::to_owned)
                } else {
                    None
                }
            })
            .collect();
        disk_frags.sort();

        for name in &disk_frags {
            let in_prod = ALL_PRODUCTION_SHADERS.contains(&name.as_str());
            let in_flutter_only = FLUTTER_ONLY_SHADERS.contains(&name.as_str());
            assert!(
                in_prod ^ in_flutter_only,
                "Shader '{name}' in {} must be in exactly one of ALL_PRODUCTION_SHADERS or FLUTTER_ONLY_SHADERS",
                dir.display()
            );
            if in_prod {
                assert!(
                    embedded_shader_source(name).is_some(),
                    "Production shader '{name}' is missing from embedded_shader_source"
                );
            }
        }

        for &name in ALL_PRODUCTION_SHADERS {
            assert!(
                disk_frags.iter().any(|f| f == name),
                "ALL_PRODUCTION_SHADERS entry '{name}' does not exist in {}",
                dir.display()
            );
        }
        for &name in FLUTTER_ONLY_SHADERS {
            assert!(
                disk_frags.iter().any(|f| f == name),
                "FLUTTER_ONLY_SHADERS entry '{name}' does not exist in {}",
                dir.display()
            );
        }
    }

    #[test]
    fn preprocesses_all_scene_bloom_and_composite_shaders() {
        let provider = DirShaderProvider::new(workspace_shader_dir());

        for dialect in [GlslDialect::Es300, GlslDialect::Core330] {
            let expected_header = match dialect {
                GlslDialect::Es300 => "#version 300 es\nprecision highp float;\n",
                GlslDialect::Core330 => "#version 330 core\n",
            };
            for &shader in ALL_PRODUCTION_SHADERS {
                let output = preprocess_fragment_shader(&provider, shader, dialect)
                    .unwrap_or_else(|e| panic!("Failed to preprocess {shader} ({dialect:?}): {e}"));

                assert!(
                    output.starts_with(expected_header),
                    "{shader} ({dialect:?}) missing expected header"
                );
                assert!(
                    !output.contains("#include"),
                    "{shader} ({dialect:?}) still contains an unresolved #include"
                );
                assert!(
                    !output.contains("flutter/runtime_effect.glsl"),
                    "{shader} ({dialect:?}) still references flutter/runtime_effect.glsl"
                );
                assert!(
                    !output.contains("#version 460"),
                    "{shader} ({dialect:?}) still contains #version 460"
                );
                assert!(
                    output.contains("vec2 FlutterFragCoord()"),
                    "{shader} ({dialect:?}) missing FlutterFragCoord shim"
                );
                assert!(
                    output.contains("layout(location = 0) out vec4 fragColor;"),
                    "{shader} ({dialect:?}) missing fragColor output"
                );
            }
        }
    }

    #[test]
    fn detects_circular_includes() {
        let mut provider = MemoryShaderProvider::new();
        provider.insert("a.frag", "#version 460 core\n#include \"b.glsl\"\n");
        provider.insert("b.glsl", "#include \"a.frag\"\n");

        let err = preprocess_fragment_shader(&provider, "a.frag", GlslDialect::Es300)
            .expect_err("Expected circular include error");
        assert!(
            err.to_string().contains("Circular #include"),
            "Unexpected error: {err}"
        );
    }

    #[test]
    fn strips_uniform_layout_location_but_keeps_output_location() {
        let mut provider = MemoryShaderProvider::new();
        provider.insert(
            "test.frag",
            "#version 460 core\n\
             #include <flutter/runtime_effect.glsl>\n\
             layout(location = 0) out vec4 fragColor;\n\
             layout(location = 1) uniform vec2 uSize;\n\
             void main() { fragColor = vec4(FlutterFragCoord() / uSize, 0.0, 1.0); }\n",
        );

        let out = preprocess_fragment_shader(&provider, "test.frag", GlslDialect::Core330)
            .expect("Preprocess should succeed");
        assert!(out.contains("layout(location = 0) out vec4 fragColor;"));
        assert!(out.contains("uniform vec2 uSize;"));
        assert!(!out.contains("layout(location = 1)"));
        assert!(out.contains("#define noise2 rv_noise2_fn\n"));
    }

    #[test]
    fn preserves_mrt_output_locations_for_neon_street_passes() {
        let provider = FallbackShaderProvider::new(PathBuf::new());
        for dialect in [GlslDialect::Es300, GlslDialect::Core330] {
            for (shader, expected_macro) in [
                ("neon_street_arch.frag", "#define NS_PASS_ARCH"),
                ("neon_street_arch_t0.frag", "#define NS_PASS_ARCH"),
                ("neon_street_street.frag", "#define NS_PASS_PROPS"),
                ("neon_street_street_lite.frag", "#define NS_PASS_PROPS"),
                ("neon_street_props_t0.frag", "#define NS_PASS_PROPS"),
                ("neon_street_ground.frag", "#define NS_PASS_GROUND"),
            ] {
                let out = preprocess_fragment_shader(&provider, shader, dialect)
                    .unwrap_or_else(|e| panic!("preprocess {shader} ({dialect:?}): {e}"));
                assert!(
                    out.contains(expected_macro),
                    "{shader} ({dialect:?}) missing {expected_macro}"
                );
                assert!(
                    out.contains("layout(location = 0) out vec4 fragColor;"),
                    "{shader} ({dialect:?}) missing location 0 output"
                );
                assert!(
                    out.contains("layout(location = 1) out vec4 fragDepth;"),
                    "{shader} ({dialect:?}) missing MRT location 1 depth output"
                );
            }
            let out = preprocess_fragment_shader(&provider, "neon_street_ground_t0.frag", dialect)
                .unwrap_or_else(|e| {
                    panic!("preprocess neon_street_ground_t0.frag ({dialect:?}): {e}")
                });
            assert!(
                out.contains("#define NS_PASS_GROUND") && out.contains("#define RV_T0"),
                "neon_street_ground_t0.frag ({dialect:?}) missing expected T0 ground macros"
            );
            assert!(
                out.contains("layout(location = 0) out vec4 fragColor;"),
                "neon_street_ground_t0.frag ({dialect:?}) missing location 0 output"
            );
        }
    }

    #[test]
    fn embedded_fallback_preprocesses_all_twenty_shaders_for_empty_missing_and_binary_dirs() {
        let tmp_binary_dir =
            std::env::temp_dir().join(format!("visualizer_gl_iplr_test_{}", std::process::id()));
        fs::create_dir_all(&tmp_binary_dir).expect("create temp dir");
        for &shader in ALL_PRODUCTION_SHADERS {
            // Simulate a compiled Impeller IPLR binary file at the shader path.
            fs::write(tmp_binary_dir.join(shader), b"IPLR\x00\x01\x02\x03binary")
                .expect("write mock binary");
        }

        let providers = [
            FallbackShaderProvider::new(PathBuf::new()),
            FallbackShaderProvider::new("/nonexistent/rune/shader/dir"),
            FallbackShaderProvider::new(&tmp_binary_dir),
        ];

        for provider in &providers {
            for dialect in [GlslDialect::Es300, GlslDialect::Core330] {
                for &shader in ALL_PRODUCTION_SHADERS {
                    let output = preprocess_fragment_shader(provider, shader, dialect)
                        .unwrap_or_else(|e| {
                            panic!(
                                "Fallback failed for {shader} ({dialect:?}) with root {:?}: {e}",
                                provider.root()
                            )
                        });
                    assert!(
                        !output.contains("#include"),
                        "{shader} ({dialect:?}) has unresolved #include"
                    );
                    assert!(
                        output.contains("layout(location = 0) out vec4 fragColor;"),
                        "{shader} ({dialect:?}) missing fragColor output"
                    );
                }
            }
        }

        let _ = fs::remove_dir_all(&tmp_binary_dir);
    }

    #[test]
    fn shader_watch_tracks_transitive_includes_and_detects_mtime_changes() {
        let tmp_dir =
            std::env::temp_dir().join(format!("visualizer_gl_watch_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).expect("create temp dir");

        let leaf_path = tmp_dir.join("leaf.glsl");
        let mid_path = tmp_dir.join("mid.glsl");
        let entry_path = tmp_dir.join("entry.frag");

        fs::write(&leaf_path, "float helper() { return 1.0; }\n").expect("write leaf");
        fs::write(&mid_path, "#include \"leaf.glsl\"\n").expect("write mid");
        fs::write(
            &entry_path,
            "#version 460 core\n\
             #include <flutter/runtime_effect.glsl>\n\
             #include \"mid.glsl\"\n\
             layout(location = 0) out vec4 fragColor;\n\
             void main() { fragColor = vec4(helper()); }\n",
        )
        .expect("write entry");

        let provider = FallbackShaderProvider::new(&tmp_dir);
        let preprocessed =
            preprocess_fragment_shader_with_deps(&provider, "entry.frag", GlslDialect::Es300)
                .expect("preprocess with deps");
        assert_eq!(
            preprocessed.dependencies,
            vec!["entry.frag", "mid.glsl", "leaf.glsl"]
        );

        let mut watch = ShaderWatch::capture(&tmp_dir, &preprocessed.dependencies);
        assert!(
            !watch.has_changed(),
            "freshly captured watch should be clean"
        );

        // Sleep briefly to guarantee a distinct filesystem mtime across coarse timers.
        std::thread::sleep(std::time::Duration::from_millis(25));
        fs::write(&leaf_path, "float helper() { return 0.5; }\n").expect("update leaf");

        assert!(
            watch.has_changed(),
            "editing a transitive #include file must trigger ShaderWatch::has_changed"
        );

        watch.refresh();
        assert!(
            !watch.has_changed(),
            "refresh() should absorb the updated mtime"
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn preprocess_raw_glsl_es300_preserves_es300_and_converts_core330() {
        let raw = "\
#version 300 es
precision highp float;
precision mediump int;
precision highp sampler2D;

in vec3 aPos;
out vec4 fragColor;
void main() {
    fragColor = vec4(aPos, 1.0);
}
";

        let es_out = preprocess_raw_glsl_es300(raw, GlslDialect::Es300);
        assert_eq!(es_out, raw);
        assert!(es_out.starts_with("#version 300 es\n"));
        assert!(es_out.contains("precision highp float;"));

        let core_out = preprocess_raw_glsl_es300(raw, GlslDialect::Core330);
        assert!(core_out.starts_with("#version 330 core\n"));
        assert!(!core_out.contains("#version 300 es"));
        assert!(!core_out.contains("precision highp float;"));
        assert!(!core_out.contains("precision mediump int;"));
        assert!(!core_out.contains("precision highp sampler2D;"));
        assert!(core_out.contains("in vec3 aPos;"));
        assert!(core_out.contains("fragColor = vec4(aPos, 1.0);"));

        let crlf_raw = raw.replace('\n', "\r\n");
        let crlf_es = preprocess_raw_glsl_es300(&crlf_raw, GlslDialect::Es300);
        assert_eq!(crlf_es, raw);
        assert!(crlf_es.starts_with("#version 300 es\n"));
        assert!(!crlf_es.contains('\r'));

        let crlf_core = preprocess_raw_glsl_es300(&crlf_raw, GlslDialect::Core330);
        assert_eq!(crlf_core, core_out);
        assert!(crlf_core.starts_with("#version 330 core\n"));
        assert!(!crlf_core.contains('\r'));
    }

    #[test]
    fn meadow_all_files_embedded_and_non_empty() {
        let meadow_dir = workspace_shader_dir().join("meadow");
        let shaders = meadow_shader_sources();
        let pairs = shaders.all();
        assert_eq!(pairs.len(), 13);

        let mut disk_stage_files: Vec<String> = fs::read_dir(&meadow_dir)
            .unwrap_or_else(|e| panic!("Failed to read {}: {e}", meadow_dir.display()))
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let ext = path.extension()?.to_str()?;
                if ext == "vert" || ext == "frag" {
                    path.file_name()?.to_str().map(str::to_owned)
                } else {
                    None
                }
            })
            .collect();
        disk_stage_files.sort();
        assert_eq!(
            disk_stage_files.len(),
            22,
            "Expected 22 .vert/.frag files in {}",
            meadow_dir.display()
        );

        let expected_stage_map: [(&str, &str, &str); 13] = [
            ("hm", "hm.vert", "hm.frag"),
            ("ground", "ground.vert", "ground.frag"),
            ("grass", "grass.vert", "grass.frag"),
            ("tree", "tree.vert", "tree.frag"),
            ("flower", "flower.vert", "flower.frag"),
            ("blob", "blob.vert", "blob.frag"),
            ("shadow", "shadow.vert", "shadow.frag"),
            ("part", "part.vert", "part.frag"),
            ("sky", "fs.vert", "sky.frag"),
            ("bright", "fs.vert", "bright.frag"),
            ("blur", "fs.vert", "blur.frag"),
            ("rays", "fs.vert", "rays.frag"),
            ("post", "fs.vert", "post.frag"),
        ];

        for (i, ((name, vert_src, frag_src), (exp_name, vert_file, frag_file))) in
            pairs.iter().zip(expected_stage_map.iter()).enumerate()
        {
            assert_eq!(name, exp_name, "Program order mismatch at index {i}");
            assert!(!vert_src.is_empty(), "{name} vertex source is empty");
            assert!(!frag_src.is_empty(), "{name} fragment source is empty");

            let disk_vert = fs::read_to_string(meadow_dir.join(vert_file))
                .unwrap_or_else(|e| panic!("Failed to read {vert_file}: {e}"));
            let disk_frag = fs::read_to_string(meadow_dir.join(frag_file))
                .unwrap_or_else(|e| panic!("Failed to read {frag_file}: {e}"));

            assert!(
                vert_src.contains(disk_vert.trim()),
                "{name} vertex source missing content from {vert_file}"
            );
            assert!(
                frag_src.contains(disk_frag.trim()),
                "{name} fragment source missing content from {frag_file}"
            );
        }

        for file in &disk_stage_files {
            let covered = expected_stage_map
                .iter()
                .any(|(_, v, f)| v == file || f == file);
            assert!(
                covered,
                "meadow file '{file}' is not covered by any of the 13 shader pairs"
            );
        }
    }

    #[test]
    fn meadow_all_thirteen_pairs_preprocess_for_es300_and_core330() {
        let shaders = meadow_shader_sources();
        for (name, vert_raw, frag_raw) in shaders.all() {
            for (stage, raw) in [("vertex", vert_raw), ("fragment", frag_raw)] {
                let es_out = preprocess_raw_glsl_es300(raw, GlslDialect::Es300);
                assert!(
                    es_out.contains("#version 300 es"),
                    "{name} ({stage}) Es300 missing #version 300 es"
                );
                assert!(
                    es_out.starts_with("#version 300 es\n"),
                    "{name} ({stage}) Es300 must start with #version 300 es"
                );

                let core_out = preprocess_raw_glsl_es300(raw, GlslDialect::Core330);
                assert!(
                    core_out.contains("#version 330 core"),
                    "{name} ({stage}) Core330 missing #version 330 core"
                );
                assert!(
                    core_out.starts_with("#version 330 core\n"),
                    "{name} ({stage}) Core330 must start with #version 330 core"
                );
                assert!(
                    !core_out.contains("#version 300 es"),
                    "{name} ({stage}) Core330 still contains #version 300 es"
                );
                assert!(
                    !core_out
                        .lines()
                        .any(|line| line.trim().starts_with("precision highp")),
                    "{name} ({stage}) Core330 still contains a precision highp line"
                );
            }
        }
    }

    /// The words of `src` that are exactly `word` (so `uint` does not match `uintBitsToFloat`).
    fn count_word(src: &str, word: &str) -> usize {
        let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
        src.match_indices(word)
            .filter(|(at, _)| {
                let before = src[..*at].chars().next_back();
                let after = src[at + word.len()..].chars().next();
                !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
            })
            .count()
    }

    /// Counts calls of `name`: the whole identifier, then optional ASCII whitespace, then `(`.
    fn count_call(src: &str, name: &str) -> usize {
        let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
        src.match_indices(name)
            .filter(|(at, _)| {
                !src[..*at].ends_with(is_ident)
                    && src[at + name.len()..]
                        .trim_start_matches(|c: char| c.is_ascii_whitespace())
                        .starts_with('(')
            })
            .count()
    }

    #[test]
    fn count_call_sees_calls_with_a_space_before_the_bracket() {
        assert_eq!(count_call("texture (uEmoji, uv)", "texture"), 1);
        assert_eq!(count_call("textureLod (uEmoji, uv, 0.0)", "texture"), 0);
        assert_eq!(count_call("round (x)", "round"), 1);
        assert_eq!(count_call("x.round(y)", "round"), 1);
        assert_eq!(count_call("myround(x)", "round"), 0);
    }

    fn et_shader(rel: &str) -> String {
        fs::read_to_string(workspace_shader_dir().join(rel))
            .unwrap_or_else(|e| panic!("read {rel}: {e}"))
    }

    /// `src` as a compiler with `defines` set would see it: comments dropped, inactive
    /// `#ifdef` / `#ifndef` blocks removed. Only `#ifdef`, `#ifndef`, `#else`, `#endif` and
    /// `#define` are understood; `#if` and `#elif` panic, which keeps the shaders testable.
    fn active_lines(src: &str, defines: &[&str]) -> String {
        let mut set: Vec<String> = defines.iter().map(|d| d.to_string()).collect();
        // (this block is active, its parent is active, a branch was already taken)
        let mut stack: Vec<(bool, bool)> = Vec::new();
        let mut out = String::new();
        for raw in src.lines() {
            let line = raw.split("//").next().unwrap_or("");
            let t = line.trim();
            let active = stack.iter().all(|(on, _)| *on);
            if let Some(name) = t.strip_prefix("#ifdef ") {
                stack.push((set.iter().any(|d| d == name.trim()), active));
            } else if let Some(name) = t.strip_prefix("#ifndef ") {
                stack.push((!set.iter().any(|d| d == name.trim()), active));
            } else if t == "#else" {
                let top = stack.last_mut().expect("#else without #ifdef");
                top.0 = !top.0;
            } else if t == "#endif" {
                stack.pop().expect("#endif without #ifdef");
            } else if t.starts_with("#if ") || t.starts_with("#elif") {
                panic!("`{t}`: only #ifdef / #ifndef / #else / #endif are allowed");
            } else if active {
                if let Some(name) = t
                    .strip_prefix("#define ")
                    .and_then(|rest| rest.split_whitespace().next())
                {
                    set.push(name.to_string());
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        assert!(stack.is_empty(), "unbalanced #ifdef");
        out
    }

    #[test]
    fn active_lines_follows_ifdef_and_define() {
        let src = "#ifdef A\none\n#else\ntwo\n#endif\n#ifndef A\nthree\n#endif\n#define B 1\n#ifdef B\nfour\n#endif\n";
        assert_eq!(active_lines(src, &["A"]), "one\n#define B 1\nfour\n");
        assert_eq!(active_lines(src, &[]), "two\nthree\n#define B 1\nfour\n");
    }

    #[test]
    fn emoji_t0_samples_the_atlas_once() {
        let src = active_lines(&et_shader("emoji_tunnel/emoji_body.glsl"), &["RV_T0"]);
        assert_eq!(count_call(&src, "textureLod"), 1);
        for banned in ["uEmojiSdf", "etEmojiDof", "x16"] {
            assert_eq!(count_word(&src, banned), 0, "{banned} in the T0 shader");
        }
        assert_eq!(count_call(&src, "rv_srgb_to_linear"), 0);
    }

    #[test]
    fn emoji_t1_samples_atlas_and_sdf_once_each() {
        let src = active_lines(&et_shader("emoji_tunnel/emoji_body.glsl"), &["RV_T1"]);
        assert_eq!(count_call(&src, "textureLod"), 2);
        assert!(src.contains("uniform sampler2D uEmojiSdf;"));
        for banned in ["etEmojiDof", "x16"] {
            assert_eq!(count_word(&src, banned), 0, "{banned} in the T1 shader");
        }
        assert_eq!(count_call(&src, "rv_srgb_to_linear"), 0);
    }

    #[test]
    fn emoji_full_keeps_focus_at_two_taps_and_guards_the_blur() {
        let src = active_lines(&et_shader("emoji_tunnel/emoji_body.glsl"), &[]);
        assert_eq!(count_call(&src, "textureLod"), 2);
        assert_eq!(src.matches("textureLod(uEmoji,").count(), 1);
        assert_eq!(src.matches("textureLod(uEmojiSdf,").count(), 1);
        assert!(src.contains("if (vTexB.z > 0.0) {"));
        assert!(src.contains("n < 8"));
        assert!(src.contains("outer = !outer;"));
    }

    #[test]
    fn emoji_tunnel_hw_shaders_keep_the_gl_dialect() {
        for rel in [
            "emoji_tunnel/emoji.vert",
            "emoji_tunnel/emoji_body.glsl",
            "emoji_tunnel/backdrop_body.glsl",
            "emoji_tunnel/fx.vert",
            "emoji_tunnel/fx.frag",
            "emoji_tunnel/rast_common.glsl",
        ] {
            let src = active_lines(&et_shader(rel), &[]);
            let no_logic = src.replace("&&", "").replace("||", "");
            assert!(!no_logic.contains('&'), "{rel}: single &");
            assert!(!no_logic.contains('|'), "{rel}: single |");
            assert_eq!(count_word(&src, "uint"), 0, "{rel}: uint");
            assert_eq!(count_call(&src, "round"), 0, "{rel}: round()");
            assert_eq!(count_call(&src, "texture"), 0, "{rel}: texture()");
            assert_eq!(count_word(&src, "192"), 0, "{rel}: hero index literal");
            for line in src.lines().filter(|l| l.contains("sampler2D")) {
                assert!(line.trim_start().starts_with("uniform "), "{rel}: {line}");
            }
        }
        let vert = et_shader("emoji_tunnel/emoji.vert");
        assert!(vert.contains("aInstRy.w >= 1.5"));
        assert!(vert.contains("const float ET_HERO_FLAG = 2.0;"));
        assert!(vert.contains("const float ET_MAX_LOD = 3.0;"));
        let common = et_shader("emoji_tunnel/rast_common.glsl");
        for slot in [
            "#define ET_RING_Z uHead[1].w",
            "#define ET_FOCUS_ZC uHead[2].w",
            "#define ET_RING_S uHead[3].w",
        ] {
            assert!(common.contains(slot), "missing {slot}");
        }
    }

    #[test]
    fn emoji_atlas_constants_match_the_shader() {
        let vert = et_shader("emoji_tunnel/emoji.vert");
        use crate::scenes::emoji_tunnel::EMOJI_ATLAS_MAX_LOD;
        assert!(vert.contains(&format!(
            "const float ET_MAX_LOD = {EMOJI_ATLAS_MAX_LOD}.0;"
        )));
    }

    #[test]
    fn backdrop_wall_pulse_is_uniform_gated_and_tiered() {
        let src = et_shader("emoji_tunnel/backdrop_body.glsl");
        assert!(src.contains("if (ringE > 0.004) {"));
        let t0 = active_lines(&src, &["RV_LITE", "RV_T0"]);
        assert!(t0.contains("0.5 * rvLiteNoise(wispP)"));
        assert!(!t0.contains("rvLiteFbm(wispP"));
        for defines in [&["RV_LITE"][..], &[][..]] {
            assert!(active_lines(&src, defines).contains("rvLiteFbm(wispP, 2)"));
        }
        let live = active_lines(&src, &[]);
        for line in live
            .lines()
            .filter(|l| !l.trim_start().starts_with("uniform "))
        {
            assert!(
                !line.contains("uBeat"),
                "the wall pulse reads no beat: {line}"
            );
        }
        assert!(!live.contains("rvReadInput(0"));
        assert!(!live.contains("rvReadInput(2"));
    }

    #[test]
    fn fx_light_branch_is_unchanged() {
        let src = et_shader("emoji_tunnel/fx.frag");
        let light = "float d = sqrt(r2);\n    float core = 1.0 - smoothstep(0.14, 0.22, d);\n    float glow = exp(-r2 * 9.0);\n    col = vTintScale * (core * LIGHT_CORE + glow * LIGHT_GLOW);";
        assert!(src.contains(light));
    }
}
