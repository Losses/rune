//! The gloves the hand can wear.

use crate::deco::Decoration;
use crate::raster::Palette;

/// A glove: its name, its colours and what its index finger wears.
#[derive(Clone, Copy, Debug)]
pub struct Skin {
    pub name: &'static str,
    pub palette: Palette,
    pub decoration: Decoration,
}

/// All gloves. Every coloured one has a decoration of its own and the white one has none. The place
/// in the list is the number of a skin outside of the crate.
pub const SKINS: [Skin; 8] = [
    CLASSIC,
    Skin {
        name: "Sakura",
        palette: Palette {
            cloth: [0.985, 0.792, 0.832],
            lining: [0.560, 0.310, 0.375],
            ink: [0.215, 0.075, 0.115],
            seam: [0.800, 0.500, 0.565],
        },
        decoration: Decoration::Bow,
    },
    Skin {
        name: "Strawberry",
        palette: Palette {
            cloth: [0.925, 0.355, 0.360],
            lining: [0.450, 0.110, 0.140],
            ink: [0.170, 0.025, 0.045],
            seam: [0.655, 0.165, 0.200],
        },
        decoration: Decoration::Cap,
    },
    Skin {
        name: "Butter",
        palette: Palette {
            cloth: [0.992, 0.862, 0.470],
            lining: [0.560, 0.410, 0.125],
            ink: [0.190, 0.115, 0.020],
            seam: [0.790, 0.600, 0.215],
        },
        decoration: Decoration::Tie,
    },
    Skin {
        name: "Mint",
        palette: Palette {
            cloth: [0.655, 0.890, 0.770],
            lining: [0.200, 0.430, 0.345],
            ink: [0.030, 0.140, 0.110],
            seam: [0.355, 0.640, 0.520],
        },
        decoration: Decoration::Scarf,
    },
    Skin {
        name: "Sky",
        palette: Palette {
            cloth: [0.610, 0.815, 0.960],
            lining: [0.185, 0.370, 0.520],
            ink: [0.030, 0.105, 0.190],
            seam: [0.330, 0.565, 0.750],
        },
        decoration: Decoration::Fish,
    },
    Skin {
        name: "Lavender",
        palette: Palette {
            cloth: [0.795, 0.735, 0.960],
            lining: [0.375, 0.310, 0.560],
            ink: [0.105, 0.065, 0.215],
            seam: [0.560, 0.480, 0.760],
        },
        decoration: Decoration::Ruby,
    },
    Skin {
        name: "Midnight",
        palette: Palette {
            cloth: [0.285, 0.345, 0.590],
            lining: [0.115, 0.140, 0.290],
            ink: [0.030, 0.035, 0.100],
            seam: [0.500, 0.565, 0.810],
        },
        decoration: Decoration::Eyes,
    },
];

/// The plain white glove. What the hands hold has its colours too, whatever they wear.
pub const CLASSIC: Skin = Skin {
    name: "Classic",
    palette: Palette {
        cloth: [0.972, 0.962, 0.932],
        lining: [0.42, 0.42, 0.39],
        ink: [0.085, 0.080, 0.070],
        seam: [0.665, 0.655, 0.620],
    },
    decoration: Decoration::None,
};
