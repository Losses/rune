//! The skeletons of the two gloves. Both hands are posed as left hands; the right one is mirrored
//! when it is drawn.

mod clearance;
pub mod hose;
pub mod jointed;

use std::ops::{Index, IndexMut};
use std::slice::Iter;

use crate::math::{Frame, Quat};
use crate::style::Style;

pub use clearance::{Channels, Way};

/// The number of the palm in every skeleton.
pub const PALM: usize = 0;

/// The world frame of every bone of a hand.
#[derive(Clone, Debug)]
pub struct Bones {
    pub style: Style,
    frames: Vec<Frame>,
}

impl Bones {
    /// All bones lie on `frame`.
    pub fn all(style: Style, frame: Frame) -> Self {
        let count = match style {
            Style::Dress => jointed::BONE_COUNT,
            Style::Toon => hose::BONE_COUNT,
        };
        Self {
            style,
            frames: vec![frame; count],
        }
    }

    pub fn palm(&self) -> &Frame {
        &self.frames[PALM]
    }

    pub fn forearm(&self) -> &Frame {
        &self.frames[match self.style {
            Style::Dress => jointed::FOREARM,
            Style::Toon => hose::FOREARM,
        }]
    }

    pub fn iter(&self) -> Iter<'_, Frame> {
        self.frames.iter()
    }

    /// Moves the whole hand `by` metres along the x axis.
    pub fn slide(&mut self, by: f32) {
        for frame in &mut self.frames {
            frame.at.x += by;
        }
    }
}

impl Index<usize> for Bones {
    type Output = Frame;
    fn index(&self, i: usize) -> &Frame {
        &self.frames[i]
    }
}

impl IndexMut<usize> for Bones {
    fn index_mut(&mut self, i: usize) -> &mut Frame {
        &mut self.frames[i]
    }
}

/// The angles of a finger in degrees: how much its three joints bend, how far it spreads towards
/// the little finger, how much it leans sideways as a whole, how much it rolls and how much it is
/// bowed to the side.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Finger {
    pub mcp: f32,
    pub pip: f32,
    pub dip: f32,
    pub yaw: f32,
    pub lean: f32,
    pub roll: f32,
    pub bow: f32,
}

/// The thumb: the attitude of its metacarpal, how much the other two joints bend and how much it
/// is bowed to the side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    pub base: Quat,
    pub mcp: f32,
    pub ip: f32,
    pub bow: f32,
}

/// The angles of a whole hand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Posture {
    pub thumb: Thumb,
    /// Index, middle, ring and little finger.
    pub fingers: [Finger; 4],
    /// How many times as long as always the fingers are. Only rubber ones stretch.
    pub stretch: f32,
}

/// The skeleton of one kind of glove.
pub enum Rig {
    Jointed(Box<jointed::Skeleton>),
    Hose,
}

impl Rig {
    pub fn new(style: Style) -> Self {
        match style {
            Style::Dress => Self::Jointed(Box::default()),
            Style::Toon => Self::Hose,
        }
    }

    pub fn style(&self) -> Style {
        match self {
            Self::Jointed(_) => Style::Dress,
            Self::Hose => Style::Toon,
        }
    }

    /// The frames of the bones for a posture, a palm and a forearm.
    pub fn pose(&self, posture: &Posture, palm: &Frame, forearm: &Frame) -> Bones {
        let mut bones = Bones::all(self.style(), *palm);
        match self {
            Self::Jointed(skeleton) => skeleton.pose(posture, forearm, &mut bones),
            Self::Hose => hose::pose(posture, forearm, &mut bones),
        }
        bones
    }

    /// Lets the thumb of a hand on its way make room for fingers that sweep past it. Thin fingers
    /// need no room.
    pub(crate) fn clear(&self, way: &mut Way, now: &Channels, posture: &mut Posture, dt: f32) {
        if let Self::Hose = self {
            way.clear(now, posture, dt);
        }
    }
}
