//! 1:1 CPU state simulation ports of the built-in scenes' `state.wgsl` + `update.wgsl` + any
//! table compute passes (`growth/layers.wgsl`, `crt-wall/plan.wgsl`).

mod aquarium;
mod armillary;
pub(crate) mod bellamy;
mod crt_wall;
mod emoji_tunnel;
pub mod endless_subway;
mod growth;
pub mod meadow;
mod neon_street;
mod paperclip;
pub(crate) mod parallel;
mod pixel_city;
mod torii_sea;

use crate::scene::rv::UpdateContext;

/// How far the camera leans in while the next section is announced, as a share of the distance:
/// the lens (or the focal length) moves by this much at full `build`. A scene applies it to the
/// value it writes out in the frame only, never to a camera state that carries over to the next
/// frame, so the lean can neither add up nor be taken as the start of the next move.
pub const BUILD_LEAN: f32 = 0.25;

/// The `build` input of a scene (its last one), in `[0, 1]`; 0 when the scene has no such input.
#[inline]
pub(crate) fn build_at(inputs: &[f32], idx: usize) -> f32 {
    inputs.get(idx).copied().unwrap_or(0.0).clamp(0.0, 1.0)
}

pub enum BuiltinSceneState {
    Paperclip(Box<paperclip::PaperclipState>),
    Armillary(Box<armillary::ArmillaryState>),
    Bellamy(Box<bellamy::BellamyState>),
    EmojiTunnel(Box<emoji_tunnel::EmojiTunnelState>),
    Meadow(Box<meadow::MeadowState>),
    EndlessSubway(Box<endless_subway::EndlessSubwayState>),
    Growth(Box<growth::GrowthState>),
    ToriiSea(Box<torii_sea::ToriiSeaState>),
    CrtWall(Box<crt_wall::CrtWallState>),
    NeonStreet(Box<neon_street::NeonStreetState>),
    Aquarium(Box<aquarium::AquariumState>),
    PixelCity(Box<pixel_city::PixelCityState>),
}

impl BuiltinSceneState {
    /// Instantiate state storage for a built-in scene manifest name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Paperclip" => Some(Self::Paperclip(Box::default())),
            "Armillary" => Some(Self::Armillary(Box::default())),
            "Bellamy" => Some(Self::Bellamy(Box::default())),
            "Emoji Tunnel" => Some(Self::EmojiTunnel(Box::default())),
            "Meadow" => Some(Self::Meadow(Box::default())),
            "Endless Subway" => Some(Self::EndlessSubway(Box::default())),
            "Growth" => Some(Self::Growth(Box::default())),
            "Torii Sea" => Some(Self::ToriiSea(Box::default())),
            "CRT Wall" => Some(Self::CrtWall(Box::default())),
            "Neon Street" => Some(Self::NeonStreet(Box::default())),
            "Aquarium" => Some(Self::Aquarium(Box::default())),
            "City Craft" => Some(Self::PixelCity(Box::default())),
            _ => None,
        }
    }

    /// Advance the scene's CPU state one frame and return the packed float array for `StatePacker`.
    pub fn update(&mut self, ctx: &mut UpdateContext) -> Vec<f32> {
        match self {
            Self::Paperclip(st) => st.update(ctx),
            Self::Armillary(st) => st.update(ctx),
            Self::Bellamy(st) => st.update(ctx),
            Self::EmojiTunnel(st) => st.update(ctx),
            Self::Meadow(st) => st.update(ctx),
            Self::EndlessSubway(st) => st.update(ctx),
            Self::Growth(st) => st.update(ctx),
            Self::ToriiSea(st) => st.update(ctx),
            Self::CrtWall(st) => st.update(ctx),
            Self::NeonStreet(st) => st.update(ctx),
            Self::Aquarium(st) => st.update(ctx),
            Self::PixelCity(st) => st.update(ctx),
        }
    }
}

#[cfg(test)]
mod build_tests;
#[cfg(test)]
mod testkit;
