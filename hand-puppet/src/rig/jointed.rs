//! The skeleton of the dress glove: 25 joints and the forearm, posed by the angles of the joints.

use super::{Bones, Posture, Thumb};
use crate::glove::dress::measured::{JOINTS, PHALANGES};
use crate::math::{Frame, Quat, Vec3, vec3};

pub const JOINT_COUNT: usize = 25;
/// The forearm comes after the joints.
pub const FOREARM: usize = JOINT_COUNT;
pub const BONE_COUNT: usize = JOINT_COUNT + 1;

/// Every finger is born with a little roll of its own, so that the tips meet when they bend.
const ROLL: [f32; 5] = [0.0, -2.0, 0.0, 5.0, 11.0];
const HUNDREDTH_MM: f32 = 1e-5;

fn metres(p: [i16; 3]) -> Vec3 {
    vec3(f32::from(p[0]), f32::from(p[1]), f32::from(p[2])) * HUNDREDTH_MM
}

/// Where joint `i` is in the relaxed hand.
pub fn relaxed_joint(i: usize) -> Vec3 {
    metres(JOINTS[i])
}

/// The length of phalanx `k` of finger `f`, thumb first, in metres.
pub fn phalanx(f: usize, k: usize) -> f32 {
    f32::from(PHALANGES[f][k]) * HUNDREDTH_MM
}

/// The first joint of finger `f`, thumb first. A finger's metacarpal is one before its knuckle.
pub const fn first_joint(f: usize) -> usize {
    if f == 0 { 1 } else { 5 * f }
}

/// The joint at the tip-side phalanx of finger `f`: the last one that bends.
pub const fn last_bend(f: usize) -> usize {
    if f == 0 { 3 } else { 5 * f + 3 }
}

const fn parent(i: usize) -> usize {
    if i == 1 || i.is_multiple_of(5) {
        0
    } else {
        i - 1
    }
}

/// Where each joint is from its parent.
fn offsets() -> [Vec3; JOINT_COUNT] {
    let mut out = [Vec3::ZERO; JOINT_COUNT];
    for (i, o) in out.iter_mut().enumerate().skip(1) {
        let (f, k) = (i / 5, i % 5);
        *o = if parent(i) == 0 {
            relaxed_joint(i)
        } else if f > 0 && k == 1 {
            relaxed_joint(i) - relaxed_joint(i - 1)
        } else {
            vec3(0.0, 0.0, -phalanx(f, k - 2))
        };
    }
    out
}

/// The skeleton's own measures, made once.
pub struct Skeleton {
    offsets: [Vec3; JOINT_COUNT],
}

impl Default for Skeleton {
    fn default() -> Self {
        Self::new()
    }
}

impl Skeleton {
    pub fn new() -> Self {
        Self { offsets: offsets() }
    }

    /// Puts the bones where the posture has them. The palm is in its place already.
    pub(super) fn pose(&self, posture: &Posture, forearm: &Frame, bones: &mut Bones) {
        let mut turns = [Quat::IDENTITY; JOINT_COUNT];
        let Thumb { base, mcp, ip, .. } = posture.thumb;
        turns[1] = base;
        turns[2] = Quat::about_y(8.0) * Quat::about_x(-mcp);
        turns[3] = Quat::about_y(-7.0) * Quat::about_x(-ip);
        for (n, a) in posture.fingers.iter().enumerate() {
            let f = n + 1;
            let knuckle = Quat::euler(a.yaw + a.bow * 0.5, -a.mcp, a.roll + ROLL[f]);
            turns[5 * f + 1] = if a.lean == 0.0 {
                knuckle
            } else {
                Quat::about_z(a.lean) * knuckle
            };
            turns[5 * f + 2] = Quat::about_x(-a.pip);
            turns[5 * f + 3] = Quat::about_x(-a.dip);
        }
        for i in 1..JOINT_COUNT {
            bones[i] = bones[parent(i)].then(&Frame::new(turns[i], self.offsets[i]));
        }
        bones[FOREARM] = *forearm;
    }
}
