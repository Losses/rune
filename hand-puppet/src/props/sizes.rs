//! How large things are and where they sit in a hand. A glove with thick fingers holds thicker
//! things, and holds them elsewhere.

use crate::math::{Vec3, vec3};
use crate::style::Style;

/// All lengths of a pencil are metres.
#[derive(Debug)]
pub(super) struct PencilSize {
    pub radius: f32,
    pub length: f32,
    /// How long the sharpened end is.
    pub nose: f32,
    /// How far the lead is from the fingers.
    pub lead: f32,
}

#[derive(Debug)]
pub(super) struct WandSize {
    pub radius: f32,
    /// How far it reaches out of the fist, above and below, in metres.
    pub above: f32,
    pub below: f32,
    /// How long its light ends are.
    pub cap: f32,
}

#[derive(Debug)]
pub(super) struct CardSize {
    pub width: f32,
    pub height: f32,
    /// How deep it is between the fingers, in metres, and how far aside, in widths.
    pub grip: f32,
    pub aside: f32,
}

#[derive(Debug)]
pub(super) struct FlowerSize {
    /// How far the head is from the fingers, in metres.
    pub stalk: f32,
    /// How long a petal is, and the radius of the middle, in metres.
    pub petal: f32,
    pub heart: f32,
    /// How thick the line of the stalk is.
    pub stem: f32,
}

#[derive(Debug)]
pub(super) struct BrushSize {
    /// The metres of a millimetre.
    pub scale: f32,
    /// How wide a stroke is, in metres.
    pub wide: f32,
}

#[derive(Debug)]
pub(super) struct CarrotSize {
    pub scale: f32,
    /// How far along the fingers it lies, in metres.
    pub along: f32,
}

#[derive(Debug)]
pub(super) struct LampSize {
    pub scale: f32,
    /// How far aside the bulb and the cord hang and how high the socket is, in metres.
    pub bulb: f32,
    pub cord: f32,
    pub socket: f32,
    /// How high the knob of the cord hangs, and its radius.
    pub knob_high: f32,
    pub knob: f32,
}

#[derive(Debug)]
pub(super) struct CigarSize {
    pub scale: f32,
    /// How far along the middle finger it lies and how far over it, in metres.
    pub along: f32,
    pub gap: f32,
    /// How far it points forward.
    pub tilt: f32,
    /// Half the width of the smoke, in metres.
    pub puff: f32,
}

/// A thing on the wall or on the desk.
#[derive(Debug)]
pub(super) struct FixedSize {
    /// Where it is for a hand that is not mirrored.
    pub at: Vec3,
    pub scale: f32,
}

#[derive(Debug)]
pub(super) struct VesselSize {
    pub scale: f32,
    /// How thick the wall and the handle are, in millimetres of the vessel.
    pub wall: f32,
    pub rod: f32,
    /// How much farther out the handle is than it was drawn, so that fingers fit through.
    pub handle_out: f32,
}

#[derive(Debug)]
pub(super) struct Sizes {
    pub pencil: PencilSize,
    /// Where the end of a pencil lies in the palm, between the thumb and the index finger.
    pub web: Vec3,
    pub wand: WandSize,
    pub card: CardSize,
    pub flower: FlowerSize,
    pub tea: VesselSize,
    pub vase: VesselSize,
    pub brush: BrushSize,
    pub carrot: CarrotSize,
    pub lamp: LampSize,
    pub cigar: CigarSize,
    pub switch: FixedSize,
    pub button: FixedSize,
    /// How large pearls and grains of salt are.
    pub pearls: f64,
    pub salt: f32,
}

const DRESS: Sizes = Sizes {
    pencil: PencilSize {
        radius: 0.0042,
        length: 0.158,
        nose: 0.017,
        lead: 0.042,
    },
    web: vec3(0.062, 0.026, -0.066),
    wand: WandSize {
        radius: 0.0052,
        above: 0.150,
        below: 0.062,
        cap: 0.030,
    },
    card: CardSize {
        width: 0.060,
        height: 0.086,
        grip: 0.012,
        aside: 0.10,
    },
    flower: FlowerSize {
        stalk: 0.104,
        petal: 0.0370,
        heart: 0.0095,
        stem: 1.7,
    },
    tea: VesselSize {
        scale: 0.00095,
        wall: 2.0,
        rod: 2.7,
        handle_out: 1.06,
    },
    vase: VesselSize {
        scale: 0.00092,
        wall: 2.2,
        rod: 4.6,
        handle_out: 1.35,
    },
    brush: BrushSize {
        scale: 0.001,
        wide: 0.0145,
    },
    carrot: CarrotSize {
        scale: 0.001,
        along: 0.034,
    },
    lamp: LampSize {
        scale: 0.00086,
        bulb: -0.016,
        cord: 0.060,
        socket: 0.158,
        knob_high: 0.056,
        knob: 0.0046,
    },
    cigar: CigarSize {
        scale: 0.001,
        along: 0.050,
        gap: 0.0148,
        tilt: 0.24,
        puff: 0.0025,
    },
    switch: FixedSize {
        at: vec3(0.060, 0.008, -0.006),
        scale: 0.00114,
    },
    button: FixedSize {
        at: vec3(0.026, -0.078, 0.006),
        scale: 0.00112,
    },
    pearls: 1.0,
    salt: 1.0,
};

const TOON: Sizes = Sizes {
    pencil: PencilSize {
        radius: 0.0072,
        length: 0.172,
        nose: 0.026,
        lead: 0.058,
    },
    web: vec3(0.090, 0.036, -0.062),
    wand: WandSize {
        radius: 0.0084,
        above: 0.150,
        below: 0.066,
        cap: 0.034,
    },
    card: CardSize {
        width: 0.068,
        height: 0.096,
        grip: 0.012,
        aside: 0.12,
    },
    flower: FlowerSize {
        stalk: 0.108,
        petal: 0.0400,
        heart: 0.0125,
        stem: 1.45,
    },
    tea: VesselSize {
        scale: 0.00104,
        wall: 2.8,
        rod: 3.8,
        handle_out: 1.30,
    },
    vase: VesselSize {
        scale: 0.00094,
        wall: 3.0,
        rod: 6.0,
        handle_out: 1.62,
    },
    brush: BrushSize {
        scale: 0.00122,
        wide: 0.0185,
    },
    carrot: CarrotSize {
        scale: 0.00114,
        along: 0.036,
    },
    lamp: LampSize {
        scale: 0.00090,
        bulb: -0.014,
        cord: 0.058,
        socket: 0.138,
        knob_high: 0.034,
        knob: 0.0060,
    },
    cigar: CigarSize {
        scale: 0.00116,
        along: 0.043,
        gap: 0.0185,
        tilt: 0.22,
        puff: 0.0032,
    },
    switch: FixedSize {
        at: vec3(0.052, 0.004, -0.006),
        scale: 0.00130,
    },
    button: FixedSize {
        at: vec3(0.022, -0.076, 0.006),
        scale: 0.00128,
    },
    pearls: 1.10,
    salt: 1.25,
};

impl Sizes {
    pub fn of(style: Style) -> &'static Self {
        style.pick(&DRESS, &TOON)
    }
}
