//! How the control points of a glove are joined: a sleeve from the knuckles to the cuff, and a tube
//! of eight columns for every finger.

use super::{dress, toon};
use crate::style::Style;

/// Points round a finger.
pub const AROUND: usize = 8;

pub type Ring = [u16; AROUND];
pub type Quad = [u16; 4];

/// A finger of the cage: the points of the palm it grows from and its rings to the tip.
pub struct Tube {
    pub base: Ring,
    pub rings: Vec<Ring>,
}

/// The part of the palm and the cuff. The fingers before it are numbered from the thumb, 0.
pub const PALM_PART: u8 = 5;

pub struct Topology {
    pub style: Style,
    pub faces: Vec<Quad>,
    /// The frame every point sits on.
    pub frames: Vec<u8>,
    /// The part every point belongs to: the finger, or [`PALM_PART`].
    pub parts: Vec<u8>,
    /// Thumb first.
    pub fingers: Vec<Tube>,
    /// Points round the palm and the cuff.
    pub columns: usize,
    /// Rows of the palm and the cuff together. The last two are turned into the cuff.
    pub rows: usize,
    /// The first row of the cuff that never touches another hand.
    pub hem: usize,
}

impl Topology {
    pub fn new(style: Style) -> Self {
        match style {
            Style::Dress => dress::topology(),
            Style::Toon => toon::topology(),
        }
    }

    pub(super) fn empty(style: Style, columns: usize, rows: usize, hem: usize) -> Self {
        Self {
            style,
            faces: Vec::new(),
            frames: Vec::new(),
            parts: Vec::new(),
            fingers: Vec::new(),
            columns,
            rows,
            hem,
        }
    }

    pub fn point_count(&self) -> usize {
        self.frames.len()
    }

    /// The row of the palm or the cuff that point `i` is in, and nothing for one of a finger.
    pub fn row(&self, i: usize) -> Option<usize> {
        (i < self.rows * self.columns).then_some(i / self.columns)
    }

    pub(super) fn point(&mut self, frame: usize, part: u8) -> u16 {
        self.frames.push(frame as u8);
        self.parts.push(part);
        (self.frames.len() - 1) as u16
    }

    /// A finger that grows from `base`: the frame of each of its rings, and its end.
    pub(super) fn tube(&mut self, base: Ring, frames: &[usize], part: u8) -> Tube {
        let rings: Vec<Ring> = frames
            .iter()
            .map(|&frame| std::array::from_fn(|_| self.point(frame, part)))
            .collect();
        let mut before = base;
        for ring in &rings {
            for k in 0..AROUND {
                let next = (k + 1) % AROUND;
                self.faces
                    .push([before[k], ring[k], ring[next], before[next]]);
            }
            before = *ring;
        }
        let e = before;
        self.faces.push([e[3], e[2], e[1], e[0]]);
        self.faces.push([e[7], e[4], e[3], e[0]]);
        self.faces.push([e[7], e[6], e[5], e[4]]);
        Tube { base, rings }
    }
}
