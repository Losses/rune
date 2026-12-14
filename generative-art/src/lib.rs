//! Generative cover art for smart radio stations.
//!
//! [`render`] draws one square cover from a [`Style`] with its drawing parameters, a colour
//! [`Ramp`] and a seed. The same inputs always give the same picture. Everything a style varies
//! by chance (positions, which of several shapes, small jitters) comes from the seed; colours
//! come only from the ramp.
//!
//! Rendering runs on the CPU in parallel rows and takes a few milliseconds to a few tens of
//! milliseconds at 512 pixels, so covers are meant to be rendered once and cached.

mod canvas;
mod color;
mod cx;
mod lettering;
mod math;
mod noise;
mod params;
mod ramp;
mod random;
mod styles;

use tiny_skia::Pixmap;

use crate::color::Encoder;
use crate::cx::Ctx;
use crate::noise::Noise;
use crate::random::Rng;

pub use crate::lettering::{Word, word, words};
pub use crate::params::*;
pub use crate::ramp::{Oklch, Ramp, RampName};
pub use crate::random::seed_from_key;

/// A rendered cover: opaque 8-bit RGBA, rows top to bottom.
#[derive(Clone, Debug)]
pub struct Cover {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Renders a square cover `size` pixels wide.
///
/// # Panics
///
/// Panics if `size` is zero.
pub fn render(style: &Style, ramp: &Ramp, seed: u32, size: u32) -> Cover {
    assert!(size > 0, "a cover needs at least one pixel");
    let mut rng = Rng::new(seed);
    let noise = Noise::new(&mut rng);
    let pal = ramp::Palette::new(ramp);
    let enc = Encoder::new();
    let mut pix = Pixmap::new(size, size).expect("cover pixmap");
    pix.fill(enc.color(pal.bg, 1.0));
    let mut cx = Ctx {
        w: size as usize,
        h: size as usize,
        wf: f64::from(size),
        hf: f64::from(size),
        pix,
        rng,
        noise,
        pal,
        enc,
    };
    styles::draw(&mut cx, style);
    Cover {
        width: size,
        height: size,
        rgba: cx.pix.take(),
    }
}
