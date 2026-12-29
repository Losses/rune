//! The two kinds of glove.

use crate::arms::{self, Arms};
use crate::shapes::{self, Shapes};

/// A kind of glove. It decides the skeleton, the cloth, the lines on it, the shapes the hand takes
/// and the size of what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    /// A dress glove on a hand as people have it, with seams, stitches and folds.
    Dress,
    /// A glove as in old cartoons: three thick fingers like rubber hoses, a round palm, a rolled
    /// cuff and three short lines on the back.
    Toon,
}

impl Style {
    pub const ALL: [Self; 2] = [Self::Dress, Self::Toon];

    /// The shapes its hands know.
    pub fn shapes(self) -> &'static Shapes {
        match self {
            Self::Dress => &shapes::dress::SHAPES,
            Self::Toon => &shapes::toon::SHAPES,
        }
    }

    /// Where the arms hold its hands.
    pub fn arms(self) -> &'static Arms {
        match self {
            Self::Dress => &arms::dress::ARMS,
            Self::Toon => &arms::toon::ARMS,
        }
    }

    /// `dress` for the dress glove and `toon` for the toon glove.
    pub fn pick<T>(self, dress: T, toon: T) -> T {
        match self {
            Self::Dress => dress,
            Self::Toon => toon,
        }
    }
}
