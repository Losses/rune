//! Where on a posed hand things are held and touched.

use crate::hand::{LITTLE, RING};
use crate::math::Vec3;
use crate::rig::Bones;
use crate::rig::hose::{FINGER_RINGS, section};
use crate::rig::jointed::{first_joint, last_bend, phalanx};
use crate::style::Style;

/// The radius of each finger of the dress glove near its tip, thumb first, in metres.
const TIP: [f32; 5] = [0.0086, 0.0071, 0.0072, 0.0070, 0.0062];
/// How thick the thumb and the first two fingers of each glove are where they hold something.
const DRESS_PAD: [f32; 3] = [0.0088, 0.0074, 0.0076];
const TOON_PAD: [f32; 3] = [0.0142, 0.0146, 0.0146];
/// The rings of a hose that is a finger, before those that close its tip.
const HOSE: usize = FINGER_RINGS.len() - 2;

/// How far from its first joint a finger presses a switch.
pub fn pressing(style: Style) -> f32 {
    style.pick(0.0815, 0.0660)
}

/// The two sides of a finger where it holds things.
#[derive(Clone, Copy, Debug)]
pub struct Pad {
    pub inside: Vec3,
    pub back: Vec3,
}

pub fn pad(bones: &Bones, f: usize) -> Pad {
    let (middle, back, thick) = match bones.style {
        Style::Dress => {
            let bone = &bones[last_bend(f)];
            (bone.at - bone.z * (phalanx(f, 2) * 0.6), bone.y, DRESS_PAD)
        }
        Style::Toon => {
            let bone = &bones[section(f, HOSE - 1)];
            (bone.at, bone.y, TOON_PAD)
        }
    };
    Pad {
        inside: middle - back * thick[f],
        back: middle + back * thick[f],
    }
}

/// The point between the thumb and the index finger where they hold something small.
pub fn between(bones: &Bones) -> Vec3 {
    pad(bones, 0).inside.lerp(pad(bones, 1).inside, 0.5)
}

/// A point inside a finger, which way the finger goes there and which way its back faces.
#[derive(Clone, Copy, Debug)]
pub struct Along {
    pub at: Vec3,
    pub ahead: Vec3,
    pub up: Vec3,
}

/// The bones along finger `f`, which is not the thumb, and how many they are.
pub(crate) fn line(style: Style, f: usize) -> (usize, usize) {
    match style {
        Style::Dress => (first_joint(f) + 1, 4),
        Style::Toon => (section(f, 0), HOSE),
    }
}

/// The point `metres` from the first joint of finger `f`, which is not the thumb.
pub fn along(bones: &Bones, f: usize, metres: f32) -> Along {
    let (first, count) = line(bones.style, f);
    let last = first + count - 2;
    let mut left = metres;
    let mut j = first;
    loop {
        let (a, b) = (&bones[j], &bones[j + 1]);
        let way = b.at - a.at;
        let length = way.len().max(1e-6);
        if left <= length || j == last {
            let t = (left / length).min(1.0);
            return Along {
                at: a.at + way * t,
                ahead: way * (1.0 / length),
                up: a.y * (1.0 - t) + b.y * t,
            };
        }
        left -= length;
        j += 1;
    }
}

/// The finger farthest from the thumb.
pub fn last_finger(style: Style) -> usize {
    style.pick(LITTLE, RING)
}

/// The middle of the ring a curled finger makes.
pub fn ring(bones: &Bones, f: usize) -> Vec3 {
    let (first, count) = match bones.style {
        Style::Dress => line(Style::Dress, f),
        Style::Toon => (section(f, 1), HOSE - 1),
    };
    let sum = (first..first + count).fold(Vec3::ZERO, |sum, j| sum + bones[j].at);
    sum * (1.0 / count as f32)
}

/// The middle of the last part of a finger and the way it points.
pub fn core(bones: &Bones, f: usize) -> (Vec3, Vec3) {
    match bones.style {
        Style::Dress => {
            let bone = &bones[last_bend(f)];
            (bone.at - bone.z * (phalanx(f, 2) * 0.3), -bone.z)
        }
        Style::Toon => {
            let bone = &bones[section(f, HOSE - 2)];
            (bone.at, -bone.z)
        }
    }
}

/// The largest x of the fingertips of a posed hand in the dress glove, in metres.
pub fn fingertips(bones: &Bones) -> f32 {
    (0..5)
        .map(|f| {
            let bone = &bones[last_bend(f)];
            bone.at.x - bone.z.x * phalanx(f, 2) * 0.55 - bone.y.x * 0.0015 + TIP[f]
        })
        .fold(-1.0, f32::max)
}
