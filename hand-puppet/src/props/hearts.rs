//! Small hearts that pop out of the fingertips and rise.

use super::easel::{Easel, Tone, pen, round, spline};
use crate::math::{Vec3, smoothstep, vec3};
use crate::raster::Body;

#[derive(Clone, Copy, Debug)]
struct Heart {
    at: Vec3,
    age: f32,
    life: f32,
    size: f32,
    drift: f32,
    turn: f32,
}

#[derive(Debug, Default)]
pub struct Hearts {
    rising: Vec<Heart>,
}

/// A heart about 0 that is about 2 wide.
fn shape(angle: f32) -> [f32; 2] {
    let t = angle + 0.22 * (2.0 * angle).sin();
    let x = t.sin().powi(3);
    let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
    [x, y / 16.0 + 0.14]
}

const SHINE: [[f32; 2]; 4] = [[-0.65, 0.38], [-0.71, 0.52], [-0.67, 0.67], [-0.52, 0.77]];

impl Hearts {
    /// A heart of `size` metres pops out at `at` and lasts `life` seconds. It drifts aside by
    /// `drift` metres and is turned by `turn` radians.
    pub fn pop(&mut self, at: Vec3, size: f32, life: f32, drift: f32, turn: f32) {
        let nearer = self.rising.len() as f32 * 0.005;
        self.rising.push(Heart {
            at: at + vec3(0.0, 0.0, nearer),
            age: 0.0,
            life,
            size,
            drift,
            turn,
        });
    }

    pub(super) fn put_down(&mut self) {
        for h in &mut self.rising {
            h.life = h.life.min(h.age + 0.25);
        }
    }

    pub(super) fn step(&mut self, dt: f32) {
        self.rising.iter_mut().for_each(|h| h.age += dt);
        self.rising.retain(|h| h.age < h.life);
    }

    pub(super) fn draw(&self, easel: &mut Easel) {
        for h in &self.rising {
            h.draw(easel);
        }
    }
}

impl Heart {
    fn draw(&self, easel: &mut Easel) {
        let t = self.age;
        let popped = if t < 0.34 {
            1.0 - (-t * 17.0).exp() * (t * 25.0).cos()
        } else {
            1.0
        };
        let size = self.size * popped * (1.0 - smoothstep(0.72, 1.0, t / self.life));
        if size < 0.0008 {
            return;
        }
        let speed = if self.size > 0.015 { 0.022 } else { 0.036 };
        let swing = (t * 4.2 + self.turn * 5.0).sin() * 0.0045 * t.min(1.0);
        let aside = self.drift * (t * 2.0).min(1.0) + swing;
        let at = self.at + vec3(aside, speed * (t - 0.22).max(0.0), 0.0);
        let (across, up) = easel.facing(at);
        let front = easel.towards(at);
        let (sin, cos) = (self.turn + (t * 4.2 + 1.0).sin() * 0.10).sin_cos();
        let place = |[x, y]: [f32; 2], raised: f32| {
            let (px, py) = ((x * cos - y * sin) * size, (x * sin + y * cos) * size);
            at + front * raised + across * px + up * py
        };
        easel.body = Body::Heart;
        easel.fan(at, &round(80, |a| place(shape(a), 0.0)), Tone::Paper);
        let width = (size / 0.0065).min(1.0);
        easel.outline(&round(80, |a| place(shape(a), 0.0006)), pen(width));
        if self.size > 0.012 {
            let shine: Vec<Vec3> = spline(&SHINE, 3)
                .into_iter()
                .map(|p| place(p, 0.0008))
                .collect();
            easel.line(&shine, pen(0.8 * width).tapers());
        }
    }
}
