//! Acts with a string of pearls.

use std::array::from_fn;

use crate::arms::{ASIDE_FOR_OTHER, AWAY, Arm};
use crate::hand::{INDEX, LITTLE, MIDDLE, RING, THUMB, channel::*, sway, wave};
use crate::math::{Vec3, vec3};
use crate::props::LARGEST;
use crate::puppet::Puppet;
use crate::script::{closing, ease, off, opening};
use crate::shapes::{Digit, Shape, Shapes};
use crate::style::Style;

/// When the thief of [`swipe`] tears the necklace away.
pub const TEARS: f64 = 4.26;

/// The thumb with these degrees more at its joints.
fn thumb([a, b, c, d, e, f]: Digit, by: [f32; 5]) -> Digit {
    [a + by[0], b + by[1], c + by[2], d + by[3], e + by[4], f]
}

const fn finger(knuckle: f32, middle: f32, last: f32, spread: f32) -> Digit {
    [knuckle, middle, last, spread, 0.0, 0.0]
}

/// How the fingers hold the necklace, and how the arms do.
#[derive(Clone, Copy)]
struct Grips {
    /// The thumb and the index finger when they pinch and nothing is between them.
    thumb: Digit,
    index: Digit,
    /// The owner shows the necklace off, with elegant fingers.
    shows: Shape,
    flattered: Shape,
    /// The thief: thumb and index finger do it all, the others are out of the way.
    takes: Shape,
    opens: Shape,
    half_open: Shape,
    shuts: Shape,
    wide_open: Shape,
    /// How high the owner holds the necklace, in metres.
    top: f32,
    /// How the owner's arm lies.
    owner: Arm,
    /// How the thief's arm lies when it comes and when it holds the pearl.
    coming: Arm,
    there: Arm,
}

impl Grips {
    /// Where a pearl is between them the index finger is less bent, by as much as that pearl is
    /// thick.
    fn of(style: Style, shapes: &Shapes) -> Self {
        let on = shapes.pinch[THUMB];
        let index = |up: f32, aside: f32| {
            let [a, b, c, spread, ..] = shapes.pinch[INDEX];
            finger(a - up, b, c, spread + aside)
        };
        let [a, b, c, spread, ..] = shapes.pinch[INDEX];
        let wide = |knuckle: f32| finger(a - knuckle, b - 8.0, c - 4.0, spread - 4.0);
        let thumb = |by: [f32; 5]| thumb(on, by);
        let [half, open, far] = [
            thumb([4.0, -4.0, -4.0, 0.0, -2.0]),
            thumb([9.0, -9.0, -8.0, 0.0, -4.0]),
            thumb([16.0, -20.0, -12.0, -6.0, -10.0]),
        ];
        match style {
            Style::Dress => {
                let thief = |thumb: Digit, index: Digit| {
                    let middle = finger(52.0, 50.0, 28.0, 2.0);
                    let ring = finger(56.0, 56.0, 30.0, 4.0);
                    [thumb, index, middle, ring, finger(58.0, 60.0, 32.0, 8.0)]
                };
                Self {
                    thumb: on,
                    index: index(0.0, 0.0),
                    shows: [
                        on,
                        index(4.2, 0.0),
                        finger(36.0, 34.0, 18.0, 1.0),
                        finger(26.0, 30.0, 16.0, 6.0),
                        finger(16.0, 24.0, 13.0, 13.0),
                    ],
                    flattered: [
                        on,
                        index(4.2, 0.0),
                        finger(18.0, 22.0, 13.0, 1.0),
                        finger(8.0, 18.0, 11.0, 6.0),
                        finger(0.0, 14.0, 9.0, 13.0),
                    ],
                    takes: thief(on, index(9.3, 0.0)),
                    opens: thief(open, index(32.0, -3.0)),
                    half_open: thief(half, index(19.0, -1.0)),
                    shuts: thief(on, index(1.0, 0.0)),
                    wide_open: thief(far, wide(50.0)),
                    top: 0.066,
                    owner: [0.0, 0.0, 0.0, -46.0, -20.0, 276.0, 0.0, 0.0],
                    coming: [0.0, 0.0, 0.0, -22.0, -14.0, 256.0, 20.0, 0.0],
                    there: [0.0, 0.0, 0.0, -34.0, -54.0, 238.0, 20.0, 0.0],
                }
            }
            Style::Toon => {
                let thief = |thumb: Digit, index: Digit| {
                    let last = finger(50.0, 56.0, 30.0, 6.0);
                    [thumb, index, finger(46.0, 50.0, 28.0, 2.0), last, last]
                };
                let shown = finger(18.0, 28.0, 17.0, 9.0);
                let raised = finger(4.0, 16.0, 12.0, 9.0);
                Self {
                    thumb: on,
                    index: index(2.0, 0.0),
                    shows: [
                        on,
                        index(4.7, 0.0),
                        finger(22.0, 30.0, 17.0, 2.0),
                        shown,
                        shown,
                    ],
                    flattered: [
                        on,
                        index(4.7, 0.0),
                        finger(8.0, 18.0, 12.0, 2.0),
                        raised,
                        raised,
                    ],
                    takes: thief(on, index(11.4, 0.0)),
                    opens: thief(open, index(34.0, -3.0)),
                    half_open: thief(half, index(21.0, -1.0)),
                    shuts: thief(on, index(4.0, 0.0)),
                    wide_open: thief(far, wide(48.0)),
                    top: 0.070,
                    owner: [0.0, 0.0, 0.0, -38.0, -44.0, 285.0, 0.0, 0.0],
                    coming: [0.0, 0.0, 0.0, -62.0, -20.0, 231.0, 20.0, 0.0],
                    there: [0.0, 0.0, 0.0, -46.0, -60.0, 231.0, 20.0, 0.0],
                }
            }
        }
    }
}

/// The two hands of [`swipe`] and where they are.
#[derive(Clone, Copy)]
struct Theft {
    thief: usize,
    owner: usize,
    /// Which side of the picture the owner's hand is on: 1 or -1.
    side: f32,
    grips: Grips,
    /// Where the largest pearl hangs when nothing swings.
    foot: Vec3,
}

impl Theft {
    /// The owner's arm when the pearl it holds is this far from its place, in millimetres.
    fn shows(self, p: &Puppet) -> Arm {
        let grips = &self.grips;
        p.aim(
            self.owner,
            &grips.shows,
            grips.owner,
            vec3(0.0, grips.top, 0.0),
        )
    }

    /// The thief's arm when its fingers are `across` and `up` millimetres from `pearl` and it
    /// leans by `lean`. When `reached` is 1 the thumb is in front and the index finger behind.
    fn takes(
        self,
        p: &Puppet,
        pearl: Vec3,
        [across, up]: [f32; 2],
        lean: f32,
        reached: f32,
    ) -> Arm {
        let Grips { coming, there, .. } = self.grips;
        let mut arm: Arm = from_fn(|i| coming[i] + (there[i] - coming[i]) * reached);
        arm[3] += lean;
        let to = pearl + vec3(across * self.side, up, 0.0) * 0.001;
        p.aim(self.thief, &self.grips.takes, arm, to)
    }

    fn hand_over(self, p: &mut Puppet, arm: Arm, pull: (f32, f32)) {
        p.hands[self.thief].set_arm(arm, pull.into());
    }

    /// The thief follows the largest pearl wherever it swings.
    fn stalk(self, p: &mut Puppet, began: f64, step: usize, was: Option<(Vec3, f64)>) {
        const STEPS: usize = 30usize;
        const EVERY: f64 = 0.02;
        let foot = self.foot;
        let near = ease((step as f32 / 18.0).min(1.0));
        let pearl = p.props.necklace.pearl(LARGEST).unwrap_or(foot);
        let ahead = was.map_or(Vec3::ZERO, |(at, then)| {
            let speed = (pearl - at) * (0.07 / (p.now - then).max(1e-3) as f32);
            let most = |v: f32| v.clamp(-0.014, 0.014);
            vec3(most(speed.x), most(speed.y), most(speed.z))
        });
        let seen = was
            .filter(|(_, then)| p.now - then <= 0.012)
            .unwrap_or((pearl, p.now));
        let away = pearl + ahead * near - foot;
        let to = foot
            + vec3(
                away.x.clamp(-0.030, 0.030),
                away.y.clamp(-0.016, 0.016),
                away.z.clamp(-0.016, 0.016),
            );
        let from = [32.0 * (1.0 - near), -4.0 * (1.0 - near)];
        let arm = self.takes(p, to, from, 0.0, near);
        self.hand_over(p, arm, (16.0 + 14.0 * near, 1.0));
        if step < STEPS {
            let next = began + (step + 1) as f64 * EVERY;
            p.at(next - p.now, move |p| {
                self.stalk(p, began, step + 1usize, Some(seen))
            });
        }
    }

    /// The thief has the pearl at `from`: a little pull first, and then it tears.
    fn tear(self, p: &mut Puppet, from: Vec3, shows: Arm) {
        const HELD: f64 = 3.42;
        let to = move |p: &mut Puppet, t: f64, by: [f32; 2], pull: (f32, f32)| {
            p.at(t - HELD, move |p| {
                let arm = self.takes(p, from, by, 0.0, 1.0);
                self.hand_over(p, arm, pull);
            });
        };
        to(p, 3.45, [2.0, -9.0], (13.0, 0.9));
        to(p, 3.68, [1.0, 0.0], (9.0, 0.95));
        // It gives a little first. Then the thread is taut and takes the owner's hand along
        // before it slips out.
        to(p, 4.06, [-2.0, 11.0], (14.0, 0.95));
        p.at(TEARS - HELD, move |p| {
            p.when_taut(move |p| self.lose(p, shows));
            let far = p.style.pick(74.0, 88.0);
            let arm = self.takes(p, from, [far, -16.0], -6.0, 1.0);
            self.hand_over(p, arm, (20.0, 0.75));
        });
        p.at(4.58 - HELD, |p| p.necklace_is_taut());
    }

    /// The necklace slips out of the owner's fingers, which close on nothing.
    fn lose(self, p: &mut Puppet, shows: Arm) {
        let o = self.owner;
        p.arm(
            o,
            0.0,
            off(shows, [22.0, -22.0, 4.0, -7.0, 0.0, 0.0, -14.0]),
            (34.0, 0.8),
        );
        p.at(0.055, move |p| {
            p.props.necklace.let_go(o);
            p.hands[o].set_digit(THUMB, self.grips.thumb, (60.0, 1.0).into());
            p.hands[o].set_digit(INDEX, self.grips.index, (60.0, 1.0).into());
        });
        p.arm(
            o,
            0.17,
            off(shows, [-4.0, 6.0, 0.0, 3.0, 0.0, 0.0, 6.0]),
            (13.0, 0.55),
        );
        p.arm(o, 0.52, shows, (9.0, 0.85));
    }
}

/// One hand shows off a necklace. The other one creeps up from below, takes the largest pearl
/// between two fingers, tears the necklace away, hides it and shows its empty palm.
pub fn swipe(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let grips = Grips::of(p.style, p.shapes);
    let theft = Theft {
        thief: m,
        owner: o,
        side: -p.hands[m].mirror(),
        grips,
        foot: vec3(0.0, grips.top - p.props.necklace.half_length() * 0.97, 0.0),
    };
    let hidden = p.out_of_sight();
    let hold = theft.shows(p);
    p.hands[o].unwind(&grips.owner);
    p.hands[m].unwind(&grips.there);
    p.arm(
        o,
        0.0,
        off(hold, [-20.0, hidden + 60.0, 0.0, 6.0]),
        (9.5, 1.0),
    );
    p.shape(o, 0.26, &grips.shows, closing(14.0).lag(0.01));
    p.arm(
        m,
        0.04,
        off(ASIDE_FOR_OTHER, [-40.0, -46.0, 0.0, -10.0]),
        6.0,
    );
    p.at(0.52, move |p| p.props.necklace.hang(o, &p.hands[o]));
    p.arm(o, 0.54, off(hold, [0.0, 9.0, 4.0, -4.0]), (8.0, 0.82));
    p.arm(o, 1.08, hold, 8.0);
    p.steady(o, 1.10);
    p.steady(m, 1.10);
    let shows_off = [
        sway(ACROSS, 10.0),
        sway(WRIST, 6.0).late(0.2),
        sway(LEAN, 4.0).late(0.1),
        sway(knuckle(LITTLE), 9.0).late(0.25),
        sway(knuckle(RING), 6.0).late(0.2),
    ];
    p.swing(o, 1.20, wave(1.35, 2.0, shows_off));
    creep_up(p, theft);
    let began = p.now + 2.80;
    p.at(2.80, move |p| theft.stalk(p, began, 0usize, None));
    // While the open fingers reach round the pearl they do not push it.
    p.at(2.90, move |p| p.props.necklace.ghost = Some(m));
    p.at(3.48, |p| p.props.necklace.ghost = None);
    p.shape(
        m,
        3.13,
        &grips.takes,
        closing(20.0).lag(0.004).damping(0.95),
    );
    p.at(3.27, move |p| {
        p.props.necklace.hold(m, &p.hands[m], LARGEST)
    });
    p.at(3.42, move |p| {
        let from = p.pinched(m);
        theft.tear(p, from, hold);
    });
    // The owner only nods.
    p.arm(
        o,
        3.51,
        off(hold, [0.0, -5.0, 0.0, 3.0, 0.0, 0.0, -7.0]),
        (13.0, 0.8),
    );
    p.arm(
        o,
        3.78,
        off(hold, [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 2.0]),
        (9.0, 0.8),
    );
    let flattered = opening(11.0).only(&[MIDDLE, RING, LITTLE]).lag(0.05);
    p.shape(o, 3.80, &grips.flattered, flattered);
    look_at_loot(p, theft);
    miss_it(p, theft, hold);
    show_empty(p, m);
    p.at(8.66, move |p| {
        [o, m].iter().for_each(|&h| p.hands[h].steady = false)
    });
    p.shape(o, 8.62, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.unwind_to_rest(o, 8.62);
    p.back(o, 8.64, 7.0);
    p.shape(m, 8.76, &p.shapes.relaxed, closing(7.5).lag(0.035));
    p.unwind_to_rest(m, 8.76);
    p.back(m, 8.80, 7.0);
    9.60
}

/// Step by step from below. The fingers try the pinch twice in the air.
fn creep_up(p: &mut Puppet, theft: Theft) {
    let Theft {
        thief: m,
        grips,
        foot,
        ..
    } = theft;
    let two = [THUMB, INDEX];
    p.shape(m, 0.90, &grips.half_open, closing(10.0).lag(0.02));
    let near = |p: &Puppet, by: [f32; 2], lean: f32| theft.takes(p, foot, by, lean, 0.0);
    let arm = near(p, [84.0, -14.0], 8.0);
    p.arm(m, 0.96, arm, (7.0, 0.95));
    for t in [1.38, 1.66] {
        p.shape(
            m,
            t,
            &grips.wide_open,
            closing(24.0).lag(0.0).only(&two).damping(0.8),
        );
        p.shape(
            m,
            t + 0.15,
            &grips.shuts,
            closing(34.0).lag(0.0).only(&two).damping(0.75),
        );
    }
    p.shape(m, 1.96, &grips.half_open, closing(12.0).lag(0.0).only(&two));
    let arm = near(p, [56.0, -8.0], 4.0);
    p.arm(m, 1.98, arm, (13.0, 0.85));
    let arm = near(p, [36.0, -5.0], 0.0);
    p.arm(m, 2.42, arm, (13.0, 0.85));
    p.shape(m, 2.46, &grips.opens, closing(9.0).lag(0.02));
}

/// The thief lifts the necklace to look at it, freezes when it is found out and slips away.
fn look_at_loot(p: &mut Puppet, theft: Theft) {
    let m = theft.thief;
    let (across, first, quick) = p.style.pick((0.070, 4.54, 11.0), (0.072, 4.60, 13.0));
    let mine = vec3(theft.side * across, theft.grips.top - 0.022, 0.016);
    let hidden = p.out_of_sight();
    let mut to = |t: f64, by: [f32; 2], lean: f32, more: [f32; 4], pull: (f32, f32)| {
        let arm = off(theft.takes(p, mine, by, lean, 1.0), more);
        p.arm(m, t, arm, pull);
    };
    let none = [0.0, 0.0, 0.0, 0.0];
    to(first, [6.0, 8.0], 6.0, none, (quick, 0.8));
    to(4.86, [0.0, 0.0], 6.0, none, (9.0, 0.85));
    to(5.80, [3.0, 5.0], 0.0, none, (26.0, 0.8));
    to(6.14, [0.0, 8.0], 0.0, none, (12.0, 0.9));
    to(
        6.26,
        [0.0, 0.0],
        0.0,
        [-10.0, hidden + 20.0, 0.0, 14.0],
        (9.0, 1.0),
    );
    let swings = [
        sway(ACROSS, 5.0),
        sway(WRIST, 5.0).late(0.1),
        sway(LEAN, 3.0).late(0.1),
    ];
    p.swing(m, 5.10, wave(2.0, 1.4, swings));
    p.at(6.86, |p| p.props.necklace.shown = false);
}

/// The owner rubs its empty fingers, understands, and points and shouts.
#[expect(clippy::approx_constant, reason = "6.28 is a time in seconds")]
fn miss_it(p: &mut Puppet, theft: Theft, hold: Arm) {
    let Theft {
        owner: o, grips, ..
    } = theft;
    let grasp = closing(24.0).lag(0.0).only(&[THUMB, INDEX]).damping(0.9);
    for (t, a) in [(4.86, 7.0), (5.02, -5.0), (5.18, 7.0), (5.34, 0.0)] {
        let mut rubs = grips.shows;
        rubs[THUMB] = thumb(grips.thumb, [0.0, 0.0, 0.0, 0.0, -a]);
        rubs[INDEX] = off(grips.index, [0.0, a, a * 0.6]);
        p.shape(o, t, &rubs, grasp);
    }
    p.shape(
        o,
        5.02,
        &grips.shows,
        closing(9.0).only(&[MIDDLE, RING, LITTLE]),
    );
    p.arm(
        o,
        5.36,
        off(hold, [0.0, 3.0, 6.0, -4.0, 0.0, 0.0, 8.0]),
        (9.0, 0.9),
    );
    p.shape(o, 5.44, &p.shapes.relaxed, opening(9.0).lag(0.02));
    let (x, y) = p.style.pick((-104.0, -16.0), (-92.0, 0.0));
    let shocked = [x, y, -10.0, -14.0, 0.0, 214.0, 14.0, 0.0];
    p.at(5.70, move |p| p.hands[o].unwind(&shocked));
    p.shape(
        o,
        5.72,
        &p.shapes.fan,
        opening(30.0).lag(0.004).damping(0.55),
    );
    p.arm(o, 5.70, shocked, (22.0, 0.68));
    p.tremble(o, 5.84, 6.16, 1.1);
    p.at(6.24, move |p| p.hands[o].unwind(&p.arms.aside));
    let shouts = off(p.arms.aside, [p.style.pick(-46.0, -34.0), 6.0]);
    p.arm(
        o,
        6.28,
        off(shouts, [-14.0, 0.0, 0.0, 6.0, 0.0, 0.0, 14.0]),
        (10.0, 0.9),
    );
    p.shape(o, 6.28, &p.shapes.point, closing(13.0).lag(0.014));
    for t in [6.66, 7.02, 7.80] {
        p.arm(
            o,
            t,
            off(shouts, [12.0, 0.0, 0.0, -4.0, 0.0, 0.0, -8.0]),
            (24.0, 0.7),
        );
        p.arm(
            o,
            t + 0.14,
            off(shouts, [-6.0, 0.0, 0.0, 2.0, 0.0, 0.0, 6.0]),
            (12.0, 0.85),
        );
    }
}

/// The thief comes back with nothing: the palm, the back and the palm again.
fn show_empty(p: &mut Puppet, m: usize) {
    let (x, aside) = p.style.pick((-112.0, -18.0), (-100.0, -14.0));
    let empty = [x, -52.0, 0.0, 14.0, -13.0, 194.0, 16.0, 0.0];
    p.at(6.94, move |p| p.hands[m].unwind(&empty));
    p.shape(m, 6.94, &p.shapes.fan, closing(10.0).lag(0.03).damping(0.8));
    p.arm(
        m,
        6.96,
        off(empty, [0.0, 10.0, 0.0, 3.0, 0.0, 0.0, 6.0]),
        (9.0, 0.78),
    );
    p.arm(
        m,
        7.50,
        off(empty, [aside, 4.0, 0.0, -14.0, 0.0, 158.0, -14.0]),
        (16.0, 0.86),
    );
    p.arm(
        m,
        8.14,
        off(empty, [0.0, 8.0, 0.0, 4.0, 0.0, 0.0, 10.0]),
        (15.0, 0.82),
    );
    p.arm(m, 8.46, empty, 8.0);
}

/// When the necklace of [`twirl`] begins to go round and when it slows down.
pub const TWIRLS: [f64; 2] = [1.9, 4.95];

/// The index finger comes up with a necklace round it, swings it twice and whirls it round.
pub fn twirl(p: &mut Puppet) -> f64 {
    let (m, o) = p.solo();
    let hold = p.style.pick(
        [-106.0, -64.0, 0.0, -60.0, 30.0, 180.0, 0.0, 0.0],
        [-84.0, -50.0, 0.0, -72.0, 38.0, 198.0, 0.0, 0.0],
    );
    // What is tied round the finger or sits on it takes the place where the necklace goes.
    let along = if p.decorations.fills_middle(m) {
        p.style.pick(0.78, 0.84)
    } else {
        p.style.pick(0.62, 0.84)
    };
    let low = p.out_of_sight() + 30.0;
    p.hands[m].unwind(&hold);
    p.arm(o, 0.03, off(AWAY, [-26.0, -100.0, -20.0, 6.0]), 7.0);
    p.arm(m, 0.0, off(hold, [0.0, low, 0.0, 8.0]), (9.5, 1.0));
    p.shape(m, 0.05, &p.shapes.point, closing(12.0));
    p.at(0.52, move |p| {
        p.props.necklace.wear(m, &p.hands[m], along, 0.68)
    });
    p.arm(m, 0.54, off(hold, [0.0, 8.0, 0.0, -2.0]), (8.5, 0.82));
    p.arm(m, 1.04, hold, 8.0);
    p.steady(m, 1.08);
    let way = -f64::from(p.hands[m].mirror());
    p.at(1.26, move |p| p.props.necklace.start_whirl(way));
    p.at(TWIRLS[1], |p| p.props.necklace.calm_whirl());
    p.at(6.4, move |p| {
        p.props.necklace.stop_whirl();
        p.hands[m].push = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    });
    p.at(6.50, move |p| p.hands[m].steady = false);
    p.arm(m, 6.56, off(hold, [0.0, low - 60.0, 0.0, 8.0]), (7.5, 1.0));
    p.at(7.10, |p| p.props.necklace.shown = false);
    p.shape(m, 7.16, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.unwind_to_rest(m, 7.18);
    p.back(m, 7.20, 7.5);
    p.back(o, 7.16, 6.5);
    8.05
}
