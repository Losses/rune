//! The gloves: a control cage that follows the bones and the smooth cloth over it.

mod cage;
pub mod dress;
mod reach;
mod subdivision;
pub mod toon;
mod topology;

pub use cage::Cage;
pub use reach::Reach;
pub use subdivision::{Surface, SurfacePoint, TIP};
pub use topology::{PALM_PART, Topology};
