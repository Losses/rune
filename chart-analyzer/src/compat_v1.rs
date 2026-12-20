//! `compat_v1`: the numbers the deployed Semantic Tone model was trained on, frozen.
//!
//! The Semantic Tone feature bank (`semantic-tone`, the 187-D and 285-D vectors) reads the
//! tempo, the onset strength and the legacy front-end curves of this crate. Its student model
//! was distilled on `origin/master` `2527a29d3`, so those inputs must not follow later tuning of
//! the analysis. This module is that analysis, frozen: a vendored mirror of the rhythm half of
//! `2527a29d3`'s `back::rhythm` (`back.rs:356-431`) and of its `tempo.rs`, with the front end run
//! at [`Params::v1_frozen`].
//!
//! What it is *not*: it has no drum weight, no slow-grid octave (C3), no semantic prior, no meter
//! and downbeats, no sections, no event streams and no curves. Those belong to the modern
//! analysis (`back::back_with`), which is free to change. A change to this file, or to
//! `compat_v1/tempo.rs`, is a change of the model's input and needs a new model: the oracle
//! test `tests/compat_v1_parity.rs` and the 285-D test in `database` pin it.
//!
//! The constants below are those of `2527a29d3`'s `back.rs`. They are a frozen mirror, not new
//! parameters: the modern analysis' values are in [`crate::Params`], and these do not follow them.
//!
//! # Streaming
//!
//! [`Extractor`] takes the samples in any chunks: `with_sink`, `push` each chunk, `finish`. One
//! pass feeds the front end, whose own coarse spectrum (`Stft(CN, CHOP)`) the feature bank also
//! needs: each row goes to a [`CoarseRowSink`] as it is made (`FrontBuilder::push_with`; no second
//! STFT, and the whole spectrum is never held). The caller keeps no 22,050 Hz sample buffer
//! either: it folds what it needs of the samples in the same callback.

mod tempo;

use crate::front::{BLOCK, EPS, FPS, Front, FrontBuilder};
use crate::ndimage::{gaussian_filter1d, uniform_filter1d};
use crate::np::{interp, mean, median, percentile, round_to, std};
use crate::params::Params;
use tempo::{dp_beats, feel, near_max, tempo, tempo_window};

/// The width (frames) of the Gaussian that smooths each raw onset curve.
const ODF_SIGMA: f64 = 1.0;
/// The percentile of a curve that reads 1: a song's strong onsets read about 1.
const SCALE_PERCENTILE: f64 = 98.0;
/// No onset reads more than this.
const ODF_CEILING: f64 = 1.5;
/// The window (s) a band's level is measured against, for the beat's onset strength.
const LOCAL_SECONDS: f64 = 3.0;
/// A band's local level is at least this fraction of its mean over the song.
const LOCAL_FLOOR: f64 = 0.1;
/// Pulse clarity (the autocorrelation peak) from this much counts a little as a pulse, and fully
/// `CLARITY_RANGE` above.
const CLARITY_FROM: f64 = 0.1;
const CLARITY_RANGE: f64 = 0.25;
/// Below this pulse (the 75th percentile of the windows' clarity) the song has no beats.
const MIN_PULSE: f64 = 0.3;
/// The percentile of the windows' pulse that is the song's.
const PULSE_PERCENTILE: f64 = 75.0;
/// A step of more than this many periods between beats has a beat missing.
const SKIPPED_BEAT: f64 = 1.5;
/// How many beats the half-beat check compares, either side.
const HALF_BEAT_SPAN: usize = 16;
/// The half-beat check needs more than this many beats.
const HALF_BEAT_MIN: usize = 8;
/// Beats sit on 10 ms frames: span this many to read the tempo finely.
const BPM_SPAN: usize = 16;
/// Kick and snare strength are read within this many frames of a beat.
const NEAR: usize = 3;

/// What the Semantic Tone feature bank takes from the analysis of one song.
pub struct SemanticToneExtract {
    /// The front end's curves, made at [`Params::v1_frozen`].
    pub front: Front,
    /// The onset strength for the beat, over all `front.flux.len()` fine frames.
    pub onset_strength: Vec<f64>,
    /// The tempo in bpm (0 when there is no pulse or the song is too short), two decimals.
    pub bpm: f64,
    /// The song's pulse, 0 to 1, two decimals.
    pub bpm_confidence: f64,
    /// How fast the song sounds (Hz), two decimals.
    pub feel_hz: f64,
}

/// Takes the rows of the coarse spectrum (`CN` points every `CHOP` samples) as the front end makes
/// them: one row of `CN / 2 + 1` magnitudes per frame, in frame order, the last frames over the
/// zeros past the end (`Stft::finish`). A sink folds each row and keeps what it needs of it, so
/// the whole spectrum (about 10 MB a minute) is never held.
pub trait CoarseRowSink {
    /// One coarse row, exactly the slice [`CollectRows`] copies.
    fn row(&mut self, row: &[f32]);
}

/// A sink that takes no rows.
impl CoarseRowSink for () {
    fn row(&mut self, _: &[f32]) {}
}

/// A sink that keeps every row, as the whole-song `coarse_mag` did: the independent baseline the
/// folding sinks are tested against.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CollectRows {
    pub rows: Vec<Vec<f32>>,
}

impl CoarseRowSink for CollectRows {
    fn row(&mut self, row: &[f32]) {
        self.rows.push(row.to_vec());
    }
}

/// Makes a [`SemanticToneExtract`] as the samples come. The coarse spectrum is the front end's
/// own (the same `Stft(CN, CHOP)` it runs for the timbre and the chroma), not a second one over
/// the same samples; each of its rows goes to the sink `S` (a generic, so no virtual call).
pub struct Extractor<S: CoarseRowSink = ()> {
    front: FrontBuilder,
    sink: S,
}

impl Default for Extractor<()> {
    fn default() -> Self {
        Self::new()
    }
}

impl Extractor<()> {
    /// An extractor that takes no coarse rows.
    pub fn new() -> Extractor<()> {
        Extractor::with_sink(())
    }
}

impl<S: CoarseRowSink> Extractor<S> {
    pub fn with_sink(sink: S) -> Extractor<S> {
        Extractor {
            front: FrontBuilder::with_params(BLOCK, &Params::v1_frozen()),
            sink,
        }
    }

    /// The next samples of the song: mono, 22050 Hz, in chunks of any size.
    pub fn push(&mut self, samples: &[f32]) {
        let sink = &mut self.sink;
        self.front.push_with(samples, &mut |row| sink.row(row));
    }

    /// The song is over: what the feature bank takes of it, and the sink that has had every row.
    pub fn finish(mut self) -> (SemanticToneExtract, S) {
        let sink = &mut self.sink;
        let front = self.front.finish_with(&mut |row| sink.row(row));
        let nf = front.flux.len();
        let onset_strength = onset_strength(&front, nf);
        let (bpm, bpm_confidence, feel_hz) = rhythm(&front, &onset_strength, nf);
        (
            SemanticToneExtract {
                front,
                onset_strength,
                bpm,
                bpm_confidence,
                feel_hz,
            },
            self.sink,
        )
    }
}

/// `x` divided by its q-th percentile, so a song's strong onsets read about 1. The division is
/// in `f32`, as numpy does it with a `float32` array and a `float64` scalar.
fn scale01(x: &[f64], q: f64) -> Vec<f64> {
    let reference = if x.iter().any(|&v| v > 0.0) {
        percentile(x, q)
    } else {
        1.0
    };
    let divisor = (reference + EPS) as f32;
    x.iter().map(|&v| f64::from(v as f32 / divisor)).collect()
}

/// One onset stream of the first `nf` frames: smoothed (a `float32` result), scaled to the song
/// and capped.
fn odf_stream(raw: &[f64], nf: usize) -> Vec<f64> {
    let smooth: Vec<f64> = gaussian_filter1d(&raw[..nf], ODF_SIGMA)
        .iter()
        .map(|&v| f64::from(v as f32))
        .collect();
    scale01(&smooth, SCALE_PERCENTILE)
        .into_iter()
        .map(|v| v.min(ODF_CEILING))
        .collect()
}

/// The onset strength for the beat: the whole-spectrum bands, each against its local level,
/// then the square root of their sum, in units of its standard deviation.
pub(crate) fn onset_strength(f: &Front, nf: usize) -> Vec<f64> {
    if nf == 0 {
        return vec![];
    }
    let size = (LOCAL_SECONDS * FPS) as usize;
    let mut sum = vec![0.0; nf];
    for band in [&f.band_low, &f.band_mid, &f.band_high] {
        let band = &band[..nf];
        let local = uniform_filter1d(band, size);
        let floor = LOCAL_FLOOR * mean(band) + EPS;
        for ((s, b), l) in sum.iter_mut().zip(band).zip(&local) {
            *s += b / l.max(floor);
        }
    }
    let odf: Vec<f64> = sum.iter().map(|v| v.sqrt()).collect();
    let s = std(&odf) + EPS;
    odf.iter().map(|v| v / s).collect()
}

/// The beats (frame numbers) of the song: found by DP from the onset strength steered by kick
/// and snare, with the skipped beats put back and the beats moved if the half-beat points carry
/// more kick and snare.
fn find_beats(odf: &[f64], km: &[f64], period: &[f64]) -> Vec<usize> {
    let mut b = dp_beats(&period_steered(odf, km), period);
    // Where kick and snare fall on every other beat the path may step two beats at a time: put
    // the missing beats back, never slower than the tempo found above.
    if b.len() > 2 {
        let mut with: Vec<usize> = b.clone();
        for w in b.windows(2) {
            if (w[1] - w[0]) as f64 > SKIPPED_BEAT * period[w[0]] {
                with.push((w[0] + w[1]) / 2);
            }
        }
        with.sort_unstable();
        b = with;
    }
    // Where the half-beat points carry more kick and snare than the beats around them (16
    // beats either way), the beats there are off by half.
    let mids: Vec<usize> = b.windows(2).map(|w| (w[0] + w[1]) / 2).collect();
    if mids.len() > HALF_BEAT_MIN {
        let before = &b[..b.len() - 1];
        let on = uniform_filter1d(&near_max(km, before, NEAR), HALF_BEAT_SPAN);
        let off = uniform_filter1d(&near_max(km, &mids, NEAR), HALF_BEAT_SPAN);
        b = (0..mids.len())
            .map(|i| if off[i] > on[i] { mids[i] } else { before[i] })
            .collect();
    }
    b
}

/// The onset strength with kick and snare added: they sit on the beat more than hats do, so
/// they also steer where the beats go.
fn period_steered(odf: &[f64], km: &[f64]) -> Vec<f64> {
    let s = std(km) + EPS;
    odf.iter().zip(km).map(|(o, k)| o + k / s).collect()
}

/// The tempo in bpm from the beats' spacing over `BPM_SPAN` beats, `fallback` when there are
/// too few beats.
fn bpm_from_beats(beats_t: &[f64], fallback: f64) -> f64 {
    let span = BPM_SPAN.min(beats_t.len().saturating_sub(1));
    if span == 0 {
        return fallback;
    }
    let ibi: Vec<f64> = (span..beats_t.len())
        .map(|i| (beats_t[i] - beats_t[i - span]) / span as f64)
        .collect();
    60.0 / median(&ibi)
}

/// The rhythm half of `2527a29d3`'s `back()`, down to the tempo: the rounded bpm, pulse and feel
/// of the first `nf` fine frames. A song of fewer fine frames than `tempo_window()` (8 s) has no
/// tempo: `(0, 0, 0)`.
fn rhythm(f: &Front, odf: &[f64], nf: usize) -> (f64, f64, f64) {
    if nf < tempo_window() {
        return (0.0, 0.0, 0.0);
    }
    // Only the low and mid streams are read (kick and snare steer the beats).
    let low = odf_stream(&f.raw_low, nf);
    let mid = odf_stream(&f.raw_mid, nf);
    let fl = feel(&f.flux[..nf]);
    let act_sum: f64 = fl.act.iter().sum();
    let song_feel = fl
        .values
        .iter()
        .zip(&fl.act)
        .map(|(v, a)| v * a)
        .sum::<f64>()
        / (act_sum + EPS);
    let t = tempo(odf, song_feel);
    let periods: Vec<f64> = t.periods.iter().map(|&p| p as f64).collect();
    // The beat period at every frame, following the tempo through the song.
    let period: Vec<f64> = (0..nf)
        .map(|i| interp(i as f64 / FPS, &t.centers, &periods))
        .collect();
    let bpm0 = 60.0 * FPS / median(&periods);
    let conf_w: Vec<f64> = t
        .clarity
        .iter()
        .map(|c| ((c - CLARITY_FROM) / CLARITY_RANGE).clamp(0.0, 1.0))
        .collect();
    let song_pulse = percentile(&conf_w, PULSE_PERCENTILE);
    let mut bpm = 0.0;
    if song_pulse >= MIN_PULSE {
        let km: Vec<f64> = low.iter().zip(&mid).map(|(a, b)| a + b).collect();
        let b = find_beats(odf, &km, &period);
        let beats_t: Vec<f64> = b.iter().map(|&i| i as f64 / FPS).collect();
        bpm = round_to(bpm_from_beats(&beats_t, bpm0), 2);
    }
    (bpm, round_to(song_pulse, 2), round_to(song_feel, 2))
}
