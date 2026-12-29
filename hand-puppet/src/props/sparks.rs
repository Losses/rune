//! Short lines that burst from where things hit each other. They always face the eye.

use super::easel::Easel;
use crate::ink::PropInk;
use crate::math::Vec3;

/// The most lines a burst has.
const RAYS: usize = 6;

#[derive(Clone, Copy, Debug)]
pub struct Spark {
    at: Vec3,
    /// The ways the lines go in degrees: 0 is right and 90 up.
    rays: [Option<f32>; RAYS],
    /// How far from `at` they begin and how far they go, in metres.
    from: f32,
    length: f32,
    width: f32,
    life: f32,
    age: f32,
}

impl Spark {
    pub fn new(at: Vec3, rays: &[f32], from: f32, length: f32) -> Self {
        Self {
            at,
            rays: std::array::from_fn(|i| rays.get(i).copied()),
            from,
            length,
            width: 1.0,
            life: 0.17,
            age: 0.0,
        }
    }

    /// How wide the lines are, in widths of the outline of the hand.
    pub const fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// How long it is seen, in seconds.
    pub const fn lasts(mut self, seconds: f32) -> Self {
        self.life = seconds;
        self
    }

    fn draw(&self, easel: &mut Easel) {
        let u = self.age / self.life;
        let near = self.from + self.length * u * u;
        let far = self.from + self.length * (1.0 - (1.0 - (u * 1.6).min(1.0)).powi(3));
        if far - near < 0.0012 {
            return;
        }
        let (across, up) = easel.facing(self.at);
        for (i, ray) in self.rays.iter().flatten().enumerate() {
            let (sin, cos) = ray.to_radians().sin_cos();
            let way = across * cos + up * sin;
            let part = if i % 2 == 1 { 0.8 } else { 1.0 };
            let line: Vec<Vec3> = (0..7)
                .map(|j| self.at + way * (near + (far - near) * part * (j as f32 / 6.0)))
                .collect();
            easel.line_by(&line, PropInk::Ink, |u| self.width * (1.25 - 0.95 * u));
        }
    }
}

#[derive(Debug, Default)]
pub struct Sparks {
    flying: Vec<Spark>,
}

impl Sparks {
    pub fn hit(&mut self, spark: Spark) {
        self.flying.push(spark);
    }

    pub(super) fn step(&mut self, dt: f32) {
        self.flying.iter_mut().for_each(|s| s.age += dt);
        self.flying.retain(|s| s.age < s.life);
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        for s in &self.flying {
            s.draw(easel);
        }
    }
}
