//! Steps of a dance. Unlike all other acts they go with the beat of the music: they are written in
//! beats, and [`Puppet::beat`] says how long one is.

use std::f64::consts::TAU;

use super::book;
use super::fingers::slip;
use crate::arms::Arm;
use crate::hand::{INDEX, LITTLE, MIDDLE, RING, Sway, THUMB, channel::*, sway, wave};
use crate::puppet::Puppet;
use crate::script::{closing, ease, off, opening};

/// Every step has this long to get ready, in seconds. Then it is on the beat.
const READY: f64 = 0.62;
pub const ON_BEAT: [f64; 1] = [READY];
/// How long after its cue a pose strikes the eye.
const STRIKE: f64 = 0.08;
/// How long a hand needs from the last beat back to rest.
const HOME: f64 = 1.0;

/// The length of the shortest number of beats that is at least `seconds`. It is a power of two.
fn beats_of(beat: f64, seconds: f64) -> f64 {
    let mut length = beat.max(0.05) * 0.5;
    while length < seconds {
        length *= 2.0;
    }
    length
}

/// The length of the number of beats that is nearest to `seconds`. It is a power of two.
fn beats_near(beat: f64, seconds: f64) -> f64 {
    let beat = beat.max(0.05);
    beat * (seconds / beat).log2().round().exp2()
}

/// Back to rest after the last beat of a step.
fn end(p: &mut Puppet, h: usize, t: f64) -> f64 {
    p.shape(h, t, &p.shapes.relaxed, opening(7.5).lag(0.03));
    p.unwind_to_rest(h, t);
    p.back(h, t + 0.06, 7.5);
    t + HOME
}

/// Snaps on every strong beat, once on this side and once on that.
pub fn snaps(p: &mut Puppet) -> f64 {
    const SNAPS: usize = 8;
    let (m, _) = p.solo();
    let hold = [-104.0, -40.0, 28.0, -8.0, 0.0, 252.0, 6.0, 0.0];
    let every = beats_of(p.beat, 0.46);
    p.arm(m, 0.0, hold, 9.0);
    p.shape(m, 0.02, &p.shapes.snap_ready, closing(15.0).lag(0.02));
    for i in 0..SNAPS {
        let hit = READY + i as f64 * every;
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        let there = off(hold, [16.0 * side, 0.0, 0.0, 13.0 * side]);
        let grip = closing(34.0)
            .lag(0.0)
            .only(&[THUMB, INDEX, MIDDLE])
            .damping(1.0);
        p.shape(m, hit - 0.24, &p.shapes.snap_hold, grip);
        let cocked = [0.0, 6.0, -4.0, 2.0, 0.0, -4.0, 12.0];
        p.arm(m, hit - 0.24, off(there, cocked), (13.0, 0.95));
        slip(p, m, hit, p.shapes.snap_slip[MIDDLE]);
        p.digit(m, hit, INDEX, p.shapes.snap_slip[INDEX], (44.0, 0.7));
        let thrown = [2.0, -8.0, 8.0, 1.0, 4.0, 4.0, -8.0];
        p.arm(m, hit, off(there, thrown), (17.0, 0.8));
        let rest = closing(16.0).lag(0.0).only(&[THUMB, INDEX, RING, LITTLE]);
        p.shape(m, hit + 0.07, &p.shapes.snap_done, rest);
        p.digit(m, hit + 0.07, MIDDLE, p.shapes.snap_done[MIDDLE], 26.0);
    }
    end(p, m, READY + (SNAPS - 1) as f64 * every + 0.5)
}

/// Throws the horns with the beat, and shakes them at the end.
pub fn horns(p: &mut Puppet) -> f64 {
    let (m, _) = p.solo();
    p.arm(m, 0.0, off(HORNS, [0.0, -16.0, -14.0, 4.0]), 9.0);
    p.shape(m, 0.02, &p.shapes.curl, closing(16.0).fingers());
    p.digit(m, 0.06, THUMB, p.shapes.rock[THUMB], 14.0);
    throw_horns(p, m, READY)
}

const HORNS: Arm = [-92.0, -44.0, 20.0, -4.0, 4.0, 184.0, 2.0, 0.0];

/// The poses that count from four down to one.
const COUNT: [usize; 4] = [94, 93, 92, 98];

/// Counts four beats down on the fingers. The horns are out on the beat after that.
pub fn countdown(p: &mut Puppet) -> f64 {
    let (m, _) = p.solo();
    let every = horns_every(p);
    p.arm(m, 0.0, off(HORNS, [0.0, -8.0]), 9.0);
    p.shape(m, 0.02, &p.shapes.curl, closing(16.0));
    for (i, pose) in COUNT.into_iter().enumerate() {
        book::strike(p, m, READY - STRIKE + i as f64 * every, pose);
    }
    let hit = READY + COUNT.len() as f64 * every;
    let crouch = off(HORNS, [0.0, -20.0, -14.0, 0.0, -12.0]);
    p.at(hit - every * 0.55, |p| p.hands[p.lead].unwind(&HORNS));
    p.arm(m, hit - every * 0.55, crouch, 16.0);
    p.shape(
        m,
        hit - every * 0.55,
        &p.shapes.curl,
        closing(24.0).fingers(),
    );
    p.digit(m, hit - every * 0.5, THUMB, p.shapes.rock[THUMB], 20.0);
    throw_horns(p, m, hit)
}

fn horns_every(p: &Puppet) -> f64 {
    beats_of(p.beat, 0.32)
}

/// The horns come out at `first` and are thrown eight times with the beat.
fn throw_horns(p: &mut Puppet, m: usize, first: f64) -> f64 {
    const THROWS: usize = 8;
    let every = horns_every(p);
    let out = closing(30.0)
        .only(&[INDEX, RING, LITTLE])
        .lag(0.0)
        .damping(0.56);
    p.shape(m, first - 0.13, &p.shapes.rock, out);
    let mut hit = first;
    for i in 0..THROWS {
        let side = if (i / 2) % 2 == 0 { 1.0 } else { -1.0 };
        let there = off(HORNS, [9.0 * side, 0.0, 0.0, 10.0 * side]);
        if i > 0 {
            let up = [0.0, 14.0, -8.0, 0.0, -13.0, 0.0, 8.0];
            p.arm(m, hit - every * 0.45, off(there, up), (13.0, 0.9));
        }
        let down = [0.0, -9.0, 16.0, 0.0, 19.0, 0.0, -10.0];
        p.arm(m, hit - 0.04, off(there, down), (22.0, 0.66));
        hit += every;
    }
    let high = off(HORNS, [0.0, 16.0, 8.0, 0.0, 0.0, 0.0, 6.0]);
    p.arm(m, hit - 0.05, high, (18.0, 0.6));
    p.tremble(m, hit, hit + every, 1.6);
    end(p, m, hit + every)
}

/// The legs of a hand that walks on two fingers. The knee of the leg that comes forward bends.
fn legs() -> [Sway; 6] {
    [
        sway(knuckle(INDEX), -15.5).late(0.12),
        sway(knuckle(MIDDLE), 15.5).late(0.12),
        sway(middle(INDEX), 50.0).late(-0.13).above(),
        sway(middle(MIDDLE), 50.0).late(0.37).above(),
        sway(UP, 6.0).late(0.30).times(2.0),
        sway(LEAN, 3.0).late(0.1).times(2.0),
    ]
}

/// How long before a foot comes down a pair of steps begins, in pairs, so that it does on a beat.
const FOOTFALL: f64 = 0.325;
/// How far a pair of steps goes, in metres.
const PAIR: f32 = 0.102;
/// How long the hand needs to turn upside down, in seconds. Then it walks on the beat.
const TURNED: f64 = 0.95;
pub const WALKS: [f64; 1] = [TURNED];
/// How the hand stands on two fingers.
fn stands(p: &Puppet) -> Arm {
    let mut arm = p.arms.walk;
    arm[0] = -84.0;
    // What hangs from the finger needs room below it.
    arm[1] += 20.0;
    arm
}

/// Walks up and down on two fingers: some steps there, a jump that turns it round, and the same
/// steps back. The whole hand moves over the desktop; see [`Puppet::travel`].
pub fn stroll(p: &mut Puppet) -> f64 {
    let (m, _) = p.solo();
    // Two steps, one on each beat.
    let stride = beats_near(p.beat, 0.85);
    // Towards the side where there is more room, and no farther than that.
    let [left, right] = p.leeway;
    let (way, room) = if left >= right {
        (-1.0, left)
    } else {
        (1.0, right)
    };
    let pairs = 3.0;
    let far = (PAIR * pairs as f32).min(room.max(0.0));
    let stands = stands(p);
    let back_way = off(stands, [0.0, 0.0, 0.0, 0.0, 0.0, -180.0]);
    // The palm looks the way it goes. The right hand in the picture is mirrored.
    let ahead = -p.hands[m].mirror() * way;
    let (there, back) = if ahead > 0.0 {
        (back_way, stands)
    } else {
        (stands, back_way)
    };
    p.hands[m].unwind(&there);
    p.arm(m, 0.0, there, 6.5);
    p.shape(m, 0.02, &p.shapes.walk, closing(13.0));
    let walk = pairs * stride;
    let turned = TURNED + walk + stride * 2.0;
    for (start, from, to) in [(TURNED, 0.0, way * far), (turned, way * far, 0.0)] {
        p.at(start, move |p| {
            p.travel_from = p.travel - from;
        });
        // The feet come down on the beats.
        let start = start + FOOTFALL * stride;
        p.tween(start, walk, move |p, u| {
            // The body gets going and stops softly; between that it is as fast as its feet.
            let soft = u + ((f64::from(u) * TAU).sin() / TAU) as f32 * 0.12;
            p.travel = p.travel_from + from + (to - from) * soft.clamp(0.0, 1.0);
        });
        let gait = wave((1.0 / stride) as f32, pairs as f32, legs());
        p.swing(m, start, gait.hold(-0.9));
    }
    // The feet stand before the jump, and the hand lands on a beat.
    leap(p, m, TURNED + walk + stride, stride, back);
    let done = turned + walk;
    leap(p, m, done + stride, stride, there);
    // It turns round again slowly enough to be seen.
    let t = done + stride * 2.0;
    p.shape(m, t, &p.shapes.relaxed, opening(6.0).lag(0.04));
    p.unwind_to_rest(m, t);
    p.back(m, t + 0.06, 5.2);
    t + HOME + 0.3
}

/// Bends both legs, jumps and comes down in `stands` when `length` is over.
fn leap(p: &mut Puppet, m: usize, t: f64, length: f64, stands: Arm) {
    for f in [INDEX, MIDDLE] {
        let bent = off(p.shapes.walk[f], [12.0, 26.0, 14.0]);
        p.digit(m, t, f, bent, 24.0);
        p.digit(m, t + length * 0.25, f, p.shapes.walk[f], (30.0, 0.7));
        p.digit(m, t + length * 0.78, f, bent, 26.0);
        p.digit(m, t + length, f, p.shapes.walk[f], (22.0, 0.7));
    }
    p.arm(m, t + length * 0.25, off(stands, [0.0, 34.0]), (15.0, 0.85));
    p.arm(m, t + length * 0.70, off(stands, [0.0, -6.0]), (22.0, 0.7));
    p.arm(m, t + length, stands, 14.0);
}

/// Poses that follow each other well: each row is a phrase.
const PHRASES: [[usize; 8]; 5] = [
    [98, 92, 93, 94, 95, 102, 90, 91],
    [18, 32, 19, 34, 85, 20, 67, 91],
    [75, 34, 39, 82, 20, 27, 85, 90],
    [30, 6, 35, 23, 5, 73, 15, 22],
    [96, 97, 60, 100, 68, 104, 91, 20],
];

/// Eight poses of the book from pose `page` on that one hand can hold, and the page after them.
fn leaf(mut page: usize) -> ([usize; 8], usize) {
    let mut poses = [0; 8];
    for pose in &mut poses {
        while book::takes_both(page % book::POSES) {
            page += 1;
        }
        *pose = page % book::POSES;
        page += 1;
    }
    (poses, page % book::POSES)
}

/// Strikes a pose on every beat, as in front of a mirror. Every second time it goes on through
/// the book, so that sooner or later all of its poses are seen.
pub fn vogue(p: &mut Puppet) -> f64 {
    let (m, _) = p.solo();
    let turn = p.phrases;
    p.phrases += 1;
    let phrase = if turn.is_multiple_of(2) {
        PHRASES[turn / 2 % PHRASES.len()]
    } else {
        let (poses, page) = leaf(p.page);
        p.page = page;
        poses
    };
    let every = beats_of(p.beat, 0.44);
    p.arm(m, 0.0, off(p.arms.aside, [0.0, -8.0]), 8.0);
    p.shape(m, 0.05, &p.shapes.curl, closing(12.0));
    for (i, pose) in phrase.into_iter().enumerate() {
        // A pose that is struck is there a little after its cue.
        book::strike(p, m, READY - STRIKE + i as f64 * every, pose);
    }
    end(p, m, READY + phrase.len() as f64 * every)
}

/// Drums with the fingers: the thumb on the beat, the other fingers in between, and a roll.
pub fn drum(p: &mut Puppet) -> f64 {
    let (m, _) = p.solo();
    let rest = *p.rest(m);
    let table = off(rest, [0.0, -4.0, 10.0, 6.0, -26.0, 0.0, 14.0]);
    p.arm(m, 0.0, table, 9.0);
    let half = beats_of(p.beat, 0.40) * 0.5;
    let press = |p: &mut Puppet, t: f64, f: usize, deep: f32| {
        let up = p.shapes.rest(m)[f];
        let raised = off(up, [-9.0, -4.0]);
        let down = if f == THUMB {
            off(up, [-10.0, 16.0, 14.0, 14.0, 16.0])
        } else {
            off(up, [26.0 * deep, 14.0 * deep, 7.0 * deep])
        };
        p.digit(m, t - 0.10, f, raised, 30.0);
        p.digit(m, t - 0.025, f, down, (62.0, 0.95));
        p.digit(m, t + 0.07, f, up, 24.0);
    };
    let bars = 2;
    for bar in 0..bars {
        let start = READY + bar as f64 * half * 8.0;
        for (n, f) in [THUMB, INDEX, MIDDLE, INDEX, THUMB, MIDDLE, RING, INDEX]
            .into_iter()
            .enumerate()
        {
            let t = start + n as f64 * half;
            let (deep, nod) = if n % 2 == 0 {
                (1.1, -14.0)
            } else {
                (0.7, -2.0)
            };
            press(p, t, f, deep);
            p.arm(
                m,
                t - 0.03,
                off(table, [0.0, nod * 0.5, 0.0, 0.0, 0.0, 0.0, nod]),
                (30.0, 0.7),
            );
            p.arm(m, t + half * 0.45, table, 14.0);
        }
    }
    // The roll goes from the little finger to the index finger twice and ends on the thumb.
    let roll = READY + bars as f64 * half * 8.0;
    for (n, f) in [LITTLE, RING, MIDDLE, INDEX, LITTLE, RING, MIDDLE, INDEX]
        .into_iter()
        .enumerate()
    {
        press(p, roll + n as f64 * half * 0.5, f, 1.2);
    }
    let last = roll + half * 4.0;
    press(p, last, THUMB, 1.0);
    p.arm(
        m,
        last,
        off(table, [0.0, 14.0, 0.0, -6.0, 0.0, 0.0, 22.0]),
        (18.0, 0.7),
    );
    end(p, m, last + 0.55)
}

/// Where a baton is on the beats of a bar of four: down, in, out and up. Across and up in
/// millimetres, and how far the hand leans.
const BATON: [[f32; 3]; 4] = [
    [0.0, -24.0, -20.0],
    [20.0, -8.0, 18.0],
    [-26.0, -6.0, -52.0],
    [-2.0, 26.0, 6.0],
];

/// Conducts two bars with a baton and closes the last one.
pub fn conduct(p: &mut Puppet) -> f64 {
    let (m, _) = p.solo();
    // High enough that the whole arm stays in the picture on the first beat.
    let hold = off(p.arms.wand, [0.0, 38.0]);
    let every = beats_of(p.beat, 0.42);
    let ready = off(hold, [0.0, 26.0, -6.0, 26.0, 0.0, 0.0, -4.0, 6.0]);
    p.arm(m, 0.0, off(hold, [0.0, -12.0, -8.0, 14.0]), 9.5);
    p.shape(m, 0.02, &p.shapes.curl, closing(14.0).fingers());
    p.digit(m, 0.08, THUMB, p.shapes.fist[THUMB], 14.0);
    p.at(0.26, move |p| p.props.wand.take(m));
    p.arm(m, 0.30, ready, 13.0);
    let beats = 8;
    for i in 0..beats {
        let [x, y, lean] = BATON[i % 4];
        let t = READY + i as f64 * every;
        // It falls onto the beat and springs off again.
        let there = off(hold, [x, y - 5.0, 8.0, lean, 0.0, 0.0, 4.0, lean * -0.2]);
        p.arm(m, t - 0.09, there, (14.0, 0.8));
        p.arm(m, t + 0.12, off(there, [0.0, 14.0, -4.0, 8.0]), 8.0);
    }
    let t = READY + beats as f64 * every;
    let closes = off(hold, [0.0, -20.0, 14.0, -30.0, 0.0, 0.0, 6.0, -14.0]);
    p.arm(m, t - 0.14, closes, (12.0, 0.75));
    p.at(t + 0.02, |p| p.props.wand.throw_stars(6));
    p.tremble(m, t, t + 0.16, 0.8);
    p.at(t + 0.62, |p| p.props.wand.shown = false);
    end(p, m, t + 0.66)
}

/// The open hand flutters and swings from side to side, two beats each way.
pub fn jazz(p: &mut Puppet) -> f64 {
    let (m, _) = p.solo();
    let hold = [-88.0, -46.0, 18.0, -6.0, 4.0, 184.0, 0.0, 0.0];
    let every = beats_of(p.beat, 0.60);
    p.arm(m, 0.0, off(hold, [0.0, -18.0, -10.0]), 9.5);
    p.shape(m, 0.02, &p.shapes.curl, closing(16.0));
    p.shape(
        m,
        READY - 0.09,
        &p.shapes.fan,
        closing(30.0).lag(0.0).damping(0.5),
    );
    p.arm(m, READY - 0.09, off(hold, [0.0, 10.0, 8.0]), (20.0, 0.6));
    let swings = 8;
    let length = swings as f64 * every;
    let flutter = [sway(TURN, 24.0), sway(LEAN, 3.0).late(0.2)];
    // It flutters a whole number of times on each swing.
    let hz = (6.4 * every).round() / every;
    p.swing(
        m,
        READY + 0.10,
        wave(hz as f32, (hz * length) as f32, flutter),
    );
    for i in 0..swings {
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        let t = READY + (i + 1) as f64 * every;
        let there = off(hold, [20.0 * side, 6.0, 4.0, 19.0 * side]);
        p.arm(m, t - 0.05, there, (19.0, 0.68));
    }
    end(p, m, READY + length)
}

/// A wave runs through the hand, from the wrist into the fingertips, with every second beat.
pub fn ride(p: &mut Puppet) -> f64 {
    let (m, _) = p.solo();
    let hold = [-104.0, -14.0, 22.0, -62.0, -6.0, 268.0, 0.0, 0.0];
    let every = beats_of(p.beat, 0.80);
    let waves = 5.0;
    p.hands[m].unwind(&hold);
    p.arm(m, 0.0, hold, 8.5);
    p.shape(m, 0.04, &p.shapes.flat, closing(9.0));
    let mut parts = vec![
        sway(UP, 13.0),
        sway(WRIST, 24.0).late(0.18),
        sway(ACROSS, 9.0).late(0.25).times(0.5),
    ];
    for f in 1..5 {
        let late = 0.34 + f as f32 * 0.018;
        parts.push(sway(knuckle(f), -17.0).late(late));
        parts.push(sway(middle(f), -13.0).late(late + 0.10));
    }
    p.swing(m, READY, wave((1.0 / every) as f32, waves, parts));
    // It dives a little deeper in the middle.
    p.tween(READY, waves as f64 * every, move |p, u| {
        let deep = ease(1.0 - (u * 2.0 - 1.0).abs());
        p.hands[m].slide(hold[0] - 16.0 * deep);
    });
    end(p, m, READY + f64::from(waves) * every)
}
