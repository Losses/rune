//! Meter and tempo from a grid of onsets. The player follows the actual group
//! times; the standalone analyzer reports the inferred periods and their scores.

mod form;
mod meter;
mod pulse;
mod timeline;

pub(crate) use meter::timeline;
pub use meter::{SegmentReport, analyze};
pub use pulse::TempoReport;
pub use timeline::{MeterAction, MeterGroup, MeterSpan, MeterState, MeterTimeline};

/// Cost of changing rhythmic models in the playback segmentation.
pub const DEFAULT_SWITCH_PENALTY: f64 = 3.6;
/// Periodicity evidence a fixed meter must exceed to displace a changing pulse.
pub const DEFAULT_SHIFTING_BASELINE: f64 = 0.13;

/// One slot on the tempo-following grid.
#[derive(Clone, Copy)]
struct Point {
    t: f64,
    kick: f64,
    snare: f64,
    hat: f64,
    odf: f64,
    hchg: f64,
    loud: f64,
    chroma: [f64; 12],
    confidence: f64,
    pulsed: bool,
}

/// Beat periods in fine frames, sampled at the window centers in seconds.
struct Pulse {
    times: Vec<f64>,
    periods: Vec<f64>,
    clarity: Vec<f64>,
    acfs: Vec<Vec<f32>>,
}
