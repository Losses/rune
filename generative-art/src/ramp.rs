//! Colour ramps: five OKLCH stops from the darkest colour to the lightest, plus an accent.
//!
//! The first thirteen ramps are the defaults tuned for the thirteen built-in stations. The rest
//! are a library: each follows one real light or material and keeps the same lightness steps and
//! restraint. Any cover can use any ramp, and a caller can build its own with [`Ramp::new`].

use serde::{Deserialize, Serialize};

use crate::color::{Lab64, mix64, oklch};

/// A colour in OKLCH: lightness 0 to 1, chroma, hue in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Oklch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

impl Oklch {
    pub const fn new(l: f64, c: f64, h: f64) -> Self {
        Self { l, c, h }
    }
}

/// Five stops from dark to light, an accent, and whether covers sit on the dark end.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ramp {
    /// Covers use the dark end as their ground and the light end for highlights.
    pub dark: bool,
    pub stops: [Oklch; 5],
    pub accent: Oklch,
}

impl Ramp {
    pub const fn new(dark: bool, stops: [Oklch; 5], accent: Oklch) -> Self {
        Self {
            dark,
            stops,
            accent,
        }
    }

    /// One of the built-in ramps.
    pub const fn named(name: RampName) -> Self {
        match name {
            RampName::Dawn => Ramp::new(
                false,
                [
                    Oklch::new(0.32, 0.07, 275.0),
                    Oklch::new(0.5, 0.09, 310.0),
                    Oklch::new(0.68, 0.1, 355.0),
                    Oklch::new(0.82, 0.085, 45.0),
                    Oklch::new(0.95, 0.04, 85.0),
                ],
                Oklch::new(0.6, 0.08, 225.0),
            ),
            RampName::Day => Ramp::new(
                false,
                [
                    Oklch::new(0.3, 0.1, 262.0),
                    Oklch::new(0.48, 0.14, 258.0),
                    Oklch::new(0.66, 0.13, 242.0),
                    Oklch::new(0.83, 0.08, 228.0),
                    Oklch::new(0.97, 0.02, 95.0),
                ],
                Oklch::new(0.86, 0.15, 88.0),
            ),
            RampName::Dusk => Ramp::new(
                true,
                [
                    Oklch::new(0.2, 0.06, 295.0),
                    Oklch::new(0.36, 0.12, 330.0),
                    Oklch::new(0.58, 0.17, 22.0),
                    Oklch::new(0.74, 0.15, 52.0),
                    Oklch::new(0.9, 0.1, 85.0),
                ],
                Oklch::new(0.68, 0.08, 250.0),
            ),
            RampName::Night => Ramp::new(
                true,
                [
                    Oklch::new(0.16, 0.05, 262.0),
                    Oklch::new(0.3, 0.1, 262.0),
                    Oklch::new(0.5, 0.13, 248.0),
                    Oklch::new(0.72, 0.11, 218.0),
                    Oklch::new(0.93, 0.05, 195.0),
                ],
                Oklch::new(0.8, 0.13, 75.0),
            ),
            RampName::Midnight => Ramp::new(
                true,
                [
                    Oklch::new(0.16, 0.1, 285.0),
                    Oklch::new(0.3, 0.16, 288.0),
                    Oklch::new(0.47, 0.2, 300.0),
                    Oklch::new(0.63, 0.23, 325.0),
                    Oklch::new(0.86, 0.09, 335.0),
                ],
                Oklch::new(0.8, 0.1, 200.0),
            ),
            RampName::Energy => Ramp::new(
                false,
                [
                    Oklch::new(0.34, 0.12, 22.0),
                    Oklch::new(0.54, 0.19, 28.0),
                    Oklch::new(0.68, 0.18, 48.0),
                    Oklch::new(0.81, 0.15, 72.0),
                    Oklch::new(0.95, 0.07, 95.0),
                ],
                Oklch::new(0.42, 0.09, 265.0),
            ),
            RampName::Relax => Ramp::new(
                false,
                [
                    Oklch::new(0.3, 0.05, 205.0),
                    Oklch::new(0.47, 0.07, 195.0),
                    Oklch::new(0.65, 0.08, 178.0),
                    Oklch::new(0.82, 0.06, 160.0),
                    Oklch::new(0.95, 0.025, 110.0),
                ],
                Oklch::new(0.76, 0.09, 60.0),
            ),
            RampName::Happy => Ramp::new(
                false,
                [
                    Oklch::new(0.42, 0.15, 355.0),
                    Oklch::new(0.62, 0.18, 22.0),
                    Oklch::new(0.75, 0.16, 55.0),
                    Oklch::new(0.87, 0.15, 92.0),
                    Oklch::new(0.97, 0.05, 100.0),
                ],
                Oklch::new(0.58, 0.12, 240.0),
            ),
            RampName::Soft => Ramp::new(
                false,
                [
                    Oklch::new(0.42, 0.05, 320.0),
                    Oklch::new(0.59, 0.06, 345.0),
                    Oklch::new(0.74, 0.06, 10.0),
                    Oklch::new(0.87, 0.04, 45.0),
                    Oklch::new(0.96, 0.015, 75.0),
                ],
                Oklch::new(0.7, 0.05, 265.0),
            ),
            RampName::Jazz => Ramp::new(
                true,
                [
                    Oklch::new(0.17, 0.025, 45.0),
                    Oklch::new(0.3, 0.07, 25.0),
                    Oklch::new(0.48, 0.09, 48.0),
                    Oklch::new(0.7, 0.11, 75.0),
                    Oklch::new(0.9, 0.05, 88.0),
                ],
                Oklch::new(0.55, 0.06, 185.0),
            ),
            RampName::Lyric => Ramp::new(
                true,
                [
                    Oklch::new(0.2, 0.04, 255.0),
                    Oklch::new(0.34, 0.06, 260.0),
                    Oklch::new(0.52, 0.07, 268.0),
                    Oklch::new(0.72, 0.055, 295.0),
                    Oklch::new(0.9, 0.03, 335.0),
                ],
                Oklch::new(0.7, 0.08, 20.0),
            ),
            RampName::Dance => Ramp::new(
                true,
                [
                    Oklch::new(0.15, 0.07, 300.0),
                    Oklch::new(0.32, 0.17, 302.0),
                    Oklch::new(0.55, 0.25, 330.0),
                    Oklch::new(0.72, 0.2, 355.0),
                    Oklch::new(0.92, 0.06, 340.0),
                ],
                Oklch::new(0.82, 0.13, 195.0),
            ),
            RampName::Burn => Ramp::new(
                true,
                [
                    Oklch::new(0.14, 0.03, 30.0),
                    Oklch::new(0.32, 0.12, 25.0),
                    Oklch::new(0.52, 0.2, 30.0),
                    Oklch::new(0.7, 0.18, 52.0),
                    Oklch::new(0.93, 0.09, 92.0),
                ],
                Oklch::new(0.6, 0.04, 250.0),
            ),
            RampName::Terracotta => Ramp::new(
                false,
                [
                    Oklch::new(0.32, 0.08, 35.0),
                    Oklch::new(0.48, 0.12, 37.0),
                    Oklch::new(0.64, 0.11, 50.0),
                    Oklch::new(0.8, 0.08, 63.0),
                    Oklch::new(0.95, 0.03, 80.0),
                ],
                Oklch::new(0.6, 0.065, 200.0),
            ),
            RampName::Celadon => Ramp::new(
                false,
                [
                    Oklch::new(0.3, 0.04, 187.0),
                    Oklch::new(0.47, 0.055, 180.0),
                    Oklch::new(0.64, 0.06, 170.0),
                    Oklch::new(0.8, 0.045, 163.0),
                    Oklch::new(0.95, 0.018, 120.0),
                ],
                Oklch::new(0.7, 0.06, 10.0),
            ),
            RampName::Wheat => Ramp::new(
                false,
                [
                    Oklch::new(0.34, 0.06, 72.0),
                    Oklch::new(0.5, 0.075, 78.0),
                    Oklch::new(0.66, 0.095, 84.0),
                    Oklch::new(0.82, 0.085, 88.0),
                    Oklch::new(0.95, 0.04, 95.0),
                ],
                Oklch::new(0.62, 0.06, 256.0),
            ),
            RampName::Lavender => Ramp::new(
                false,
                [
                    Oklch::new(0.3, 0.085, 285.0),
                    Oklch::new(0.46, 0.095, 290.0),
                    Oklch::new(0.62, 0.08, 296.0),
                    Oklch::new(0.78, 0.055, 300.0),
                    Oklch::new(0.94, 0.02, 310.0),
                ],
                Oklch::new(0.72, 0.08, 100.0),
            ),
            RampName::Coral => Ramp::new(
                false,
                [
                    Oklch::new(0.36, 0.1, 15.0),
                    Oklch::new(0.54, 0.135, 22.0),
                    Oklch::new(0.7, 0.125, 32.0),
                    Oklch::new(0.84, 0.08, 45.0),
                    Oklch::new(0.96, 0.03, 70.0),
                ],
                Oklch::new(0.62, 0.06, 190.0),
            ),
            RampName::Glacier => Ramp::new(
                false,
                [
                    Oklch::new(0.3, 0.06, 245.0),
                    Oklch::new(0.48, 0.07, 240.0),
                    Oklch::new(0.66, 0.06, 226.0),
                    Oklch::new(0.82, 0.04, 215.0),
                    Oklch::new(0.96, 0.012, 200.0),
                ],
                Oklch::new(0.72, 0.09, 35.0),
            ),
            RampName::Sakura => Ramp::new(
                false,
                [
                    Oklch::new(0.36, 0.075, 350.0),
                    Oklch::new(0.52, 0.095, 355.0),
                    Oklch::new(0.7, 0.08, 5.0),
                    Oklch::new(0.84, 0.05, 12.0),
                    Oklch::new(0.96, 0.015, 30.0),
                ],
                Oklch::new(0.62, 0.05, 160.0),
            ),
            RampName::Sage => Ramp::new(
                false,
                [
                    Oklch::new(0.3, 0.035, 140.0),
                    Oklch::new(0.46, 0.05, 135.0),
                    Oklch::new(0.62, 0.06, 128.0),
                    Oklch::new(0.8, 0.045, 118.0),
                    Oklch::new(0.95, 0.018, 100.0),
                ],
                Oklch::new(0.62, 0.075, 320.0),
            ),
            RampName::Dune => Ramp::new(
                false,
                [
                    Oklch::new(0.34, 0.05, 55.0),
                    Oklch::new(0.5, 0.06, 60.0),
                    Oklch::new(0.66, 0.06, 68.0),
                    Oklch::new(0.8, 0.05, 75.0),
                    Oklch::new(0.95, 0.02, 85.0),
                ],
                Oklch::new(0.6, 0.07, 254.0),
            ),
            RampName::Lagoon => Ramp::new(
                false,
                [
                    Oklch::new(0.3, 0.06, 222.0),
                    Oklch::new(0.48, 0.09, 210.0),
                    Oklch::new(0.66, 0.09, 200.0),
                    Oklch::new(0.82, 0.06, 195.0),
                    Oklch::new(0.96, 0.02, 190.0),
                ],
                Oklch::new(0.75, 0.11, 50.0),
            ),
            RampName::Olive => Ramp::new(
                false,
                [
                    Oklch::new(0.34, 0.055, 115.0),
                    Oklch::new(0.5, 0.075, 110.0),
                    Oklch::new(0.66, 0.095, 105.0),
                    Oklch::new(0.82, 0.09, 100.0),
                    Oklch::new(0.96, 0.035, 100.0),
                ],
                Oklch::new(0.6, 0.085, 326.0),
            ),
            RampName::Smoke => Ramp::new(
                false,
                [
                    Oklch::new(0.32, 0.012, 260.0),
                    Oklch::new(0.48, 0.012, 250.0),
                    Oklch::new(0.64, 0.012, 80.0),
                    Oklch::new(0.8, 0.013, 80.0),
                    Oklch::new(0.95, 0.008, 85.0),
                ],
                Oklch::new(0.6, 0.1, 10.0),
            ),
            RampName::DeepSea => Ramp::new(
                true,
                [
                    Oklch::new(0.15, 0.04, 240.0),
                    Oklch::new(0.3, 0.07, 225.0),
                    Oklch::new(0.48, 0.09, 205.0),
                    Oklch::new(0.68, 0.09, 195.0),
                    Oklch::new(0.9, 0.04, 190.0),
                ],
                Oklch::new(0.72, 0.11, 35.0),
            ),
            RampName::Aurora => Ramp::new(
                true,
                [
                    Oklch::new(0.14, 0.04, 250.0),
                    Oklch::new(0.28, 0.07, 210.0),
                    Oklch::new(0.48, 0.1, 175.0),
                    Oklch::new(0.7, 0.11, 160.0),
                    Oklch::new(0.92, 0.05, 145.0),
                ],
                Oklch::new(0.65, 0.1, 320.0),
            ),
            RampName::Embers => Ramp::new(
                true,
                [
                    Oklch::new(0.14, 0.03, 30.0),
                    Oklch::new(0.28, 0.08, 28.0),
                    Oklch::new(0.44, 0.12, 35.0),
                    Oklch::new(0.62, 0.13, 50.0),
                    Oklch::new(0.84, 0.09, 70.0),
                ],
                Oklch::new(0.55, 0.07, 225.0),
            ),
            RampName::Wine => Ramp::new(
                true,
                [
                    Oklch::new(0.14, 0.04, 350.0),
                    Oklch::new(0.27, 0.08, 355.0),
                    Oklch::new(0.42, 0.11, 5.0),
                    Oklch::new(0.6, 0.1, 10.0),
                    Oklch::new(0.84, 0.05, 20.0),
                ],
                Oklch::new(0.7, 0.06, 100.0),
            ),
            RampName::Rain => Ramp::new(
                true,
                [
                    Oklch::new(0.16, 0.02, 250.0),
                    Oklch::new(0.3, 0.03, 245.0),
                    Oklch::new(0.46, 0.035, 240.0),
                    Oklch::new(0.66, 0.03, 230.0),
                    Oklch::new(0.88, 0.015, 220.0),
                ],
                Oklch::new(0.75, 0.11, 70.0),
            ),
            RampName::Pine => Ramp::new(
                true,
                [
                    Oklch::new(0.14, 0.025, 170.0),
                    Oklch::new(0.27, 0.04, 165.0),
                    Oklch::new(0.42, 0.05, 155.0),
                    Oklch::new(0.62, 0.05, 140.0),
                    Oklch::new(0.86, 0.03, 120.0),
                ],
                Oklch::new(0.7, 0.08, 40.0),
            ),
            RampName::Amethyst => Ramp::new(
                true,
                [
                    Oklch::new(0.15, 0.06, 295.0),
                    Oklch::new(0.3, 0.11, 295.0),
                    Oklch::new(0.46, 0.13, 300.0),
                    Oklch::new(0.66, 0.1, 310.0),
                    Oklch::new(0.88, 0.04, 320.0),
                ],
                Oklch::new(0.78, 0.09, 85.0),
            ),
            RampName::Verdigris => Ramp::new(
                true,
                [
                    Oklch::new(0.16, 0.03, 70.0),
                    Oklch::new(0.32, 0.05, 100.0),
                    Oklch::new(0.5, 0.07, 170.0),
                    Oklch::new(0.7, 0.08, 180.0),
                    Oklch::new(0.9, 0.035, 175.0),
                ],
                Oklch::new(0.62, 0.1, 30.0),
            ),
        }
    }
}

/// The built-in ramps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RampName {
    /// Violet through rose to a pale morning gold.
    Dawn,
    /// Deep sky blue up to a warm white.
    Day,
    /// Plum through coral to evening amber, on a dark ground.
    Dusk,
    /// Navy up to a cool street-light cyan, on a dark ground.
    Night,
    /// Indigo through violet to magenta, on a dark ground.
    Midnight,
    /// Brick red through orange to a hot yellow.
    Energy,
    /// Slate teal up to a pale green-white.
    Relax,
    /// Raspberry through tangerine to lemon.
    Happy,
    /// Mauve through dusty pink to cream.
    Soft,
    /// Smoky brown up to brass, on a dark ground.
    Jazz,
    /// Blue-grey up to a faded lilac, on a dark ground.
    Lyric,
    /// Ultraviolet through hot pink, on a dark ground.
    Dance,
    /// Charcoal through red to flame yellow, on a dark ground.
    Burn,
    /// Terracotta.
    Terracotta,
    /// Celadon.
    Celadon,
    /// Wheat.
    Wheat,
    /// Lavender.
    Lavender,
    /// Coral.
    Coral,
    /// Glacier.
    Glacier,
    /// Sakura.
    Sakura,
    /// Sage.
    Sage,
    /// Dune.
    Dune,
    /// Lagoon.
    Lagoon,
    /// Olive grove.
    Olive,
    /// Smoke.
    Smoke,
    #[serde(rename = "deepsea")]
    /// Deep sea, on a dark ground.
    DeepSea,
    /// Aurora, on a dark ground.
    Aurora,
    /// Embers, on a dark ground.
    Embers,
    /// Wine, on a dark ground.
    Wine,
    /// Rainy night, on a dark ground.
    Rain,
    /// Pine night, on a dark ground.
    Pine,
    /// Amethyst, on a dark ground.
    Amethyst,
    /// Verdigris, on a dark ground.
    Verdigris,
}

impl RampName {
    /// Every built-in ramp: the station defaults first, then the library.
    pub const ALL: [RampName; 33] = [
        RampName::Dawn,
        RampName::Day,
        RampName::Dusk,
        RampName::Night,
        RampName::Midnight,
        RampName::Energy,
        RampName::Relax,
        RampName::Happy,
        RampName::Soft,
        RampName::Jazz,
        RampName::Lyric,
        RampName::Dance,
        RampName::Burn,
        RampName::Terracotta,
        RampName::Celadon,
        RampName::Wheat,
        RampName::Lavender,
        RampName::Coral,
        RampName::Glacier,
        RampName::Sakura,
        RampName::Sage,
        RampName::Dune,
        RampName::Lagoon,
        RampName::Olive,
        RampName::Smoke,
        RampName::DeepSea,
        RampName::Aurora,
        RampName::Embers,
        RampName::Wine,
        RampName::Rain,
        RampName::Pine,
        RampName::Amethyst,
        RampName::Verdigris,
    ];
}

/// A ramp resolved into OKLab colours.
pub(crate) struct Palette {
    pub dark: bool,
    stops: [Lab64; 5],
    pub acc: Lab64,
    pub bg: Lab64,
    pub ink: Lab64,
}

impl Palette {
    pub(crate) fn new(ramp: &Ramp) -> Self {
        let stops = ramp.stops.map(|s| oklch(s.l, s.c, s.h));
        let acc = oklch(ramp.accent.l, ramp.accent.c, ramp.accent.h);
        let mut p = Self {
            dark: ramp.dark,
            stops,
            acc,
            bg: [0.0; 3],
            ink: [0.0; 3],
        };
        if p.dark {
            p.bg = p.at(0.03);
            p.ink = p.at(1.0);
        } else {
            p.bg = p.at(0.9);
            p.ink = mix64(p.at(0.0), [0.16, 0.0, 0.0], 0.5);
        }
        p
    }

    /// The colour at `t` along the ramp, 0 the darkest stop and 1 the lightest.
    pub(crate) fn at(&self, t: f64) -> Lab64 {
        let t = t.clamp(0.0, 1.0) * 4.0;
        let i = (t as usize).min(3);
        mix64(self.stops[i], self.stops[i + 1], t - i as f64)
    }

    /// [`Palette::at`] in single precision, for per-pixel work.
    #[inline]
    pub(crate) fn at32(&self, t: f32) -> crate::color::Lab {
        let t = t.clamp(0.0, 1.0) * 4.0;
        let i = (t as usize).min(3);
        let (a, b) = (self.stops[i], self.stops[i + 1]);
        let f = t - i as f32;
        [
            a[0] as f32 + (b[0] - a[0]) as f32 * f,
            a[1] as f32 + (b[1] - a[1]) as f32 * f,
            a[2] as f32 + (b[2] - a[2]) as f32 * f,
        ]
    }

    /// The list for a dark ramp or the one for a light ramp.
    pub(crate) fn pick4<'a>(&self, dark: &'a [f64], light: &'a [f64]) -> &'a [f64] {
        if self.dark { dark } else { light }
    }

    /// `light` on a light ramp and `dark` on a dark one.
    pub(crate) fn pick(&self, dark: f64, light: f64) -> f64 {
        if self.dark { dark } else { light }
    }
}
