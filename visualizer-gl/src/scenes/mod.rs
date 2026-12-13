#![forbid(unsafe_code)]

//! Modular native OpenGL scene renderers matching `SceneRegistry`.

pub mod armillary;
pub mod bellamy;
pub mod crt_wall;
pub mod emoji_tunnel;
pub mod growth;
pub mod neon_street;
pub mod paperclip;
pub mod torii_sea;

use glow::Program;
use visualizer::FrameSnapshot;

use crate::renderer::GlOps;
use crate::state::PackedFrameData;

/// Active scene identifier supported by the native GL renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActiveScene {
    Validation,
    Growth,
    Armillary,
    Bellamy,
    CrtWall,
    EmojiTunnel,
    NeonStreet,
    Paperclip,
    ToriiSea,
}

impl ActiveScene {
    /// Parse a scene identifier or display name (case-insensitive, ignoring
    /// optional `builtin:` prefix, spaces, hyphens, and underscores).
    pub fn parse(id: &str) -> Option<Self> {
        let lower = id.trim().to_ascii_lowercase();
        let stripped = lower.strip_prefix("builtin:").unwrap_or(&lower);
        let norm: String = stripped
            .chars()
            .filter(|c| !matches!(c, ' ' | '_' | '-'))
            .collect();
        match norm.as_str() {
            "validation" => Some(Self::Validation),
            "growth" => Some(Self::Growth),
            "armillary" => Some(Self::Armillary),
            "bellamy" => Some(Self::Bellamy),
            "crtwall" => Some(Self::CrtWall),
            "emojitunnel" => Some(Self::EmojiTunnel),
            "neonstreet" => Some(Self::NeonStreet),
            "paperclip" => Some(Self::Paperclip),
            "toriisea" => Some(Self::ToriiSea),
            _ => None,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Validation => "Validation",
            Self::Growth => "Growth",
            Self::Armillary => "Armillary",
            Self::Bellamy => "Bellamy",
            Self::CrtWall => "CRT Wall",
            Self::EmojiTunnel => "Emoji Tunnel",
            Self::NeonStreet => "Neon Street",
            Self::Paperclip => "Paperclip",
            Self::ToriiSea => "Torii Sea",
        }
    }
}

/// Compute scaled pass dimensions matching `PassSpec.sizeFor` in `scene_spec.dart`.
pub fn pass_size(width: u32, height: u32, scale: f32) -> (u32, u32) {
    let max_w = width.max(2);
    let max_h = height.max(2);
    let min_w = max_w.min(32);
    let min_h = max_h.min(32);
    let pw = ((max_w as f32 * scale).round() as u32).clamp(min_w, max_w);
    let ph = ((max_h as f32 * scale).round() as u32).clamp(min_h, max_h);
    (pw, ph)
}

/// Bind the standard 22-float scene header plus `uFrame[60]` and `uHead[136]`
/// matching `ShaderGraphRenderer` and `SceneUniforms` 1:1.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bind_scene_uniforms(
    ops: GlOps<'_>,
    prog: Program,
    snapshot: &FrameSnapshot,
    packed: &PackedFrameData,
    pass_w: u32,
    pass_h: u32,
    tier_number: f32,
    max_raymarch_steps: f32,
    render_scale: f32,
    state_height: u32,
) {
    let seed_norm = f32::from((snapshot.seed & 0xFFFF) as u16) / 65535.0;
    ops.set_uniform_1f(prog, "uFlipYHeight", 0.0);
    ops.set_uniform_2f(prog, "uSize", pass_w as f32, pass_h as f32);
    ops.set_uniform_4f(
        prog,
        "uTimeInfo",
        snapshot.time,
        snapshot.dt,
        snapshot.song_time,
        seed_norm,
    );
    ops.set_uniform_4f(
        prog,
        "uAudio",
        snapshot.music.energy,
        snapshot.music.bass,
        snapshot.music.mids,
        snapshot.music.treble,
    );
    ops.set_uniform_4f(
        prog,
        "uBeat",
        snapshot.music.pulse,
        snapshot.music.beat,
        snapshot.music.tempo,
        snapshot.music.hit,
    );
    ops.set_uniform_4f(
        prog,
        "uTierInfo",
        tier_number,
        max_raymarch_steps,
        render_scale,
        state_height as f32,
    );
    ops.set_uniform_4f(
        prog,
        "uAccent",
        snapshot.accent[0],
        snapshot.accent[1],
        snapshot.accent[2],
        if snapshot.has_accent { 1.0 } else { 0.0 },
    );
    ops.set_uniform_4_f32_slice(prog, "uFrame", &packed.u_frame);
    ops.set_uniform_4_f32_slice(prog, "uHead", &packed.u_head);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_supported_scene_ids_and_variants() {
        assert_eq!(
            ActiveScene::parse("validation"),
            Some(ActiveScene::Validation)
        );
        assert_eq!(ActiveScene::parse("growth"), Some(ActiveScene::Growth));
        assert_eq!(
            ActiveScene::parse("builtin:Growth"),
            Some(ActiveScene::Growth)
        );
        assert_eq!(
            ActiveScene::parse("armillary"),
            Some(ActiveScene::Armillary)
        );
        assert_eq!(
            ActiveScene::parse("builtin:Armillary"),
            Some(ActiveScene::Armillary)
        );
        assert_eq!(ActiveScene::parse("bellamy"), Some(ActiveScene::Bellamy));
        assert_eq!(
            ActiveScene::parse("builtin:Bellamy"),
            Some(ActiveScene::Bellamy)
        );
        assert_eq!(ActiveScene::parse("crt_wall"), Some(ActiveScene::CrtWall));
        assert_eq!(ActiveScene::parse("CRT Wall"), Some(ActiveScene::CrtWall));
        assert_eq!(
            ActiveScene::parse("builtin:CRT Wall"),
            Some(ActiveScene::CrtWall)
        );
        assert_eq!(
            ActiveScene::parse("emoji_tunnel"),
            Some(ActiveScene::EmojiTunnel)
        );
        assert_eq!(
            ActiveScene::parse("Emoji Tunnel"),
            Some(ActiveScene::EmojiTunnel)
        );
        assert_eq!(
            ActiveScene::parse("builtin:emoji-tunnel"),
            Some(ActiveScene::EmojiTunnel)
        );
        assert_eq!(
            ActiveScene::parse("neon_street"),
            Some(ActiveScene::NeonStreet)
        );
        assert_eq!(
            ActiveScene::parse("Neon Street"),
            Some(ActiveScene::NeonStreet)
        );
        assert_eq!(
            ActiveScene::parse("builtin:neon-street"),
            Some(ActiveScene::NeonStreet)
        );
        assert_eq!(
            ActiveScene::parse("paperclip"),
            Some(ActiveScene::Paperclip)
        );
        assert_eq!(
            ActiveScene::parse("builtin:Paperclip"),
            Some(ActiveScene::Paperclip)
        );
        assert_eq!(ActiveScene::parse("torii_sea"), Some(ActiveScene::ToriiSea));
        assert_eq!(ActiveScene::parse("Torii Sea"), Some(ActiveScene::ToriiSea));
        assert_eq!(
            ActiveScene::parse("builtin:Torii Sea"),
            Some(ActiveScene::ToriiSea)
        );
        assert_eq!(ActiveScene::parse("unknown_scene"), None);
    }

    #[test]
    fn pass_size_matches_scale_and_clamp_bounds() {
        assert_eq!(pass_size(1280, 720, 0.75), (960, 540));
        assert_eq!(pass_size(1280, 720, 0.30), (384, 216));
        assert_eq!(pass_size(64, 64, 0.25), (32, 32));
        assert_eq!(pass_size(16, 16, 0.5), (16, 16));
    }
}
