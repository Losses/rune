#![forbid(unsafe_code)]

//! Modular native OpenGL scene renderers matching `SceneRegistry`.

pub mod armillary;
pub mod bellamy;
pub mod crt_wall;
pub mod emoji_tunnel;
pub mod growth;
pub mod meadow;
pub mod neon_street;
pub mod paperclip;
pub mod torii_sea;

use visualizer::FrameSnapshot;

use crate::renderer::{GlOps, ProgramId, TierRenderProfile};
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
    Meadow,
    NeonStreet,
    Paperclip,
    ToriiSea,
    Lyrics,
    CoverWall,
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
            "meadow" => Some(Self::Meadow),
            "neonstreet" => Some(Self::NeonStreet),
            "paperclip" => Some(Self::Paperclip),
            "toriisea" => Some(Self::ToriiSea),
            "lyrics" => Some(Self::Lyrics),
            "coverwall" => Some(Self::CoverWall),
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
            Self::Meadow => "Meadow",
            Self::NeonStreet => "Neon Street",
            Self::Paperclip => "Paperclip",
            Self::ToriiSea => "Torii Sea",
            Self::Lyrics => "Lyrics",
            Self::CoverWall => "Cover Wall",
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Validation => "validation",
            Self::Growth => "growth",
            Self::Armillary => "armillary",
            Self::Bellamy => "bellamy",
            Self::CrtWall => "crt-wall",
            Self::EmojiTunnel => "emoji-tunnel",
            Self::Meadow => "meadow",
            Self::NeonStreet => "neon-street",
            Self::Paperclip => "paperclip",
            Self::ToriiSea => "torii-sea",
            Self::Lyrics => "lyrics",
            Self::CoverWall => "cover-wall",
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
    prog: ProgramId,
    snapshot: &FrameSnapshot,
    packed: &PackedFrameData,
    pass_w: u32,
    pass_h: u32,
    profile: TierRenderProfile,
    state_height: u32,
) {
    ops.bind_common_scene_uniforms(
        prog,
        snapshot,
        packed,
        pass_w,
        pass_h,
        profile,
        state_height,
    );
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
        assert_eq!(ActiveScene::parse("meadow"), Some(ActiveScene::Meadow));
        assert_eq!(ActiveScene::parse("Meadow"), Some(ActiveScene::Meadow));
        assert_eq!(
            ActiveScene::parse("builtin:Meadow"),
            Some(ActiveScene::Meadow)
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
        assert_eq!(
            ActiveScene::parse("cover_wall"),
            Some(ActiveScene::CoverWall)
        );
        assert_eq!(
            ActiveScene::parse("Cover Wall"),
            Some(ActiveScene::CoverWall)
        );
        assert_eq!(
            ActiveScene::parse("builtin:cover-wall"),
            Some(ActiveScene::CoverWall)
        );
        assert_eq!(ActiveScene::CoverWall.slug(), "cover-wall");
        assert_eq!(ActiveScene::CoverWall.display_name(), "Cover Wall");
    }

    #[test]
    fn pass_size_matches_scale_and_clamp_bounds() {
        assert_eq!(pass_size(1280, 720, 0.75), (960, 540));
        assert_eq!(pass_size(1280, 720, 0.30), (384, 216));
        assert_eq!(pass_size(64, 64, 0.25), (32, 32));
        assert_eq!(pass_size(16, 16, 0.5), (16, 16));
    }

    #[test]
    fn scene_tier_shader_routing_matches_585f547ea() {
        use visualizer::DeviceTier;

        assert_eq!(
            armillary::shader_for_tier(DeviceTier::T0),
            "armillary_lite.frag"
        );
        assert_eq!(
            armillary::shader_for_tier(DeviceTier::T1),
            "armillary_lite.frag"
        );
        assert_eq!(armillary::shader_for_tier(DeviceTier::T2), "armillary.frag");
        assert_eq!(armillary::shader_for_tier(DeviceTier::T3), "armillary.frag");

        let cw_t0 = crt_wall::shaders_for_tier(DeviceTier::T0);
        assert_eq!(
            cw_t0.screen,
            ("crt_wall/screen_lite.vert", "crt_wall/screen_t0.frag")
        );
        assert_eq!(
            cw_t0.front,
            ("crt_wall/front_lite.vert", "crt_wall/front_t0.frag")
        );
        assert_eq!(
            cw_t0.sides,
            ("crt_wall/sides_lite.vert", "crt_wall/sides_t0.frag")
        );
        assert_eq!(cw_t0.back, ("crt_wall/back.vert", "crt_wall/back_t0.frag"));
        assert_eq!(cw_t0.scale, 1.0);

        let cw_t1 = crt_wall::shaders_for_tier(DeviceTier::T1);
        assert_eq!(
            cw_t1.screen,
            ("crt_wall/screen_lite.vert", "crt_wall/screen_lite.frag")
        );
        assert_eq!(cw_t1.scale, 1.0);

        let cw_t2 = crt_wall::shaders_for_tier(DeviceTier::T2);
        assert_eq!(
            cw_t2.screen,
            ("crt_wall/screen.vert", "crt_wall/screen.frag")
        );
        assert_eq!(cw_t2.scale, 1.0);

        let cw_t3 = crt_wall::shaders_for_tier(DeviceTier::T3);
        assert_eq!(
            cw_t3.screen,
            ("crt_wall/screen.vert", "crt_wall/screen.frag")
        );
        assert_eq!(cw_t3.scale, 1.0);

        let et_t0 = emoji_tunnel::shaders_for_tier(DeviceTier::T0);
        assert_eq!(et_t0.backdrop.1, "emoji_tunnel/backdrop_t0.frag");
        assert_eq!(et_t0.emoji.1, "emoji_tunnel/emoji_t0.frag");
        assert_eq!(et_t0.resolve, "emoji_tunnel/resolve_lite.frag");
        assert!(!et_t0.uses_sdf);
        assert_eq!(et_t0.scale, 1.0);

        let et_t1 = emoji_tunnel::shaders_for_tier(DeviceTier::T1);
        assert_eq!(et_t1.backdrop.1, "emoji_tunnel/backdrop_lite.frag");
        assert_eq!(et_t1.emoji.1, "emoji_tunnel/emoji_t1.frag");
        assert_eq!(et_t1.resolve, "emoji_tunnel/resolve_lite.frag");
        assert!(et_t1.uses_sdf);
        assert_eq!(et_t1.scale, 1.0);

        let et_t2 = emoji_tunnel::shaders_for_tier(DeviceTier::T2);
        assert_eq!(et_t2.backdrop.1, "emoji_tunnel/backdrop.frag");
        assert_eq!(et_t2.emoji.1, "emoji_tunnel/emoji.frag");
        assert_eq!(et_t2.resolve, "emoji_tunnel/resolve.frag");
        assert!(et_t2.uses_sdf);
        assert_eq!(et_t2.scale, 1.0);

        let et_t3 = emoji_tunnel::shaders_for_tier(DeviceTier::T3);
        assert_eq!(et_t3.backdrop.1, "emoji_tunnel/backdrop.frag");
        assert_eq!(et_t3.emoji.1, "emoji_tunnel/emoji.frag");
        assert_eq!(et_t3.resolve, "emoji_tunnel/resolve.frag");
        assert!(et_t3.uses_sdf);
        assert_eq!(et_t3.scale, 1.0);

        assert_eq!(
            growth::view_shader_for_tier(DeviceTier::T0),
            "growth/plate_t0.frag"
        );
        assert_eq!(
            growth::view_shader_for_tier(DeviceTier::T1),
            "growth/plate_lite.frag"
        );
        assert_eq!(
            growth::view_shader_for_tier(DeviceTier::T2),
            "growth/plate.frag"
        );
        assert_eq!(
            growth::view_shader_for_tier(DeviceTier::T3),
            "growth/plate.frag"
        );

        let ns_t0 = neon_street::shaders_for_tier(DeviceTier::T0);
        assert_eq!(
            ns_t0.facade_shop_lower.1,
            "neon_street/facade_shop_lower_t0.frag"
        );
        assert_eq!(
            ns_t0.facade_shop_fascia.1,
            "neon_street/facade_shop_fascia_t0.frag"
        );
        assert_eq!(ns_t0.facade_upper.1, "neon_street/facade_upper_t0.frag");
        assert!(ns_t0.wall_sign.is_none());
        assert_eq!(ns_t0.solid_prop.1, "neon_street/solid_prop_t0.frag");
        assert_eq!(ns_t0.ground.1, "neon_street/ground_t0.frag");
        assert!(ns_t0.wires.is_none());

        let ns_t1 = neon_street::shaders_for_tier(DeviceTier::T1);
        assert_eq!(
            ns_t1.facade_shop_lower.1,
            "neon_street/facade_shop_lower.frag"
        );
        assert_eq!(
            ns_t1.facade_shop_fascia.1,
            "neon_street/facade_shop_fascia.frag"
        );
        assert_eq!(ns_t1.facade_upper.1, "neon_street/facade_upper_t1.frag");
        assert!(ns_t1.wall_sign.is_some());
        assert!(ns_t1.wall_sign_alpha.is_some());
        assert_eq!(ns_t1.city.1, "neon_street/city_t1.frag");
        assert_eq!(ns_t1.solid_prop.1, "neon_street/solid_prop_lite.frag");
        assert_eq!(ns_t1.cutout_prop.1, "neon_street/cutout_prop_t1.frag");
        assert_eq!(ns_t1.ground.1, "neon_street/ground_t1.frag");
        assert_eq!(
            ns_t1.wires,
            Some(("neon_street/wires_lite.vert", "neon_street/wires_lite.frag"))
        );

        let ns_t2 = neon_street::shaders_for_tier(DeviceTier::T2);
        assert_eq!(ns_t2.solid_prop.1, "neon_street/solid_prop.frag");
        assert_eq!(ns_t2.glyph_prop.1, "neon_street/glyph_prop.frag");
        assert!(ns_t2.wires.is_some());

        let ns_t3 = neon_street::shaders_for_tier(DeviceTier::T3);
        assert_eq!(ns_t3.solid_prop.1, "neon_street/solid_prop.frag");
        assert_eq!(ns_t3.glyph_prop.1, "neon_street/glyph_prop.frag");
        assert!(ns_t3.wires.is_some());

        assert_eq!(
            torii_sea::shader_for_tier(DeviceTier::T0),
            "torii_sea_t0.frag"
        );
        assert_eq!(
            torii_sea::shader_for_tier(DeviceTier::T1),
            "torii_sea_lite.frag"
        );
        assert_eq!(torii_sea::shader_for_tier(DeviceTier::T2), "torii_sea.frag");
        assert_eq!(torii_sea::shader_for_tier(DeviceTier::T3), "torii_sea.frag");
    }
}
