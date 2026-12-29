//! A gloved hand that acts. The crate holds everything the hand needs: the skeleton and the cloth
//! over it, the springs that move it, its repertoire of gestures and the renderer that draws it
//! with ink on white cloth into a plain RGBA image.

// A finger has the same number in every array, so loops go over the numbers.
#![allow(clippy::needless_range_loop)]

pub mod acts;
pub mod arms;
pub mod camera;
mod cloth;
pub mod dancer;
pub mod deco;
pub mod ffi;
pub mod finger;
pub mod glove;
mod groove;
pub mod hand;
pub mod ink;
mod lap;
pub mod math;
pub mod music;
pub mod props;
pub mod puppet;
pub mod raster;
pub mod rig;
mod script;
pub mod shapes;
pub mod skin;
pub mod style;
mod timing;
pub mod touch;
pub mod view;
