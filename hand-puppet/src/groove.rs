//! How the hand moves to the music all the time: open, it waves from one side to the other and is
//! there on every beat. It is a hose: what is farther from its cuff goes later and farther, and it
//! gets a little flat whenever it lands. All of it is a loop that never stops, and a plain function
//! of a clock, so that it cannot jump.

use std::f64::consts::PI;

use crate::arms::Arm;
use crate::hand::Swing;
use crate::script::ease;

/// Where the loop is, in bounces. The hand lands at the whole numbers.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pulse {
    clock: f64,
}

/// How much later than the cuff each part of the hand goes, in bounces.
const HAND: f64 = 0.08;
const WRIST: f64 = 0.17;
const FINGERS: f64 = 0.27;
/// How much later every finger goes than the one beside it.
const NEXT: f64 = 0.03;

impl Pulse {
    /// The part of a bounce in which the hand falls.
    const FALLS: f64 = 0.45;

    pub fn at(clock: f64) -> Self {
        Self { clock }
    }

    /// How far down what goes `late` is: 1 where it lands and 0 at the top. It stops gently at
    /// both.
    fn down(&self, late: f64) -> f32 {
        let since = (self.clock - late).rem_euclid(1.0);
        let rises = 1.0 - Self::FALLS;
        if since < rises {
            1.0 - ease((since / rises) as f32)
        } else {
            ease(((since - rises) / Self::FALLS) as f32)
        }
    }

    /// To which side what goes `late` is, from -1 to 1: there on one landing and back on the next.
    fn side(&self, late: f64) -> f32 {
        ((self.clock - late) * PI).cos() as f32
    }
}

/// How the hand is held while it waves: its palm looks out of the picture.
pub const HOLD: Arm = [-84.0, -50.0, 12.0, -3.0, 0.0, 188.0, 0.0, 0.0];

/// What the music does to the hand. `strength` is 1 for lively music.
pub fn swing(pulse: &Pulse, strength: f32) -> Swing {
    let finger = |f: usize| FINGERS + f as f64 * NEXT;
    let fingers = [0, 1, 2, 3, 4].map(finger);
    let across = 21.0 * pulse.side(0.0);
    let up = 11.0 * (0.5 - pulse.down(0.0));
    let lean = -15.0 * pulse.side(HAND);
    let wrist = -5.0 * pulse.down(WRIST);
    let aside = 15.0 * pulse.side(WRIST);
    Swing {
        arm: [across, up, 0.0, lean, 0.0, 0.0, wrist, aside],
        bend: fingers.map(|late| 9.0 * pulse.down(late)),
        bow: fingers.map(|late| 15.0 * pulse.side(late)),
        flat: 0.05 * pulse.down(0.04),
    }
    .times(strength)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hand::held;

    const FPS: f64 = 60.0;
    /// How many bounces there are in a second at the fastest.
    const PACE: f64 = 2.3;

    /// Where the cuff and the fingertips are over sixteen bounces, in millimetres.
    fn dance() -> Vec<[f32; 4]> {
        (0..(16.0 * FPS / PACE) as usize)
            .map(|i| {
                let swing = swing(&Pulse::at(i as f64 / FPS * PACE), 1.0);
                let palm = held(&std::array::from_fn(|c| HOLD[c] + swing.arm[c])).1;
                let tips = palm.at - palm.z * 0.1;
                [palm.at.x, palm.at.y, tips.x, tips.y].map(|v| v * 1000.0)
            })
            .collect()
    }

    #[test]
    fn it_waves_far_and_bounces_a_little() {
        let seen = dance();
        for (what, least, most) in [(1, 8.0, 20.0), (2, 80.0, 140.0)] {
            let of = seen.iter().map(|p| p[what]);
            let (low, high) = of.fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
            let far = high - low;
            assert!(far > least && far < most, "{what}: {low} to {high}");
        }
    }

    #[test]
    fn nothing_ever_jerks() {
        for w in dance().windows(3) {
            for k in 0..4 {
                let jolt = (w[2][k] - 2.0 * w[1][k] + w[0][k]).abs();
                assert!(jolt < 3.0, "{jolt} mm in {k}");
            }
        }
    }

    #[test]
    fn it_lands_on_every_beat_on_the_other_side() {
        for beat in 0..16 {
            let near = |by: f64| Pulse::at(f64::from(beat) + by);
            assert!((near(0.0).down(0.0) - 1.0).abs() < 1e-3);
            assert!(near(-0.12).down(0.0) < 0.95 && near(0.12).down(0.0) < 0.95);
            let (one, next) = (near(0.0).side(0.0), near(1.0).side(0.0));
            assert!((one + next).abs() < 1e-3 && one.abs() > 0.99);
        }
    }

    #[test]
    fn the_fingers_follow_the_hand() {
        // The hand is on its way back already when the fingers get to the side.
        let farthest = |of: &dyn Fn(f64) -> f32| {
            (0..200)
                .map(|i| f64::from(i) / 100.0 - 0.5)
                .max_by(|a, b| of(*a).total_cmp(&of(*b)))
                .unwrap_or_default()
        };
        let swing = |at: f64| swing(&Pulse::at(at + 16.0), 1.0);
        let cuff = farthest(&|at| swing(at).arm[0]);
        let wrist = farthest(&|at| swing(at).arm[7]);
        let fingers = farthest(&|at| swing(at).bow[2]);
        assert!(cuff < wrist - 0.1 && wrist < fingers - 0.1);
    }
}
