//! The eye that looks at the hand.

use crate::math::{Vec3, vec3};

/// How far the eye is from what it looks at, in metres.
const DISTANCE: f32 = 1.05;

/// How far the eye is above the hands, in radians.
pub const ABOVE: f32 = 0.03;

/// The point between the two hands that the eye looks at.
pub const LOOKS_AT: Vec3 = vec3(0.0, 0.013, 0.0);

/// A point in the picture: pixels from its middle, `y` up, and how far it is from the eye in
/// metres.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seen {
    pub x: f32,
    pub y: f32,
    pub depth: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: Vec3,
    right: Vec3,
    up: Vec3,
    /// From what is looked at towards the eye.
    back: Vec3,
    focal: f32,
    pub width: usize,
    pub height: usize,
    /// Pixels to the metre where the camera looks.
    pub px_per_metre: f32,
    /// How wide the ink outline is, in pixels.
    pub line: f32,
    /// Where the middle of the picture is from what the eye looks at, in pixels.
    aside: [f32; 2],
    flat: Flat,
}

/// How the picture is pressed together: the part of its height that it loses, and the point that
/// stays where it is, in pixels from the middle. It gets wider by as much as it gets lower.
#[derive(Clone, Copy, Debug, Default)]
struct Flat {
    by: f32,
    about: [f32; 2],
}

/// What a camera looks at and from where.
#[derive(Clone, Copy, Debug)]
pub struct Framing {
    pub width: usize,
    pub height: usize,
    /// The point that the eye looks at.
    pub at: Vec3,
    /// How far the middle of the picture is to the right of that point and above it, in metres. The
    /// eye stays where it is, so that the hand looks the same everywhere in the picture.
    pub aside: [f32; 2],
    /// Half the height of the picture there, in metres.
    pub half_height: f32,
    /// How far the eye goes round the hand and above it, in radians.
    pub yaw: f32,
    pub pitch: f32,
    /// How wide the ink outline is, in pixels.
    pub line: f32,
}

impl Camera {
    pub fn new(f: &Framing) -> Self {
        let (sy, cy) = f.yaw.sin_cos();
        let (sp, cp) = f.pitch.sin_cos();
        let back = vec3(sy * cp, sp, cy * cp);
        let right = vec3(0.0, 1.0, 0.0).cross(back).unit();
        let half = f.height as f32 / 2.0;
        let px_per_metre = half / f.half_height;
        Self {
            eye: f.at + back * DISTANCE,
            right,
            up: back.cross(right),
            back,
            focal: half * DISTANCE / f.half_height,
            width: f.width,
            height: f.height,
            px_per_metre,
            line: f.line,
            aside: f.aside.map(|v| v * px_per_metre),
            flat: Flat::default(),
        }
    }

    /// From now on what it sees loses the part `by` of its height. `foot` stays where it is.
    pub fn flatten(&mut self, by: f32, foot: Vec3) {
        self.flat = Flat::default();
        let Seen { x, y, .. } = self.see(foot);
        self.flat = Flat { by, about: [x, y] };
    }

    pub fn see(&self, p: Vec3) -> Seen {
        let q = p - self.eye;
        let depth = -q.dot(self.back);
        let k = self.focal / depth;
        let x = q.dot(self.right) * k - self.aside[0];
        let y = q.dot(self.up) * k - self.aside[1];
        let Flat { by, about } = self.flat;
        Seen {
            x: x + (x - about[0]) * by * 0.7,
            y: y - (y - about[1]) * by,
            depth,
        }
    }

    /// The point moved `metres` towards the eye, seen from there.
    pub fn see_raised(&self, p: Vec3, metres: f32) -> Seen {
        self.see(p + (self.eye - p).unit() * metres)
    }
}
