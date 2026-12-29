//! Vectors, quaternions and rigid frames, metres and radians.

use std::ops::{Add, AddAssign, Mul, Neg, Sub, SubAssign};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub const fn vec3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3 { x, y, z }
}

impl Vec3 {
    pub const ZERO: Self = vec3(0.0, 0.0, 0.0);

    pub fn dot(self, o: Self) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn cross(self, o: Self) -> Self {
        vec3(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// The unit vector the same way; a zero vector stays zero.
    pub fn unit(self) -> Self {
        let l = self.len();
        if l > 0.0 { self * (1.0 / l) } else { self }
    }

    pub fn lerp(self, o: Self, t: f32) -> Self {
        self + (o - self) * t
    }

    /// The point mirrored left to right.
    pub fn mirrored(self) -> Self {
        vec3(-self.x, self.y, self.z)
    }

    /// The point with its x multiplied by `s`, which is -1 for a mirrored hand and 1 for the other.
    pub fn sided(self, s: f32) -> Self {
        vec3(self.x * s, self.y, self.z)
    }
}

impl Add for Vec3 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        vec3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl AddAssign for Vec3 {
    fn add_assign(&mut self, o: Self) {
        *self = *self + o;
    }
}

impl Sub for Vec3 {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        vec3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl SubAssign for Vec3 {
    fn sub_assign(&mut self, o: Self) {
        *self = *self - o;
    }
}

impl Mul<f32> for Vec3 {
    type Output = Self;
    fn mul(self, s: f32) -> Self {
        vec3(self.x * s, self.y * s, self.z * s)
    }
}

impl Neg for Vec3 {
    type Output = Self;
    fn neg(self) -> Self {
        vec3(-self.x, -self.y, -self.z)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

pub const fn quat(x: f32, y: f32, z: f32, w: f32) -> Quat {
    Quat { x, y, z, w }
}

impl Quat {
    pub const IDENTITY: Self = quat(0.0, 0.0, 0.0, 1.0);

    /// A turn of `degrees` about the x axis; [`Quat::about_y`] and [`Quat::about_z`] are the
    /// others.
    pub fn about_x(degrees: f32) -> Self {
        let (s, c) = (degrees.to_radians() / 2.0).sin_cos();
        quat(s, 0.0, 0.0, c)
    }

    pub fn about_y(degrees: f32) -> Self {
        let (s, c) = (degrees.to_radians() / 2.0).sin_cos();
        quat(0.0, s, 0.0, c)
    }

    pub fn about_z(degrees: f32) -> Self {
        let (s, c) = (degrees.to_radians() / 2.0).sin_cos();
        quat(0.0, 0.0, s, c)
    }

    /// Yaw, then pitch, then roll, in degrees.
    pub fn euler(yaw: f32, pitch: f32, roll: f32) -> Self {
        Self::about_y(yaw) * Self::about_x(pitch) * Self::about_z(roll)
    }

    pub fn unit(self) -> Self {
        let l = (self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w).sqrt();
        let k = if l > 0.0 { 1.0 / l } else { 1.0 };
        quat(self.x * k, self.y * k, self.z * k, self.w * k)
    }

    pub fn rotate(self, p: Vec3) -> Vec3 {
        let v = vec3(self.x, self.y, self.z);
        let u = v.cross(p) + p * self.w;
        p + v.cross(u) * 2.0
    }
}

impl Mul for Quat {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        let (a, b) = (self, o);
        quat(
            a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
            a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
            a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
            a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
        )
    }
}

/// A place and an attitude: three axes and an origin. A finger points down its own `-z`, `y` is
/// the back of the hand and `x` the side of the little finger.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x: Vec3,
    pub y: Vec3,
    pub z: Vec3,
    pub at: Vec3,
}

impl Default for Frame {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Frame {
    pub const IDENTITY: Self = Self {
        x: vec3(1.0, 0.0, 0.0),
        y: vec3(0.0, 1.0, 0.0),
        z: vec3(0.0, 0.0, 1.0),
        at: Vec3::ZERO,
    };

    pub fn new(q: Quat, at: Vec3) -> Self {
        let Quat { x, y, z, w } = q;
        Self {
            x: vec3(
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y + z * w),
                2.0 * (x * z - y * w),
            ),
            y: vec3(
                2.0 * (x * y - z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z + x * w),
            ),
            z: vec3(
                2.0 * (x * z + y * w),
                2.0 * (y * z - x * w),
                1.0 - 2.0 * (x * x + y * y),
            ),
            at,
        }
    }

    /// The direction `v` of this frame, in the world.
    pub fn turn(&self, v: Vec3) -> Vec3 {
        self.x * v.x + self.y * v.y + self.z * v.z
    }

    /// The point `p` of this frame, in the world.
    pub fn place(&self, p: Vec3) -> Vec3 {
        self.turn(p) + self.at
    }

    /// The components of the direction `v` of the world along the axes of this frame.
    pub fn components(&self, v: Vec3) -> Vec3 {
        vec3(self.x.dot(v), self.y.dot(v), self.z.dot(v))
    }

    /// The frame `inner`, given in this one, in the world.
    pub fn then(&self, inner: &Frame) -> Frame {
        Frame {
            x: self.turn(inner.x),
            y: self.turn(inner.y),
            z: self.turn(inner.z),
            at: self.place(inner.at),
        }
    }

    pub fn inverse(&self) -> Frame {
        let x = vec3(self.x.x, self.y.x, self.z.x);
        let y = vec3(self.x.y, self.y.y, self.z.y);
        let z = vec3(self.x.z, self.y.z, self.z.z);
        let turned = Frame {
            x,
            y,
            z,
            at: Vec3::ZERO,
        };
        Frame {
            at: -turned.turn(self.at),
            ..turned
        }
    }

    pub fn rotation(&self) -> Quat {
        let (x, y, z) = (self.x, self.y, self.z);
        let trace = x.x + y.y + z.z;
        if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            quat((y.z - z.y) / s, (z.x - x.z) / s, (x.y - y.x) / s, s / 4.0)
        } else if x.x > y.y && x.x > z.z {
            let s = (1.0 + x.x - y.y - z.z).sqrt() * 2.0;
            quat(s / 4.0, (y.x + x.y) / s, (z.x + x.z) / s, (y.z - z.y) / s)
        } else if y.y > z.z {
            let s = (1.0 + y.y - x.x - z.z).sqrt() * 2.0;
            quat((y.x + x.y) / s, s / 4.0, (z.y + y.z) / s, (z.x - x.z) / s)
        } else {
            let s = (1.0 + z.z - x.x - y.y).sqrt() * 2.0;
            quat((z.x + x.z) / s, (z.y + y.z) / s, s / 4.0, (x.y - y.x) / s)
        }
    }
}

/// Hermite step from 0 at `a` to 1 at `b`; `a` may be the larger one, which turns it round.
pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
