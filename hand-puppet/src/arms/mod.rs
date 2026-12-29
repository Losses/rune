//! Where an arm holds the hand.

pub mod dress;
pub mod toon;

/// Millimetres: across, up and towards the eye. Then degrees: how far the forearm leans to the
/// side, how far it tips forward, how far it is turned (at 180 the palm faces the eye, at 270 the
/// thumb does and at 0 the back of the hand), how far the wrist bends back and how far sideways.
pub type Arm = [f32; 8];

/// Where the left and the right hand hang at rest.
pub const REST: [Arm; 2] = [
    [-118.0, -44.0, 0.0, -10.0, 0.0, 231.0, 0.0, 0.0],
    [-114.0, -54.0, 4.0, -11.0, 0.0, 226.0, 3.0, 0.0],
];
/// Out of the way of the hand that acts, and farther out of the way.
pub const ASIDE_FOR_OTHER: Arm = [-128.0, -54.0, -10.0, -11.0, 0.0, 233.0, 3.0, 0.0];
pub const AWAY: Arm = [-140.0, -66.0, -18.0, -4.0, 0.0, 232.0, 2.0, 0.0];

/// Where the arms of a glove hold the hand in the acts.
pub struct Arms {
    pub wag: Arm,
    pub steeple: Arm,
    pub steeple_in: Arm,
    pub heart: Arm,
    pub pray: Arm,
    pub ok: Arm,
    pub gun: Arm,
    pub punch: Arm,
    pub please: Arm,
    pub phone: Arm,
    pub aside: Arm,
    pub shoo: Arm,
    pub cup: Arm,
    pub switch_down: Arm,
    pub switch_up: Arm,
    pub dab: Arm,
    pub pull_cord: Arm,
    pub hold_carrot: Arm,
    pub small_heart: Arm,
    pub applaud_palm: Arm,
    pub applaud_fingers: Arm,
    pub hook_a: Arm,
    pub hook_b: Arm,
    pub shake_a: Arm,
    pub shake_b: Arm,
    pub hold_vase: Arm,
    pub hold_cigar: Arm,
    pub hold_brush: Arm,
    pub hold_cup: Arm,
    pub pluck: Arm,
    pub poke: Arm,
    pub seize: Arm,
    pub creep: Arm,
    pub idea: Arm,
    pub press: Arm,
    pub hold_flower: Arm,
    pub shock_curled: Arm,
    pub shock_flat: Arm,
    pub point_at_you: Arm,
    pub wand: Arm,
    pub card: Arm,
    pub grab: Arm,
    pub held: Arm,
    pub lace_a: Arm,
    pub lace_b: Arm,
    pub write: Arm,
    pub spin: Arm,
    pub walk: Arm,
    pub salt: Arm,
    pub thumb_down: Arm,
    pub come: Arm,
    pub point_down: Arm,
    pub so_so: Arm,
    pub chop: Arm,
    pub salute: Arm,
    pub drop: Arm,
    pub triangle: Arm,
    pub guns: Arm,
    pub rock_paper_scissors: Arm,
    pub shout: Arm,
    pub cover: Arm,
    pub rub: Arm,
    pub bump: Arm,
    pub wrap: Arm,
    pub wrapped_fist: Arm,
    pub talk: Arm,
    pub rhombus: Arm,
    pub heart_high: Arm,
    pub heart_bent: Arm,
}
