//! The drawing: every line the hand is made of, worked out from the cloth each frame.

mod contour;
mod cuff;
mod cut;
mod dress_pattern;
mod groove;
mod marks;
mod stroke;
mod toon_pattern;

pub use contour::Contour;
pub use dress_pattern::dress_pattern;
pub use groove::Groove;
pub use marks::{Mark, Marks};
pub use toon_pattern::toon_pattern;

/// What a line is, which decides its colour and how it goes behind things.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineKind {
    /// The outline. `mound` says how much of it is the edge of the thumb's mound, which is drawn
    /// as a seam where the mound hardly stands out. `part` is the part of the hand it belongs to,
    /// numbered like [`crate::raster`] does it.
    Outline { mound: f32, part: u8 },
    /// Where two pieces of cloth are sewn together: thin and grey.
    Seam,
    /// The stitches round the cuff, with how many stitches there are up to here.
    Stitch(f32),
    /// A fold on the inside of a joint or round the wrist, which grows out of the outline.
    Crease,
    /// A fold between the fingers or across the palm.
    Fold,
    /// A stroke of the pen on the toon glove.
    Stroke,
    /// The groove round the cuff of the toon glove.
    Groove,
    /// A line on something the hand holds.
    Prop(PropInk),
}

/// The colours of the lines on a prop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PropInk {
    Ink,
    Paper,
    Grey,
    Tint([f32; 3]),
}

/// One cross-section of a line. Lines run through consecutive samples; `starts` begins a new one.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// The middle of the line, pixels from the middle of the picture, and its depth in metres.
    pub x: f32,
    pub y: f32,
    pub depth: f32,
    /// A unit vector across the line.
    pub across: [f32; 2],
    /// Half its width, in pixels.
    pub half: f32,
    pub alpha: f32,
    pub kind: LineKind,
    /// The point that must be visible for this part of the line to be drawn.
    pub probe: [f32; 3],
    pub starts: bool,
    /// It goes on into another line, so that it does not thin out there.
    pub joined: bool,
}

/// All lines of a frame, back to front.
#[derive(Default)]
pub struct Drawing {
    pub samples: Vec<Sample>,
}

fn between(x: f32, y: f32) -> f32 {
    x.hypot(y)
}

/// The unit vector the same way, and zero for zero.
fn direction(x: f32, y: f32) -> [f32; 2] {
    let l = between(x, y);
    if l > 0.0 { [x / l, y / l] } else { [0.0, 0.0] }
}
