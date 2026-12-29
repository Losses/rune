//! The shapes a hand can take, in degrees. Where fingers touch, the angles were solved against the
//! cloth so that they meet without going through each other, so every glove has its own.

pub mod dress;
pub mod toon;

use crate::hand::LEFT;

/// The angles of one finger: the bends of its three joints, how far it spreads towards the little
/// finger, how much it leans and how much it rolls. For the thumb: how far its base spreads, how
/// far it reaches in front of the palm, how much it rolls, and the bends of its other two joints.
pub type Digit = [f32; 6];

/// The thumb and the four fingers after it.
pub type Shape = [Digit; 5];

/// Every shape the hands of a glove know.
pub struct Shapes {
    // Hands at rest.
    pub rest_left: Shape,
    pub rest_right: Shape,
    pub relaxed: Shape,
    // Open hands.
    pub open: Shape,
    pub fan: Shape,
    pub flat: Shape,
    pub halt: Shape,
    pub level: Shape,
    pub edge: Shape,
    pub salute: Shape,
    pub paper: Shape,
    pub please: Shape,
    pub press: Shape,
    pub hang: Shape,
    pub drop: Shape,
    pub vulcan: Shape,
    // Fists.
    pub curl: Shape,
    pub fist: Shape,
    pub tucked: Shape,
    pub thumb_in: Shape,
    pub thumb_up: Shape,
    pub paw: Shape,
    pub handle: Shape,
    // Counting and pointing.
    pub point: Shape,
    pub two: Shape,
    pub three: Shape,
    pub four: Shape,
    pub wag: Shape,
    pub point_at_you: Shape,
    pub idea: Shape,
    pub gun: Shape,
    pub scissors: Shape,
    pub two_together: Shape,
    pub tap: Shape,
    pub tap_in: Shape,
    pub tap_up: Shape,
    pub dab: Shape,
    pub dab_up: Shape,
    pub dab_in: Shape,
    // Signs.
    pub ok: Shape,
    pub rock: Shape,
    pub love_you: Shape,
    pub phone: Shape,
    pub crossed: Shape,
    pub middle_up: Shape,
    pub bit_ready: Shape,
    pub bit: Shape,
    pub small_heart_ready: Shape,
    pub small_heart: Shape,
    // Snapping and flicking.
    pub snap_ready: Shape,
    pub snap_hold: Shape,
    pub snap_slip: Shape,
    pub snap_done: Shape,
    pub flick_ready: Shape,
    pub flick_hold: Shape,
    pub flick_done: Shape,
    // Calling over.
    pub beckon_up: Shape,
    pub beckon_in: Shape,
    pub come: Shape,
    pub come_in: Shape,
    // Picking up and holding.
    pub pinch_ready: Shape,
    pub pinch: Shape,
    pub pinch_off: Shape,
    pub take_ready: Shape,
    pub take: Shape,
    pub take_rub: Shape,
    pub spin: Shape,
    pub rub_back: Shape,
    pub rub: Shape,
    pub rub_forth: Shape,
    pub hold_stem: Shape,
    pub hold_cup: Shape,
    pub hold_brush: Shape,
    pub hold_cigar: Shape,
    pub hold_carrot: Shape,
    pub throw_carrot: Shape,
    pub hold_card: Shape,
    pub pluck: Shape,
    pub pluck_ready: Shape,
    // Grabbing.
    pub claw: Shape,
    pub claw_ready: Shape,
    pub creep: Shape,
    pub grab: Shape,
    pub grab_ready: Shape,
    pub seize_ready: Shape,
    pub seize: Shape,
    pub walk: Shape,
    // Both hands together.
    pub steeple: Shape,
    pub steeple_in: Shape,
    pub heart_ready: Shape,
    pub heart: Shape,
    pub pray: Shape,
    pub applaud_palm: Shape,
    pub applaud_fingers: Shape,
    pub cup: Shape,
    pub triangle: Shape,
    pub horn: Shape,
    pub dome: Shape,
    pub wrap: Shape,
    pub beak: Shape,
    pub beak_open: Shape,
    pub lace: Shape,
    pub lace_ready: Shape,
    pub poke: Shape,
    pub hook: Shape,
    pub hook_ready: Shape,
    pub shock_curled: Shape,
    pub shock_flat: Shape,
    pub shake_ready: Shape,
    pub shake_reach_a: Shape,
    pub shake_reach_b: Shape,
    pub shake_close_a: Shape,
    pub shake_close_b: Shape,
    pub shake_a: Shape,
    pub shake_b: Shape,
    // The book of poses.
    pub offer: Shape,
    pub loose_point: Shape,
    pub loose_palm: Shape,
    pub curled_side: Shape,
    pub limp: Shape,
    pub four_closed: Shape,
    pub hooked_index: Shape,
    pub reach: Shape,
    pub loose_fist: Shape,
    pub drooping: Shape,
    pub two_spread: Shape,
    pub tray: Shape,
    pub fingers_together: Shape,
    pub fan_wide: Shape,
    pub gun_wide: Shape,
    pub half_fist: Shape,
    pub glass: Shape,
    pub half_claw: Shape,
    pub hanging: Shape,
    pub soft_point: Shape,
    pub cupped: Shape,
    pub cupped_side: Shape,
    pub cupped_up: Shape,
    pub scout: Shape,
    pub little_up: Shape,
    pub rhombus: Shape,
    pub heart_high: Shape,
    pub heart_bent: Shape,
}

impl Shapes {
    /// The shape of a hand between the acts.
    pub fn rest(&self, hand: usize) -> &Shape {
        if hand == LEFT {
            &self.rest_left
        } else {
            &self.rest_right
        }
    }
}
