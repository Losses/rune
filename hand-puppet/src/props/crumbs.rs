//! What falls off things that are bitten and tapped.

use std::f32::consts::TAU;

use super::easel::{Easel, Tone, pen, rough};
use crate::math::{Vec3, vec3};

/// How long a crumb is seen, in seconds.
const LIFE: f32 = 0.9;

#[derive(Clone, Copy, Debug)]
pub(super) struct Crumb {
    pub at: Vec3,
    pub speed: Vec3,
    pub radius: f32,
    pub turn: f32,
}

#[derive(Debug, Default)]
pub(super) struct Crumbs {
    falling: Vec<(f32, Crumb)>,
}

impl Crumbs {
    pub fn clear(&mut self) {
        self.falling.clear();
    }

    pub fn fall(&mut self, crumb: Crumb) {
        self.falling.push((0.0, crumb));
    }

    pub fn step(&mut self, weight: f32, dt: f32) {
        for (age, c) in &mut self.falling {
            *age += dt;
            c.speed.y -= dt * weight;
            c.at += c.speed * dt;
        }
        self.falling.retain(|&(age, _)| age < LIFE);
    }

    pub fn draw(&self, easel: &mut Easel, line: f32) {
        const CORNERS: usize = 7;
        for (age, c) in &self.falling {
            let rim: Vec<Vec3> = (0..CORNERS)
                .map(|i| {
                    let a = i as f32 / CORNERS as f32 * TAU + c.turn + age * 5.0;
                    let ragged = rough(i as f64, f64::from(c.turn) * 10.0);
                    let r = c.radius * (0.82 + 0.26 * ragged);
                    c.at + vec3(a.cos() * r, a.sin() * r * 0.8, 0.001)
                })
                .collect();
            easel.fan(c.at, &rim, Tone::Paper);
            let edge = easel.all_raised(&rim, 0.0009);
            easel.outline(&edge, pen(line));
        }
    }
}
