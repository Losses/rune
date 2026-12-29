//! The points of the toon glove and how they are joined: a sleeve of 24 columns from the knuckles
//! to the cuff, and tubes of eight columns for the three fingers and the thumb.

use std::f32::consts::TAU;

use crate::glove::topology::{AROUND, PALM_PART, Ring, Topology, Tube};
use crate::math::{Vec3, vec3};
use crate::rig::PALM;
use crate::rig::hose::{FINGER_RINGS, FINGERS, FOREARM, MM, THUMB_RINGS, WRIST, section};
use crate::style::Style;

/// Points round the palm and the cuff.
pub const COLUMNS: usize = AROUND * FINGERS;

/// A cross-section of the palm: where it is, half its width, half its thickness and how high its
/// middle is, in millimetres.
pub const PALM_ROWS: [[f32; 4]; 8] = [
    [-51.0, 42.0, 19.0, 0.8],
    [-43.0, 45.5, 22.6, 0.2],
    [-34.0, 47.4, 25.6, -0.8],
    [-25.0, 47.6, 27.6, -1.6],
    [-16.0, 45.8, 28.2, -2.0],
    [-7.0, 42.0, 27.2, -1.9],
    [1.5, 35.6, 24.2, -1.1],
    [9.0, 27.0, 19.6, -0.2],
];
/// The first row of the cuff. Before it are the row the fingers grow from and the palm.
pub const FIRST_CUFF: usize = PALM_ROWS.len() + 1;
/// The rolled cuff: how far each row is from the wrist and how much wider than it. The last ones
/// are turned inwards.
const CUFF: [[f32; 2]; 9] = [
    [11.4, -1.4],
    [11.2, 0.6],
    [12.4, 3.8],
    [16.2, 5.6],
    [20.4, 4.4],
    [22.4, 1.0],
    [21.2, -2.6],
    [15.0, -4.2],
    [7.0, -5.0],
];
/// The first of the three rows and the column of the hole that the thumb grows from.
const HOLE: usize = 2;
pub const HOLE_COLUMN: usize = 21;
/// How many degrees the rows round the hole open towards the back of the hand and towards the palm,
/// and how much of it the columns farther away still open.
const GAP: [f32; 9] = [0.0, 3.0, 10.0, 18.0, 18.0, 10.0, 3.0, 0.0, 0.0];
const FALL: [f32; 9] = [1.0, 0.88, 0.76, 0.64, 0.52, 0.40, 0.28, 0.16, 0.06];
/// How much the back of the first rows follows the fingers.
const BUMP: [f32; 4] = [0.0, 1.0, 0.55, 0.2];

/// The point of the palm at row `r`, column `c`, which wraps round.
pub fn palm(r: usize, c: usize) -> u16 {
    (r * COLUMNS + c % COLUMNS) as u16
}

/// The column of the palm that finger `f` (1 to 3) grows its column `k` from: the back of the hand
/// first, then the inside.
const fn column(f: usize, k: usize) -> usize {
    if k < 4 {
        4 * (f - 1) + k
    } else {
        4 * FINGERS + 4 * (FINGERS - f) + (k - 4)
    }
}

/// The finger over column `c` of the palm, and the column of the finger there.
const fn over(c: usize) -> (usize, usize) {
    let half = COLUMNS / 2;
    if c < half {
        ((c >> 2) + 1, c & 3)
    } else {
        (FINGERS - ((c - half) >> 2), 4 + ((c - half) & 3))
    }
}

/// Point `k` of the ring of a finger with these radii in millimetres, turned by `twist` points.
pub fn ring_point([_, rx, ry]: [f32; 3], k: usize, twist: f32) -> Vec3 {
    // The cloth lies a little inside of its control points.
    const OUTSIDE: f32 = 1.09;
    let (sin, cos) = (22.5 + 45.0 * (k as f32 + twist)).to_radians().sin_cos();
    vec3(cos * rx, sin * ry, 0.0) * (OUTSIDE * MM)
}

/// The angle of column `c` round the palm.
pub fn turn(c: usize) -> f32 {
    (c as f32 + 0.5) / COLUMNS as f32 * TAU
}

/// Point `c` of row `r` of the palm.
fn palm_point(r: usize, c: usize) -> Vec3 {
    let [z, wide, thick, high] = PALM_ROWS[r - 1];
    let half = COLUMNS as i32 / 2;
    let from_hole = (c as i32 - HOLE_COLUMN as i32 - 1 + 3 * half).rem_euclid(2 * half) - half;
    let fall = |n: i32| FALL.get(n as usize).copied().unwrap_or(0.0);
    let gap = if from_hole >= 0 {
        fall(from_hole)
    } else {
        -fall(-1 - from_hole)
    } * GAP[r];
    let (sin, cos) = (turn(c) + gap.to_radians()).sin_cos();
    let bump = if c < COLUMNS / 2 {
        [-1.6, 1.5, 1.5, -1.6][c & 3] * BUMP.get(r).copied().unwrap_or(0.0)
    } else {
        0.0
    };
    vec3(cos * wide, sin * thick + high + bump, z) * MM
}

/// Where every point sits on its frame while the hand is at rest, in the order of [`topology`].
pub fn resting() -> Vec<Vec3> {
    let mut out: Vec<Vec3> = (0..COLUMNS)
        .map(|c| ring_point(FINGER_RINGS[0], over(c).1, 0.0))
        .collect();
    for r in 1..FIRST_CUFF {
        out.extend((0..COLUMNS).map(|c| palm_point(r, c)));
    }
    let [_, wide, thick, _] = PALM_ROWS[PALM_ROWS.len() - 1];
    for [z, wider] in CUFF {
        out.extend((0..COLUMNS).map(|c| {
            let (sin, cos) = turn(c).sin_cos();
            vec3(cos * (wide + wider), sin * (thick + wider), z) * MM
        }));
    }
    let fingers = std::iter::repeat_n(&FINGER_RINGS[1..], FINGERS);
    for ring in fingers.chain([&THUMB_RINGS[1..]]).flatten() {
        out.extend((0..AROUND).map(|k| ring_point(*ring, k, 0.0)));
    }
    out
}

/// The joined points of the glove.
pub fn topology() -> Topology {
    let rows = FIRST_CUFF + CUFF.len();
    let mut t = Topology::empty(Style::Toon, COLUMNS, rows, FIRST_CUFF + 1);
    sleeve(&mut t);
    let grow = |t: &mut Topology, base: Ring, f: usize| {
        let frames: Vec<usize> = (1..FINGER_RINGS.len()).map(|i| section(f, i)).collect();
        t.tube(base, &frames, f as u8)
    };
    let fingers: Vec<Tube> = (1..=FINGERS)
        .map(|f| grow(&mut t, std::array::from_fn(|k| column(f, k) as u16), f))
        .collect();
    let (c, next) = (HOLE_COLUMN, HOLE_COLUMN + 1);
    let hole = [
        palm(HOLE + 3, c),
        palm(HOLE + 3, next),
        palm(HOLE + 2, next),
        palm(HOLE + 1, next),
        palm(HOLE, next),
        palm(HOLE, c),
        palm(HOLE + 1, c),
        palm(HOLE + 2, c),
    ];
    let thumb = grow(&mut t, hole, 0);
    t.fingers.push(thumb);
    t.fingers.extend(fingers);
    t
}

fn sleeve(t: &mut Topology) {
    for c in 0..COLUMNS {
        t.point(section(over(c).0, 0), PALM_PART);
    }
    for r in 1..t.rows {
        let frame = match r {
            _ if r >= FIRST_CUFF => FOREARM,
            _ if r == FIRST_CUFF - 1 => WRIST,
            _ => PALM,
        };
        for _ in 0..COLUMNS {
            t.point(frame, PALM_PART);
        }
    }
    let last = t.rows - 1;
    for r in 0..last {
        for c in 0..COLUMNS {
            // The thumb grows out of the hole left here.
            if c == HOLE_COLUMN && (HOLE..HOLE + 3).contains(&r) {
                continue;
            }
            t.faces.push([
                palm(r, c),
                palm(r, c + 1),
                palm(r + 1, c + 1),
                palm(r + 1, c),
            ]);
        }
    }
    // The cuff has a floor, so that nobody sees the fingers from inside.
    for c in 0..COLUMNS / 2 - 1 {
        t.faces.push([
            palm(last, c),
            palm(last, c + 1),
            palm(last, COLUMNS - 2 - c),
            palm(last, COLUMNS - 1 - c),
        ]);
    }
    for f in 1..FINGERS {
        t.faces.push(
            [
                column(f, 4),
                column(f + 1, 7),
                column(f + 1, 0),
                column(f, 3),
            ]
            .map(|c| c as u16),
        );
    }
}
