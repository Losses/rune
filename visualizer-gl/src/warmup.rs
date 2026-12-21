//! Foreground shader warmup plan, weighted EMA compile progress/ETA estimator,
//! and driver-environment warmup manifest verification.
//!
//! Each warmup step renders a valid minimal-resolution (`32x32`) synthetic
//! [`FrameSnapshot`] through the real scene pipeline so FBO formats, VAO
//! layouts, transform-feedback varyings, and post-draw `ProgramBinaryState`
//! refreshes all execute identically to live playback.

use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use visualizer::{DeviceTier, FrameSnapshot, TransitionUniforms};

use crate::glsl::{GlslDialect, embedded_shader_source};
use crate::renderer::TierRenderProfile;
use crate::scenes::ActiveScene;

/// Minimal offscreen resolution used for foreground warmup steps.
pub const WARMUP_RENDER_SIZE: u32 = 32;

/// Schema version written into `warmup_manifest.json`.
pub const WARMUP_CACHE_VERSION: u32 = 2;

/// Filename of the warmup manifest inside `cache_dir`.
pub const WARMUP_MANIFEST_FILENAME: &str = "warmup_manifest.json";

/// Steps finishing faster than this threshold (in milliseconds) are treated as
/// driver/disk binary cache hits and excluded from online speed calibration `k`.
pub const CACHE_HIT_THRESHOLD_MS: f64 = 5.0;

/// Exponential moving average smoothing factor (`alpha`) for online speed
/// calibration `k` (milliseconds per unit weight).
pub const EMA_ALPHA: f64 = 0.35;

static MANIFEST_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Target shader-compiler backend profile used to select static compile weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WarmupBackend {
    /// Embedded / mobile / desktop Mesa GLES or OpenGL drivers.
    MesaGles,
    /// Windows ANGLE D3D11 / FXC backend.
    AngleD3d11,
}

impl WarmupBackend {
    /// Infer the weight profile from GL driver identity strings.
    pub fn detect(gl_vendor: &str, gl_renderer: &str, gl_version: &str) -> Self {
        let combined = format!("{gl_vendor} {gl_renderer} {gl_version}").to_ascii_lowercase();
        if combined.contains("angle")
            || combined.contains("direct3d11")
            || combined.contains("d3d11")
        {
            Self::AngleD3d11
        } else {
            Self::MesaGles
        }
    }
}

/// Static default relative compile weights for Mesa / GLES drivers.
const MESA_GLES_WEIGHTS: &[(&str, f64)] = &[
    ("paperclip.frag", 2.0),
    ("composite.frag", 3.5),
    ("bloom_pass.frag", 1.5),
    ("bloom_up.frag", 1.5),
    ("emoji_tunnel/badge.frag", 2.0),
    ("emoji_tunnel/flake.frag", 1.5),
    ("emoji_tunnel/backdrop.frag", 2.5),
    ("emoji_tunnel/backdrop_lite.frag", 2.2),
    ("emoji_tunnel/backdrop_t0.frag", 2.0),
    ("emoji_tunnel/emoji.frag", 2.8),
    ("emoji_tunnel/emoji_t1.frag", 2.2),
    ("emoji_tunnel/emoji_t0.frag", 1.8),
    ("emoji_tunnel/fx.frag", 1.2),
    ("emoji_tunnel/resolve.frag", 1.5),
    ("emoji_tunnel/resolve_lite.frag", 1.2),
    ("bellamy_backdrop.frag", 2.5),
    ("bellamy.frag", 4.0),
    ("armillary/planet.frag", 2.0),
    ("armillary/sky.frag", 2.0),
    ("armillary/ring_line.frag", 2.5),
    ("armillary/ring_line_lite.frag", 2.0),
    ("armillary/mark.frag", 1.5),
    ("armillary/shape.frag", 3.0),
    ("armillary/shape_lite.frag", 2.0),
    ("armillary/ascii_planet.frag", 2.5),
    ("armillary/resolve.frag", 2.0),
    ("armillary/resolve_lite.frag", 1.5),
    ("crt_wall/screen.frag", 4.5),
    ("crt_wall/screen_lite.frag", 3.0),
    ("crt_wall/screen_t0.frag", 2.2),
    ("crt_wall/front.frag", 3.5),
    ("crt_wall/front_lite.frag", 2.5),
    ("crt_wall/front_t0.frag", 1.8),
    ("crt_wall/sides.frag", 2.5),
    ("crt_wall/sides_lite.frag", 2.0),
    ("crt_wall/sides_t0.frag", 1.5),
    ("crt_wall/back.frag", 2.0),
    ("crt_wall/back_t0.frag", 1.5),
    ("crt_wall/scope_decay.frag", 1.5),
    ("crt_wall_scope.frag", 3.0),
    ("growth/shadow.frag", 1.5),
    ("growth/plate.frag", 5.0),
    ("growth/plate_lite.frag", 3.5),
    ("growth/plate_t0.frag", 3.0),
    ("growth/rod.frag", 2.0),
    ("growth/rod_lite.frag", 1.5),
    ("growth/rod_t0.frag", 1.2),
    ("growth/sky.frag", 3.0),
    ("growth/sky_lite.frag", 2.2),
    ("growth/sky_t0.frag", 1.8),
    ("growth_dof.frag", 3.5),
    ("torii_sea/torii.frag", 5.5),
    ("torii_sea/torii_lite.frag", 3.8),
    ("torii_sea/lantern.frag", 2.5),
    ("torii_sea/sky.frag", 2.5),
    ("torii_sea/sea.frag", 6.5),
    ("torii_sea/sea_lite.frag", 4.0),
    ("torii_sea/spirit_ribbon.frag", 2.5),
    ("torii_sea/spirit_flake.frag", 2.0),
    ("meadow/hm", 2.5),
    ("meadow/sky", 3.5),
    ("meadow/ground", 5.5),
    ("meadow/tree", 5.0),
    ("meadow/tree_fade", 3.5),
    ("meadow/grass", 5.5),
    ("meadow/flower", 3.5),
    ("meadow/part", 2.5),
    ("meadow/rays", 3.0),
    ("meadow/post", 3.0),
    ("neon_street/facade_shop_lower.frag", 3.5),
    ("neon_street/facade_shop_fascia.frag", 5.5),
    ("neon_street/facade_upper.frag", 3.5),
    ("neon_street/wall_sign.frag", 5.5),
    ("neon_street/wall_sign_alpha.frag", 5.0),
    ("neon_street/city_quad.frag", 4.0),
    ("neon_street/billboard.frag", 4.5),
    ("neon_street/sign.frag", 5.5),
    ("neon_street/prop.frag", 6.0),
    ("neon_street/cutout.frag", 5.0),
    ("neon_street/ground_sky.frag", 6.5),
    ("neon_street/string.frag", 2.5),
    ("neon_street/wire.frag", 2.0),
    ("neon_street_compose.frag", 4.0),
    ("neon_street_grade.frag", 3.0),
];

/// Static default relative compile weights for Windows ANGLE / D3D11 / FXC.
const ANGLE_D3D11_WEIGHTS: &[(&str, f64)] = &[
    ("paperclip.frag", 2.5),
    ("composite.frag", 5.0),
    ("bloom_pass.frag", 1.8),
    ("bloom_up.frag", 1.8),
    ("emoji_tunnel/badge.frag", 2.6),
    ("emoji_tunnel/flake.frag", 1.8),
    ("emoji_tunnel/backdrop.frag", 3.2),
    ("emoji_tunnel/backdrop_lite.frag", 2.8),
    ("emoji_tunnel/backdrop_t0.frag", 2.4),
    ("emoji_tunnel/emoji.frag", 3.6),
    ("emoji_tunnel/emoji_t1.frag", 2.8),
    ("emoji_tunnel/emoji_t0.frag", 2.2),
    ("emoji_tunnel/fx.frag", 1.5),
    ("emoji_tunnel/resolve.frag", 2.0),
    ("emoji_tunnel/resolve_lite.frag", 1.5),
    ("bellamy_backdrop.frag", 3.0),
    ("bellamy.frag", 5.5),
    ("armillary/planet.frag", 2.5),
    ("armillary/sky.frag", 2.5),
    ("armillary/ring_line.frag", 3.2),
    ("armillary/ring_line_lite.frag", 2.4),
    ("armillary/mark.frag", 1.8),
    ("armillary/shape.frag", 4.0),
    ("armillary/shape_lite.frag", 2.8),
    ("armillary/ascii_planet.frag", 3.5),
    ("armillary/resolve.frag", 2.5),
    ("armillary/resolve_lite.frag", 1.8),
    ("crt_wall/screen.frag", 7.0),
    ("crt_wall/screen_lite.frag", 4.5),
    ("crt_wall/screen_t0.frag", 3.0),
    ("crt_wall/front.frag", 5.0),
    ("crt_wall/front_lite.frag", 3.5),
    ("crt_wall/front_t0.frag", 2.4),
    ("crt_wall/sides.frag", 3.2),
    ("crt_wall/sides_lite.frag", 2.4),
    ("crt_wall/sides_t0.frag", 1.8),
    ("crt_wall/back.frag", 2.5),
    ("crt_wall/back_t0.frag", 1.8),
    ("crt_wall/scope_decay.frag", 1.8),
    ("crt_wall_scope.frag", 4.0),
    ("growth/shadow.frag", 1.8),
    ("growth/plate.frag", 8.0),
    ("growth/plate_lite.frag", 5.0),
    ("growth/plate_t0.frag", 4.2),
    ("growth/rod.frag", 2.5),
    ("growth/rod_lite.frag", 1.8),
    ("growth/rod_t0.frag", 1.5),
    ("growth/sky.frag", 4.5),
    ("growth/sky_lite.frag", 3.0),
    ("growth/sky_t0.frag", 2.5),
    ("growth_dof.frag", 5.0),
    ("torii_sea/torii.frag", 8.5),
    ("torii_sea/torii_lite.frag", 5.5),
    ("torii_sea/lantern.frag", 3.2),
    ("torii_sea/sky.frag", 3.2),
    ("torii_sea/sea.frag", 10.0),
    ("torii_sea/sea_lite.frag", 6.0),
    ("torii_sea/spirit_ribbon.frag", 3.0),
    ("torii_sea/spirit_flake.frag", 2.4),
    ("meadow/hm", 3.2),
    ("meadow/sky", 4.5),
    ("meadow/ground", 8.0),
    ("meadow/tree", 7.5),
    ("meadow/tree_fade", 5.0),
    ("meadow/grass", 8.5),
    ("meadow/flower", 5.0),
    ("meadow/part", 3.2),
    ("meadow/rays", 4.5),
    ("meadow/post", 4.0),
    ("neon_street/facade_shop_lower.frag", 6.0),
    ("neon_street/facade_shop_fascia.frag", 9.5),
    ("neon_street/facade_upper.frag", 5.5),
    ("neon_street/wall_sign.frag", 9.0),
    ("neon_street/wall_sign_alpha.frag", 8.0),
    ("neon_street/city_quad.frag", 5.5),
    ("neon_street/billboard.frag", 6.5),
    ("neon_street/sign.frag", 8.5),
    ("neon_street/prop.frag", 9.0),
    ("neon_street/cutout.frag", 7.5),
    ("neon_street/ground_sky.frag", 10.5),
    ("neon_street/string.frag", 3.5),
    ("neon_street/wire.frag", 2.5),
    ("neon_street_compose.frag", 6.0),
    ("neon_street_grade.frag", 4.0),
];

fn count_word_occurrences(line: &str, word: &str) -> usize {
    let bytes = line.as_bytes();
    let word_bytes = word.as_bytes();
    if word_bytes.is_empty() || bytes.len() < word_bytes.len() {
        return 0;
    }
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut count = 0_usize;
    let mut idx = 0_usize;
    while let Some(pos) = line[idx..].find(word) {
        let abs = idx + pos;
        let before_ok = abs == 0 || !is_ident(bytes[abs - 1]);
        let after_idx = abs + word_bytes.len();
        let after_ok = after_idx >= bytes.len() || !is_ident(bytes[after_idx]);
        if before_ok && after_ok {
            count += 1;
        }
        idx = abs + word_bytes.len();
    }
    count
}

/// Heuristic compile-cost weight estimator for any unlisted GLSL shader based
/// on non-empty line count plus loop (`for`) and texture (`texelFetch`/`texture`)
/// operation weighting.
pub fn estimate_heuristic_weight(source: &str) -> f64 {
    let mut non_empty_lines = 0_usize;
    let mut loop_count = 0_usize;
    let mut texture_ops = 0_usize;

    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        non_empty_lines += 1;
        loop_count += count_word_occurrences(line, "for");
        texture_ops += count_word_occurrences(line, "texelFetch");
        texture_ops += count_word_occurrences(line, "texture");
        texture_ops += count_word_occurrences(line, "textureLod");
        texture_ops += count_word_occurrences(line, "texture2D");
    }

    let raw =
        (non_empty_lines as f64) * 0.12 + (loop_count as f64) * 4.5 + (texture_ops as f64) * 1.8;
    raw.max(1.0)
}

/// Resolve the relative compile weight for `shader_key` on `backend`, falling
/// back to [`estimate_heuristic_weight`] when the shader is not in the static
/// weight table.
pub fn weight_for_shader(
    backend: WarmupBackend,
    shader_key: &str,
    fallback_source: Option<&str>,
) -> f64 {
    let table = match backend {
        WarmupBackend::MesaGles => MESA_GLES_WEIGHTS,
        WarmupBackend::AngleD3d11 => ANGLE_D3D11_WEIGHTS,
    };
    if let Some((_, w)) = table.iter().find(|(k, _)| *k == shader_key) {
        return *w;
    }
    if let Some(src) = fallback_source.or_else(|| embedded_shader_source(shader_key)) {
        return estimate_heuristic_weight(src);
    }
    3.0
}

/// Single step in a foreground shader warmup plan.
#[derive(Clone, Debug)]
pub struct WarmupStep {
    pub id: String,
    pub scene: ActiveScene,
    pub snapshot: FrameSnapshot,
    pub expected_shaders: Vec<&'static str>,
}

impl WarmupStep {
    /// Total static/heuristic weight of all shaders associated with this step.
    pub fn weight(&self, backend: WarmupBackend) -> f64 {
        let sum: f64 = self
            .expected_shaders
            .iter()
            .map(|s| weight_for_shader(backend, s, None))
            .sum();
        sum.max(1.0)
    }
}

/// Build a deterministic full-coverage foreground warmup plan for `tier`.
///
/// Covers all 9 GPU scenes ordered small/medium first so online speed
/// calibration `k` converges before the heaviest multi-pass scenes.
pub fn build_warmup_plan(tier: DeviceTier) -> Vec<WarmupStep> {
    let is_t0 = matches!(tier, DeviceTier::T0);
    let is_hdr = matches!(tier, DeviceTier::T2 | DeviceTier::T3);
    let lite = matches!(tier, DeviceTier::T0 | DeviceTier::T1);

    let mut steps = Vec::with_capacity(11);

    // 1. Paperclip (+ fade transition on step 1 so `composite.frag` is warmed
    // on T0/T1, and bloom > 0.01 on T2/T3 so `bloom_pass.frag`/`bloom_up.frag`
    // are warmed immediately).
    {
        let mut snap = base_snapshot("Paperclip", tier, 1.5);
        snap.transition = Some(TransitionUniforms {
            kind: 0, // KIND_FADE
            progress: 0.5,
            seed: 42,
            color: [0.0, 0.0, 0.0, 1.0],
            cutin: [0.0; 4],
            extra: [0.0; 4],
        });
        let mut shaders = vec!["paperclip.frag", "composite.frag"];
        if is_hdr {
            shaders.push("bloom_pass.frag");
            shaders.push("bloom_up.frag");
        }
        steps.push(WarmupStep {
            id: "paperclip".to_string(),
            scene: ActiveScene::Paperclip,
            snapshot: snap,
            expected_shaders: shaders,
        });
    }

    // 2. Emoji Tunnel (valid state len >= 3992 with visible badge, flake, emoji, spark, light)
    {
        let snap = build_emoji_tunnel_snapshot(tier);
        let (backdrop_frag, emoji_frag, resolve_frag) = match tier {
            DeviceTier::T0 => (
                "emoji_tunnel/backdrop_t0.frag",
                "emoji_tunnel/emoji_t0.frag",
                "emoji_tunnel/resolve_lite.frag",
            ),
            DeviceTier::T1 => (
                "emoji_tunnel/backdrop_lite.frag",
                "emoji_tunnel/emoji_t1.frag",
                "emoji_tunnel/resolve_lite.frag",
            ),
            DeviceTier::T2 | DeviceTier::T3 => (
                "emoji_tunnel/backdrop.frag",
                "emoji_tunnel/emoji.frag",
                "emoji_tunnel/resolve.frag",
            ),
        };
        steps.push(WarmupStep {
            id: "emoji_tunnel".to_string(),
            scene: ActiveScene::EmojiTunnel,
            snapshot: snap,
            expected_shaders: vec![
                "emoji_tunnel/badge.frag",
                "emoji_tunnel/flake.frag",
                backdrop_frag,
                emoji_frag,
                "emoji_tunnel/fx.frag",
                resolve_frag,
            ],
        });
    }

    // 3. Bellamy
    {
        let snap = base_snapshot("Bellamy", tier, 2.5);
        steps.push(WarmupStep {
            id: "bellamy".to_string(),
            scene: ActiveScene::Bellamy,
            snapshot: snap,
            expected_shaders: vec!["bellamy_backdrop.frag", "bellamy.frag"],
        });
    }

    // 4. Armillary (valid state len >= 2848 with visible shapes, marks, rings)
    {
        let snap = build_armillary_snapshot(tier);
        let shaders = if lite {
            vec![
                "armillary/planet.frag",
                "armillary/sky.frag",
                "armillary/ring_line_lite.frag",
                "armillary/mark.frag",
                "armillary/shape_lite.frag",
                "armillary/ascii_planet.frag",
                "armillary/resolve_lite.frag",
            ]
        } else {
            vec![
                "armillary/planet.frag",
                "armillary/sky.frag",
                "armillary/ring_line.frag",
                "armillary/mark.frag",
                "armillary/shape.frag",
                "armillary/ascii_planet.frag",
                "armillary/resolve.frag",
            ]
        };
        steps.push(WarmupStep {
            id: "armillary".to_string(),
            scene: ActiveScene::Armillary,
            snapshot: snap,
            expected_shaders: shaders,
        });
    }

    // 5. CRT Wall
    {
        let snap = build_crt_wall_snapshot(tier);
        let shaders = match tier {
            DeviceTier::T0 => vec![
                "crt_wall/screen_t0.frag",
                "crt_wall/front_t0.frag",
                "crt_wall/sides_t0.frag",
                "crt_wall/back_t0.frag",
                "crt_wall/scope_decay.frag",
                "crt_wall_scope.frag",
            ],
            DeviceTier::T1 => vec![
                "crt_wall/screen_lite.frag",
                "crt_wall/front_lite.frag",
                "crt_wall/sides_lite.frag",
                "crt_wall/back.frag",
                "crt_wall/scope_decay.frag",
                "crt_wall_scope.frag",
            ],
            DeviceTier::T2 | DeviceTier::T3 => vec![
                "crt_wall/screen.frag",
                "crt_wall/front.frag",
                "crt_wall/sides.frag",
                "crt_wall/back.frag",
                "crt_wall/scope_decay.frag",
                "crt_wall_scope.frag",
            ],
        };
        steps.push(WarmupStep {
            id: "crt_wall".to_string(),
            scene: ActiveScene::CrtWall,
            snapshot: snap,
            expected_shaders: shaders,
        });
    }

    // 6. Growth (params[21] > 0.0 for shadow, params[27] > 0.01 for rod)
    {
        let snap = build_growth_snapshot(tier);
        let shaders = if is_t0 {
            vec![
                "growth/shadow.frag",
                "growth/plate_t0.frag",
                "growth/rod_t0.frag",
                "growth/sky_t0.frag",
            ]
        } else if lite {
            vec![
                "growth/shadow.frag",
                "growth/plate_lite.frag",
                "growth/rod_lite.frag",
                "growth/sky_lite.frag",
            ]
        } else {
            vec![
                "growth/shadow.frag",
                "growth/plate.frag",
                "growth/rod.frag",
                "growth/sky.frag",
                "growth_dof.frag",
            ]
        };
        steps.push(WarmupStep {
            id: "growth".to_string(),
            scene: ActiveScene::Growth,
            snapshot: snap,
            expected_shaders: shaders,
        });
    }

    // 7. Torii Sea (T0: marks; T1-T3: marks + faceted, with waterline geometry
    // and active spirits)
    {
        let snap_marks = build_torii_sea_snapshot(tier, false);
        let shaders_marks = if lite {
            vec![
                "torii_sea/torii_lite.frag",
                "torii_sea/lantern.frag",
                "torii_sea/sky.frag",
                "torii_sea/sea_lite.frag",
                "torii_sea/spirit_ribbon.frag",
                "torii_sea/spirit_flake.frag",
            ]
        } else {
            vec![
                "torii_sea/torii.frag",
                "torii_sea/lantern.frag",
                "torii_sea/sky.frag",
                "torii_sea/sea.frag",
                "torii_sea/spirit_ribbon.frag",
                "torii_sea/spirit_flake.frag",
            ]
        };
        steps.push(WarmupStep {
            id: "torii_sea:marks".to_string(),
            scene: ActiveScene::ToriiSea,
            snapshot: snap_marks,
            expected_shaders: shaders_marks,
        });

        if !is_t0 {
            let snap_faceted = build_torii_sea_snapshot(tier, true);
            let shaders_faceted = if lite {
                vec!["torii_sea/torii_lite.frag", "torii_sea/sea_lite.frag"]
            } else {
                vec!["torii_sea/torii.frag", "torii_sea/sea.frag"]
            };
            steps.push(WarmupStep {
                id: "torii_sea:faceted".to_string(),
                scene: ActiveScene::ToriiSea,
                snapshot: snap_faceted,
                expected_shaders: shaders_faceted,
            });
        }
    }

    // 8. Meadow (valid state len >= 963, rays enabled, part_count >= 1; plus
    // 2nd step on T1-T3 with camera/chunk offset to exercise `PROG_TREE_FADE`)
    {
        let snap_base = build_meadow_snapshot(tier, false);
        steps.push(WarmupStep {
            id: "meadow:base".to_string(),
            scene: ActiveScene::Meadow,
            snapshot: snap_base,
            expected_shaders: vec![
                "meadow/hm",
                "meadow/sky",
                "meadow/ground",
                "meadow/tree",
                "meadow/grass",
                "meadow/flower",
                "meadow/part",
                "meadow/rays",
                "meadow/post",
            ],
        });

        if !is_t0 {
            let snap_fade = build_meadow_snapshot(tier, true);
            steps.push(WarmupStep {
                id: "meadow:tree_fade".to_string(),
                scene: ActiveScene::Meadow,
                snapshot: snap_fade,
                expected_shaders: vec!["meadow/tree_fade"],
            });
        }
    }

    // 9. Neon Street (on T1-T3 ensure `u_frame[45] > 0.0` (`inkP`) so
    // `neon_street_compose.frag` is warmed, with non-empty visible batches)
    {
        let snap = build_neon_street_snapshot(tier);
        let mut shaders = vec![
            "neon_street/facade_shop_lower.frag",
            "neon_street/facade_shop_fascia.frag",
            "neon_street/facade_upper.frag",
            "neon_street/city_quad.frag",
            "neon_street/billboard.frag",
            "neon_street/sign.frag",
            "neon_street/prop.frag",
            "neon_street/cutout.frag",
            "neon_street/ground_sky.frag",
            "neon_street/string.frag",
            "neon_street_grade.frag",
        ];
        if !is_t0 {
            shaders.push("neon_street/wall_sign.frag");
            shaders.push("neon_street/wall_sign_alpha.frag");
            shaders.push("neon_street/wire.frag");
            shaders.push("neon_street_compose.frag");
        }
        steps.push(WarmupStep {
            id: "neon_street".to_string(),
            scene: ActiveScene::NeonStreet,
            snapshot: snap,
            expected_shaders: shaders,
        });
    }

    steps
}

fn base_snapshot(scene_name: &str, tier: DeviceTier, time: f32) -> FrameSnapshot {
    let profile = TierRenderProfile::from_tier(tier);
    let mut snap = FrameSnapshot::cover_wall();
    snap.is_cover_wall = false;
    snap.scene_name = scene_name.to_string();
    snap.time = time;
    snap.dt = 1.0 / 60.0;
    snap.song_time = 12.5 + time;
    snap.seed = 0x1357_9BDF;
    snap.song_seed = 0x2468_ACE0;
    snap.frame_index = 120;
    snap.first_frame = false;
    snap.covers_count = 8;
    snap.quality = profile.frame_quality;
    snap.tier = tier;
    snap.accent = [0.32, 0.68, 0.95];
    snap.has_accent = true;
    snap.music.energy = 0.65;
    snap.music.bass = 0.55;
    snap.music.mids = 0.45;
    snap.music.treble = 0.40;
    snap.music.pulse = 0.60;
    snap.music.beat = 8.0;
    snap.music.tempo = 124.0;
    snap.music.hit = 0.50;
    snap.music_floats = vec![0.4; 32];
    snap.inputs = vec![0.5; 32];
    snap.params = vec![0.5; 128];
    snap.shot = vec![0.0; 16];
    snap.look = vec![0.5; 8];
    snap.post = vec![0.0; 24];
    snap.post[0] = 1.0; // exposure
    snap.post[1] = if profile.enable_hdr { 0.45 } else { 0.0 }; // bloom (> 0.01 on T2/T3)
    snap.post[2] = 0.60; // bloom threshold
    snap.post[4] = 0.10; // chromatic
    snap.post[5] = 0.20; // vignette
    snap.post[6] = 0.05; // grain
    snap.post[7] = 1.0; // contrast
    snap.post[8] = 1.0; // saturation
    snap.spectrum = vec![0.45; 64];
    snap.waveform = vec![0.1; 64];
    snap
}

fn build_emoji_tunnel_snapshot(tier: DeviceTier) -> FrameSnapshot {
    let mut snap = base_snapshot("Emoji Tunnel", tier, 2.0);
    let mut st = vec![0.0_f32; 3992];

    // Header: (phase, turn, colour, focal)
    st[0] = 2.0;
    st[1] = 0.25;
    st[2] = 0.5;
    st[3] = 1.4;
    // cam_pos = (0, 0, 0), cam_fwd = (0, 0, 1), cam_right = (1, 0, 0), cam_up = (0, 1, 0)
    st[10] = 1.0;
    st[12] = 1.0;
    st[17] = 1.0;
    // Spare camera lanes: wall pulse front z (7), burst focus depth (11) and signed pulse
    // strength (15), so the pulse branch and the depth-of-field focus run during warmup.
    st[7] = 30.0;
    st[11] = 10.0;
    st[15] = 0.6;

    // Palette & ramp defaults so shading is finite and non-black.
    for k in 0..28 {
        let base = 20 + k * 4;
        st[base] = 0.6;
        st[base + 1] = 0.5;
        st[base + 2] = 0.4;
    }

    // Place 5 visible items in front of camera (badge, flake, emoji, spark, light)
    // so every hardware rasterization pass compiles and draws during warmup.
    let items: [(usize, f32, f32, f32, f32, f32); 5] = [
        (0, -1.0, 0.0, 8.0, 0.5, 6.0),   // BADGE (kind 0, shape 6)
        (1, 1.0, 0.0, 9.0, 0.5, 10.0),   // CUBE/FLAKE (kind 1)
        (2, 0.0, 0.5, 10.0, 0.8, 30.0),  // EMOJI (kind 3)
        (3, -0.5, -0.5, 7.0, 0.4, 20.0), // SPARK (kind 2)
        (4, 0.5, -0.5, 7.5, 0.5, 40.0),  // LIGHT (kind 4)
    ];
    for (idx, x, y, z, sz, kind_shape) in items {
        let p = 132 + idx * 4;
        st[p] = x;
        st[p + 1] = y;
        st[p + 2] = z;
        st[p + 3] = sz;

        let rx = 904 + idx * 4;
        st[rx] = 1.0;
        st[rx + 3] = kind_shape;

        let ry = 1676 + idx * 4;
        st[ry + 1] = 1.0;
        st[ry + 3] = 1.0;

        let rz = 2448 + idx * 4;
        st[rz + 2] = 1.0;
        st[rz + 3] = 1.0;

        let sc = 3220 + idx * 4;
        st[sc] = x / z * 1.4;
        st[sc + 1] = y / z * 1.4;
        st[sc + 2] = 0.25;
        st[sc + 3] = z;
    }

    snap.state = st;
    snap
}

fn build_armillary_snapshot(tier: DeviceTier) -> FrameSnapshot {
    let mut snap = base_snapshot("Armillary", tier, 3.0);
    let mut st = vec![0.0_f32; 2848];

    // Camera at (0, 0, 6) looking at origin along -Z with focal length 1.2.
    st[0] = 0.0;
    st[1] = 0.0;
    st[2] = 6.0;
    st[3] = 1.2; // focal
    // cam_right = (1, 0, 0), cam_up = (0, 1, 0), cam_fwd = (0, 0, -1)
    st[4] = 1.0;
    st[8] = 0.0;
    st[9] = 1.0;
    st[14] = -1.0;

    // 5 active rings (stride 16 starting around offset 16) with non-zero radii.
    for ring_i in 0..5 {
        let base = 16 + ring_i * 16;
        let r = 1.4 + ring_i as f32 * 0.35;
        st[base] = 1.0; // rx.x
        st[base + 3] = r; // radius
        st[base + 5] = 1.0; // ry.y
        st[base + 7] = 0.25; // amp
        st[base + 10] = 1.0; // rz.z
        st[base + 11] = 1.0; // active weight
        st[base + 12] = 0.8; // color r
        st[base + 13] = 0.7; // color g
        st[base + 14] = 0.95; // color b
        st[base + 15] = 24.0; // mark count
    }

    // Shape hit count and 4 visible floating polygon shapes.
    st[156] = 4.0;
    for j in 0..4 {
        let h_off = 160 + j * 4;
        st[h_off] = -0.2 + j as f32 * 0.13; // sx
        st[h_off + 1] = -0.1 + j as f32 * 0.07; // sy
        st[h_off + 2] = 0.08; // screen radius
        st[h_off + 3] = j as f32; // shape index

        let p_off = 544 + j * 4;
        st[p_off] = -0.8 + j as f32 * 0.5;
        st[p_off + 1] = 0.2;
        st[p_off + 2] = 1.5;
        st[p_off + 3] = 0.25; // size

        let n_off = 928 + j * 4;
        st[n_off + 2] = 1.0; // normal z
        st[n_off + 3] = 6.0; // sides

        let u_off = 1312 + j * 4;
        st[u_off] = 1.0; // u_axis x

        let lit_off = 1696 + j * 4;
        st[lit_off + 1] = 0.9; // lit

        let depth_off = 2080 + j * 4;
        st[depth_off + 3] = 4.5; // s_depth > 0.1

        let tint_off = 2464 + j * 4;
        st[tint_off] = 0.9;
        st[tint_off + 1] = 0.75;
        st[tint_off + 2] = 0.5;
    }

    snap.state = st;
    snap
}

fn build_crt_wall_snapshot(tier: DeviceTier) -> FrameSnapshot {
    let mut snap = base_snapshot("CRT Wall", tier, 3.5);
    snap.wants_covers = true;
    // Provide non-empty state buffer for cabinet/scope layouts.
    let mut st = vec![0.0_f32; 512];
    st[0] = 0.0;
    st[1] = 0.0;
    st[2] = 4.0;
    st[3] = 1.0;
    snap.state = st;
    snap
}

fn build_growth_snapshot(tier: DeviceTier) -> FrameSnapshot {
    let mut snap = base_snapshot("Growth", tier, 4.0);
    // Ensure shadow map (`params[21] > 0.0`) and central rod (`params[27] > 0.01`).
    snap.params[21] = 0.85;
    snap.params[27] = 0.25;
    let mut st = vec![0.0_f32; 256];
    // Non-zero camera & active square parameters so plates are emitted.
    st[0] = 12.0; // cam x
    st[1] = 10.0; // cam y
    st[2] = 18.0; // cam z
    st[4] = 0.0; // look x
    st[5] = 6.0; // look y
    st[6] = 0.0; // look z
    st[8] = 1.2; // focal
    st[16] = 12.0; // height / settled progress
    snap.state = st;
    snap
}

fn build_torii_sea_snapshot(tier: DeviceTier, faceted: bool) -> FrameSnapshot {
    let mut snap = base_snapshot("Torii Sea", tier, if faceted { 5.0 } else { 4.5 });
    // `params[70]`: 0.0 => marks mode, 1.0 => faceted mode (on T1-T3).
    snap.params[70] = if faceted { 1.0 } else { 0.0 };
    snap.params[3] = 0.5; // swell
    snap.params[4] = 0.4; // rough
    snap.params[26] = 0.8; // spirit brightness
    snap.params[47] = 0.6; // lantern glow
    snap.params[68] = 0.5; // gate scale

    // Full state length covers STATE_TORII_C_OFF (8132) + MAX_TORII (384) * 4 = 9668.
    let mut st = vec![0.0_f32; 9668];
    // Camera at (0, 3.0, 0) looking along +Z.
    st[0] = 0.0;
    st[1] = 3.0;
    st[2] = 0.0;
    st[3] = 1.2;
    st[4] = 1.0; // right.x
    st[9] = 1.0; // up.y
    st[14] = 1.0; // fwd.z

    // Active spirit 0 header (`STATE_SPIRIT_OFF = 20`) + ribbon points (`STATE_RIBBON_OFF = 260`)
    // and flakes (`STATE_FLAKE_OFF = 3460`).
    st[20] = 1.0; // spirit 0 live
    st[21] = 1.0;
    st[22] = 1.0;
    st[23] = 1.0;
    for pt in 0..8 {
        let r_off = 260 + pt * 4;
        st[r_off] = -1.0 + pt as f32 * 0.3;
        st[r_off + 1] = 3.5 + (pt as f32 * 0.4).sin() * 0.4;
        st[r_off + 2] = 10.0 + pt as f32 * 1.2;
        st[r_off + 3] = 1.0; // present

        let rn_off = 1860 + pt * 4;
        st[rn_off + 1] = 1.0;
        st[rn_off + 3] = 1.0;

        let f_off = 3460 + pt * 4;
        st[f_off] = -0.8 + pt as f32 * 0.25;
        st[f_off + 1] = 3.2;
        st[f_off + 2] = 11.0 + pt as f32 * 0.8;
        st[f_off + 3] = 1.0;

        let fn_off = 4260 + pt * 4;
        st[fn_off + 2] = -1.0;
        st[fn_off + 3] = 0.5;
    }

    // Waterline-intersecting torii gate at z = 14.0 (`base = -1.0` below sea level,
    // `size = 6.0` extending well above waterline).
    let a0 = 5060;
    st[a0] = 0.0; // x
    st[a0 + 1] = -1.0; // base (intersects waterline y = 0)
    st[a0 + 2] = 14.0; // z in front of camera
    st[a0 + 3] = 6.0; // size
    let b0 = 6596;
    st[b0] = 1.0; // alive / kind
    st[b0 + 1] = 0.0; // yaw
    st[b0 + 2] = 0.0; // lean
    st[b0 + 3] = 1.0; // lantern enabled
    let c0 = 8132;
    st[c0] = 1.0;
    st[c0 + 1] = 1.0;

    snap.state = st;
    snap
}

fn build_meadow_snapshot(tier: DeviceTier, fade_step: bool) -> FrameSnapshot {
    let mut snap = base_snapshot("Meadow", tier, if fade_step { 6.2 } else { 5.5 });
    // Meadow requires `state.len() >= 963 + part_count * 23` (1 particle => 986).
    let mut st = vec![0.0_f32; 1024];
    st[0] = 42.0; // seed low16
    st[1] = 0.0; // seed high16
    st[2] = 2.0; // px_scale
    st[4] = 12.0; // cam_y
    st[5] = if fade_step { 36.0 } else { 0.0 }; // world z
    // cam_f (forward vector)
    st[8] = 0.0;
    st[9] = -0.1;
    st[10] = 1.0;
    // p_cam
    st[11] = 0.0;
    st[12] = 12.0;
    st[13] = if fade_step { 36.0 } else { 0.0 };
    // cam_mod (slight camera/chunk offset on step 2 to trigger chunk fade)
    st[14] = if fade_step { 16.0 } else { 0.0 };
    st[15] = if fade_step { 36.0 } else { 0.0 };
    st[18] = 180.0; // view_d
    st[19] = 0.8; // shadow_strength
    st[20] = if fade_step { 1.15 } else { 1.0 }; // now
    // sun_dir_light
    st[22] = 0.4;
    st[23] = 0.7;
    st[24] = 0.5;
    // Rays enabled (`st[122] > 0.5 && st[125] > 0.003`)
    st[122] = 1.0;
    st[125] = 0.5;

    // Grass ring metadata (`st[250 + ri * 8 ..]` for rings 0..3)
    for ri in 0..3 {
        let base = 250 + ri * 8;
        st[base + 2] = (ri as f32) * 14.0; // r_min
        st[base + 3] = 16.0 + (ri as f32) * 18.0; // r_max
        st[base + 4] = 4.0; // r_fade
        st[base + 5] = 4.0; // items_per_cell
        st[base + 6] = 0.8; // den_x
        st[base + 7] = 0.8; // den_y
    }

    // Trigger chunk transition fade on step 2 (`PROG_TREE_FADE`).
    st[285] = if fade_step { 1.0 } else { 0.0 }; // trans_active
    st[286] = if fade_step { 2.0 } else { 1.0 }; // refresh_seq
    st[288] = -1.0; // world_lock

    // Populate non-zero theme bank values (`st[290..962]`)
    for v in &mut st[290..962] {
        *v = 0.5;
    }

    // Particle emitter (`part_count >= 1`)
    st[962] = 1.0;
    let p = 963;
    st[p] = 1.0;
    st[p + 1] = 1.0;
    st[p + 2] = 1.0;
    st[p + 3] = 1.0;
    st[p + 15] = 0.9;
    st[p + 16] = 0.85;
    st[p + 17] = 0.6;
    st[p + 21] = 1.0; // pi_val > 0
    st[p + 22] = 24.0; // particle count > 0

    snap.state = st;
    snap
}

fn build_neon_street_snapshot(tier: DeviceTier) -> FrameSnapshot {
    let mut snap = base_snapshot("Neon Street", tier, 7.0);
    // Ensure visible batches (torii, arches, roof torii, detail) and
    // `u_frame[45] > 0.0` (`inkP`, packed from `params[45]`) on T1-T3 so
    // `neon_street_compose.frag` is warmed.
    snap.params[21] = 1.0; // street_torii
    snap.params[24] = 1.0; // arches
    snap.params[25] = 1.0; // roof_torii
    snap.params[27] = 1.0; // detail
    snap.params[33] = if matches!(tier, DeviceTier::T0) {
        0.0
    } else {
        0.25
    }; // blurP
    snap.params[45] = if matches!(tier, DeviceTier::T0) {
        0.0
    } else {
        0.35
    }; // inkP -> u_frame[45]

    let mut st = vec![0.0_f32; 256];
    st[0] = 0.0; // cam x
    st[1] = 2.0; // cam y
    st[2] = 12.0; // cam z
    st[3] = 1.2; // focal
    st[4] = 1.0; // right.x
    st[9] = 1.0; // up.y
    st[14] = 1.0; // fwd.z
    snap.state = st;
    snap
}

/// Snapshot of current foreground warmup progress and calibrated ETA.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarmupProgress {
    pub completed_steps: usize,
    pub total_steps: usize,
    /// Weighted progress in `0.0..=1.0`.
    pub progress: f32,
    /// Estimated remaining seconds, or `None` until at least one non-cached
    /// step (`elapsed_ms >= 5.0`) has calibrated the speed factor `k`.
    pub eta_seconds: Option<f32>,
    /// Next pending scene, or `None` when warmup is complete.
    pub current_scene: Option<ActiveScene>,
    pub is_complete: bool,
}

#[derive(Clone, Debug)]
struct WeightedStepRecord {
    id: String,
    scene: ActiveScene,
    weight: f64,
    elapsed_ms: Option<f64>,
    was_cache_hit: bool,
}

/// Weighted progress and EMA-calibrated ETA estimator for foreground warmup.
#[derive(Clone, Debug)]
pub struct CompileProgressEstimator {
    backend: WarmupBackend,
    steps: Vec<WeightedStepRecord>,
    total_weight: f64,
    completed_weight: f64,
    completed_steps: usize,
    /// Online speed factor `k` (milliseconds per unit weight), updated via EMA
    /// exclusively from non-cached steps (`elapsed_ms >= 5.0`).
    ms_per_weight: Option<f64>,
}

impl CompileProgressEstimator {
    /// Construct an estimator from a warmup plan and backend weight profile.
    pub fn from_plan(plan: &[WarmupStep], backend: WarmupBackend) -> Self {
        let entries: Vec<(String, ActiveScene, f64)> = plan
            .iter()
            .map(|step| (step.id.clone(), step.scene, step.weight(backend)))
            .collect();
        Self::from_weighted_steps(backend, entries)
    }

    /// Construct an estimator directly from `(id, scene, weight)` tuples.
    pub fn from_weighted_steps(
        backend: WarmupBackend,
        entries: Vec<(String, ActiveScene, f64)>,
    ) -> Self {
        let mut steps = Vec::with_capacity(entries.len());
        let mut total_weight = 0.0_f64;
        for (id, scene, raw_weight) in entries {
            let weight = if raw_weight.is_finite() && raw_weight > 0.0 {
                raw_weight
            } else {
                1.0
            };
            total_weight += weight;
            steps.push(WeightedStepRecord {
                id,
                scene,
                weight,
                elapsed_ms: None,
                was_cache_hit: false,
            });
        }
        Self {
            backend,
            steps,
            total_weight,
            completed_weight: 0.0,
            completed_steps: 0,
            ms_per_weight: None,
        }
    }

    /// Update the static weights of any remaining (not yet completed) steps if
    /// the actual GL backend differs from the initial assumption.
    pub fn reconfigure_backend(&mut self, plan: &[WarmupStep], backend: WarmupBackend) {
        if self.backend == backend || self.completed_steps > 0 {
            return;
        }
        *self = Self::from_plan(plan, backend);
    }

    /// Record the completion of the next pending step with wall-clock duration
    /// `elapsed_ms`.
    ///
    /// Cache hits (`elapsed_ms < 5.0`) advance `completed_weight` and
    /// `completed_steps`, but are strictly excluded from online speed factor
    /// `k` updates so they never skew remaining ETA estimates.
    pub fn record_step(&mut self, elapsed_ms: f64) -> WarmupProgress {
        if self.completed_steps >= self.steps.len() {
            return self.snapshot();
        }
        let elapsed_ms = if elapsed_ms.is_finite() && elapsed_ms >= 0.0 {
            elapsed_ms
        } else {
            0.0
        };
        let step = &mut self.steps[self.completed_steps];
        let weight = step.weight;
        let is_cache_hit = elapsed_ms < CACHE_HIT_THRESHOLD_MS;

        step.elapsed_ms = Some(elapsed_ms);
        step.was_cache_hit = is_cache_hit;

        self.completed_weight += weight;
        self.completed_steps += 1;

        if !is_cache_hit && weight > 0.0 {
            let sample_k = elapsed_ms / weight;
            self.ms_per_weight = Some(match self.ms_per_weight {
                None => sample_k,
                Some(prev_k) => EMA_ALPHA * sample_k + (1.0 - EMA_ALPHA) * prev_k,
            });
        }

        self.snapshot()
    }

    /// Current calibrated speed factor `k` (milliseconds per unit weight), if
    /// at least one non-cached step has been observed.
    pub fn ms_per_weight(&self) -> Option<f64> {
        self.ms_per_weight
    }

    /// Returns `true` when all steps have completed.
    pub fn is_complete(&self) -> bool {
        self.completed_steps >= self.steps.len()
    }

    /// Produce a point-in-time [`WarmupProgress`] snapshot.
    pub fn snapshot(&self) -> WarmupProgress {
        let total_steps = self.steps.len();
        let is_complete = self.completed_steps >= total_steps;
        let progress = if is_complete || self.total_weight <= 0.0 {
            1.0
        } else {
            (self.completed_weight / self.total_weight).clamp(0.0, 1.0) as f32
        };
        let remaining_weight = (self.total_weight - self.completed_weight).max(0.0);
        let eta_seconds = if is_complete {
            Some(0.0)
        } else {
            self.ms_per_weight
                .map(|k| ((remaining_weight * k) / 1000.0).max(0.0) as f32)
        };
        let current_scene = if is_complete {
            None
        } else {
            Some(self.steps[self.completed_steps].scene)
        };

        WarmupProgress {
            completed_steps: self.completed_steps,
            total_steps,
            progress,
            eta_seconds,
            current_scene,
            is_complete,
        }
    }

    /// Serialize measured normalized step weights as pretty-printed JSON for
    /// `--dump-weights` calibration runs.
    pub fn dump_weights_json(&self) -> String {
        #[derive(Serialize)]
        struct StepWeightEntry<'a> {
            id: &'a str,
            scene: &'a str,
            static_weight: f64,
            elapsed_ms: Option<f64>,
            was_cache_hit: bool,
            normalized_weight: f64,
        }
        #[derive(Serialize)]
        struct WeightDump<'a> {
            backend: WarmupBackend,
            ms_per_weight: Option<f64>,
            steps: Vec<StepWeightEntry<'a>>,
        }

        let measured_sum: f64 = self
            .steps
            .iter()
            .filter_map(|s| (!s.was_cache_hit).then_some(s.elapsed_ms).flatten())
            .sum();
        let measured_count = self
            .steps
            .iter()
            .filter(|s| !s.was_cache_hit && s.elapsed_ms.is_some())
            .count();
        let norm_scale = if measured_sum > 0.0 && measured_count > 0 {
            // Normalize so the mean measured step weight equals 10.0.
            (measured_count as f64) * 10.0 / measured_sum
        } else {
            0.0
        };

        let entries: Vec<StepWeightEntry<'_>> = self
            .steps
            .iter()
            .map(|s| {
                let normalized_weight = match (s.elapsed_ms, s.was_cache_hit) {
                    (Some(ms), false) if norm_scale > 0.0 => {
                        ((ms * norm_scale) * 100.0).round() / 100.0
                    }
                    _ => ((s.weight) * 100.0).round() / 100.0,
                };
                StepWeightEntry {
                    id: &s.id,
                    scene: s.scene.display_name(),
                    static_weight: s.weight,
                    elapsed_ms: s.elapsed_ms,
                    was_cache_hit: s.was_cache_hit,
                    normalized_weight,
                }
            })
            .collect();

        let dump = WeightDump {
            backend: self.backend,
            ms_per_weight: self.ms_per_weight,
            steps: entries,
        };
        serde_json::to_string_pretty(&dump).unwrap_or_else(|_| "{}".to_string())
    }
}

/// Canonical string identifier for a [`GlslDialect`] stored in `warmup_manifest.json`.
pub const fn dialect_name(dialect: GlslDialect) -> &'static str {
    match dialect {
        GlslDialect::Es300 => "Es300",
        GlslDialect::Core330 => "Core330",
    }
}

/// Canonical string identifier for a [`DeviceTier`] stored in `warmup_manifest.json`.
pub const fn tier_name(tier: DeviceTier) -> &'static str {
    match tier {
        DeviceTier::T0 => "T0",
        DeviceTier::T1 => "T1",
        DeviceTier::T2 => "T2",
        DeviceTier::T3 => "T3",
    }
}

/// Metadata persisted at `<cache_dir>/warmup_manifest.json` after a full
/// foreground warmup completes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarmupManifest {
    pub gl_vendor: String,
    pub gl_renderer: String,
    pub gl_version: String,
    pub dialect: String,
    pub tier: String,
    pub cache_version: u32,
    pub completed_at_unix_secs: u64,
}

/// Single drifted parameter reported by [`WarmupManifest::verify_against`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestFieldMismatch {
    pub field: &'static str,
    pub expected: String,
    pub actual: String,
}

impl fmt::Display for ManifestFieldMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (manifest='{}', current='{}')",
            self.field, self.expected, self.actual
        )
    }
}

/// Result of verifying an on-disk `warmup_manifest.json` against the live GL
/// context parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WarmupManifestCheck {
    /// No manifest file exists yet in `cache_dir`.
    Missing,
    /// Manifest exists and matches the current GL driver and dialect.
    Matched(WarmupManifest),
    /// Manifest exists, but one or more context parameters drifted.
    Mismatch {
        manifest: WarmupManifest,
        mismatches: Vec<ManifestFieldMismatch>,
    },
    /// Manifest could not be read or parsed.
    Corrupt(String),
}

impl WarmupManifest {
    /// Create a new manifest stamped with the current Unix timestamp and
    /// [`WARMUP_CACHE_VERSION`].
    pub fn new(
        gl_vendor: impl Into<String>,
        gl_renderer: impl Into<String>,
        gl_version: impl Into<String>,
        dialect: GlslDialect,
        tier: DeviceTier,
    ) -> Self {
        let completed_at_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            gl_vendor: gl_vendor.into(),
            gl_renderer: gl_renderer.into(),
            gl_version: gl_version.into(),
            dialect: dialect_name(dialect).to_string(),
            tier: tier_name(tier).to_string(),
            cache_version: WARMUP_CACHE_VERSION,
            completed_at_unix_secs,
        }
    }

    /// Return `<cache_dir>/warmup_manifest.json`.
    pub fn manifest_path(cache_dir: &Path) -> PathBuf {
        cache_dir.join(WARMUP_MANIFEST_FILENAME)
    }

    /// Persist this manifest atomically into `<cache_dir>/warmup_manifest.json`.
    pub fn write_atomic(&self, cache_dir: &Path) -> Result<()> {
        fs::create_dir_all(cache_dir)
            .with_context(|| format!("Failed to create cache dir {}", cache_dir.display()))?;
        let path = Self::manifest_path(cache_dir);
        let payload =
            serde_json::to_string_pretty(self).context("Failed to serialize WarmupManifest")?;

        let tmp_name = format!(
            "{WARMUP_MANIFEST_FILENAME}.{}.{}.tmp",
            process::id(),
            MANIFEST_TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let tmp_path = cache_dir.join(tmp_name);
        if let Err(err) = fs::write(&tmp_path, payload.as_bytes()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err).with_context(|| {
                format!(
                    "Failed to write temporary warmup manifest {}",
                    tmp_path.display()
                )
            });
        }
        if fs::rename(&tmp_path, &path).is_err() {
            let _ = fs::remove_file(&path);
            if let Err(err) = fs::rename(&tmp_path, &path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(err).with_context(|| {
                    format!(
                        "Failed to rename temporary warmup manifest to {}",
                        path.display()
                    )
                });
            }
        }
        Ok(())
    }

    /// Read `<cache_dir>/warmup_manifest.json` if it exists.
    pub fn read_from(cache_dir: &Path) -> Result<Option<Self>> {
        let path = Self::manifest_path(cache_dir);
        match fs::read_to_string(&path) {
            Ok(raw) => {
                let manifest: Self = serde_json::from_str(&raw).with_context(|| {
                    format!("Failed to parse warmup manifest {}", path.display())
                })?;
                Ok(Some(manifest))
            }
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err)
                .with_context(|| format!("Failed to read warmup manifest {}", path.display())),
        }
    }

    /// Verify `<cache_dir>/warmup_manifest.json` against the active GL context
    /// parameters and return structured match/mismatch diagnostics.
    pub fn verify_against(
        cache_dir: &Path,
        vendor: &str,
        renderer: &str,
        version: &str,
        dialect: GlslDialect,
    ) -> WarmupManifestCheck {
        let manifest = match Self::read_from(cache_dir) {
            Ok(Some(m)) => m,
            Ok(None) => return WarmupManifestCheck::Missing,
            Err(err) => return WarmupManifestCheck::Corrupt(format!("{err:#}")),
        };

        let mut mismatches = Vec::new();
        if manifest.cache_version != WARMUP_CACHE_VERSION {
            mismatches.push(ManifestFieldMismatch {
                field: "cache_version",
                expected: manifest.cache_version.to_string(),
                actual: WARMUP_CACHE_VERSION.to_string(),
            });
        }
        if manifest.gl_vendor != vendor {
            mismatches.push(ManifestFieldMismatch {
                field: "gl_vendor",
                expected: manifest.gl_vendor.clone(),
                actual: vendor.to_string(),
            });
        }
        if manifest.gl_renderer != renderer {
            mismatches.push(ManifestFieldMismatch {
                field: "gl_renderer",
                expected: manifest.gl_renderer.clone(),
                actual: renderer.to_string(),
            });
        }
        if manifest.gl_version != version {
            mismatches.push(ManifestFieldMismatch {
                field: "gl_version",
                expected: manifest.gl_version.clone(),
                actual: version.to_string(),
            });
        }
        let expected_dialect = dialect_name(dialect);
        if manifest.dialect != expected_dialect {
            mismatches.push(ManifestFieldMismatch {
                field: "dialect",
                expected: manifest.dialect.clone(),
                actual: expected_dialect.to_string(),
            });
        }

        if mismatches.is_empty() {
            WarmupManifestCheck::Matched(manifest)
        } else {
            WarmupManifestCheck::Mismatch {
                manifest,
                mismatches,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use tempfile::TempDir;

    use crate::state::pack_frame_snapshot;

    #[test]
    fn estimator_weighting_ema_calibration_and_cache_hit_exclusion() {
        let mut est = CompileProgressEstimator::from_weighted_steps(
            WarmupBackend::MesaGles,
            vec![
                ("step_a".to_string(), ActiveScene::Paperclip, 10.0),
                ("step_b".to_string(), ActiveScene::Bellamy, 20.0),
                ("step_c".to_string(), ActiveScene::Growth, 30.0),
                ("step_d".to_string(), ActiveScene::NeonStreet, 40.0),
            ],
        );

        let initial = est.snapshot();
        assert_eq!(initial.completed_steps, 0);
        assert_eq!(initial.total_steps, 4);
        assert_eq!(initial.progress, 0.0);
        assert_eq!(initial.eta_seconds, None);
        assert_eq!(initial.current_scene, Some(ActiveScene::Paperclip));
        assert!(!initial.is_complete);

        // Step 0: cache hit (< 5.0 ms) advances weight/progress but does NOT calibrate `k`.
        let p1 = est.record_step(1.2);
        assert_eq!(p1.completed_steps, 1);
        assert!((p1.progress - 0.10).abs() < 1e-5);
        assert_eq!(p1.eta_seconds, None);
        assert_eq!(est.ms_per_weight(), None);
        assert_eq!(p1.current_scene, Some(ActiveScene::Bellamy));

        // Step 1: cold compile (200 ms for weight 20 => k = 10.0 ms/weight).
        // Remaining weight = 70 => ETA = 700 ms = 0.7 s.
        let p2 = est.record_step(200.0);
        assert_eq!(p2.completed_steps, 2);
        assert!((p2.progress - 0.30).abs() < 1e-5);
        assert!((est.ms_per_weight().unwrap() - 10.0).abs() < 1e-6);
        assert!((p2.eta_seconds.unwrap() - 0.7).abs() < 1e-4);

        // Step 2: another cache hit (< 5.0 ms) advances progress to 0.60 while
        // keeping `k` strictly unchanged at 10.0 ms/weight (ETA = 40 * 10 / 1000 = 0.4 s).
        let p3 = est.record_step(0.8);
        assert_eq!(p3.completed_steps, 3);
        assert!((p3.progress - 0.60).abs() < 1e-5);
        assert!((est.ms_per_weight().unwrap() - 10.0).abs() < 1e-6);
        assert!((p3.eta_seconds.unwrap() - 0.4).abs() < 1e-4);

        // Step 3: cold compile (800 ms for weight 40 => sample_k = 20.0).
        // EMA: 0.35 * 20.0 + 0.65 * 10.0 = 13.5 ms/weight.
        let p4 = est.record_step(800.0);
        assert_eq!(p4.completed_steps, 4);
        assert_eq!(p4.progress, 1.0);
        assert_eq!(p4.eta_seconds, Some(0.0));
        assert_eq!(p4.current_scene, None);
        assert!(p4.is_complete);
        assert!((est.ms_per_weight().unwrap() - 13.5).abs() < 1e-6);

        // Verify `--dump-weights` JSON output is valid and contains normalized weights.
        let json = est.dump_weights_json();
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid weights json");
        assert_eq!(parsed["backend"], "MesaGles");
        let steps_arr = parsed["steps"].as_array().expect("steps array");
        assert_eq!(steps_arr.len(), 4);
        assert_eq!(steps_arr[0]["was_cache_hit"], true);
        assert_eq!(steps_arr[1]["was_cache_hit"], false);
        assert!(
            steps_arr[3]["normalized_weight"].as_f64().unwrap()
                > steps_arr[1]["normalized_weight"].as_f64().unwrap()
        );
    }

    #[test]
    fn heuristic_weight_fallback_scales_with_lines_loops_and_textures() {
        let simple = r#"
            // comment line
            void main() {
                fragColor = vec4(1.0);
            }
        "#;
        let heavy = r#"
            void main() {
                vec4 acc = vec4(0.0);
                for (int i = 0; i < 16; i++) {
                    acc += texelFetch(uState, ivec2(i, 0), 0);
                    acc += texture(uTex, vec2(float(i) * 0.05, 0.5));
                }
                for (int j = 0; j < 8; j++) {
                    acc += textureLod(uTex, vec2(0.5), 1.0);
                }
                fragColor = acc;
            }
        "#;

        let w_simple = estimate_heuristic_weight(simple);
        let w_heavy = estimate_heuristic_weight(heavy);
        assert!(w_simple >= 1.0);
        assert!(w_heavy > w_simple * 5.0);

        // Unlisted shader uses heuristic fallback when source is provided.
        let w_unlisted = weight_for_shader(
            WarmupBackend::MesaGles,
            "unlisted/custom_shader.frag",
            Some(heavy),
        );
        assert!((w_unlisted - w_heavy).abs() < 1e-6);

        // Listed shader uses backend-specific static weight table.
        let w_mesa = weight_for_shader(
            WarmupBackend::MesaGles,
            "neon_street/facade_shop_fascia.frag",
            None,
        );
        let w_angle = weight_for_shader(
            WarmupBackend::AngleD3d11,
            "neon_street/facade_shop_fascia.frag",
            None,
        );
        assert!(w_angle > w_mesa);
    }

    #[test]
    fn warmup_manifest_roundtrip_and_drift_detection() {
        let dir = TempDir::new().expect("tempdir");

        assert_eq!(
            WarmupManifest::verify_against(
                dir.path(),
                "Mesa",
                "Mali-G52",
                "OpenGL ES 3.1 Mesa 24.0",
                GlslDialect::Es300,
            ),
            WarmupManifestCheck::Missing
        );

        let manifest = WarmupManifest::new(
            "Mesa",
            "Mali-G52",
            "OpenGL ES 3.1 Mesa 24.0",
            GlslDialect::Es300,
            DeviceTier::T1,
        );
        assert_eq!(manifest.cache_version, WARMUP_CACHE_VERSION);
        manifest
            .write_atomic(dir.path())
            .expect("write warmup manifest");

        // Exact match
        let matched = WarmupManifest::verify_against(
            dir.path(),
            "Mesa",
            "Mali-G52",
            "OpenGL ES 3.1 Mesa 24.0",
            GlslDialect::Es300,
        );
        assert_eq!(matched, WarmupManifestCheck::Matched(manifest.clone()));

        // Drift in driver version and dialect
        let drifted = WarmupManifest::verify_against(
            dir.path(),
            "Mesa",
            "Mali-G52",
            "OpenGL ES 3.2 Mesa 25.0",
            GlslDialect::Core330,
        );
        match drifted {
            WarmupManifestCheck::Mismatch { mismatches, .. } => {
                let fields: HashSet<&str> = mismatches.iter().map(|m| m.field).collect();
                assert!(fields.contains("gl_version"));
                assert!(fields.contains("dialect"));
                assert!(!fields.contains("gl_vendor"));
                assert!(!fields.contains("gl_renderer"));
            }
            other => panic!("expected Mismatch, got {other:?}"),
        }

        // Corrupt JSON handling
        fs::write(WarmupManifest::manifest_path(dir.path()), "{not valid json").unwrap();
        assert!(matches!(
            WarmupManifest::verify_against(
                dir.path(),
                "Mesa",
                "Mali-G52",
                "OpenGL ES 3.1 Mesa 24.0",
                GlslDialect::Es300,
            ),
            WarmupManifestCheck::Corrupt(_)
        ));
    }

    #[test]
    fn warmup_plan_coverage_invariants_across_all_tiers() {
        let all_nine = [
            ActiveScene::Paperclip,
            ActiveScene::EmojiTunnel,
            ActiveScene::Bellamy,
            ActiveScene::Armillary,
            ActiveScene::CrtWall,
            ActiveScene::Growth,
            ActiveScene::ToriiSea,
            ActiveScene::Meadow,
            ActiveScene::NeonStreet,
        ];

        for tier in [
            DeviceTier::T0,
            DeviceTier::T1,
            DeviceTier::T2,
            DeviceTier::T3,
        ] {
            let plan = build_warmup_plan(tier);

            // All 9 GPU scenes covered, ordered small/medium first.
            let seen: HashSet<ActiveScene> = plan.iter().map(|s| s.scene).collect();
            for scene in all_nine {
                assert!(
                    seen.contains(&scene),
                    "tier {tier:?} missing scene {scene:?}"
                );
            }
            assert_eq!(plan.first().unwrap().scene, ActiveScene::Paperclip);
            assert_eq!(plan.last().unwrap().scene, ActiveScene::NeonStreet);

            // At least one step carries a fade transition (progress = 0.5) so
            // `composite.frag` is warmed on T0/T1 as well as T2/T3.
            assert!(
                plan.iter().any(|s| {
                    s.snapshot
                        .transition
                        .as_ref()
                        .is_some_and(|t| t.kind == 0 && (t.progress - 0.5).abs() < 1e-5)
                }),
                "tier {tier:?} missing fade transition step"
            );

            // Bloom > 0.01 on T2/T3.
            if matches!(tier, DeviceTier::T2 | DeviceTier::T3) {
                assert!(
                    plan.iter()
                        .any(|s| s.snapshot.post.get(1).copied().unwrap_or(0.0) > 0.01),
                    "tier {tier:?} missing bloom > 0.01"
                );
            }

            // Meadow invariants: state len >= 963, rays enabled, part_count >= 1,
            // plus 2nd step with camera/chunk offset on T1-T3.
            let meadow_steps: Vec<&WarmupStep> = plan
                .iter()
                .filter(|s| s.scene == ActiveScene::Meadow)
                .collect();
            if matches!(tier, DeviceTier::T0) {
                assert_eq!(meadow_steps.len(), 1);
            } else {
                assert_eq!(meadow_steps.len(), 2);
                assert_ne!(
                    (
                        meadow_steps[0].snapshot.state[14],
                        meadow_steps[0].snapshot.state[15]
                    ),
                    (
                        meadow_steps[1].snapshot.state[14],
                        meadow_steps[1].snapshot.state[15]
                    ),
                    "meadow step 2 on {tier:?} must offset camera/chunk for PROG_TREE_FADE"
                );
            }
            for ms in meadow_steps {
                assert!(ms.snapshot.state.len() >= 963);
                assert!(ms.snapshot.state[122] > 0.5);
                assert!(ms.snapshot.state[125] > 0.003);
                assert!(ms.snapshot.state[962] >= 1.0);
                assert!(ms.snapshot.state.len() >= 963 + 23);
            }

            // Armillary invariants: state len >= 2848.
            let armillary = plan
                .iter()
                .find(|s| s.scene == ActiveScene::Armillary)
                .expect("armillary step");
            assert!(armillary.snapshot.state.len() >= 2848);
            assert!(armillary.snapshot.state[156] >= 1.0);

            // Torii Sea invariants: marks + faceted on T1-T3.
            let torii_steps: Vec<&WarmupStep> = plan
                .iter()
                .filter(|s| s.scene == ActiveScene::ToriiSea)
                .collect();
            if matches!(tier, DeviceTier::T0) {
                assert_eq!(torii_steps.len(), 1);
                assert!((torii_steps[0].snapshot.params[70] - 0.0).abs() < 1e-5);
            } else {
                assert_eq!(torii_steps.len(), 2);
                assert!((torii_steps[0].snapshot.params[70] - 0.0).abs() < 1e-5);
                assert!((torii_steps[1].snapshot.params[70] - 1.0).abs() < 1e-5);
            }

            // Neon Street invariants: u_frame[45] > 0.0 (`inkP`) on T1-T3.
            let neon = plan
                .iter()
                .find(|s| s.scene == ActiveScene::NeonStreet)
                .expect("neon_street step");
            let profile = TierRenderProfile::from_tier(tier);
            let packed = pack_frame_snapshot(
                &neon.snapshot,
                profile.tier_number,
                profile.max_raymarch_steps,
                profile.render_scale,
                1.0,
            );
            if matches!(tier, DeviceTier::T0) {
                assert_eq!(packed.u_frame[45], 0.0);
            } else {
                assert!(
                    packed.u_frame[45] > 0.0,
                    "neon_street on {tier:?} must set u_frame[45] > 0.0 for neon_street_compose.frag"
                );
            }

            // Growth invariants: params[21] > 0.0 (shadow) and params[27] > 0.01 (rod).
            let growth = plan
                .iter()
                .find(|s| s.scene == ActiveScene::Growth)
                .expect("growth step");
            assert!(growth.snapshot.params[21] > 0.0);
            assert!(growth.snapshot.params[27] > 0.01);
        }
    }
}
