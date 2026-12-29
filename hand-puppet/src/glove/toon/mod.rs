//! The toon glove: a round ball of a palm that three hoses and a thumb grow out of, with a rolled
//! cuff.

mod cage;
mod flesh;
mod relax;
mod topology;

pub use cage::{ToonCage, open_hand};
pub use topology::{COLUMNS, palm, topology};
