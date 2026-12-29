//! What eyes do from frame to frame: they go from one mood to the next, look at things, lag behind
//! the hand and blink.

use std::f32::consts::PI;

use super::mood::{Drawn, Features, Mood};
use crate::hand::share;
use crate::math::{Vec3, vec3};

/// The eyes of one hand as they are now.
#[derive(Clone, Copy, Debug)]
pub struct Gaze {
    pub open: [f32; 2],
    pub lower: f32,
    pub slant: f32,
    pub pupil: f32,
    pub size: f32,
    size_speed: f32,
    pub drawn: Drawn,
    pub shines: bool,
    /// How far they tremble up and to the right, in millimetres on a thin finger.
    pub trembles: [f32; 2],
    /// How large a heart is now.
    pub heart: f32,
    /// Where they look, and how far they lag behind the hand.
    pub look: Vec3,
    pub lag: Vec3,
    /// Short looks to the side, right and up.
    pub glance: [f32; 2],
    /// How far a blink has gone.
    pub shut: f32,
    mood: Option<Mood>,
}

impl Default for Gaze {
    fn default() -> Self {
        Self {
            open: [1.0; 2],
            lower: 0.0,
            slant: 0.0,
            pupil: 1.0,
            size: 1.0,
            size_speed: 0.0,
            drawn: Drawn::Open,
            shines: false,
            trembles: [0.0; 2],
            heart: 0.66,
            look: Vec3::ZERO,
            lag: Vec3::ZERO,
            glance: [0.0; 2],
            shut: 0.0,
            mood: None,
        }
    }
}

/// What the eyes are told in a frame.
#[derive(Clone, Copy, Debug)]
pub struct Told {
    pub mood: Mood,
    pub features: Features,
    /// The way they look, and whether that is just out of the picture.
    pub way: Vec3,
    pub at_you: bool,
    /// How fast the finger goes.
    pub speed: Vec3,
    pub hand: usize,
    pub now: f64,
}

/// A number from 0 to 1 that is always the same for `n`.
fn chance(n: f64) -> f32 {
    let v = (n * 91.7).sin() * 43_758.545_3;
    (v - v.floor()) as f32
}

impl Gaze {
    pub fn step(&mut self, told: &Told, dt: f32) {
        let to = told.features;
        let toward = |now: &mut f32, to: f32, pace: f32| *now += (to - *now) * share(pace, dt);
        let held = |v: f32| (v * 0.9).clamp(-0.45, 0.45);
        let speed = vec3(held(told.speed.x), held(told.speed.y), held(told.speed.z));
        self.lag += (speed - self.lag) * share(9.0, dt);
        let side = told.hand as f64;
        let beat = ((told.now + side * 1.7) / 1.45).floor();
        let glances = told.at_you && chance(beat * 1.9 + 5.0) > 0.45;
        let glance = if glances {
            [
                (chance(beat + side * 13.0) - 0.5) * 0.7,
                (chance(beat * 3.1 + side) - 0.5) * 0.4,
            ]
        } else {
            [0.0; 2]
        };
        for i in 0..2 {
            toward(&mut self.glance[i], glance[i], 22.0);
            toward(&mut self.open[i], to.open[i], 20.0);
        }
        toward(&mut self.lower, to.lower, 16.0);
        toward(&mut self.slant, to.slant, 18.0);
        toward(&mut self.pupil, to.pupil, 15.0);
        (self.drawn, self.shines) = (to.drawn, to.shines);
        self.trembles = if to.shakes {
            [(83.0, 0.0), (97.0, 1.0)].map(|(w, from)| (told.now * w + from).sin() as f32 * 0.3)
        } else {
            [0.0; 2]
        };
        self.heart = 0.66 * (1.0 + 0.09 * (told.now * 11.0).sin() as f32);
        if self.mood != Some(told.mood) {
            if self.mood.is_some() {
                self.size_speed += told.mood.jolt();
            }
            self.mood = Some(told.mood);
        }
        let small = dt.min(0.03);
        self.size_speed += (460.0 * (to.size - self.size) - 24.0 * self.size_speed) * small;
        self.size = (self.size + self.size_speed * small).clamp(0.8, 1.35);
        self.look += (told.way - self.look) * share(24.0, dt);
        self.shut = blink(told.now + side * 0.9, to.shakes);
    }
}

fn blink(t: f64, shakes: bool) -> f32 {
    const EVERY: f64 = 3.7;
    const LASTS: f64 = 0.17;
    let t = t.rem_euclid(EVERY) / LASTS;
    if t < 1.0 && !shakes {
        (t as f32 * PI).sin()
    } else {
        0.0
    }
}
