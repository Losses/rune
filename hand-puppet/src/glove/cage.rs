//! The control cage: the points that the cloth is laid over.

use super::dress::DressCage;
use super::toon::ToonCage;
use super::topology::Topology;
use crate::math::{Vec3, vec3};
use crate::rig::Bones;
use crate::style::Style;

/// The cage of one kind of glove.
pub enum Cage {
    Dress(Box<DressCage>),
    Toon(Box<ToonCage>),
}

impl Cage {
    pub fn new(topology: &Topology) -> Self {
        match topology.style {
            Style::Dress => Self::Dress(Box::new(DressCage::new(topology))),
            Style::Toon => Self::Toon(Box::new(ToonCage::new(topology))),
        }
    }

    /// The control points as the last [`Self::drape`] left them, `x y z 1`.
    pub fn points(&self) -> &[[f32; 4]] {
        match self {
            Self::Dress(cage) => &cage.points,
            Self::Toon(cage) => &cage.points,
        }
    }

    fn points_mut(&mut self) -> &mut [[f32; 4]] {
        match self {
            Self::Dress(cage) => &mut cage.points,
            Self::Toon(cage) => &mut cage.points,
        }
    }

    /// Where control point `i` is.
    pub fn at(&self, i: usize) -> Vec3 {
        let p = self.points()[i];
        vec3(p[0], p[1], p[2])
    }

    /// How much of point `i` belongs to the mound of the thumb. The palm of the toon glove is round
    /// all over.
    pub fn mound(&self, i: usize) -> f32 {
        match self {
            Self::Dress(cage) => cage.mound(i),
            Self::Toon(_) => 0.0,
        }
    }

    /// Puts the control points on the bones. `side` is -1 to mirror them.
    pub fn drape(&mut self, bones: &Bones, side: f32) {
        match self {
            Self::Dress(cage) => cage.drape(bones),
            Self::Toon(cage) => cage.drape(bones),
        }
        self.mirror(side);
    }

    /// Puts the control points on the bones of a hand that `eye` looks at. The cuff of the toon
    /// glove turns its best side to it.
    pub fn drape_for(&mut self, bones: &Bones, side: f32, eye: Vec3) {
        match self {
            Self::Dress(cage) => cage.drape(bones),
            Self::Toon(cage) => cage.drape_for(bones, eye.sided(side)),
        }
        self.mirror(side);
    }

    fn mirror(&mut self, side: f32) {
        if side < 0.0 {
            for p in self.points_mut() {
                p[0] = -p[0];
            }
        }
    }

    /// Presses the hand flat against another one in the middle of the picture. Either goes a little
    /// past the middle, so that there is no gap between them.
    pub fn press_flat(&mut self, side: f32) {
        const SOFT: f32 = 0.005;
        const PAST: f32 = 0.0009;
        for p in self.points_mut() {
            let x = p[0] * side;
            if x > -SOFT {
                let gives = 1.0 - (-(x + SOFT) / (SOFT + PAST)).exp();
                p[0] = (gives * (SOFT + PAST) - SOFT) * side;
            }
        }
    }
}
