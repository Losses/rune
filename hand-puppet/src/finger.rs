//! The shape of the index finger, for things that it pushes, that hang on it and that it wears.

use std::f32::consts::TAU;

use crate::hand::{Hand, INDEX};
use crate::math::Vec3;
use crate::rig::Bones;
use crate::style::Style;
use crate::touch::line;

/// The most bones along a finger.
const MOST: usize = 8;

/// The index finger of a glove as it was measured. All lengths are millimetres from its first
/// joint.
#[derive(Debug)]
pub struct Fit {
    /// The length the thicknesses were measured on.
    long: f32,
    pub end: f32,
    /// Where something is tied round it and where a ring sits.
    pub neck: f32,
    pub ring: f32,
    /// How large what it wears is, 1 on a thin finger.
    pub size: f32,
    /// Distances and how thick the finger is there on its back, on its inside, at the thumb and at
    /// the middle finger.
    thickness: &'static [[f32; 5]],
}

const DRESS: Fit = Fit {
    long: 88.9,
    end: 88.5,
    neck: 51.0,
    ring: 32.0,
    size: 1.0,
    thickness: &[
        [0.0, 8.6, 10.0, 9.6, 8.5],
        [20.0, 8.6, 10.0, 9.6, 8.5],
        [30.0, 8.1, 10.6, 9.0, 8.5],
        [45.0, 7.5, 9.3, 8.7, 8.4],
        [60.0, 6.9, 8.3, 8.1, 7.9],
        [70.0, 6.7, 6.9, 7.4, 7.8],
        [80.0, 5.3, 6.0, 6.4, 6.7],
        [88.0, 3.0, 3.0, 3.5, 4.0],
    ],
};

const TOON: Fit = Fit {
    long: 69.3,
    end: 78.5,
    neck: 40.0,
    ring: 19.0,
    size: 1.62,
    thickness: &[
        [0.0, 14.7, 15.0, 14.0, 13.7],
        [40.0, 15.1, 15.1, 14.6, 14.9],
        [60.0, 14.3, 14.3, 13.7, 14.3],
        [70.0, 12.3, 12.3, 11.7, 12.4],
        [75.0, 7.2, 7.2, 6.8, 7.5],
        [78.0, 2.0, 2.0, 2.0, 2.0],
    ],
};

impl Fit {
    pub fn of(style: Style) -> &'static Self {
        style.pick(&DRESS, &TOON)
    }

    /// How thick the finger is `d` millimetres from its first joint: on its back, on its inside, at
    /// the thumb and at the middle finger.
    pub fn girth(&self, d: f32) -> [f32; 4] {
        let d = (d * 4.0).round() / 4.0;
        let rows = self.thickness;
        let last = rows.len() - 1;
        let i = (1..last).find(|&i| rows[i][0] >= d).unwrap_or(last);
        let (a, b) = (&rows[i - 1], &rows[i]);
        let t = ((d - a[0]) / (b[0] - a[0])).clamp(0.0, 1.0);
        std::array::from_fn(|k| a[k + 1] + (b[k + 1] - a[k + 1]) * t)
    }

    /// The largest of the four numbers of [`Self::girth`].
    pub fn widest(&self, d: f32) -> f32 {
        self.girth(d).into_iter().fold(0.0, f32::max)
    }

    /// How thick the finger is there in one direction, in millimetres. `angle` goes from its back
    /// round to the thumb.
    pub fn thickness(&self, d: f32, angle: f32) -> f32 {
        let [back, inside, thumb, middle] = self.girth(d);
        let (sin, cos) = angle.sin_cos();
        let along = if cos > 0.0 { back } else { inside };
        let across = if sin > 0.0 { thumb } else { middle };
        1.0 / (cos / along).hypot(sin / across)
    }
}

/// What a decoration adds to the finger, in millimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Padding {
    pub around: f32,
    pub end: f32,
}

/// A place in the finger: the way to its tip, to its back and to the thumb.
#[derive(Clone, Copy, Debug)]
pub struct Section {
    pub at: Vec3,
    pub ahead: Vec3,
    pub back: Vec3,
    pub aside: Vec3,
}

impl Section {
    /// The point so many millimetres ahead, towards the back and towards the thumb.
    pub fn point(&self, ahead: f32, back: f32, aside: f32) -> Vec3 {
        self.at + (self.ahead * ahead + self.back * back + self.aside * aside) * 0.001
    }

    /// The same place, turned about the finger from its back towards the thumb.
    pub fn turned(&self, angle: f32) -> Self {
        let (sin, cos) = angle.sin_cos();
        Self {
            back: self.back * cos + self.aside * sin,
            aside: self.aside * cos - self.back * sin,
            ..*self
        }
    }

    /// The angle of a direction, from the back round to the thumb.
    fn angle(&self, way: Vec3) -> f32 {
        way.dot(self.aside).atan2(way.dot(self.back))
    }
}

/// The index finger of a hand as it is in the picture.
#[derive(Clone, Debug)]
pub struct IndexFinger {
    pub fit: &'static Fit,
    pub padding: Padding,
    count: usize,
    joints: [Vec3; MOST],
    backs: [Vec3; MOST],
    /// How far each joint is from the first one.
    reach: [f32; MOST],
    side: f32,
}

impl IndexFinger {
    pub fn new(hand: &Hand) -> Self {
        Self::of(&hand.bones, hand.mirror(), hand.padding)
    }

    fn of(bones: &Bones, side: f32, padding: Padding) -> Self {
        let (first, count) = line(bones.style, INDEX);
        let mut out = Self {
            fit: Fit::of(bones.style),
            padding,
            count,
            joints: [Vec3::ZERO; MOST],
            backs: [Vec3::ZERO; MOST],
            reach: [0.0; MOST],
            side,
        };
        for i in 0..count {
            let bone = &bones[first + i];
            out.joints[i] = bone.at;
            out.backs[i] = bone.y;
            if i > 0 {
                out.reach[i] = out.reach[i - 1] + (bone.at - out.joints[i - 1]).len();
            }
        }
        out
    }

    /// The point and the back of the finger `d` millimetres from its first joint. The line goes on
    /// at both ends.
    fn on_line(&self, d: f32) -> (Vec3, Vec3) {
        let last = self.count - 1;
        let x = d * self.reach[last] / self.fit.long;
        let i = (1..last).find(|&i| self.reach[i] >= x).unwrap_or(last);
        let t = (x - self.reach[i - 1]) / (self.reach[i] - self.reach[i - 1]).max(1e-6);
        (
            self.joints[i - 1].lerp(self.joints[i], t),
            self.backs[i - 1].lerp(self.backs[i], t.clamp(0.0, 1.0)),
        )
    }

    /// The finger `d` millimetres from its first joint, round where it bends.
    pub fn section(&self, d: f32) -> Section {
        let (before, _) = self.on_line(d - 5.0);
        let (after, _) = self.on_line(d + 5.0);
        let (own, back) = self.on_line(d);
        let ahead = (after - before).unit();
        let back = (back - ahead * back.dot(ahead)).unit();
        Section {
            at: ((before + after + own * 2.0) * 0.25).sided(self.side),
            ahead: ahead.sided(self.side),
            back: back.sided(self.side),
            aside: ahead.cross(back).sided(self.side),
        }
    }

    /// How thick the finger is with what it wears, in metres.
    pub fn thickness(&self, d: f32, angle: f32) -> f32 {
        (self.fit.thickness(d, angle) + self.padding.around) * 0.001
    }

    /// The same on the side of `way` at `section`, which is `d` millimetres from the first joint.
    pub fn towards(&self, section: &Section, d: f32, way: Vec3) -> f32 {
        self.thickness(d, section.angle(way))
    }

    /// The part of the finger that presses things, `[section, millimetres from the first joint]`.
    pub fn pushing(&self) -> impl Iterator<Item = (Section, f32)> {
        const STEP: f32 = 1.5;
        let length = 26.0 * self.fit.size;
        let count = (length / STEP).ceil() as usize;
        (0..count).map(move |i| {
            let d = self.fit.end - length + STEP * i as f32;
            (self.section(d), d)
        })
    }

    /// A point of a line round the finger at `section`, `d` millimetres from its first joint:
    /// `off` millimetres from the cloth and `ahead` of the section.
    pub fn round(&self, section: &Section, d: f32, angle: f32, off: f32, ahead: f32) -> Vec3 {
        let [back, inside, thumb, middle] = self.fit.girth(d);
        let (sin, cos) = angle.rem_euclid(TAU).sin_cos();
        let up = if cos > 0.0 { back } else { inside };
        let aside = if sin > 0.0 { thumb } else { middle };
        section.point(ahead, cos * (up + off), sin * (aside + off))
    }
}
