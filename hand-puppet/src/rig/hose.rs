//! The skeleton of the toon glove. Its fingers have no joints: each is a hose whose bends are
//! spread over a stretch of it, walked in small steps from the root to the tip, so that it bends
//! round without a corner. The ring finger and the little one are a single finger.

use super::{Bones, Finger, PALM, Posture, Thumb};
use crate::math::{Frame, Vec3, smoothstep, vec3};

/// The sizes are written in millimetres and the whole glove is a little larger.
pub const MM: f32 = 0.001_16;
/// The fingers that are not the thumb.
pub const FINGERS: usize = 3;

/// The bone after the palm.
pub const FOREARM: usize = 1;
/// Halves the bend between the forearm and the palm.
pub const WRIST: usize = 2;
const FIRST: usize = 3;
pub const BONE_COUNT: usize = FIRST + FINGERS * FINGER_RINGS.len() + THUMB_RINGS.len();

/// The rings of a finger and of the thumb: how far each is from the root and its two radii.
pub const FINGER_RINGS: [[f32; 3]; 10] = [
    [2.0, 12.8, 13.6],
    [12.0, 12.0, 12.8],
    [20.0, 12.1, 12.8],
    [29.0, 12.6, 13.0],
    [38.0, 13.0, 13.3],
    [47.0, 13.0, 13.3],
    [55.0, 12.4, 12.7],
    [61.7, 11.2, 11.4],
    [66.4, 6.2, 6.3],
    [67.6, 1.4, 1.4],
];
pub const THUMB_RINGS: [[f32; 3]; 10] = [
    [0.0, 0.0, 0.0],
    [30.0, 15.5, 15.0],
    [38.0, 14.2, 13.8],
    [46.0, 13.2, 12.8],
    [55.0, 13.3, 12.9],
    [64.0, 14.0, 13.6],
    [72.5, 13.8, 13.4],
    [79.5, 12.1, 11.9],
    [84.3, 6.8, 6.7],
    [85.6, 1.5, 1.5],
];

/// Where a finger grows out of the palm.
struct Root {
    at: [f32; 3],
    /// How many times as long as the others it is.
    long: f32,
    yaw: f32,
}

const fn root(at: [f32; 3], long: f32, yaw: f32) -> Root {
    Root { at, long, yaw }
}

const ROOTS: [Root; FINGERS + 1] = [
    root([15.0, -6.0, -13.0], 1.0, 0.0),
    root([27.2, 0.4, -55.4], 1.0, -2.0),
    root([0.0, 2.5, -60.0], 1.08, 0.0),
    root([-27.2, 0.0, -53.4], 0.95, 3.0),
];

/// Between which places, in millimetres from the root, each joint has its bend.
const FINGER_BENDS: [[f32; 2]; 3] = [[-9.0, 14.0], [11.0, 41.0], [36.0, 60.0]];
const THUMB_BENDS: [[f32; 2]; 2] = [[22.0, 46.0], [45.0, 72.0]];

/// Fingers that are not there are the last one.
pub const fn finger(f: usize) -> usize {
    if f > FINGERS { FINGERS } else { f }
}

/// The bone in ring `i` of finger `f`, thumb first.
pub const fn section(f: usize, i: usize) -> usize {
    let place = if f == 0 { FINGERS } else { finger(f) - 1 };
    FIRST + place * FINGER_RINGS.len() + i
}

/// How many times as long as the others finger `f` is.
pub const fn longness(f: usize) -> f32 {
    ROOTS[f].long
}

/// A hose before it grows.
struct Hose<'a> {
    rings: &'a [[f32; 3]],
    /// Where it begins and how it lies there.
    root: Frame,
    bends: &'a [[f32; 2]],
    /// How much it bends in each place, in radians.
    angles: &'a [f32],
    /// How far it spreads at its root, and how far it is bowed to the side along its length.
    yaw: f32,
    bow: f32,
    stretch: f32,
}

impl Hose<'_> {
    /// How far it has bent `s` millimetres from its root. The bend sets in and ends gently.
    fn bent(&self, s: f32) -> f32 {
        self.bends
            .iter()
            .zip(self.angles)
            .map(|(&[from, to], angle)| {
                let u = (s - from) / (to - from);
                let share = if u <= -0.08 {
                    0.0
                } else if u >= 1.08 {
                    1.0
                } else if u < 0.08 {
                    (u + 0.08).powi(2) / 0.32
                } else if u > 0.92 {
                    1.0 - (1.08 - u).powi(2) / 0.32
                } else {
                    u
                };
                angle * share
            })
            .sum()
    }

    fn aside(&self, s: f32) -> f32 {
        self.yaw * smoothstep(-9.0, 7.0, s) + self.bow * smoothstep(2.0, 60.0, s)
    }

    /// Puts the frames of its rings into `bones` from `first` on.
    fn grow(&self, bones: &mut Bones, first: usize) {
        const START: f32 = -10.0;
        const STEP: f32 = 1.6;
        let Frame { x, y, z, at } = self.root;
        let mut at = at - z * (START * MM);
        let mut s = START;
        for (i, ring) in self.rings.iter().enumerate() {
            while s < ring[0] - 1e-6 {
                let to = (s + STEP).min(ring[0]);
                let middle = (s + to) / 2.0;
                // First to the side and then towards the palm.
                let (sin, cos) = self.aside(middle).sin_cos();
                let (down, on) = self.bent(middle).sin_cos();
                let way = (z * cos + x * sin) * on + y * down;
                at -= way * ((to - s) * self.stretch * MM);
                s = to;
            }
            let (sin, cos) = self.aside(ring[0]).sin_cos();
            let (down, on) = self.bent(ring[0]).sin_cos();
            let back = z * cos + x * sin;
            bones[first + i] = Frame {
                x: x * cos - z * sin,
                y: y * on - back * down,
                z: back * on + y * down,
                at,
            };
        }
    }
}

/// The root of finger `f` on a palm.
fn rooted(f: usize, palm: &Frame) -> Vec3 {
    let [x, y, z] = ROOTS[f].at;
    palm.place(vec3(x, y, z) * MM)
}

/// One finger out of the ring finger and the little one: it bends like the one that bends more.
fn merged(a: &Finger, b: &Finger) -> Finger {
    let more = |a: f32, b: f32| (a + b) / 2.0 + ((a - b).powi(2) + 9.0).sqrt() / 2.0 - 1.5;
    let mean = |a: f32, b: f32| (a + b) / 2.0;
    Finger {
        mcp: more(a.mcp, b.mcp),
        pip: more(a.pip, b.pip),
        dip: more(a.dip, b.dip),
        yaw: mean(a.yaw, b.yaw),
        lean: mean(a.lean, b.lean),
        roll: mean(a.roll, b.roll),
        bow: mean(a.bow, b.bow),
    }
}

/// Grows all fingers but the thumb out of the palm of `bones`.
pub(super) fn grow_fingers(fingers: &[Finger; 4], stretch: f32, bones: &mut Bones) {
    let palm = bones[PALM];
    let three = [fingers[0], fingers[1], merged(&fingers[2], &fingers[3])];
    for (n, a) in three.iter().enumerate() {
        let f = n + 1;
        let (sin, cos) = (-a.lean).to_radians().sin_cos();
        let hose = Hose {
            rings: &FINGER_RINGS,
            root: Frame {
                x: palm.x * cos - palm.y * sin,
                y: palm.x * sin + palm.y * cos,
                z: palm.z,
                at: rooted(f, &palm),
            },
            bends: &FINGER_BENDS,
            angles: &[a.mcp, a.pip, a.dip].map(f32::to_radians),
            yaw: (a.yaw + ROOTS[f].yaw).to_radians(),
            bow: (a.bow + a.roll).to_radians(),
            stretch: ROOTS[f].long * stretch,
        };
        hose.grow(bones, section(f, 0));
    }
}

/// Grows the thumb out of the palm of `bones`.
pub(super) fn grow_thumb(thumb: &Thumb, bones: &mut Bones) {
    let palm = bones[PALM];
    let turned = Frame::new(thumb.base, Vec3::ZERO);
    let hose = Hose {
        rings: &THUMB_RINGS,
        root: Frame {
            x: palm.turn(turned.x),
            y: palm.turn(turned.y),
            z: palm.turn(turned.z),
            at: rooted(0, &palm),
        },
        bends: &THUMB_BENDS,
        angles: &[thumb.mcp, thumb.ip].map(f32::to_radians),
        yaw: 0.0,
        bow: thumb.bow.to_radians(),
        stretch: 1.0,
    };
    hose.grow(bones, section(0, 0));
}

/// Puts the bones where the posture has them. The palm is in its place already.
pub(super) fn pose(posture: &Posture, forearm: &Frame, bones: &mut Bones) {
    let palm = bones[PALM];
    bones[FOREARM] = *forearm;
    let z = (palm.z + forearm.z).unit();
    let x = palm.x + forearm.x;
    let x = (x - z * x.dot(z)).unit();
    bones[WRIST] = Frame {
        x,
        y: z.cross(x),
        z,
        at: palm.at,
    };
    grow_fingers(&posture.fingers, posture.stretch, bones);
    grow_thumb(&posture.thumb, bones);
}
