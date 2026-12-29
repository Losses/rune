//! Acts of two hands.

use super::palms_give;
use crate::arms::{ASIDE_FOR_OTHER, Arm, REST};
use crate::hand::{INDEX, LEFT, LITTLE, MIDDLE, RIGHT, RING, THUMB, channel::*, sway, wave};
use crate::math::vec3;
use crate::props::Spark;
use crate::puppet::Puppet;
use crate::script::{closing, each_finger, ease, off, opening};
use crate::shapes::{Digit, Shape};
use crate::style::Style;

/// All ten fingertips meet and press twice, as if there were a mirror.
pub fn steeple(p: &mut Puppet) -> f64 {
    p.both_busy();
    let (hold, pressed) = (p.arms.steeple, p.arms.steeple_in);
    p.together(|p, h| {
        p.arm(
            h,
            0.0,
            off(hold, [-22.0, 0.0, 0.0, 4.0, 0.0, -8.0, 4.0]),
            8.0,
        );
        p.shape(h, 0.05, &p.shapes.steeple, opening(9.5).lag(0.02));
        p.steady(h, 0.30);
        p.arm(h, 0.48, hold, (9.0, 1.0));
        p.meet(h, 0.66, false, 0.0);
        for t in [1.05, 1.75] {
            p.arm(h, t, pressed, (9.0, 0.95));
            p.shape(
                h,
                t,
                &p.shapes.steeple_in,
                closing(9.0).lag(0.0).damping(0.95),
            );
            p.arm(h, t + 0.36, hold, (8.5, 0.95));
            p.shape(
                h,
                t + 0.36,
                &p.shapes.steeple,
                closing(8.5).lag(0.0).damping(0.95),
            );
        }
        p.part(h, 2.56);
        p.arm(
            h,
            2.56,
            off(hold, [-20.0, 2.0, 0.0, 3.0, 0.0, -12.0, 8.0]),
            9.0,
        );
        p.back(h, 2.80, 7.5);
    });
    3.6
}

/// When the heart of [`heart`] beats.
pub const HEARTBEATS: [f64; 2] = [1.15, 1.42];

/// Each hand is half of a heart, and it beats twice.
pub fn heart(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.heart;
    p.together(|p, h| {
        p.arm(h, 0.0, off(hold, [-26.0, -8.0, 0.0, 8.0, 0.0, -10.0]), 8.0);
        p.shape(h, 0.05, &p.shapes.heart_ready, closing(9.5).lag(0.022));
        p.steady(h, 0.34);
        p.shape(
            h,
            0.50,
            &p.shapes.heart,
            closing(11.0).lag(0.012).damping(0.95),
        );
        p.arm(h, 0.52, hold, (10.0, 1.0));
        p.meet(h, 0.72, false, 0.0);
        for t in HEARTBEATS {
            p.arm(h, t, off(hold, [0.0, 5.0, 12.0]), (16.0, 0.8));
            p.arm(h, t + 0.12, hold, (13.0, 0.8));
        }
        p.part(h, 2.22);
        p.arm(
            h,
            2.22,
            off(hold, [-22.0, 0.0, 0.0, 6.0, 0.0, -14.0, 4.0]),
            9.0,
        );
        p.shape(h, 2.24, &p.shapes.relaxed, opening(8.0).lag(0.03));
        p.back(h, 2.48, 7.5);
    });
    3.25
}

/// The palms lie flat against each other from the heel to the tips, and bow twice.
pub fn pray(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.pray;
    let give = palms_give(p.style);
    p.look(0.12, 40.0, 3.0, 5.0);
    p.together(|p, h| {
        p.arm(
            h,
            0.0,
            off(hold, [-46.0, 2.0, 0.0, 6.0, 0.0, -14.0, 6.0]),
            8.0,
        );
        p.shape(h, 0.05, &p.shapes.pray, opening(9.5).lag(0.02));
        p.steady(h, 0.30);
        p.arm(h, 0.42, hold, (11.0, 1.0));
        p.meet(h, 0.56, true, give);
        for t in [1.10, 1.78] {
            p.arm(h, t, off(hold, [0.0, -9.0, 10.0, 0.0, 22.0]), (8.5, 0.95));
            p.arm(h, t + 0.34, hold, (8.0, 0.95));
        }
        p.part(h, 2.56);
        p.arm(
            h,
            2.56,
            off(hold, [-40.0, 0.0, 0.0, 6.0, 0.0, -16.0, 6.0]),
            9.0,
        );
        p.unsink(h, 2.78);
        p.back(h, 2.76, 7.5);
    });
    p.look(2.50, 0.0, 0.0, 5.0);
    3.55
}

/// When the hands of [`clap`] meet.
pub const CLAPS: [f64; 7] = [0.62, 1.05, 1.45, 1.80, 2.11, 2.40, 2.68];

/// Blows that follow each other: when they land, how far the hands open before each and how long
/// they stay together.
struct Blows<'a> {
    times: &'a [f64],
    wide: &'a [f32],
    stays: f64,
}

impl Blows<'_> {
    /// How the hands ring after the last blow: `hz` in radians a second, dying away with `fade`.
    fn ring(&self, t: f64, hz: f32, fade: f32) -> f32 {
        self.since(t)
            .filter(|&q| q > 0.0)
            .map_or(0.0, |q| (q * hz).sin() * (-q * fade).exp())
    }

    /// How hard the palms are pressed after the last blow.
    fn pressed(&self, t: f64) -> f32 {
        self.since(t).map_or(0.0, |q| (-q * 26.0).exp())
    }

    /// How long ago the last blow was, when it was less than 0.3 seconds ago.
    fn since(&self, t: f64) -> Option<f32> {
        let last = self.times.iter().rev().find(|&&b| t >= b)?;
        (t < last + 0.3).then_some((t - last) as f32)
    }

    /// The blow before `t` and the time the hands part after it.
    fn parted(&self, t: f64) -> Option<(usize, f64)> {
        let i = self.times.iter().rposition(|&b| t >= b)?;
        Some((i, self.times[i] + self.stays))
    }
}

/// Claps seven times, faster and faster. The hands swing about the elbows; the wrists come later
/// and the fingers last of all.
pub fn clap(p: &mut Puppet) -> f64 {
    p.both_busy();
    let give = palms_give(p.style);
    // How far the fingers trail behind, how flat a blow presses the palms and how far they give.
    let (trails, squeeze, slack) = p.style.pick((28.0, 2.2, 0.0025), (40.0, 4.0, 0.0045));
    let blows = Blows {
        times: &CLAPS,
        wide: &[1.0, 1.0, 0.94, 0.84, 0.76, 0.70, 0.92],
        stays: 0.10,
    };
    let end = 3.02;
    p.look(0.08, 40.0, 6.0, 5.0);
    let hold = [3.0, -3.0].map(|d| {
        let arm = off(p.arms.rub, [0.0, -d, 0.0, 0.0, -d]);
        let across = (give - p.breadth(&p.shapes.pray, &arm)) * 1000.0;
        off(arm, [across])
    });
    // How far the hands are apart: 1 is wide open and 0 together.
    let apart = |t: f64| -> f32 {
        let Some((i, parted)) = blows.parted(t) else {
            let u = ((blows.times[0] - t) / 0.17).clamp(0.0, 1.0) as f32;
            return 1.0 - (1.0 - u).powf(2.3);
        };
        if t <= parted {
            return 0.0;
        }
        let next = blows
            .times
            .get(i + 1usize)
            .copied()
            .unwrap_or(parted + 0.62);
        let widest = parted + (next - parted) * 0.56;
        let u = if t < widest {
            1.0 - (1.0 - ((t - parted) / (widest - parted)) as f32).powf(2.2)
        } else {
            1.0 - (((t - widest) / (next - widest)).min(1.0) as f32).powf(2.3)
        };
        blows.wide[i] * u
    };
    let pose = |h: usize, t: f64| -> Arm {
        let (wide, before, ring) = (apart(t), apart(t - 0.016), blows.ring(t, 46.0, 17.0));
        off(
            hold[h],
            [
                -48.0 * wide + squeeze * blows.pressed(t),
                9.0 * wide - 11.0 * ring,
                -5.0 * wide + 4.0 * ring,
                13.0 * wide,
                5.0 * ring,
                -7.0 * wide,
                22.0 * before,
            ],
        )
    };
    p.together(|p, h| {
        p.arm(h, 0.0, pose(h, 0.40), 9.5);
        p.shape(h, 0.04, &p.shapes.pray, opening(11.0).lag(0.02));
        p.at(0.34, move |p| {
            let hand = &mut p.hands[h];
            hand.steady = true;
            hand.gripping = true;
            hand.meeting.wall = true;
            hand.meeting.sink = give + slack;
        });
    });
    let first = 0.36;
    for i in 0..=((end - first) * 200.0_f64).round() as usize {
        let t = first + i as f64 / 200.0;
        let speed = (14.0 + (t - first) as f32 * 900.0).min(120.0);
        let wide = apart(t);
        let trailing = -trails * (apart(t - 0.040) - wide);
        let late = (trailing * 0.7).max(0.0);
        let digits: [Digit; 5] = std::array::from_fn(|f| {
            let [a, b, c, spread, ..] = p.shapes.pray[f];
            [
                a + 5.0 * wide + trailing * (0.9 + f as f32 * 0.05),
                b + 5.0 * wide + late,
                c + 3.0 * wide + late / 2.0,
                spread * (1.0 + 1.6 * wide),
                0.0,
                0.0,
            ]
        });
        let arms = [pose(LEFT, t), pose(RIGHT, t)];
        p.at(t, move |p| {
            for (hand, arm) in p.hands.iter_mut().zip(arms) {
                hand.set_arm(arm, (speed, 1.0).into());
                for f in 1..5 {
                    hand.set_digit(f, digits[f], (speed, 1.0).into());
                }
            }
        });
    }
    let (high, radius, longest, thick) = p
        .style
        .pick((0.052, 0.056, 0.024, 1.0), (0.018, 0.066, 0.026, 1.25));
    for (&t, &wide) in blows.times.iter().zip(blows.wide) {
        let length = longest * (0.7 + 0.3 * wide);
        p.at(t + 0.004, move |p| {
            let rays = [-28.0, 2.0, 32.0, 148.0, 178.0, 208.0];
            let spark = Spark::new(vec3(0.0, high, 0.0), &rays, radius, length).width(thick);
            p.props.sparks.hit(spark);
        });
    }
    p.together(|p, h| {
        p.at(end, move |p| p.hands[h].gripping = false);
        p.arm(
            h,
            end,
            off(hold[h], [-50.0, 2.0, 0.0, 6.0, 0.0, -8.0, 8.0]),
            9.0,
        );
        p.back(h, end + 0.16, 7.5);
        p.at(end + 0.02, move |p| {
            p.hands[h].meeting.wall = false;
            p.hands[h].meeting.sink = 0.0;
        });
    });
    p.look(end - 0.1, 0.0, 0.0, 5.0);
    3.85
}

/// Applauds with grace: the left palm is held out and four fingers of the right hand pat it.
pub fn applaud(p: &mut Puppet) -> f64 {
    p.both_busy();
    let (a, b) = (LEFT, RIGHT);
    let (palm, over) = (p.arms.applaud_palm, p.arms.applaud_fingers);
    let (lifted, trails) = p.style.pick(
        ([-22.0, 10.0, 34.0, 38.0, 0.0, -78.0, 16.0, 0.0], 18.0),
        ([-24.0, 8.0, 34.0, 38.0, 0.0, -74.0, 14.0, 0.0], 22.0),
    );
    let end = 3.40;
    let blows = Blows {
        times: &[0.92, 1.31, 1.69, 2.07, 2.44, 2.81, 3.17],
        wide: &[1.0, 1.0, 0.94, 1.05, 0.95, 1.0, 1.12],
        stays: 0.07,
    };
    let apart = |t: f64| -> f32 {
        let Some((i, parted)) = blows.parted(t) else {
            let u = ((blows.times[0] - t) / 0.10).clamp(0.0, 1.0) as f32;
            return 1.0 - (1.0 - u).powi(2i32);
        };
        if t <= parted {
            return 0.0;
        }
        let next = blows
            .times
            .get(i + 1usize)
            .copied()
            .unwrap_or(parted + 0.36);
        let widest = parted + (next - parted) * 0.68;
        let u = if t < widest {
            let u = ((t - parted) / (widest - parted)) as f32;
            ease(u) * 0.6 + 0.4 * (1.0 - (1.0 - u).powi(2i32))
        } else {
            1.0 - (((t - widest) / (next - widest)).min(1.0) as f32).powi(2i32)
        };
        blows.wide[i] * u
    };
    p.arm(
        a,
        0.0,
        off(palm, [-26.0, -20.0, -10.0, 12.0, 0.0, 16.0]),
        9.5,
    );
    p.shape(a, 0.02, &p.shapes.applaud_palm, opening(10.0));
    p.arm(a, 0.32, palm, 8.0);
    p.hands[b].unwind(&over);
    p.arm(
        b,
        0.0,
        off(over, [-60.0, -6.0, 46.0, 34.0, 0.0, -84.0, 12.0]),
        (9.0, 0.95),
    );
    p.shape(b, 0.04, &p.shapes.applaud_fingers, opening(9.0).lag(0.02));
    p.arm(b, 0.40, off(over, lifted), (8.5, 0.95));
    p.at(0.66, |p| {
        for hand in &mut p.hands {
            hand.steady = true;
            hand.gripping = true;
        }
    });
    let first = 0.70;
    for i in 0..=((end - first) * 200.0_f64).round() as usize {
        let t = first + i as f64 / 200.0;
        let speed = (12.0 + (t - first) as f32 * 700.0).min(110.0);
        let ring = blows.ring(t, 30.0, 14.0);
        let (wide, turned, bent) = (apart(t), apart(t - 0.014), apart(t - 0.030));
        let trailing = trails * (wide - apart(t - 0.05));
        let under = off(
            palm,
            [
                0.0,
                -2.0 * ring,
                -3.0 * ring,
                0.0,
                -1.5 * ring,
                0.0,
                -2.0 * ring,
            ],
        );
        let above = off(
            over,
            [
                lifted[0] * wide,
                lifted[1] * wide - 1.5 * ring,
                lifted[2] * wide - 3.0 * ring,
                lifted[3] * turned,
                0.0,
                lifted[5] * turned,
                lifted[6] * bent,
            ],
        );
        p.at(t, move |p| {
            let pull = (speed, 1.0).into();
            p.hands[a].set_arm(under, pull);
            p.hands[b].set_arm(above, pull);
            for f in 1..5 {
                let by = [
                    5.0 * bent + trailing * (0.8 + f as f32 * 0.08),
                    9.0 * bent + (trailing * 0.6).max(0.0),
                    5.0 * bent,
                ];
                p.hands[b].set_digit(f, off(p.shapes.applaud_fingers[f], by), pull);
                p.hands[a].set_digit(
                    f,
                    off(p.shapes.applaud_palm[f], [-3.0 * ring, -2.0 * ring]),
                    pull,
                );
            }
        });
    }
    p.at(end, |p| p.hands.iter_mut().for_each(|h| h.gripping = false));
    p.arm(
        b,
        end,
        off(over, [-60.0, 4.0, 50.0, 34.0, 0.0, -84.0, 12.0]),
        (8.0, 0.95),
    );
    p.arm(
        a,
        end + 0.06,
        off(palm, [-26.0, -14.0, -10.0, 12.0, 0.0, 16.0]),
        (7.5, 0.95),
    );
    p.unwind_to_rest(b, end + 0.30);
    p.back(b, end + 0.31, 7.0);
    p.back(a, end + 0.28, 7.0);
    4.4
}

/// Both hands make a bowl and lift it.
pub fn cup(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.cup;
    p.together(|p, h| {
        p.arm(
            h,
            0.0,
            off(hold, [-46.0, 4.0, -8.0, -10.0, 8.0, 24.0, -8.0]),
            8.0,
        );
        p.shape(h, 0.05, &p.shapes.cup, closing(9.0).lag(0.03));
        p.steady(h, 0.32);
        p.arm(h, 0.44, hold, (8.5, 1.0));
        p.meet(h, 0.62, true, 0.0);
        p.arm(h, 1.04, off(hold, [0.0, 14.0, 8.0, 0.0, 5.0]), (6.5, 0.9));
        p.arm(h, 1.56, off(hold, [0.0, 2.0]), (6.0, 0.95));
        p.part(h, 2.24);
        p.arm(h, 2.24, off(hold, [-42.0, 0.0, 0.0, -6.0, 6.0, 16.0]), 8.5);
        p.shape(h, 2.24, &p.shapes.relaxed, closing(7.5).lag(0.03));
        p.back(h, 2.46, 7.5);
    });
    3.25
}

/// Two Ls make a picture frame, look around with it and go closer.
pub fn frame(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold: [Arm; 2] = [
        [-108.0, -58.0, 6.0, -90.0, 0.0, 180.0, 0.0, 0.0],
        [-108.0, 72.0, 40.0, -90.0, 0.0, 360.0, 0.0, 0.0],
    ];
    let side = |h: usize| if h == RIGHT { -1.0 } else { 1.0 };
    p.together(|p, h| {
        let turned = if h == RIGHT { -24.0 } else { 0.0 };
        p.arm(
            h,
            0.0,
            off(hold[h], [-14.0, 0.0, 0.0, 14.0, 0.0, turned]),
            8.0,
        );
        p.shape(h, 0.04, &p.shapes.gun, closing(11.0));
        p.steady(h, 0.30);
    });
    // The frame goes across and up, gets smaller and comes nearer.
    for (t, [x, y, smaller_x, smaller_y, nearer], pull) in [
        (0.40, [0.0, 0.0, 0.0, 0.0, 0.0], (9.5, 0.85)),
        (0.98, [16.0, 0.0, 0.0, 0.0, 0.0], (6.5, 0.95)),
        (1.46, [-16.0, 2.0, 0.0, 0.0, 0.0], (5.5, 0.95)),
        (1.98, [0.0, 0.0, 0.0, 0.0, 0.0], (7.0, 0.95)),
        (2.26, [0.0, 0.0, -3.0, -3.0, 24.0], (10.0, 0.8)),
    ] {
        p.together(|p, h| {
            let by = [x * side(h) + smaller_x, y + smaller_y * side(h), nearer];
            p.arm(h, t, off(hold[h], by), pull);
        });
    }
    p.together(|p, h| {
        p.shape(h, 2.72, &p.shapes.relaxed, opening(8.0).lag(0.03));
        p.back(h, 2.80, 7.5);
    });
    3.6
}

/// Thumbs and index fingers meet and leave a triangle open, which comes towards you.
pub fn triangle(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.triangle;
    p.together(|p, h| {
        p.arm(h, 0.0, off(hold, [-26.0, 0.0, 0.0, 8.0, 0.0, -8.0]), 8.0);
        p.shape(h, 0.04, &p.shapes.triangle, opening(9.5).lag(0.02));
        p.steady(h, 0.30);
        p.arm(h, 0.46, hold, (9.5, 1.0));
        p.meet(h, 0.62, false, 0.0012);
        p.arm(h, 1.06, off(hold, [0.0, 4.0, 34.0]), (8.0, 0.85));
        p.arm(h, 1.56, off(hold, [0.0, -2.0]), (7.0, 0.9));
        p.part(h, 2.30);
        p.arm(
            h,
            2.30,
            off(hold, [-24.0, 0.0, 0.0, 8.0, 0.0, -12.0, 4.0]),
            9.0,
        );
        p.unsink(h, 2.5);
        p.back(h, 2.52, 7.5);
    });
    3.3
}

/// Rubs the palms against each other, faster and faster.
pub fn rub_hands(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.rub;
    let give = palms_give(p.style);
    p.look(0.10, 44.0, 5.0, 5.0);
    p.together(|p, h| {
        let s = if h == RIGHT { -1.0 } else { 1.0 };
        p.arm(
            h,
            0.0,
            off(hold, [-44.0, 0.0, 0.0, 6.0, 0.0, -12.0, 6.0]),
            8.5,
        );
        p.shape(h, 0.04, &p.shapes.pray, opening(10.0).lag(0.02));
        p.steady(h, 0.28);
        p.arm(h, 0.40, hold, (11.0, 1.0));
        p.meet(h, 0.52, true, give);
        for (t, hz, cycles, far) in [(0.72, 2.3, 2.0, 15.0), (1.54, 3.5, 3.5, 12.0)] {
            let parts = [sway(UP, far * s), sway(WRIST, 4.0 * s).late(0.1)];
            p.swing(h, t, wave(hz, cycles, parts));
        }
        p.part(h, 2.50);
        p.arm(
            h,
            2.50,
            off(hold, [-38.0, 0.0, 0.0, 6.0, 0.0, -14.0, 6.0]),
            9.0,
        );
        p.unsink(h, 2.70);
        p.back(h, 2.68, 7.5);
    });
    p.look(2.44, 0.0, 0.0, 5.0);
    3.45
}

/// The left palm wraps the right fist, which is the polite way round, and both salute.
pub fn wrap_fist(p: &mut Puppet) -> f64 {
    p.both_busy();
    let (a, b) = (LEFT, RIGHT);
    let hold = [p.arms.wrap, p.arms.wrapped_fist];
    p.arm(a, 0.0, off(hold[a], [-50.0, -6.0, 0.0, 14.0]), 8.5);
    p.arm(b, 0.0, off(hold[b], [-44.0, -4.0, 0.0, 12.0]), 8.5);
    p.shape(b, 0.03, &p.shapes.curl, closing(13.0).fingers());
    p.digit(b, 0.12, THUMB, p.shapes.fist[THUMB], 13.0);
    p.shape(a, 0.05, &p.shapes.level, opening(10.0));
    p.steady(a, 0.34);
    p.steady(b, 0.34);
    p.arm(b, 0.40, hold[b], (12.0, 0.9));
    p.arm(a, 0.46, hold[a], (12.0, 0.85));
    p.shape(
        a,
        0.50,
        &p.shapes.wrap,
        opening(14.0).lag(0.02).damping(0.9),
    );
    p.together(|p, h| {
        p.arm(
            h,
            0.96,
            off(hold[h], [0.0, 8.0, 26.0, 0.0, 12.0]),
            (10.0, 0.75),
        );
        p.swing(
            h,
            1.24,
            wave(2.5, 2.5, [sway(UP, -11.0), sway(NEAR, 5.0).late(0.05)]),
        );
        p.arm(h, 2.24, hold[h], 8.0);
        p.arm(h, 2.62, off(hold[h], [-44.0, -6.0, 0.0, 14.0]), 9.0);
        p.back(h, 2.80, 7.5);
    });
    p.shape(a, 2.58, &p.shapes.relaxed, opening(9.0).lag(0.02));
    p.shape(b, 2.66, &p.shapes.relaxed, opening(8.0).lag(0.03));
    3.6
}

/// When the fists of [`bump`] hit each other.
pub const BUMPS: f64 = 0.76;

/// Two fists run into each other and explode.
pub fn bump(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.bump;
    let far = -hold[0];
    let (open, later) = p.style.pick((-3.0, 3.0), (10.0, 16.0));
    p.together(|p, h| {
        p.arm(h, 0.0, off(hold, [-22.0]), 9.0);
        p.shape(h, 0.02, &p.shapes.curl, closing(14.0).fingers().lag(0.02));
        p.digit(h, 0.12, THUMB, p.shapes.fist[THUMB], 14.0);
        p.arm(
            h,
            0.36,
            off(hold, [-40.0, 0.0, 0.0, 5.0, 0.0, 0.0, 12.0]),
            9.0,
        );
        p.at(0.60, move |p| {
            let hand = &mut p.hands[h];
            hand.steady = true;
            hand.meeting.whole = true;
            hand.meeting.wall = true;
            hand.meeting.sink = 0.005;
        });
        p.arm(
            h,
            0.66,
            off(hold, [40.0, 0.0, 0.0, 0.0, 0.0, 0.0, -4.0]),
            (34.0, 1.0),
        );
        p.tremble(h, 0.80, 1.0, 1.0);
        p.arm(h, 0.92, off(hold, [14.0]), 14.0);
        p.arm(
            h,
            1.24,
            off(hold, [-far * 0.34, open, 8.0, 66.0, 0.0, -138.0, -10.0]),
            (21.0, 0.66),
        );
        p.shape(
            h,
            1.33,
            &p.shapes.open,
            opening(25.0).lag(0.006).damping(0.58),
        );
        let sparkle = each_finger(|f| [sway(knuckle(f), 9.0).late(f as f32 * 0.17)]);
        p.swing(h, 1.46, wave(5.5, 4.0, sparkle));
        p.arm(
            h,
            1.56,
            off(hold, [-far * 0.38, later, 6.0, 70.0, 0.0, -144.0, -6.0]),
            (5.0, 0.95),
        );
        p.at(1.32, move |p| {
            p.hands[h].meeting.wall = false;
            p.hands[h].meeting.sink = 0.0;
        });
        p.shape(h, 2.22, &p.shapes.relaxed, opening(7.5).lag(0.035));
        p.back(h, 2.28, 7.0);
    });
    3.05
}

/// Both hands make a megaphone: one short shout and a long one.
pub fn shout(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.shout;
    p.together(|p, h| {
        p.arm(
            h,
            0.0,
            off(hold, [-14.0, -26.0, -10.0, 6.0, -8.0, 0.0, -6.0]),
            8.0,
        );
        p.shape(h, 0.03, &p.shapes.horn, opening(11.0).lag(0.02));
        p.arm(h, 0.34, hold, (9.5, 0.8));
        for (t, length, k) in [(0.80, 0.16, 0.8), (1.36, 0.70, 1.1)] {
            p.arm(
                h,
                t,
                off(hold, [-3.0, -5.0, -16.0, 0.0, -8.0, 0.0, -6.0]),
                12.0,
            );
            p.arm(
                h,
                t + 0.16,
                off(hold, [5.0, 6.0, 34.0 * k, -3.0, 12.0, 4.0, 8.0]),
                (20.0, 0.62),
            );
            p.tremble(h, t + 0.20, t + 0.16 + length, 0.7 * k);
            p.arm(h, t + 0.18 + length, hold, 8.5);
        }
        p.shape(h, 2.50, &p.shapes.relaxed, opening(7.5).lag(0.03));
        p.back(h, 2.56, 7.5);
    });
    3.4
}

/// Catches something that struggles, peeps at it, shuts again, and opens: it is gone.
pub fn cover(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.cover;
    p.together(|p, h| {
        p.arm(
            h,
            0.0,
            off(hold, [-40.0, 4.0, 0.0, 22.0, 0.0, -10.0, -8.0]),
            8.5,
        );
        p.shape(h, 0.03, &p.shapes.fan, opening(11.0));
        p.steady(h, 0.30);
        p.arm(h, 0.42, off(hold, [8.0]), (22.0, 0.95));
        p.shape(
            h,
            0.42,
            &p.shapes.dome,
            closing(20.0).lag(0.004).damping(0.95),
        );
        p.meet(h, 0.54, true, 0.0025);
        for (t, length) in [(0.78, 0.14), (1.04, 0.06), (1.16, 0.22)] {
            p.tremble(h, t, t + length, 1.0);
        }
        p.arm(h, 1.0, off(hold, [0.0, 5.0, 4.0]), 14.0);
        p.arm(h, 1.18, hold, 12.0);
        p.arm(
            h,
            1.52,
            off(hold, [0.0, 6.0, 12.0, 0.0, 6.0, -26.0]),
            (8.0, 0.9),
        );
        p.arm(h, 2.10, hold, (24.0, 0.85));
        p.tremble(h, 2.16, 2.34, 0.9);
        p.part(h, 2.62);
        p.arm(
            h,
            2.62,
            off(hold, [-26.0, 6.0, 6.0, 12.0, 0.0, -56.0]),
            (9.0, 0.7),
        );
        p.shape(h, 2.62, &p.shapes.fan, opening(10.0).lag(0.03));
        p.unsink(h, 2.8);
        p.shape(h, 3.30, &p.shapes.relaxed, closing(7.5).lag(0.03));
        p.back(h, 3.36, 7.5);
    });
    4.2
}

/// When the pistols of [`guns`] fire: the left one, the right one, and both at the end.
pub const SHOTS: [[f64; 3]; 2] = [[1.02, 1.46, 2.10], [1.24, 1.68, 2.10]];

/// Draws two pistols and fires them in turn. The thumb is the hammer and the hand recoils.
pub fn guns(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.guns;
    p.together(|p, h| {
        p.arm(h, 0.0, off(hold, [6.0, -62.0, -8.0, -34.0]), 10.0);
        p.shape(
            h,
            0.02,
            &p.shapes.curl,
            closing(14.0).only(&[MIDDLE, RING, LITTLE]).lag(0.015),
        );
        p.digit(h, 0.04, INDEX, [30.0, 40.0, 20.0, -3.0, 0.0, 0.0], 12.0);
        p.digit(h, 0.36, INDEX, p.shapes.gun[INDEX], (26.0, 0.6));
        p.digit(h, 0.36, THUMB, p.shapes.gun[THUMB], (22.0, 0.6));
        p.arm(
            h,
            0.36,
            off(hold, [0.0, 6.0, 6.0, 5.0, 0.0, 0.0, 2.0]),
            (16.0, 0.58),
        );
        p.arm(h, 0.66, hold, 9.0);
        for t in SHOTS[h] {
            p.digit(
                h,
                t,
                THUMB,
                off(p.shapes.gun[THUMB], [0.0, 0.0, 0.0, 30.0, 26.0]),
                (46.0, 0.9),
            );
            p.arm(
                h,
                t + 0.01,
                off(hold, [6.0, 9.0, 8.0, -16.0, 0.0, 0.0, 14.0]),
                (34.0, 0.6),
            );
            p.arm(h, t + 0.10, hold, (14.0, 0.75));
            p.digit(h, t + 0.14, THUMB, p.shapes.gun[THUMB], (18.0, 0.8));
        }
        p.shape(h, 2.62, &p.shapes.relaxed, opening(7.5).lag(0.03));
        p.back(h, 2.68, 7.5);
    });
    3.5
}

/// What a hand throws in [`rock_paper_scissors`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Throw {
    Rock,
    Scissors,
    Paper,
}

impl Throw {
    pub const ALL: [Self; 3] = [Self::Rock, Self::Scissors, Self::Paper];

    pub const fn beats(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Rock, Self::Scissors)
                | (Self::Scissors, Self::Paper)
                | (Self::Paper, Self::Rock)
        )
    }
}

/// Three shakes and both hands throw. The winner jumps and the loser hangs its head.
pub fn rock_paper_scissors(p: &mut Puppet, throws: [Throw; 2]) -> f64 {
    p.thrown = throws;
    p.both_busy();
    let hold = p.arms.rock_paper_scissors;
    p.together(|p, h| {
        let (mine, other) = (throws[h], throws[h ^ 1usize]);
        p.arm(h, 0.0, hold, 9.0);
        p.shape(h, 0.02, &p.shapes.curl, closing(14.0).fingers().lag(0.02));
        p.digit(h, 0.12, THUMB, p.shapes.fist[THUMB], 14.0);
        for t in [0.40, 0.76, 1.12] {
            p.arm(h, t, off(hold, [0.0, 15.0, 0.0, 6.0, 0.0, 0.0, 6.0]), 13.0);
            p.arm(
                h,
                t + 0.17,
                off(hold, [0.0, -9.0, 0.0, -5.0, 0.0, 0.0, -9.0]),
                (19.0, 0.66),
            );
        }
        let thrown = opening(25.0).lag(0.004).damping(0.58);
        match mine {
            Throw::Rock => {}
            Throw::Scissors => p.shape(h, 1.24, &p.shapes.scissors, thrown),
            Throw::Paper => p.shape(h, 1.24, &p.shapes.paper, thrown),
        }
        p.arm(h, 1.50, hold, 9.0);
        if mine == other {
            p.arm(
                h,
                1.96,
                off(hold, [-10.0, 6.0, 0.0, 8.0, 0.0, 0.0, 6.0]),
                9.0,
            );
            p.swing(
                h,
                2.06,
                wave(4.2, 2.0, [sway(LEAN, 4.0), sway(WRIST, 3.0).late(0.1)]),
            );
        } else if mine.beats(other) {
            if mine == Throw::Scissors {
                snip_twice(p, h);
            }
            for t in [2.0, 2.30] {
                p.arm(
                    h,
                    t,
                    off(hold, [4.0, 20.0, 4.0, 6.0, 0.0, 0.0, 6.0]),
                    (16.0, 0.7),
                );
                p.arm(
                    h,
                    t + 0.15,
                    off(hold, [2.0, -2.0, 0.0, 0.0, 0.0, 0.0, -2.0]),
                    (16.0, 0.6),
                );
            }
        } else {
            p.arm(
                h,
                2.02,
                off(hold, [-6.0, -16.0, -6.0, 4.0, 0.0, 0.0, -34.0]),
                (7.0, 0.9),
            );
            p.shape(h, 2.04, &p.shapes.relaxed, closing(6.0).lag(0.05));
        }
        p.shape(h, 2.80, &p.shapes.relaxed, opening(7.5).lag(0.035));
        p.back(h, 2.86, 7.0);
    });
    3.7
}

fn snip_twice(p: &mut Puppet, h: usize) {
    for t in [2.0, 2.24] {
        for f in [INDEX, MIDDLE] {
            let mut shut = p.shapes.scissors[f];
            shut[3] = p.shapes.two_together[f][3];
            p.digit(h, t, f, shut, 30.0);
            p.digit(h, t + 0.11, f, p.shapes.scissors[f], (26.0, 0.7));
        }
    }
}

/// The left hand leaves the picture at `down`, comes back as the hand of somebody else in `shape`
/// and `arm`, `there` seconds from now, and is gone again for good at `end`.
fn stranger(p: &mut Puppet, there: f64, end: f64, arm: Arm, shape: Shape) {
    let h = LEFT;
    let hidden = p.out_of_sight();
    let below = off(REST[h], [0.0, hidden]);
    p.arm(h, 0.0, below, (9.0, 1.0));
    p.at(there, move |p| {
        let hand = &mut p.hands[h];
        hand.flipped = true;
        hand.set_arm(arm, 8.0.into());
        for (f, &d) in shape.iter().enumerate() {
            hand.set_digit(f, d, 10.0.into());
        }
        hand.jump();
    });
    p.at(end, move |p| {
        let hand = &mut p.hands[h];
        hand.flipped = false;
        hand.set_arm(below, 8.0.into());
        for (f, &d) in p.shapes.rest(h).iter().enumerate() {
            hand.set_digit(f, d, 10.0.into());
        }
        hand.jump();
    });
    p.back(h, end + 0.02, 7.5);
}

/// Two little fingers hook into each other and shake on it.
pub fn pinky_promise(p: &mut Puppet) -> f64 {
    p.both_busy();
    let (a, b) = (LEFT, RIGHT);
    let hold = [p.arms.hook_b, p.arms.hook_a];
    let rubber = p.style == Style::Toon;
    // The last finger of a toon glove is the ring and the little finger.
    let first = p.style.pick(LITTLE, RING);
    let gap = p.style.pick(11.0, 5.0);
    // One hand is a little nearer than the other, so that they pass each other.
    let side = |h: usize, out: f32| {
        let s = if h == LEFT { 1.0 } else { -1.0 };
        off(hold[h], [out * s, 0.0, gap * s])
    };
    let hidden = p.out_of_sight();
    let from = off(side(a, 60.0), [0.0, hidden + 40.0, 0.0, 10.0]);
    stranger(p, 0.50, 3.96, from, p.shapes.hook_ready);
    p.digit(b, 0.14, THUMB, p.shapes.hook[THUMB], 13.0);
    for f in INDEX..first {
        let late = (first - f) as f64 * 0.015;
        p.digit(b, 0.06 + late, f, p.shapes.hook[f], 13.0);
    }
    for f in first..=LITTLE {
        p.digit(b, 0.30, f, p.shapes.hook_ready[f], (20.0, 0.6));
    }
    p.arm(b, 0.10, off(side(b, 46.0), [0.0, -8.0, 0.0, 8.0]), 8.5);
    p.arm(
        a,
        0.52,
        off(side(a, 46.0), [0.0, -8.0, 0.0, -8.0]),
        (8.5, 0.95),
    );
    p.at(0.90, |p| {
        for hand in &mut p.hands {
            hand.steady = true;
            hand.gripping = true;
        }
    });
    // The point where the fingers hook stays as it is, and both hands open and close about it.
    let (lean, up) = p.style.pick((3.6_f32, 91.0), (1.4, 109.0));
    let turn = lean.to_radians();
    let leaves = p.style.pick(20.0, 34.0);
    p.together(|p, h| {
        let s = if h == RIGHT { 1.0 } else { -1.0 };
        p.arm(h, 0.98, side(h, 0.0), (11.0, 1.0));
        for f in first..=LITTLE {
            p.digit(h, 1.24, f, p.shapes.hook[f], (15.0, 1.0));
        }
        if rubber {
            p.at(1.24, move |p| p.hands[h].stretch = 1.4);
        }
        p.arm(h, 1.30, hold[h], (11.0, 1.0));
        let parts = [
            sway(UP, 13.0 - turn * hold[LEFT][0].abs()),
            sway(ACROSS, turn * up * s),
            sway(LEAN, lean * s),
        ];
        p.swing(h, 1.62, wave(2.3, 3.0, parts));
        if rubber {
            let apart = off(side(h, -6.0), [0.0, 0.0, -9.0 * s]);
            p.arm(h, 2.97, apart, (24.0, 1.0));
            p.at(3.0, move |p| p.hands[h].stretch = 1.0);
        }
        for f in first..=LITTLE {
            p.digit(h, 3.0, f, p.shapes.hook_ready[f], (leaves, 1.0));
        }
        p.arm(h, 3.09, side(h, 56.0), (9.0, 1.0));
        p.at(3.30, move |p| p.hands[h].gripping = false);
    });
    p.shape(b, 3.40, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(b, 3.44, 7.5);
    p.arm(
        a,
        3.40,
        off(side(a, 70.0), [0.0, hidden + 40.0, 0.0, 10.0]),
        (9.0, 1.0),
    );
    4.85
}

/// Somebody else's right hand comes up and shakes yours.
pub fn shake_hands(p: &mut Puppet) -> f64 {
    p.both_busy();
    let (a, b) = (LEFT, RIGHT);
    let hold = [p.arms.shake_a, p.arms.shake_b];
    let hidden = p.out_of_sight();
    let from = off(hold[a], [76.0, hidden + 60.0, 12.0, -50.0]);
    stranger(p, 0.52, 3.86, from, p.shapes.shake_ready);
    p.arm(b, 0.12, off(hold[b], [-50.0, -8.0, -12.0, 8.0]), 8.5);
    p.shape(b, 0.14, &p.shapes.shake_ready, opening(10.0).lag(0.025));
    p.shape(b, 0.62, &p.shapes.shake_reach_b, closing(9.0).lag(0.0));
    p.arm(a, 0.54, off(hold[a], [48.0, -6.0, 12.0, -6.0]), (8.0, 0.95));
    p.shape(a, 0.70, &p.shapes.shake_reach_a, closing(9.0).lag(0.0));
    p.at(0.92, |p| {
        for hand in &mut p.hands {
            hand.steady = true;
            hand.gripping = true;
        }
    });
    // The hands slide into each other, lie palm to palm, and only then the fingers close.
    let shapes = [
        [
            &p.shapes.shake_close_a,
            &p.shapes.shake_a,
            &p.shapes.shake_reach_a,
        ],
        [
            &p.shapes.shake_close_b,
            &p.shapes.shake_b,
            &p.shapes.shake_reach_b,
        ],
    ];
    if p.style == Style::Toon {
        // Fingers of rubber grow longer to go all the way round.
        for (t, long) in [
            (1.22, 1.0 + 0.37 * 0.6),
            (1.33, 1.37),
            (2.80, 1.1),
            (2.90, 1.0),
        ] {
            p.at(t, move |p| p.hands[b].stretch = long);
        }
    }
    let swings = p.style.pick(20.0, 24.0);
    p.together(|p, h| {
        let [close, shut, reach] = shapes[h];
        let s = if h == RIGHT { 1.0 } else { -1.0 };
        p.arm(h, 1.0, hold[h], (13.0, 1.0));
        let at_once = |speed: f32| closing(speed).lag(0.0).damping(1.0);
        p.shape(h, 1.22, close, at_once(17.0));
        p.shape(h, 1.33, shut, at_once(17.0));
        let parts = [
            sway(UP, swings),
            sway(LEAN, 7.0 * s),
            sway(WRIST_ASIDE, 7.0),
        ];
        p.swing(h, 1.52, wave(2.5, 3.0, parts));
        p.shape(h, 2.80, close, at_once(17.0));
        p.shape(h, 2.90, reach, at_once(15.0));
        p.arm(
            h,
            3.04,
            off(hold[h], [-54.0 * s, -8.0, -12.0 * s, 7.0 * s + 1.0]),
            (9.0, 1.0),
        );
        p.at(3.20, move |p| p.hands[h].gripping = false);
    });
    p.shape(a, 3.20, &p.shapes.shake_ready, opening(9.0).lag(0.02));
    p.back(b, 3.30, 7.5);
    p.arm(a, 3.26, from, (9.0, 1.0));
    4.75
}

/// Both hands are mouths that argue, talk at the same time and turn away from each other.
pub fn talk(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.talk;
    p.together(|p, h| {
        p.arm(h, 0.0, off(hold, [-10.0, -12.0, 0.0, 4.0]), 8.5);
        p.shape(h, 0.03, &p.shapes.beak, closing(12.0).lag(0.01));
        p.arm(h, 0.34, hold, 9.0);
    });
    for (h, start, words, every, lean) in [
        (LEFT, 0.62, 3usize, 0.20, 10.0),
        (RIGHT, 1.36, 4usize, 0.18, 10.0),
        (LEFT, 2.20, 5usize, 0.155, 8.0),
        (RIGHT, 2.28, 5usize, 0.15, 8.0),
    ] {
        let half = -lean * 0.5;
        p.arm(
            h,
            start - 0.06,
            off(hold, [lean, 4.0, 0.0, half, 0.0, 0.0, -4.0]),
            12.0,
        );
        for (i, wide) in [1.0, 0.7, 1.0, 0.85]
            .into_iter()
            .cycle()
            .take(words)
            .enumerate()
        {
            let t = start + i as f64 * every;
            for f in 0..5 {
                let open = std::array::from_fn(|i| {
                    p.shapes.beak[f][i] + (p.shapes.beak_open[f][i] - p.shapes.beak[f][i]) * wide
                });
                p.digit(h, t, f, open, (24.0, 0.75));
                p.digit(h, t + 0.10, f, p.shapes.beak[f], (26.0, 0.8));
            }
            p.arm(
                h,
                t,
                off(hold, [lean, 7.0, 0.0, half, 0.0, 0.0, 4.0]),
                (18.0, 0.7),
            );
            p.arm(
                h,
                t + 0.10,
                off(hold, [lean, 0.0, 0.0, half, 0.0, 0.0, -5.0]),
                (18.0, 0.8),
            );
        }
        p.arm(
            h,
            start + words as f64 * every + 0.06,
            off(hold, [-6.0, 0.0, 0.0, 3.0]),
            9.0,
        );
    }
    p.together(|p, h| {
        p.arm(
            h,
            3.18,
            off(hold, [10.0, 10.0, 0.0, 6.0, 0.0, -70.0, 18.0]),
            (12.0, 0.72),
        );
        p.arm(
            h,
            3.72,
            off(hold, [8.0, 6.0, 0.0, 6.0, 0.0, -66.0, 14.0]),
            7.0,
        );
        p.shape(h, 4.02, &p.shapes.relaxed, opening(7.5).lag(0.03));
        p.back(h, 4.06, 7.5);
    });
    4.85
}

/// One hand sneaks up and is caught at the wrist by the other one, struggles and is dragged down.
pub fn tug(p: &mut Puppet) -> f64 {
    p.both_busy();
    let (caught, catcher) = (p.lead, p.lead ^ 1usize);
    p.actor = catcher;
    let (grabs, held) = (p.arms.grab, p.arms.held);
    let side = |h: usize| if h == RIGHT { -1.0 } else { 1.0 };
    p.arm(catcher, 0.05, ASIDE_FOR_OTHER, (6.0, 0.95));
    p.arm(
        caught,
        0.0,
        off(held, [-22.0, -76.0, -6.0, 8.0, 0.0, 14.0]),
        8.0,
    );
    p.shape(
        caught,
        0.03,
        &p.shapes.curl,
        closing(12.0).only(&[MIDDLE, RING, LITTLE]).lag(0.015),
    );
    p.digit(caught, 0.08, INDEX, p.shapes.beckon_up[INDEX], 12.0);
    p.digit(caught, 0.08, THUMB, p.shapes.point[THUMB], 12.0);
    for (t, y) in [(0.44, -48.0), (0.74, -24.0)] {
        p.arm(
            caught,
            t,
            off(held, [-14.0, y, -2.0, 5.0, 0.0, 8.0]),
            (12.0, 0.8),
        );
        let looks = [sway(bow(INDEX), 9.0), sway(knuckle(INDEX), 8.0).late(0.05)];
        p.swing(caught, t + 0.10, wave(3.4, 1.0, looks));
    }
    p.arm(
        catcher,
        0.86,
        off(grabs, [-52.0, -4.0, 12.0, 16.0, 0.0, 0.0, 10.0]),
        10.0,
    );
    p.shape(catcher, 0.90, &p.shapes.grab_ready, opening(13.0).lag(0.01));
    p.arm(caught, 1.10, off(held, [-2.0, 2.0, 4.0]), (11.0, 0.9));
    p.steady(caught, 1.16);
    p.steady(catcher, 1.16);
    p.arm(catcher, 1.20, grabs, (21.0, 0.95));
    p.shape(
        catcher,
        1.27,
        &p.shapes.grab,
        opening(24.0).lag(0.004).damping(0.95),
    );
    p.arm(caught, 1.28, held, (20.0, 0.7));
    p.shape(
        caught,
        1.30,
        &p.shapes.open,
        opening(26.0).lag(0.004).damping(0.55),
    );
    p.tremble(caught, 1.30, 1.52, 1.0);
    let falls = p.style.pick(-230.0, -190.0);
    // Both hands are one piece from here on: across, up and how far it leans.
    for (t, [x, y, lean], pull) in [
        (1.66, [-4.0, 14.0, 9.0], (11.0, 0.7)),
        (1.94, [4.0, -20.0, -8.0], (16.0, 0.75)),
        (2.20, [-5.0, -4.0, 10.0], (11.0, 0.7)),
        (2.46, [8.0, -34.0, -12.0], (15.0, 0.85)),
        (2.72, [12.0, falls, -20.0], (9.0, 1.0)),
    ] {
        let (sin, cos) = f32::to_radians(lean).sin_cos();
        let way = side(caught);
        for (h, arm) in [(caught, held), (catcher, grabs)] {
            let s = side(h);
            let (ax, ay) = (arm[0] * s, arm[1]);
            let mut to = off(arm, [0.0, 0.0, 0.0, lean * s]);
            to[0] = (ax * cos - ay * sin + x * way) * s;
            to[1] = ax * sin + ay * cos + y;
            p.arm(h, t, to, pull);
        }
    }
    let struggle = each_finger(|f| {
        let late = f as f32 * 0.045;
        [
            sway(knuckle(f), 13.0).late(late),
            sway(middle(f), 8.0).late(late + 0.04),
        ]
    });
    p.swing(caught, 1.62, wave(4.6, 5.0, struggle));
    p.at(3.24, |p| p.hands.iter_mut().for_each(|h| h.steady = false));
    p.shape(catcher, 3.24, &p.shapes.relaxed, opening(8.0).lag(0.02));
    p.shape(caught, 3.24, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(catcher, 3.26, 7.5);
    p.back(caught, 3.52, 7.5);
    4.25
}

/// The fingers of both hands slide between each other, close tight and shake.
pub fn lace(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = [p.arms.lace_a, p.arms.lace_b];
    match p.style {
        Style::Dress => {
            p.look(0.14, 42.0, 6.0, 5.0);
            p.together(|p, h| lace_closely(p, h, hold[h]));
            p.look(2.84, 0.0, 0.0, 5.0);
        }
        Style::Toon => p.together(|p, h| lace_softly(p, h, hold[h])),
    }
    3.95
}

/// One hand of a dress glove in [`lace`]: it shakes three times, and the thumbs play.
fn lace_closely(p: &mut Puppet, h: usize, hold: Arm) {
    let late = if h == RIGHT { 0.2 } else { 0.0 };
    let from = off(hold, [-44.0, -4.0, 0.0, 12.0, 0.0, -10.0, 10.0]);
    p.arm(h, 0.0, from, 8.5);
    p.shape(h, 0.03, &p.shapes.lace_ready, opening(11.0).lag(0.02));
    p.steady(h, 0.34);
    p.arm(h, 0.50, hold, (9.5, 1.0));
    p.shape(
        h,
        0.72,
        &p.shapes.lace,
        opening(11.0).lag(0.035).damping(0.95),
    );
    for t in [1.30, 1.72, 2.14] {
        p.arm(h, t, off(hold, [0.0, 9.0, 8.0, 0.0, 8.0]), (12.0, 0.85));
        let back = off(hold, [0.0, -6.0, 0.0, 0.0, -3.0]);
        p.arm(h, t + 0.16, back, (14.0, 0.75));
    }
    p.arm(h, 2.46, hold, 8.0);
    let thumb = [sway(THUMB_TIP, 7.0).late(late + 0.05)];
    p.swing(h, 1.20, wave(2.4, 3.0, thumb));
    let away = off(hold, [-46.0, 0.0, 0.0, 10.0, 0.0, -12.0, 8.0]);
    unlace(p, h, away);
}

/// One hand of a toon glove in [`lace`]: thick fingers close at once, and both hands are held out
/// to you and tremble.
fn lace_softly(p: &mut Puppet, h: usize, hold: Arm) {
    let s = if h == RIGHT { -1.0 } else { 1.0 };
    p.arm(h, 0.0, off(hold, [-46.0, 8.0 * s, -10.0, 8.0 * s]), 8.5);
    p.shape(h, 0.03, &p.shapes.lace_ready, opening(11.0).lag(0.02));
    p.steady(h, 0.34);
    p.arm(h, 0.50, hold, (9.5, 1.0));
    p.shape(h, 0.60, &p.shapes.lace, closing(12.0).lag(0.01));
    p.arm(h, 1.20, off(hold, [2.0, 6.0, 60.0]), (8.0, 0.85));
    p.tremble(h, 1.46, 1.96, 1.0);
    p.arm(h, 2.02, off(hold, [0.0, -8.0, -6.0]), (7.0, 0.9));
    p.arm(h, 2.36, hold, 8.0);
    unlace(p, h, off(hold, [-50.0, 10.0 * s, 0.0, 10.0 * s]));
}

fn unlace(p: &mut Puppet, h: usize, away: Arm) {
    p.shape(h, 2.72, &p.shapes.lace_ready, opening(12.0).lag(0.015));
    p.arm(h, 2.90, away, 9.0);
    p.shape(h, 3.12, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.back(h, 3.16, 7.5);
}

/// Two index fingers touch, draw back, touch again, and in the end rub against each other shyly.
pub fn poke(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.poke;
    let apart = |k: f32| off(hold, [-k, -k * 0.1, 0.0, k * 0.1]);
    p.together(|p, h| {
        let s = if h == RIGHT { -1.0 } else { 1.0 };
        p.arm(h, 0.0, off(hold, [-36.0, -12.0, -4.0, 8.0, 0.0, -8.0]), 8.5);
        p.shape(h, 0.03, &p.shapes.poke, closing(11.0).fingers().lag(0.018));
        p.digit(h, 0.12, THUMB, p.shapes.poke[THUMB], 11.0);
        p.arm(h, 0.44, apart(17.0), 10.0);
        p.steady(h, 0.50);
        for t in [0.84, 1.24] {
            p.arm(h, t, off(hold, [1.0]), (24.0, 0.95));
            p.arm(h, t + 0.15, apart(14.0), (14.0, 0.8));
        }
        p.arm(h, 1.66, off(hold, [1.0]), (18.0, 0.95));
        let rubs = [
            sway(UP, 1.5 * s),
            sway(NEAR, 1.5 * s).late(0.25),
            sway(middle(MIDDLE), 4.0).late(0.1),
        ];
        p.swing(h, 1.92, wave(1.25, 2.5, rubs));
        p.swing(h, 1.92, wave(0.62, 1.25, [sway(ACROSS, 8.0 * s)]));
        p.arm(h, 4.02, apart(26.0), (7.0, 1.0));
        p.shape(h, 4.06, &p.shapes.relaxed, closing(6.5).lag(0.04));
        p.back(h, 4.22, 6.5);
    });
    5.0
}

/// When the hands of [`seize`] shut.
pub const SEIZES: f64 = 1.20;

/// Reaches out with the backs of the hands to you, waits a beat, seizes something and pulls.
pub fn seize(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.seize;
    p.together(|p, h| {
        let s = if h == RIGHT { -1.0 } else { 1.0 };
        p.arm(
            h,
            0.0,
            off(hold, [-6.0, -44.0, 24.0, 8.0, 4.0, 0.0, -10.0]),
            8.5,
        );
        p.shape(h, 0.04, &p.shapes.seize_ready, opening(10.0));
        p.arm(
            h,
            0.44,
            off(hold, [-8.0, 2.0, -26.0, 2.0, -6.0, 0.0, 8.0]),
            (9.0, 0.85),
        );
        p.arm(
            h,
            0.88,
            off(hold, [-34.0, 8.0, -34.0, 8.0, -8.0, 0.0, 20.0]),
            8.5,
        );
        for f in 1..5 {
            let [a, b, c, spread, ..] = p.shapes.seize_ready[f];
            let wide = [a * 0.55, b * 0.55, c * 0.55, spread * 1.3, 0.0, 0.0];
            p.digit(h, 0.88, f, wide, 9.0);
        }
        p.arm(
            h,
            1.14,
            off(hold, [-12.0, 0.0, -20.0, -4.0, 2.0, 0.0, -8.0]),
            (30.0, 0.92),
        );
        p.shape(
            h,
            1.15,
            &p.shapes.seize,
            closing(32.0).lag(0.003).damping(0.8),
        );
        p.tremble(h, 1.23, 1.42, 1.3);
        p.arm(
            h,
            1.50,
            off(hold, [-12.0, -8.0, 46.0, -4.0, 14.0, 0.0, -14.0]),
            (13.0, 0.7),
        );
        let struggles = [
            sway(UP, 5.0 * s),
            sway(ACROSS, 3.0 * s).late(0.2),
            sway(WRIST, 4.0).late(0.1),
        ];
        p.swing(h, 1.80, wave(5.2, 4.0, struggles).decay(0.35));
        p.shape(h, 2.72, &p.shapes.seize_ready, opening(9.0).lag(0.03));
        p.arm(
            h,
            2.72,
            off(hold, [-14.0, -2.0, 14.0, 4.0, 0.0, 0.0, 6.0]),
            8.5,
        );
        p.shape(h, 3.06, &p.shapes.relaxed, opening(7.5).lag(0.03));
        p.back(h, 3.12, 7.5);
    });
    3.9
}

/// The fingers crawl closer, draw back, pounce and tickle.
pub fn tickle(p: &mut Puppet) -> f64 {
    p.both_busy();
    let hold = p.arms.creep;
    // The last finger of a toon glove is the ring and the little finger.
    let last_one = p.style.pick(LITTLE, RING);
    let crawl = |h: usize, hz: f32, cycles: f32| {
        let parts = each_finger(|f| {
            let late = f.min(last_one) as f32 * 0.25 + h as f32 * 0.35;
            [
                sway(knuckle(f), 10.0).late(late),
                sway(middle(f), 19.0).late(late + 0.14),
                sway(last(f), 9.0).late(late + 0.22),
            ]
        });
        wave(hz, cycles, parts)
    };
    p.together(|p, h| {
        let s = if h == RIGHT { -1.0 } else { 1.0 };
        p.arm(
            h,
            0.0,
            off(hold, [-14.0, -26.0, -40.0, 8.0, -8.0, 0.0, -22.0]),
            7.5,
        );
        p.shape(h, 0.05, &p.shapes.creep, opening(9.0).lag(0.04));
        p.swing(h, 0.46, crawl(h, 1.7, 3.4));
        p.arm(h, 0.86, off(hold, [-4.0, 0.0, 2.0]), (2.1, 1.0));
        p.arm(
            h,
            2.30,
            off(hold, [-16.0, 10.0, -30.0, 8.0, -10.0, 0.0, 12.0]),
            (10.0, 0.85),
        );
        p.arm(
            h,
            2.58,
            off(hold, [-16.0, -6.0, 34.0, -4.0, 16.0, 0.0, -26.0]),
            (25.0, 0.72),
        );
        p.swing(h, 2.62, crawl(h, 5.4, 6.0));
        let about = [
            sway(ACROSS, 9.0 * s),
            sway(UP, 7.0).late(0.25),
            sway(TURN, 6.0 * s).late(0.1),
        ];
        p.swing(h, 2.62, wave(2.3, 2.6, about));
        p.shape(h, 3.80, &p.shapes.relaxed, opening(7.5).lag(0.035));
        p.back(h, 3.86, 7.5);
    });
    4.65
}

/// When the hands of [`startle`] jump.
pub const JUMPS: f64 = 0.30;

/// Jumps with fright, freezes with one hand curled up and the other stiff in the air, trembles and
/// only slowly dares to come down.
pub fn startle(p: &mut Puppet) -> f64 {
    p.both_busy();
    p.together(|p, h| {
        let rest = REST[h];
        let (frozen, shape, lean) = if h == RIGHT {
            (p.arms.shock_flat, &p.shapes.shock_flat, 10.0)
        } else {
            (p.arms.shock_curled, &p.shapes.shock_curled, 8.0)
        };
        p.arm(
            h,
            0.0,
            off(rest, [0.0, -5.0, 0.0, 0.0, 0.0, 0.0, -5.0]),
            6.0,
        );
        p.arm(
            h,
            JUMPS,
            off(rest, [-4.0, 26.0, -22.0, lean, -14.0, -14.0, 30.0]),
            (36.0, 0.62),
        );
        p.shape(
            h,
            JUMPS,
            &p.shapes.fan,
            closing(40.0).lag(0.0).damping(0.52),
        );
        p.at(0.36, move |p| p.hands[h].tremble = 1.5);
        p.arm(h, 0.98, frozen, (17.0, 0.72));
        p.shape(h, 0.98, shape, closing(21.0).lag(0.003).damping(0.8));
        for (t, strength) in [(1.24, 0.8), (1.86, 0.35), (2.30, 0.0)] {
            p.at(t, move |p| p.hands[h].tremble = strength);
        }
        p.arm(
            h,
            2.26,
            off(frozen, [0.0, 7.0, 0.0, 0.0, 0.0, 0.0, 5.0]),
            (5.0, 1.0),
        );
        p.shape(h, 2.68, &p.shapes.relaxed, opening(5.5).lag(0.05));
        p.arm(
            h,
            2.68,
            off(rest, [0.0, -14.0, 0.0, 0.0, 0.0, 0.0, -12.0]),
            (5.5, 0.9),
        );
        p.back(h, 3.20, 6.0);
    });
    4.1
}
