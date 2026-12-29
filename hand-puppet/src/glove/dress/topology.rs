//! How the control points of the dress glove are joined: a sleeve of 32 columns from the knuckles
//! to the cuff, and five tubes of eight columns for the fingers.

use super::super::topology::{PALM_PART, Ring, Topology, Tube};
use crate::rig::jointed::FOREARM;
use crate::style::Style;

/// Points round the palm and the cuff.
pub const COLUMNS: usize = 32;

/// Where the rings of a finger are: the phalanx, and how far along it, where 1 is the joint.
const FINGER_RINGS: [(usize, f32); 11] = [
    (0, 0.64),
    (0, 0.86),
    (0, 1.0),
    (1, 0.14),
    (1, 0.46),
    (1, 0.84),
    (1, 1.0),
    (2, 0.15),
    (2, 0.42),
    (2, 0.70),
    (2, 0.92),
];
const THUMB_RINGS: [(usize, f32); 10] = [
    (0, 0.56),
    (0, 1.0),
    (1, 0.16),
    (1, 0.50),
    (1, 0.84),
    (1, 1.0),
    (2, 0.15),
    (2, 0.42),
    (2, 0.70),
    (2, 0.92),
];
/// How far each ring of the cuff is from the wrist, in millimetres. The last ones turn inwards.
pub const CUFF: [f32; 13] = [
    3.5, 7.5, 11.5, 15.5, 19.5, 24.5, 30.0, 36.0, 41.5, 45.4, 46.8, 45.6, 35.0,
];
/// The rows of the palm before the cuff.
const PALM_ROWS: usize = 9;

/// A frame between the two bones of a joint comes after the 26 bones: see [`middle`].
pub const FIRST_MIDDLE: usize = 26;
/// The frame between the forearm and the palm.
pub const WRIST: usize = 40;
pub const FRAME_COUNT: usize = 41;

/// The frame that halves the bend of joint `j` of finger `f` (thumb first).
pub const fn middle(f: usize, j: usize) -> usize {
    FIRST_MIDDLE + if f == 0 { j } else { 2 + (f - 1) * 3 + j }
}

/// The point of the palm at row `r`, column `c`, which wraps round.
pub fn palm(r: usize, c: i32) -> u16 {
    (r * COLUMNS) as u16 + c.rem_euclid(COLUMNS as i32) as u16
}

/// The column of the palm that finger `f` (1 to 4) grows its column `k` from: the back of the hand
/// first, then the inside.
pub const fn column(f: usize, k: usize) -> usize {
    if k < 4 {
        4 * (f - 1) + k
    } else {
        16 + 4 * (4 - f) + (k - 4)
    }
}

/// The finger over column `c` of the palm, and the column of the finger there.
const fn over(c: usize) -> (usize, usize) {
    if c < 16 {
        ((c >> 2) + 1, c & 3)
    } else {
        (4 - ((c - 16) >> 2), 4 + ((c - 16) & 3))
    }
}

/// The joined points of the glove.
pub fn topology() -> Topology {
    let rows = PALM_ROWS + CUFF.len();
    let mut t = Topology::empty(Style::Dress, COLUMNS, rows, rows - 2);
    sleeve(&mut t);
    let tubes: Vec<Tube> = (1..5)
        .map(|f| {
            let base: Ring = std::array::from_fn(|k| column(f, k) as u16);
            let frames = FINGER_RINGS.map(|(g, u)| {
                if u == 1.0 {
                    middle(f, g + 1)
                } else {
                    5 * f + 1 + g
                }
            });
            t.tube(base, &frames, f as u8)
        })
        .collect();
    let hole = [
        palm(5, 31),
        palm(5, 0),
        palm(4, 0),
        palm(3, 0),
        palm(2, 0),
        palm(2, 31),
        palm(3, 31),
        palm(4, 31),
    ];
    let mut frames = THUMB_RINGS.map(|(g, u)| if u == 1.0 { middle(0, g) } else { 1 + g });
    frames[0] = 0;
    let thumb = t.tube(hole, &frames, 0);
    t.fingers.push(thumb);
    t.fingers.extend(tubes);
    t
}

fn sleeve(t: &mut Topology) {
    for c in 0..COLUMNS {
        let (f, k) = over(c);
        let on_finger = matches!(k % 4, 1 | 2)
            || (f == 1 && matches!(k, 0 | 7))
            || (f == 4 && matches!(k, 3 | 4));
        let frame = if on_finger { 5 * f + 1 } else { middle(f, 0) };
        t.point(frame, PALM_PART);
    }
    for r in 1..PALM_ROWS {
        for c in 0..COLUMNS {
            let frame = match r {
                1 => middle(over(c).0, 0),
                8 => WRIST,
                _ => 0,
            };
            t.point(frame, PALM_PART);
        }
    }
    for _ in 0..CUFF.len() * COLUMNS {
        t.point(FOREARM, PALM_PART);
    }
    for r in 0..t.rows - 1 {
        for c in 0..COLUMNS as i32 {
            // The thumb grows out of the hole left here.
            if c == 31 && (2..5).contains(&r) {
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
    for f in 1..4 {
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
