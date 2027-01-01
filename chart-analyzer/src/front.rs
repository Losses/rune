//! The front end, a port of the Python prototype's `front()`: the part of the analysis that
//! looks only at its own neighbourhood in time, so it is computed once for a whole song and
//! cut at any point. The spectra, the percussive and harmonic split, the raw onset curves, the
//! chroma and timbre, the raw energies. [`FrontBuilder`] leaves song-wide scaling to `back`;
//! [`MeterBuilder`] keeps just the meter inputs and applies the same scaling at the end.
//!
//! The Python holds the whole song's spectrograms; this streams. `FrontBuilder` takes the
//! samples as they come, keeps only the window the STFT needs, and runs the spectra through the
//! harmonic/percussive split and the onset curves a block of frames at a time, with the margin
//! every local operation reaches over (the medians, the 3-bin maximum, the flux's lag) kept
//! from the block before and borrowed from the block after. The two ends of the song are
//! handled as the whole-array version does: scipy's `reflect` where a median runs off the
//! first or last frame, numpy's zero padding in the STFT. The result is bit for bit the
//! whole-array one (`front_whole`, which only the tests have, is compared with several block
//! sizes), so only the curves that are small stay whole: nothing holds a spectrogram of the song.
//!
//! The spectra are `f32`, as in numpy; the curves made from them are stored as `f64` holding
//! the `f32` values the Python has, and everything after is `f64`.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};

use crate::ndimage::{maximum_filter1d, median_filter1d};
use crate::np::{geomspace, hanning, pairwise_sum, round_half_even};
use crate::params::{FluxBand, Params};
use std::array;
use std::ops;

/// Sample rate the analysis runs at: 22,050 Hz, librosa's default `load` rate. Part of the frozen
/// `compat_v1` model contract.
pub const SR: usize = 22050;
/// Fine frames: onsets and beats. Window, in samples: 1024 samples at 22.05 kHz = 46.4 ms, the
/// 2048-at-44.1 kHz frame of Böck and Widmer, "Maximum filter vibrato suppression for onset
/// detection" (SuperFlux), DAFx-13.
pub const N: usize = 1024;
/// Fine hop, in samples. Fixed by the `compat_v1` model contract (220-sample fine hop ≈ 10.0 ms;
/// 4096-sample coarse FFT with 1102-sample ≈ 50.0 ms hop).
pub const HOP: usize = 220;
/// Fine frames per second.
pub const FPS: f64 = SR as f64 / HOP as f64;
/// Coarse frames: chroma, timbre, curves. Window, in samples. Fixed by the `compat_v1` model
/// contract (220-sample fine hop ≈ 10.0 ms; 4096-sample coarse FFT with 1102-sample ≈ 50.0 ms
/// hop).
pub const CN: usize = 4096;
/// Coarse hop, in samples. See [`CN`].
pub const CHOP: usize = 1102;
/// Coarse frames per second.
pub const CFPS: f64 = SR as f64 / CHOP as f64;
/// Keeps a division by a sum that may be zero finite.
pub const EPS: f64 = 1e-9;
/// `EPS` where the Python adds it to a `float32` array.
pub(crate) const EPS32: f32 = 1e-9;

/// The timbre's log-spaced bands and how many DCT coefficients it keeps (array lengths; the
/// range and the floors are in `Params`). `TIMBRE_COEFFS` is fixed by the `compat_v1` contract
/// (librosa `mfcc` takes 20 by default; the model reads 12).
pub(crate) const TIMBRE_BANDS: usize = 24;
pub(crate) const TIMBRE_COEFFS: usize = 12;

/// How many frames of the fine spectra the front end works through at a time.
pub const BLOCK: usize = 256;
/// Samples the STFT takes at a time, so that a long slice does not make a long buffer.
const PUSH: usize = 8192;
/// `Front::dominant_pitch` and `dominant_octave` of a coarse frame with no pitch.
pub const NO_PITCH: u8 = 255;

pub struct Front {
    /// Length of the audio, in samples.
    pub samples: usize,
    /// Onset streams from the percussive part: low, mid, high.
    pub raw_low: Vec<f64>,
    pub raw_mid: Vec<f64>,
    pub raw_high: Vec<f64>,
    /// The harmonic part's note onsets, from 250 Hz: the notes of a melody more than the bass.
    pub raw_harmonic: Vec<f64>,
    /// The three whole-spectrum bands, for the beat's onset strength.
    pub band_low: Vec<f64>,
    pub band_mid: Vec<f64>,
    pub band_high: Vec<f64>,
    /// The spectrum's raw change per frame, which `feel` measures.
    pub flux: Vec<f64>,
    /// Per coarse frame: 12 chroma, 12 timbre coefficients, loudness (dB), centroid (Hz).
    pub chroma: Vec<[f64; 12]>,
    pub timbre: Vec<[f64; TIMBRE_COEFFS]>,
    pub loud: Vec<f64>,
    pub cent: Vec<f64>,
    /// Per coarse frame: the K-weighted mean square (BS.1770, `loudness`) of the samples within
    /// half a hop of its centre; the short-term loudness and the loudness range come from it.
    pub k_power: Vec<f64>,
    /// Per fine frame: the energy of the percussive and harmonic parts, and of the percussive
    /// one below 160 Hz, from 160 Hz to 4 kHz and from 5 kHz.
    pub energy_p: Vec<f64>,
    pub energy_h: Vec<f64>,
    pub share_low: Vec<f64>,
    pub share_mid: Vec<f64>,
    pub share_high: Vec<f64>,
    /// The harmonic part's energy in the same three bands (same band edges): with `share_*` they
    /// give the within-band percussive share `share_b / (share_b + h_b)`.
    pub h_low: Vec<f64>,
    pub h_mid: Vec<f64>,
    pub h_high: Vec<f64>,
    /// Per coarse frame: the pitch class (0 to 11, C = 0) of the strongest chroma, or `NO_PITCH`
    /// where the frame is too quiet, or has too little of its power inside `chroma_range`, to
    /// have a pitch (see `PitchStage`).
    pub dominant_pitch: Vec<u8>,
    /// Per coarse frame: 0 where the strongest bin of the dominant pitch class lies below middle
    /// C, 1 from middle C up, `NO_PITCH` where `dominant_pitch` is.
    pub dominant_octave: Vec<u8>,
    /// Per coarse frame: the linear power (as `power_sums` sums it) in 6 and in 12 bands of the
    /// timbre's `timbre_range`, each the sum of 4 or of 2 neighbours of its 24 log-spaced bands.
    pub band6: Vec<[f32; 6]>,
    pub band12: Vec<[f32; 12]>,
}

/// A windowed spectrum made as the samples come: `Stft` is `stft(x, n, hop)` of the Python, one
/// row of `n / 2 + 1` magnitudes per frame (the signal padded by `n / 2` zeros each side,
/// frames centred every `hop` samples, magnitudes divided by `n / 4`), and keeps only the
/// samples the next frame still needs.
pub struct Stft {
    n: usize,
    hop: usize,
    win: Vec<f32>,
    scale: f32,
    fft: Arc<dyn RealToComplex<f64>>,
    input: Vec<f64>,
    output: Vec<Complex<f64>>,
    scratch: Vec<Complex<f64>>,
    row: Vec<f32>,
    /// Whether the song's own samples under the last frame made are all one value.
    flat: bool,
    /// The samples from the song's `base`-th on, as far as they were pushed.
    buf: Vec<f32>,
    base: usize,
    /// The next frame to make, and how many samples were pushed.
    next: usize,
    len: usize,
    /// The samples one pass of `push_flat` takes. Only a test build can change it
    /// (`FrontBuilder::with_sizes`): a normal build always uses `PUSH`.
    #[cfg(test)]
    push_step: usize,
}

type RealFftPlan = Arc<dyn RealToComplex<f64>>;

fn cached_stft_plan(n: usize) -> RealFftPlan {
    static PLANS: OnceLock<RwLock<HashMap<usize, RealFftPlan>>> = OnceLock::new();
    let cache = PLANS.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(plan) = cache.read().unwrap_or_else(PoisonError::into_inner).get(&n) {
        return Arc::clone(plan);
    }
    let plan = RealFftPlanner::<f64>::new().plan_fft_forward(n);
    let mut guard = cache.write().unwrap_or_else(PoisonError::into_inner);
    // A cache that is full takes no new size: the plan is made for this call alone.
    if guard.len() >= crate::MAX_FFT_PLANS && !guard.contains_key(&n) {
        return plan;
    }
    Arc::clone(guard.entry(n).or_insert(plan))
}

impl Stft {
    pub fn new(n: usize, hop: usize) -> Stft {
        #[cfg(feature = "count-construction")]
        crate::construction::stft(n, hop);
        let fft = cached_stft_plan(n);
        Stft {
            n,
            hop,
            win: hanning(n).iter().map(|&w| w as f32).collect(),
            scale: (n / 4) as f32,
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            row: Vec::with_capacity(n / 2 + 1),
            flat: false,
            buf: Vec::new(),
            base: 0,
            next: 0,
            len: 0,
            #[cfg(test)]
            push_step: PUSH,
        }
    }

    /// Makes frame `t` into `row`; the samples it covers outside the song are 0.
    fn frame(&mut self, t: usize) {
        let start = (t * self.hop) as isize - (self.n / 2) as isize - self.base as isize;
        let buf_len = self.buf.len();
        let (lo, hi) = (
            start.max(0) as usize,
            (start + self.n as isize).max(0) as usize,
        );
        let src_lo = lo.min(buf_len);
        let src_hi = hi.min(buf_len);
        self.flat = is_flat(&self.buf[src_lo..src_hi]);
        let lead = if start < 0 {
            (-start as usize).min(self.n)
        } else {
            0
        };
        let copy_len = src_hi - src_lo;
        self.input[..lead].fill(0.0);
        let mid_end = lead + copy_len;
        for ((dst, &s), &w) in self.input[lead..mid_end]
            .iter_mut()
            .zip(&self.buf[src_lo..src_hi])
            .zip(&self.win[lead..mid_end])
        {
            *dst = (s * w) as f64;
        }
        self.input[mid_end..].fill(0.0);
        let done =
            self.fft
                .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch);
        debug_assert!(done.is_ok(), "the buffers are the plan's own");
        self.row.clear();
        let scale = self.scale;
        self.row
            .extend(self.output.iter().map(|c| c.norm() as f32 / scale));
    }

    /// Takes the next samples of the song, and calls `emit` with the row of each frame they
    /// completed.
    pub fn push(&mut self, x: &[f32], emit: &mut impl FnMut(&[f32])) {
        self.push_complex(x, &mut |row, _| emit(row));
    }

    /// As `push`, and `emit` also gets the frame's spectrum before the magnitudes are scaled and
    /// narrowed (the diagnostics' complex-domain curves need the phase).
    pub fn push_complex(&mut self, x: &[f32], emit: &mut impl FnMut(&[f32], &[Complex<f64>])) {
        self.push_flat(x, &mut |row, out, _| emit(row, out));
    }

    /// As `push_complex`, and `emit` also gets whether the song's own samples under the frame
    /// are all one value (nothing is zero-padded into the test).
    pub(crate) fn push_flat(
        &mut self,
        x: &[f32],
        emit: &mut impl FnMut(&[f32], &[Complex<f64>], bool),
    ) {
        #[cfg(test)]
        let step = self.push_step;
        #[cfg(not(test))]
        let step = PUSH;
        for part in x.chunks(step) {
            self.buf.extend_from_slice(part);
            self.len += part.len();
            while self.next * self.hop + self.n / 2 <= self.len {
                self.frame(self.next);
                emit(&self.row, &self.output, self.flat);
                self.next += 1;
            }
            let needed = (self.next * self.hop).saturating_sub(self.n / 2);
            if needed > self.base {
                self.buf.drain(..needed - self.base);
                self.base = needed;
            }
        }
    }

    /// The song is over: calls `emit` with the rest of the frames, the last ones over the zeros
    /// past its end. There are `ceil((samples + 1) / hop)` in all.
    pub fn finish(&mut self, emit: &mut impl FnMut(&[f32])) {
        self.finish_complex(&mut |row, _| emit(row));
    }

    /// As `finish`, with the spectra as `push_complex` gives them.
    pub fn finish_complex(&mut self, emit: &mut impl FnMut(&[f32], &[Complex<f64>])) {
        self.finish_flat(&mut |row, out, _| emit(row, out));
    }

    /// As `finish_complex`, with the flag `push_flat` gives.
    pub(crate) fn finish_flat(&mut self, emit: &mut impl FnMut(&[f32], &[Complex<f64>], bool)) {
        let frames = (self.len + 1).div_ceil(self.hop);
        while self.next < frames {
            self.frame(self.next);
            emit(&self.row, &self.output, self.flat);
            self.next += 1;
        }
    }
}

/// Whether the samples are all one value (to `EPS32`): a constant has no pitch, whatever the
/// window and the padding make of its spectrum. An empty run is flat.
pub(crate) fn is_flat(samples: &[f32]) -> bool {
    let (lo, hi) = samples
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    samples.is_empty() || hi - lo <= EPS32
}

/// `hz_bin(f, n)`: the bin of `f` Hz in an `n`-point spectrum (Python's `round`).
pub fn hz_bin(f: f64, n: usize) -> usize {
    round_half_even(f * n as f64 / SR as f64) as usize
}

/// `np.mean` of a `float32` row: summed pairwise in `f32`, divided in `f32`.
pub(crate) fn mean_f32(values: &[f32]) -> f64 {
    f64::from(pairwise_sum(values) / values.len() as f32)
}

/// The bins that split the percussive energy: the end of the low part, the end of the mid part
/// and the start of the high part.
pub(crate) fn energy_bins(params: &Params) -> [usize; 3] {
    [
        hz_bin(params.energy_low_end, N),
        hz_bin(params.energy_mid_end, N),
        hz_bin(params.energy_high_start, N),
    ]
}

/// The sums `hpss` takes of a frame's percussive and harmonic energies per bin (`np.sum` of a
/// `float32` row, pairwise in `f32`): the percussive and harmonic ones in all, the
/// percussive one in the low, mid and high parts (`bins`, see `energy_bins`), and the harmonic
/// one in the same three parts.
pub(crate) fn energy_sums(p: &[f32], h: &[f32], bins: [usize; 3]) -> [f64; 8] {
    let [low_end, mid_end, high_start] = bins;
    [
        pairwise_sum(p),
        pairwise_sum(h),
        pairwise_sum(&p[..low_end]),
        pairwise_sum(&p[low_end..mid_end]),
        pairwise_sum(&p[high_start..]),
        pairwise_sum(&h[..low_end]),
        pairwise_sum(&h[low_end..mid_end]),
        pairwise_sum(&h[high_start..]),
    ]
    .map(f64::from)
}

/// Rows of `bins` values, the frames from `first` on: a spectrogram's window in time.
struct Rows {
    bins: usize,
    first: usize,
    data: Vec<f32>,
}

impl Rows {
    fn new(bins: usize) -> Rows {
        Rows {
            bins,
            first: 0,
            data: Vec::new(),
        }
    }

    /// One past the last frame held.
    fn end(&self) -> usize {
        self.first + self.data.len() / self.bins
    }

    fn row(&self, t: usize) -> &[f32] {
        let at = (t - self.first) * self.bins;
        &self.data[at..at + self.bins]
    }

    /// Forgets the frames before `t`.
    fn drop_before(&mut self, t: usize) {
        if t > self.first {
            self.data.drain(..(t - self.first) * self.bins);
            self.first = t;
        }
    }
}

/// Scratch the maximum filter of the onset curves reuses.
#[derive(Default)]
struct FluxScratch {
    buf: Vec<f32>,
    reference: Vec<f32>,
    change: Vec<f32>,
}

/// `superflux(L, lo, hi, lag)`, made block by block: the positive change of each bin of the
/// band `lo` to `hi` Hz from `lag` frames before, against the loudest of its neighbours then
/// (Böck and Widmer 2013), averaged over the band. The first `lag` frames are 0.
struct Superflux {
    lo: usize,
    hi: usize,
    lag: usize,
    max_size: usize,
    out: Vec<f64>,
}

impl Superflux {
    fn new(band: &FluxBand, max_size: usize) -> Superflux {
        Superflux {
            lo: hz_bin(band.lo, N),
            hi: hz_bin(band.hi, N),
            lag: band.lag,
            max_size,
            out: Vec::new(),
        }
    }

    /// Appends the values of frames `from..to` of `l`, which holds the `lag` frames before
    /// `from` as well.
    fn push(&mut self, l: &Rows, from: usize, to: usize, scratch: &mut FluxScratch) {
        let width = self.hi - self.lo;
        scratch.reference.resize(width, 0.0);
        for t in from..to {
            if t < self.lag {
                self.out.push(0.0);
                continue;
            }
            let before = &l.row(t - self.lag)[self.lo..self.hi];
            maximum_filter1d(
                before,
                self.max_size,
                &mut scratch.buf,
                &mut scratch.reference,
            );
            let now = &l.row(t)[self.lo..self.hi];
            scratch.change.clear();
            scratch.change.extend(
                now.iter()
                    .zip(&scratch.reference)
                    .map(|(a, r)| (a - r).max(0.0)),
            );
            self.out.push(mean_f32(&scratch.change));
        }
    }
}

/// `spectral_flux(L)`, appended for frames `from..to` of `l` (which holds two frames before
/// `from` as well): the spectrum's raw change (over two frames) per frame, which `feel` measures.
fn push_spectral_flux(out: &mut Vec<f64>, l: &Rows, from: usize, to: usize, change: &mut Vec<f32>) {
    for t in from..to {
        if t < 2 {
            out.push(0.0);
            continue;
        }
        change.clear();
        change.extend(
            l.row(t)
                .iter()
                .zip(l.row(t - 2))
                .map(|(a, b)| (a - b).max(0.0)),
        );
        out.push(f64::from(pairwise_sum(change)));
    }
}

/// The energies of the percussive and harmonic parts, per frame.
#[derive(Default)]
struct Energies {
    p: Vec<f64>,
    h: Vec<f64>,
    low: Vec<f64>,
    mid: Vec<f64>,
    high: Vec<f64>,
    h_low: Vec<f64>,
    h_mid: Vec<f64>,
    h_high: Vec<f64>,
}

/// Reusable scratch buffers for `Hpss::make`.
#[derive(Default)]
struct HpssScratch {
    hm: Vec<f32>,
    pm: Vec<f32>,
    energy_p: Vec<f32>,
    energy_h: Vec<f32>,
    col: Vec<f32>,
    res: Vec<f32>,
    buf: Vec<f32>,
    sorted: Vec<f32>,
    #[cfg(feature = "simd")]
    m17: crate::simd::Median17Scratch,
}

/// The median of each bin over `size` frames of `rows` (the harmonic part stands out).
fn median_over_time_into(rows: &[f32], bins: usize, size: usize, scratch: &mut HpssScratch) {
    let frames = rows.len() / bins;
    scratch.hm.resize(rows.len(), 0.0);
    // The 17-frame median (the default) runs lane-parallel on the domain its proof covers.
    #[cfg(feature = "simd")]
    if size == 17 && crate::simd::median17_over_time(rows, bins, &mut scratch.hm, &mut scratch.m17)
    {
        return;
    }
    scratch.col.resize(frames, 0.0);
    scratch.res.resize(frames, 0.0);
    for b in 0..bins {
        for (c, v) in scratch
            .col
            .iter_mut()
            .zip(rows.iter().skip(b).step_by(bins))
        {
            *c = *v;
        }
        median_filter1d(
            &scratch.col,
            size,
            &mut scratch.buf,
            &mut scratch.sorted,
            &mut scratch.res,
        );
        for (o, v) in scratch
            .hm
            .iter_mut()
            .skip(b)
            .step_by(bins)
            .zip(&scratch.res)
        {
            *o = *v;
        }
    }
}

/// The median over `size` bins of each frame of `rows` (the percussive part stands out).
fn median_over_bins_into(rows: &[f32], bins: usize, size: usize, scratch: &mut HpssScratch) {
    scratch.pm.resize(rows.len(), 0.0);
    #[cfg(feature = "simd")]
    if size == 17 && crate::simd::median17_over_bins(rows, bins, &mut scratch.pm, &mut scratch.m17)
    {
        return;
    }
    for (row, res) in rows.chunks(bins).zip(scratch.pm.chunks_mut(bins)) {
        median_filter1d(row, size, &mut scratch.buf, &mut scratch.sorted, res);
    }
}

/// Harmonic/percussive separation (Fitzgerald 2010) and the log spectra, a block of frames at a
/// time, and the onset curves made from them. The spectra `s` come in; the frames of a block
/// are made once the `margin` frames after it have come (or the song is over), from the
/// `margin` frames before it too.
struct Hpss {
    block: usize,
    /// The frames either side of a block the harmonic median reaches (half its window).
    margin: usize,
    median_size: usize,
    median_bins: usize,
    compression: f32,
    /// How many frames of the log spectra are kept from one block to the next: the longest lag
    /// of the onset curves.
    max_lag: usize,
    energy_bins: [usize; 3],
    /// The magnitude spectra from the first frame the next block's median reaches.
    s: Rows,
    /// The next frame to make.
    done: usize,
    /// `L = log1p(1000 S)` and the percussive and harmonic parts' `LP` and `LH`, the last
    /// `max_lag` frames made (and the block just made).
    l: Rows,
    lp: Rows,
    lh: Rows,
    e: Energies,
    raw_low: Superflux,
    raw_mid: Superflux,
    raw_high: Superflux,
    raw_harmonic: Superflux,
    band_low: Superflux,
    band_mid: Superflux,
    band_high: Superflux,
    flux: Vec<f64>,
    scratch: FluxScratch,
    /// The diagnostics' SuperFlux over the harmonic magnitudes; `None` on the normal path.
    harmonic_superflux: Option<crate::onset_diag::SuperfluxStage>,
    hpss_scratch: HpssScratch,
}

impl Hpss {
    fn new(block: usize, params: &Params) -> Hpss {
        #[cfg(feature = "count-construction")]
        crate::construction::hpss();
        let bins = N / 2 + 1;
        let new_flux = |band: &FluxBand| Superflux::new(band, params.flux_max_size);
        let bands = [
            &params.raw_low,
            &params.raw_mid,
            &params.raw_high,
            &params.raw_harmonic,
            &params.band_low,
            &params.band_mid,
            &params.band_high,
        ];
        // The spectral flux looks two frames back.
        let max_lag = bands.iter().map(|b| b.lag).fold(2, usize::max);
        Hpss {
            block,
            margin: params.median_size / 2,
            median_size: params.median_size,
            median_bins: params.median_bins,
            compression: params.compression,
            max_lag,
            energy_bins: energy_bins(params),
            s: Rows::new(bins),
            done: 0,
            l: Rows::new(bins),
            lp: Rows::new(bins),
            lh: Rows::new(bins),
            e: Energies::default(),
            raw_low: new_flux(&params.raw_low),
            raw_mid: new_flux(&params.raw_mid),
            raw_high: new_flux(&params.raw_high),
            raw_harmonic: new_flux(&params.raw_harmonic),
            band_low: new_flux(&params.band_low),
            band_mid: new_flux(&params.band_mid),
            band_high: new_flux(&params.band_high),
            flux: Vec::new(),
            scratch: FluxScratch::default(),
            harmonic_superflux: None,
            hpss_scratch: HpssScratch::default(),
        }
    }

    /// Takes the next frame's spectrum.
    fn push(&mut self, row: &[f32]) {
        self.s.data.extend_from_slice(row);
        self.run(false);
    }

    /// Makes the blocks that can be made: all the frames when the song is over, else whole
    /// blocks of those with their margin after them.
    fn run(&mut self, over: bool) {
        loop {
            let have = self.s.end();
            let ready = if over {
                have
            } else {
                have.saturating_sub(self.margin)
            };
            let todo = ready.saturating_sub(self.done);
            if todo == 0 || (!over && todo < self.block) {
                break;
            }
            let to = self.done + todo.min(self.block);
            self.make(self.done, to);
            self.done = to;
        }
    }

    /// Frames `from..to` of everything.
    fn make(&mut self, from: usize, to: usize) {
        let bins = self.s.bins;
        // The spectra the medians of these frames read: running off the song's first or last
        // frame is the one place the median reflects, and the chunk ends there too.
        let lo = from.saturating_sub(self.margin);
        let hi = (to + self.margin).min(self.s.end());
        let chunk = &self.s.data[(lo - self.s.first) * bins..(hi - self.s.first) * bins];
        median_over_time_into(chunk, bins, self.median_size, &mut self.hpss_scratch);
        median_over_bins_into(
            &chunk[(from - lo) * bins..(to - lo) * bins],
            bins,
            self.median_bins,
            &mut self.hpss_scratch,
        );
        self.hpss_scratch.energy_p.resize(bins, 0.0);
        self.hpss_scratch.energy_h.resize(bins, 0.0);
        let hm = &self.hpss_scratch.hm;
        let pm = &self.hpss_scratch.pm;
        let energy_p = &mut self.hpss_scratch.energy_p;
        let energy_h = &mut self.hpss_scratch.energy_h;
        let frames = to - from;
        self.l.data.reserve(frames * bins);
        self.lp.data.reserve(frames * bins);
        self.lh.data.reserve(frames * bins);
        self.e.p.reserve(frames);
        self.e.h.reserve(frames);
        self.e.low.reserve(frames);
        self.e.mid.reserve(frames);
        self.e.high.reserve(frames);
        self.e.h_low.reserve(frames);
        self.e.h_mid.reserve(frames);
        self.e.h_high.reserve(frames);
        let mut harmonic = if self.harmonic_superflux.is_some() {
            Vec::with_capacity(bins)
        } else {
            Vec::new()
        };
        let scale_h = (N / 4) as f64;
        for t in from..to {
            let src_off = (t - lo) * bins;
            let pm_off = (t - from) * bins;
            let chunk_row = &chunk[src_off..src_off + bins];
            let hm_row = &hm[src_off..src_off + bins];
            let pm_row = &pm[pm_off..pm_off + bins];
            harmonic.clear();
            let with_harm = self.harmonic_superflux.is_some();
            for b in 0..bins {
                let (v, h2, p2) = (chunk_row[b], hm_row[b] * hm_row[b], pm_row[b] * pm_row[b]);
                let mask = h2 / (h2 + p2 + EPS32);
                let (h, p) = (v * mask, v * (1.0 - mask));
                (energy_p[b], energy_h[b]) = (p * p, h * h);
                self.l.data.push((self.compression * v).ln_1p());
                self.lp.data.push((self.compression * p).ln_1p());
                self.lh.data.push((self.compression * h).ln_1p());
                if with_harm {
                    // The raw magnitude, as the full-mix SuperFlux reads it.
                    harmonic.push(f64::from(h) * scale_h);
                }
            }
            if let Some(stage) = &mut self.harmonic_superflux {
                stage.push(&harmonic);
            }
            let [p, h, low, mid, high, h_low, h_mid, h_high] =
                energy_sums(energy_p, energy_h, self.energy_bins);
            self.e.p.push(p);
            self.e.h.push(h);
            self.e.low.push(low);
            self.e.mid.push(mid);
            self.e.high.push(high);
            self.e.h_low.push(h_low);
            self.e.h_mid.push(h_mid);
            self.e.h_high.push(h_high);
        }
        let s = &mut self.scratch;
        self.raw_low.push(&self.lp, from, to, s);
        self.raw_mid.push(&self.lp, from, to, s);
        self.raw_high.push(&self.lp, from, to, s);
        self.raw_harmonic.push(&self.lh, from, to, s);
        self.band_low.push(&self.l, from, to, s);
        self.band_mid.push(&self.l, from, to, s);
        self.band_high.push(&self.l, from, to, s);
        push_spectral_flux(&mut self.flux, &self.l, from, to, &mut s.change);
        let keep = to.saturating_sub(self.max_lag);
        for rows in [&mut self.l, &mut self.lp, &mut self.lh] {
            rows.drop_before(keep);
        }
        self.s.drop_before(to.saturating_sub(self.margin));
    }
}

/// The bins of each timbre band, as ranges (the bands are runs of bins): `band_of` says which
/// band each bin is in.
pub(crate) fn band_ranges(band_of: &[Option<usize>]) -> [ops::Range<usize>; TIMBRE_BANDS] {
    array::from_fn(|k| {
        let first = band_of.iter().position(|&b| b == Some(k));
        let last = band_of.iter().rposition(|&b| b == Some(k));
        first.zip(last).map_or(0..0, |(a, b)| a..b + 1)
    })
}

/// The sums of `chroma_timbre` over a coarse frame's spectrum `row`, as numpy makes them (`sum`
/// of a `float32` row is pairwise in `f32`, of the `float64` products with the frequencies
/// `f` pairwise in `f64`): the power in all, the power weighted by the bins' frequencies, and
/// the power in each timbre band.
pub(crate) fn power_sums_with_scratch(
    row: &[f32],
    f: &[f64],
    bands: &[ops::Range<usize>; TIMBRE_BANDS],
    pw: &mut Vec<f32>,
    weighted: &mut Vec<f64>,
) -> (f32, f64, [f32; TIMBRE_BANDS]) {
    pw.clear();
    pw.extend(row.iter().map(|&v| v * v));
    weighted.clear();
    weighted.extend(pw.iter().zip(f).map(|(&p, &hz)| f64::from(p) * hz));
    let in_band = array::from_fn(|k| pairwise_sum(&pw[bands[k].clone()]));
    (pairwise_sum(pw), pairwise_sum(weighted), in_band)
}

#[cfg(test)]
pub(crate) fn power_sums(
    row: &[f32],
    f: &[f64],
    bands: &[ops::Range<usize>; TIMBRE_BANDS],
) -> (f32, f64, [f32; TIMBRE_BANDS]) {
    let mut pw = Vec::with_capacity(row.len());
    let mut weighted = Vec::with_capacity(row.len());
    power_sums_with_scratch(row, f, bands, &mut pw, &mut weighted)
}

/// The frequency (Hz) of middle C, C4 of ISO 16: the octave `dominant_octave` splits at.
pub(crate) fn middle_c_hz() -> f64 {
    440.0 * 2.0_f64.powf(-9.0 / 12.0)
}

/// `dominant_pitch` and `dominant_octave` of a coarse frame, from the sums `chroma_timbre`
/// already has: no pitch where the frame's loudness, or its loudness inside `chroma_range`, is
/// under `pitch_silence_db`, or where that range holds under `pitch_inband_min_share` of its
/// power (the edge of a loud DC offset leaks a little into every bin and has no pitch).
pub(crate) struct PitchStage {
    /// The bins of `chroma_range`, a run of bins.
    in_band: ops::Range<usize>,
    /// The pitch class of every bin and its frequency, to find the strongest bin of a class.
    pitch_class: Vec<Option<usize>>,
    f: Vec<f64>,
    middle_c: f64,
    silence_db: f64,
    min_share: f64,
    loud_floor: f32,
}

impl PitchStage {
    pub(crate) fn new(pitch_class: &[Option<usize>], f: &[f64], params: &Params) -> PitchStage {
        let first = pitch_class.iter().position(Option::is_some);
        let last = pitch_class.iter().rposition(Option::is_some);
        PitchStage {
            in_band: first.zip(last).map_or(0..0, |(a, b)| a..b + 1),
            pitch_class: pitch_class.to_vec(),
            f: f.to_vec(),
            middle_c: middle_c_hz(),
            silence_db: params.pitch_silence_db,
            min_share: params.pitch_inband_min_share,
            loud_floor: params.loud_floor,
        }
    }

    /// The dominant pitch class and octave of a frame with the powers `pw` per bin, `total`
    /// in all and the normalised `chroma`; `flat` says the song's own samples under the frame
    /// are all one value (a constant has no pitch, however long, and the frames at its edges
    /// leak into every bin).
    pub(crate) fn frame(&self, pw: &[f32], total: f32, chroma: &[f64; 12], flat: bool) -> (u8, u8) {
        let in_band = pairwise_sum(&pw[self.in_band.clone()]);
        let db = |power: f32| f64::from(10.0 * (power + self.loud_floor).log10());
        let silent = flat
            || db(total) < self.silence_db
            || db(in_band) < self.silence_db
            || f64::from(in_band) / (f64::from(total) + EPS) < self.min_share;
        if silent {
            return (NO_PITCH, NO_PITCH);
        }
        let mut pitch = 0;
        for (k, &c) in chroma.iter().enumerate() {
            if c > chroma[pitch] {
                pitch = k;
            }
        }
        let mut strongest: Option<usize> = None;
        for b in self.in_band.clone() {
            if self.pitch_class[b] == Some(pitch) && strongest.is_none_or(|s| pw[b] > pw[s]) {
                strongest = Some(b);
            }
        }
        let octave = strongest.is_some_and(|b| self.f[b] >= self.middle_c);
        (pitch as u8, u8::from(octave))
    }
}

/// The 6 and the 12 bands of `band6` and `band12`: sums of 4 and of 2 of the 24 timbre bands.
pub(crate) fn merged_bands(bands: &[f32; TIMBRE_BANDS]) -> ([f32; 6], [f32; 12]) {
    (
        array::from_fn(|i| bands[4 * i..4 * i + 4].iter().sum()),
        array::from_fn(|i| bands[2 * i] + bands[2 * i + 1]),
    )
}

/// The curves `chroma_timbre` makes per coarse frame.
pub struct ChromaTimbre {
    pub chroma: Vec<[f64; 12]>,
    pub timbre: Vec<[f64; TIMBRE_COEFFS]>,
    pub loud: Vec<f64>,
    pub cent: Vec<f64>,
    pub dominant_pitch: Vec<u8>,
    pub dominant_octave: Vec<u8>,
    pub band6: Vec<[f32; 6]>,
    pub band12: Vec<[f32; 12]>,
}

/// `chroma_timbre(C)`, a coarse frame at a time: the 12 chroma (each bin from 80 Hz to 5 kHz
/// votes for its pitch class), 12 timbre coefficients (log energy in 24 log-spaced bands, then
/// a DCT), the loudness (dB) and the centroid (Hz).
struct ChromaTimbreStage {
    f: Vec<f64>,
    /// The pitch class of the bins that vote, MIDI number mod 12.
    pitch_class: Vec<Option<usize>>,
    bands: [ops::Range<usize>; TIMBRE_BANDS],
    dct: [[f64; TIMBRE_BANDS]; TIMBRE_COEFFS],
    chroma_compression: f32,
    timbre_floor: f32,
    loud_floor: f32,
    pw_scratch: Vec<f32>,
    weighted_scratch: Vec<f64>,
    pitch: PitchStage,
    out: ChromaTimbre,
}

impl ChromaTimbreStage {
    fn new(params: &Params) -> ChromaTimbreStage {
        let f: Vec<f64> = (0..CN / 2 + 1)
            .map(|i| (i * SR) as f64 / CN as f64)
            .collect();
        let pitch_class: Vec<Option<usize>> = f
            .iter()
            .map(|&hz| {
                (params.chroma_range.0..=params.chroma_range.1)
                    .contains(&hz)
                    .then(|| {
                        (round_half_even(12.0 * (hz / 440.0).log2() + 69.0) as i64).rem_euclid(12)
                            as usize
                    })
            })
            .collect();
        let edges = geomspace(
            params.timbre_range.0,
            params.timbre_range.1,
            TIMBRE_BANDS + 1,
        );
        let band_of: Vec<Option<usize>> = f
            .iter()
            .map(|&hz| (0..TIMBRE_BANDS).find(|&k| hz >= edges[k] && hz < edges[k + 1]))
            .collect();
        let dct: [[f64; TIMBRE_BANDS]; TIMBRE_COEFFS] = array::from_fn(|j| {
            let jj = (j + 1) as f64;
            array::from_fn(|k| (PI / 24.0 * (k as f64 + 0.5) * jj).cos())
        });
        let bins = f.len();
        let pitch = PitchStage::new(&pitch_class, &f, params);
        ChromaTimbreStage {
            f,
            pitch_class,
            bands: band_ranges(&band_of),
            dct,
            chroma_compression: params.chroma_compression,
            timbre_floor: params.timbre_floor,
            loud_floor: params.loud_floor,
            pw_scratch: Vec::with_capacity(bins),
            weighted_scratch: Vec::with_capacity(bins),
            pitch,
            out: ChromaTimbre {
                chroma: Vec::new(),
                timbre: Vec::new(),
                loud: Vec::new(),
                cent: Vec::new(),
                dominant_pitch: Vec::new(),
                dominant_octave: Vec::new(),
                band6: Vec::new(),
                band12: Vec::new(),
            },
        }
    }

    /// Takes the next coarse frame's spectrum.
    fn push(&mut self, row: &[f32], flat: bool) {
        let mut chroma = [0.0f64; 12];
        for (b, &v) in row.iter().enumerate() {
            if let Some(pc) = self.pitch_class[b] {
                chroma[pc] += f64::from((self.chroma_compression * (v * v)).ln_1p());
            }
        }
        let (total, weighted, bands) = power_sums_with_scratch(
            row,
            &self.f,
            &self.bands,
            &mut self.pw_scratch,
            &mut self.weighted_scratch,
        );
        let chroma = chroma.map(|v| v as f32);
        let norm = chroma
            .iter()
            .map(|&v| f64::from(v) * f64::from(v))
            .sum::<f64>()
            .sqrt();
        let norm = (norm as f32 + EPS32) as f64;
        let chroma = chroma.map(|v| (v / norm as f32) as f64);
        let (pitch, octave) = self.pitch.frame(&self.pw_scratch, total, &chroma, flat);
        self.out.dominant_pitch.push(pitch);
        self.out.dominant_octave.push(octave);
        let (band6, band12) = merged_bands(&bands);
        self.out.band6.push(band6);
        self.out.band12.push(band12);
        self.out.chroma.push(chroma);
        let log_bands = bands.map(|v| (v + self.timbre_floor).ln());
        self.out.timbre.push(array::from_fn(|j| {
            log_bands
                .iter()
                .zip(&self.dct[j])
                .map(|(&l, w)| f64::from(l) * w)
                .sum()
        }));
        self.out
            .loud
            .push(f64::from(10.0 * (total + self.loud_floor).log10()));
        self.out.cent.push(weighted / f64::from(total + EPS32));
    }
}

/// `front(x)` of the Python, made as the samples come: `push` them (any number at a time),
/// then `finish`.
pub struct FrontBuilder {
    fine: Stft,
    coarse: Stft,
    hpss: Hpss,
    timbre: ChromaTimbreStage,
    k_power: crate::loudness::KPower,
    samples: usize,
    /// The coarse spectrum's rows, kept as they come when asked for (`with_coarse_rows`): the
    /// rows of the builder's own coarse `Stft`, one `CN / 2 + 1` magnitudes per frame, the last
    /// ones over the zeros past the end. `None` on the normal path, which keeps none.
    coarse_rows: Option<Vec<Vec<f32>>>,
    /// The diagnostics' candidate onset curves, made beside the front end; `None` on the normal
    /// path, which then runs nothing of them.
    candidates: Option<crate::onset_diag::CandidateStage>,
}

impl Default for FrontBuilder {
    fn default() -> Self {
        Self::with_block(BLOCK)
    }
}

impl FrontBuilder {
    pub fn new() -> FrontBuilder {
        FrontBuilder::default()
    }

    /// A builder that makes `block` frames of the fine spectra at a time (at least 1), which
    /// changes the memory it uses and nothing it returns.
    pub fn with_block(block: usize) -> FrontBuilder {
        FrontBuilder::with_params(block, &Params::default())
    }

    /// A test-only builder with `push` in place of `PUSH` as well as `block` in place of `BLOCK`:
    /// the two sizes `PUSH` and `BLOCK` are structural (G1), which `block_and_push_change_nothing_bit_for_bit` shows.
    #[cfg(test)]
    fn with_sizes(block: usize, push: usize, params: &Params) -> FrontBuilder {
        let mut b = FrontBuilder::with_params(block, params);
        b.fine.push_step = push.max(1);
        b.coarse.push_step = push.max(1);
        b
    }

    /// A builder that works as `with_block` does, with `params` in place of the defaults.
    pub fn with_params(block: usize, params: &Params) -> FrontBuilder {
        #[cfg(feature = "count-construction")]
        crate::construction::front();
        FrontBuilder {
            fine: Stft::new(N, HOP),
            coarse: Stft::new(CN, CHOP),
            hpss: Hpss::new(block.max(1), params),
            timbre: ChromaTimbreStage::new(params),
            k_power: crate::loudness::KPower::new(),
            samples: 0,
            coarse_rows: None,
            candidates: None,
        }
    }

    /// The builder also keeps the rows of its coarse spectrum (`finish_with_coarse` gives them),
    /// which `compat_v1` needs and would otherwise make with a second STFT of the same samples.
    /// The `Front` it makes is the same one.
    pub fn with_coarse_rows(mut self) -> FrontBuilder {
        self.coarse_rows = Some(Vec::new());
        self
    }

    /// A builder that works as `with_params` does and also makes the candidate onset curves of
    /// `onset_diag` from each fine frame's spectrum as it comes (`finish_with_candidates` gives
    /// them). The `Front` it makes is the same one.
    pub fn with_candidates(block: usize, params: &Params) -> FrontBuilder {
        let mut b = FrontBuilder::with_params(block, params);
        b.candidates = Some(crate::onset_diag::CandidateStage::new(
            N,
            HOP,
            SR,
            N as f64 / 4.0,
        ));
        b.hpss.harmonic_superflux = Some(crate::onset_diag::SuperfluxStage::new(N, HOP, SR));
        b
    }

    /// The next samples of the song: mono, 22050 Hz.
    pub fn push(&mut self, x: &[f32]) {
        self.push_with(x, &mut |_| {});
    }

    /// `push`, and each row of the coarse spectrum the samples complete is also handed to
    /// `coarse_row` (in frame order, the slice `with_coarse_rows` would copy). Nothing is kept
    /// here for them: a caller that folds the rows as they come never holds the whole spectrum.
    pub fn push_with<F: FnMut(&[f32])>(&mut self, x: &[f32], coarse_row: &mut F) {
        self.samples += x.len();
        match &mut self.candidates {
            None => self.fine.push(x, &mut |row| self.hpss.push(row)),
            Some(c) => self.fine.push_complex(x, &mut |row, spectrum| {
                self.hpss.push(row);
                c.push(spectrum);
            }),
        }
        self.coarse.push_flat(x, &mut |row, _, flat| {
            self.timbre.push(row, flat);
            if let Some(rows) = &mut self.coarse_rows {
                rows.push(row.to_vec());
            }
            coarse_row(row);
        });
        self.k_power.push(x);
    }

    /// The song is over: its `Front`.
    pub fn finish(self) -> Front {
        self.finish_with_candidates().0
    }

    /// The song is over: its `Front` and the rows of its coarse spectrum (none for a builder that
    /// was not made `with_coarse_rows`).
    pub fn finish_with_coarse(self) -> (Front, Vec<Vec<f32>>) {
        let (front, _, rows) = self.finish_all(&mut |_| {});
        (front, rows.unwrap_or_default())
    }

    /// The song is over: its `Front`, with the last coarse rows (over the zeros past the end)
    /// handed to `coarse_row` as `push_with` hands the others.
    pub fn finish_with<F: FnMut(&[f32])>(self, coarse_row: &mut F) -> Front {
        self.finish_all(coarse_row).0
    }

    /// The song is over: its `Front` and, for a builder made by `with_candidates`, the candidate
    /// curves.
    pub fn finish_with_candidates(self) -> (Front, Option<crate::onset_diag::CandidateCurves>) {
        let (front, curves, _) = self.finish_all(&mut |_| {});
        (front, curves)
    }

    #[allow(clippy::type_complexity)]
    fn finish_all<F: FnMut(&[f32])>(
        mut self,
        coarse_row: &mut F,
    ) -> (
        Front,
        Option<crate::onset_diag::CandidateCurves>,
        Option<Vec<Vec<f32>>>,
    ) {
        match &mut self.candidates {
            None => self.fine.finish(&mut |row| self.hpss.push(row)),
            Some(c) => self.fine.finish_complex(&mut |row, spectrum| {
                self.hpss.push(row);
                c.push(spectrum);
            }),
        }
        self.coarse.finish_flat(&mut |row, _, flat| {
            self.timbre.push(row, flat);
            if let Some(rows) = &mut self.coarse_rows {
                rows.push(row.to_vec());
            }
            coarse_row(row);
        });
        self.hpss.run(true);
        let mut curves = self
            .candidates
            .map(crate::onset_diag::CandidateStage::finish);
        if let (Some(curves), Some(stage)) = (&mut curves, self.hpss.harmonic_superflux.take()) {
            curves.superflux_harmonic = stage.finish();
        }
        let (h, c) = (self.hpss, self.timbre.out);
        let k_power = self.k_power.finish(c.loud.len());
        let front = Front {
            samples: self.samples,
            raw_low: h.raw_low.out,
            raw_mid: h.raw_mid.out,
            raw_high: h.raw_high.out,
            raw_harmonic: h.raw_harmonic.out,
            band_low: h.band_low.out,
            band_mid: h.band_mid.out,
            band_high: h.band_high.out,
            flux: h.flux,
            chroma: c.chroma,
            timbre: c.timbre,
            loud: c.loud,
            cent: c.cent,
            k_power,
            energy_p: h.e.p,
            energy_h: h.e.h,
            share_low: h.e.low,
            share_mid: h.e.mid,
            share_high: h.e.high,
            h_low: h.e.h_low,
            h_mid: h.e.h_mid,
            h_high: h.e.h_high,
            dominant_pitch: c.dominant_pitch,
            dominant_octave: c.dominant_octave,
            band6: c.band6,
            band12: c.band12,
        };
        (front, curves, self.coarse_rows)
    }
}

/// `front(x)` of the Python.
pub fn front(x: &[f32]) -> Front {
    front_with(x, &Params::default())
}

/// `front(x)` with `params` in place of the defaults.
pub fn front_with(x: &[f32], params: &Params) -> Front {
    let mut builder = FrontBuilder::with_params(BLOCK, params);
    builder.push(x);
    builder.finish()
}

/// Curves for tempo and meter, with the onsets scaled over the whole song.
pub struct MeterInput {
    /// Length of the audio in samples.
    pub(crate) samples: usize,
    /// Full-spectrum onset strength at fine frame rate.
    pub(crate) odf: Vec<f64>,
    /// Low-frequency percussive onsets.
    pub(crate) kick: Vec<f64>,
    /// Mid-frequency percussive onsets.
    pub(crate) snare: Vec<f64>,
    /// High-frequency percussive onsets.
    pub(crate) hat: Vec<f64>,
    /// Spectral flux at fine frame rate.
    pub(crate) flux: Vec<f64>,
    /// Normalized pitch-class strengths at coarse frame rate.
    pub(crate) chroma: Vec<[f64; 12]>,
    /// Coarse frame loudness in dB.
    pub(crate) loud: Vec<f64>,
}

impl MeterInput {
    /// Number of mono samples supplied to the builder.
    pub fn samples(&self) -> usize {
        self.samples
    }
}

/// Streaming front end for the meter tree. It wraps a whole [`FrontBuilder`] (the default
/// `Params`), so its curves are those of [`front`] and the onsets are scaled as `back` does.
pub struct MeterBuilder(FrontBuilder);

impl MeterBuilder {
    /// Process `block` fine frames at a time, as in [`FrontBuilder::with_block`].
    pub fn with_block(block: usize) -> Self {
        Self(FrontBuilder::with_block(block))
    }

    /// Append mono samples at 22050 Hz.
    pub fn push(&mut self, x: &[f32]) {
        self.0.push(x);
    }

    /// Finish the spectra and scale the onsets over the whole song.
    pub fn finish(self) -> MeterInput {
        let (f, p) = (self.0.finish(), Params::default());
        let odf = crate::back::onset_strength_with(&f, f.flux.len(), &p);
        let [kick, snare, hat] =
            [&f.raw_low, &f.raw_mid, &f.raw_high].map(|raw| crate::back::stream_odf(raw, &p));
        MeterInput {
            samples: f.samples,
            odf,
            kick,
            snare,
            hat,
            flux: f.flux,
            chroma: f.chroma,
            loud: f.loud,
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::front_whole::front_whole;
    use std::f64::consts::TAU;

    /// A noisy signal with a few kinds of events, `seconds` long: a deterministic LCG for the
    /// noise, a tone that comes and goes and clicks, so every curve has something in it.
    fn signal(seconds: f64) -> Vec<f32> {
        let n = (seconds * SR as f64) as usize;
        let mut state = 12345u32;
        (0..n)
            .map(|i| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (state >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
                let t = i as f64 / SR as f64;
                let tone = (TAU * 440.0 * t).sin() * (t * 3.0).sin().abs();
                let click = if i % 5000 < 40 { 0.8 } else { 0.0 };
                (0.2 * tone) as f32 + 0.05 * noise + click
            })
            .collect()
    }

    fn assert_same(a: &Front, b: &Front) {
        assert_eq!(a.samples, b.samples);
        fn curves(f: &Front) -> Vec<&Vec<f64>> {
            vec![
                &f.raw_low,
                &f.raw_mid,
                &f.raw_high,
                &f.raw_harmonic,
                &f.band_low,
                &f.band_mid,
                &f.band_high,
                &f.flux,
                &f.loud,
                &f.cent,
                &f.k_power,
                &f.energy_p,
                &f.energy_h,
                &f.share_low,
                &f.share_mid,
                &f.share_high,
                &f.h_low,
                &f.h_mid,
                &f.h_high,
            ]
        }
        for (i, (x, y)) in curves(a).into_iter().zip(curves(b)).enumerate() {
            assert_eq!(x, y, "curve {i}");
        }
        assert_eq!(a.chroma, b.chroma);
        assert_eq!(a.timbre, b.timbre);
        assert_eq!(a.dominant_pitch, b.dominant_pitch);
        assert_eq!(a.dominant_octave, b.dominant_octave);
        // The f32 bands, bit for bit.
        let bits =
            |v: &[[f32; 6]]| -> Vec<u32> { v.iter().flatten().map(|x| x.to_bits()).collect() };
        assert_eq!(bits(&a.band6), bits(&b.band6));
        let bits =
            |v: &[[f32; 12]]| -> Vec<u32> { v.iter().flatten().map(|x| x.to_bits()).collect() };
        assert_eq!(bits(&a.band12), bits(&b.band12));
    }

    fn tone(hz: f64, amp: f64, seconds: f64) -> Vec<f32> {
        (0..(seconds * SR as f64) as usize)
            .map(|i| (amp * (TAU * hz * i as f64 / SR as f64).sin()) as f32)
            .collect()
    }

    #[test]
    fn a_tone_has_its_pitch_class_and_octave() {
        // A4 and C3: the frames inside the song (the first and last are half over zeros, but a
        // tone has its pitch there too).
        let a4 = front_with(&tone(440.0, 0.3, 2.0), &Params::default());
        assert_eq!(a4.dominant_pitch.len(), a4.loud.len());
        assert!(a4.dominant_pitch.iter().all(|&p| p == 9));
        assert!(a4.dominant_octave.iter().all(|&o| o == 1));
        let c3 = front_with(&tone(130.8128, 0.3, 2.0), &Params::default());
        assert!(
            c3.dominant_pitch[2..c3.dominant_pitch.len() - 2]
                .iter()
                .all(|&p| p == 0)
        );
        assert!(
            c3.dominant_octave[2..c3.dominant_octave.len() - 2]
                .iter()
                .all(|&o| o == 0)
        );
    }

    #[test]
    fn silence_dc_and_out_of_band_tones_have_no_pitch_to_the_last_frame() {
        let none = |f: &Front| {
            assert!(!f.dominant_pitch.is_empty());
            assert!(
                f.dominant_pitch.iter().all(|&p| p == NO_PITCH),
                "{:?}",
                f.dominant_pitch
            );
            assert!(f.dominant_octave.iter().all(|&o| o == NO_PITCH));
        };
        let p = Params::default();
        none(&front_with(&vec![0.0; 3 * SR], &p));
        // A loud DC offset: the first and last frames are half over zeros, so their edge leaks
        // into every bin; the interior frames have nothing but bin 0.
        none(&front_with(&vec![0.5; 3 * SR], &p));
        none(&front_with(&vec![-0.9; SR], &p));
        // A constant too short to hold a whole frame: its one frame is all edge, and the
        // spectrum of a windowed step looks pitched; the samples under it are one value.
        for len in [1, 100, 3000] {
            none(&front_with(&vec![0.5; len], &p));
            none(&crate::front_whole::front_whole(&vec![0.5; len]));
        }
        none(&front_with(&tone(10.0, 0.8, 3.0), &p));
        none(&front_with(&tone(9000.0, 0.8, 3.0), &p));
        // Nothing at all: no frame, no value.
        let empty = front_with(&[], &p);
        assert!(
            empty.dominant_pitch.len() <= 1
                && empty.dominant_octave.len() == empty.dominant_pitch.len()
        );
        // A quiet tone under the floor (-80 dB) has no pitch; at -40 dB it has.
        none(&front_with(&tone(440.0, 1e-4, 2.0), &p));
        let quiet = front_with(&tone(440.0, 0.01, 2.0), &p);
        assert!(quiet.dominant_pitch.iter().all(|&q| q == 9));
    }

    #[test]
    fn the_merged_bands_are_sums_of_the_timbre_bands() {
        let f = front_with(&signal(2.0), &Params::default());
        assert_eq!(f.band6.len(), f.loud.len());
        assert_eq!(f.band12.len(), f.loud.len());
        for (b6, b12) in f.band6.iter().zip(&f.band12) {
            let (s6, s12) = (
                b6.iter().map(|&v| f64::from(v)).sum::<f64>(),
                b12.iter().map(|&v| f64::from(v)).sum::<f64>(),
            );
            assert!((s6 - s12).abs() <= 1e-5 * s6.max(1e-12), "{s6} {s12}");
            for i in 0..6 {
                let pair = f64::from(b12[2 * i]) + f64::from(b12[2 * i + 1]);
                assert!((f64::from(b6[i]) - pair).abs() <= 1e-5 * pair.max(1e-12));
            }
        }
    }

    #[test]
    fn meter_curves_match_the_full_chart() {
        let x = signal(3.0);
        let chart = front(&x);
        let mut b = MeterBuilder::with_block(64);
        x.chunks(4099).for_each(|part| b.push(part));
        let meter = b.finish();
        let n = chart.flux.len();
        let drums = crate::back::odf_streams(&chart, n, &Params::default());
        assert_eq!(meter.samples, chart.samples);
        assert_eq!(
            meter.odf,
            crate::back::onset_strength_with(&chart, n, &Params::default())
        );
        assert_eq!(meter.kick, drums.low);
        assert_eq!(meter.snare, drums.mid);
        assert_eq!(meter.hat, drums.high);
        assert_eq!(meter.flux, chart.flux);
        assert_eq!(meter.chroma, chart.chroma);
        assert_eq!(meter.loud, chart.loud);
    }

    #[test]
    fn blocks_give_the_whole_array_front_end_exactly() {
        let x = signal(3.0);
        let whole = front_whole(&x);
        // Blocks shorter than the margins, around them, and longer than the song. The Python's
        // numbers are the `v1_frozen` ones, not the defaults, which may move.
        let v1 = Params::v1_frozen();
        for block in [1, 3, 7, 8, 9, 16, 17, 100, 256, 5000] {
            let mut b = FrontBuilder::with_params(block, &v1);
            // Odd slices, so the STFT's buffer is cut everywhere.
            x.chunks(4099).for_each(|part| b.push(part));
            assert_same(&b.finish(), &whole);
        }
    }

    /// The four front-end knobs, on values other than the Python's: the stream is the whole-array
    /// front end bit for bit for every block size.
    #[test]
    fn blocks_give_the_whole_array_front_end_exactly_on_other_knob_values() {
        use crate::front_whole::{FrontKnobs, front_whole_with};
        let x = signal(3.0);
        type Set = fn(&mut Params);
        let candidates: [(&str, Set); 5] = [
            ("compression", |p| p.compression = 500.0),
            ("raw_mid", |p| p.raw_mid.lag = 3),
            ("raw_harmonic", |p| p.raw_harmonic.lag = 3),
            ("chroma_compression", |p| p.chroma_compression = 200.0),
            ("all four", |p| {
                p.compression = 707.0;
                p.raw_mid.lag = 1;
                p.raw_harmonic.lag = 5;
                p.chroma_compression = 50.0;
            }),
        ];
        let base = Params::v1_frozen();
        for (name, set) in &candidates {
            let mut params = base.clone();
            set(&mut params);
            assert_ne!(
                FrontKnobs::of(&params),
                FrontKnobs::of(&base),
                "{name} moves a knob"
            );
            let whole = front_whole_with(&x, &FrontKnobs::of(&params));
            for block in [7, 17, 5000] {
                let mut b = FrontBuilder::with_params(block, &params);
                x.chunks(4099).for_each(|part| b.push(part));
                assert_same(&b.finish(), &whole);
            }
            // The candidate really changes the front end: a knob that moved nothing would pass.
            let moved = front_whole_with(&x, &FrontKnobs::of(&base));
            let same = |a: &Front, b: &Front| {
                a.raw_mid == b.raw_mid
                    && a.raw_harmonic == b.raw_harmonic
                    && a.raw_low == b.raw_low
                    && a.flux == b.flux
                    && a.chroma == b.chroma
            };
            assert!(!same(&whole, &moved), "{name} changes the front end");
        }
    }

    /// Every output of a front end as raw bits, field by field (`f64` and `f32` through
    /// `to_bits`, so `-0.0` and a NaN's payload count), and the rows of the coarse spectrum.
    fn all_bits(f: &Front, coarse: &[Vec<f32>]) -> Vec<(&'static str, Vec<u64>)> {
        let f64s = |v: &[f64]| -> Vec<u64> { v.iter().map(|x| x.to_bits()).collect() };
        let mut out = vec![("samples", vec![f.samples as u64])];
        for (name, v) in [
            ("raw_low", &f.raw_low),
            ("raw_mid", &f.raw_mid),
            ("raw_high", &f.raw_high),
            ("raw_harmonic", &f.raw_harmonic),
            ("band_low", &f.band_low),
            ("band_mid", &f.band_mid),
            ("band_high", &f.band_high),
            ("flux", &f.flux),
            ("loud", &f.loud),
            ("cent", &f.cent),
            ("k_power", &f.k_power),
            ("energy_p", &f.energy_p),
            ("energy_h", &f.energy_h),
            ("share_low", &f.share_low),
            ("share_mid", &f.share_mid),
            ("share_high", &f.share_high),
            ("h_low", &f.h_low),
            ("h_mid", &f.h_mid),
            ("h_high", &f.h_high),
        ] {
            out.push((name, f64s(v)));
        }
        out.push((
            "chroma",
            f.chroma.iter().flatten().map(|x| x.to_bits()).collect(),
        ));
        out.push((
            "timbre",
            f.timbre.iter().flatten().map(|x| x.to_bits()).collect(),
        ));
        out.push((
            "dominant_pitch",
            f.dominant_pitch.iter().map(|&x| u64::from(x)).collect(),
        ));
        out.push((
            "dominant_octave",
            f.dominant_octave.iter().map(|&x| u64::from(x)).collect(),
        ));
        out.push((
            "band6",
            f.band6
                .iter()
                .flatten()
                .map(|x| u64::from(x.to_bits()))
                .collect(),
        ));
        out.push((
            "band12",
            f.band12
                .iter()
                .flatten()
                .map(|x| u64::from(x.to_bits()))
                .collect(),
        ));
        out.push((
            "coarse_rows",
            coarse
                .iter()
                .flatten()
                .map(|x| u64::from(x.to_bits()))
                .collect(),
        ));
        out
    }

    /// `BLOCK` and `PUSH` are structural (G1): the front end of a song, in every output field and
    /// in the rows of its coarse spectrum, is bit for bit the same for the production sizes and
    /// for other sizes of each, over a long song (several blocks), a short one, a flat one
    /// (silence), and songs cut into odd slices.
    #[test]
    fn block_and_push_change_nothing_bit_for_bit() {
        let params = Params::default();
        let long = signal(5.6);
        let flat = vec![0.0f32; 3 * SR];
        for (name, x) in [
            ("long", &long[..]),
            ("short", &long[..CN + 700]),
            ("flat", &flat[..]),
            ("empty", &long[..0]),
        ] {
            let run = |block: usize, push: usize, slice: usize| {
                let mut b = FrontBuilder::with_sizes(block, push, &params).with_coarse_rows();
                x.chunks(slice).for_each(|p| b.push(p));
                let (front, rows) = b.finish_with_coarse();
                all_bits(&front, &rows)
            };
            // The production sizes (the slice is the caller's, whatever it is).
            let want = run(BLOCK, PUSH, 100_000);
            for (block, push) in [
                (1, PUSH),
                (17, PUSH),
                (1000, PUSH),
                (BLOCK, 1),
                (BLOCK, 777),
                (BLOCK, 100_000),
                (17, 777),
                (1000, 100_000),
            ] {
                for slice in [4099, 100_000] {
                    let got = run(block, push, slice);
                    for ((field, a), (_, b)) in want.iter().zip(&got) {
                        assert_eq!(
                            a, b,
                            "{name}: {field} differs for BLOCK {block}, PUSH {push}, slices of {slice}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_song_shorter_than_a_block_or_a_median_is_exact_too() {
        // 0 samples, one frame, a few frames (fewer than the median's 17) and a frame or two
        // past a block.
        for len in [0, 1, 100, 512, 1500, 3000, 6000, SR / 4] {
            let x = signal(1.0)[..len].to_vec();
            let whole = front_whole(&x);
            for block in [1, 4, 256] {
                let mut b = FrontBuilder::with_params(block, &Params::v1_frozen());
                b.push(&x);
                assert_same(&b.finish(), &whole);
            }
        }
    }

    #[test]
    fn the_harmonic_superflux_is_the_whole_array_one_for_any_block_and_push_size() {
        use crate::front_whole::harmonic_magnitudes;
        use crate::onset_diag::SuperfluxStage;
        let x = signal(3.0);
        let h = harmonic_magnitudes(&x);
        let mut stage = SuperfluxStage::new(N, HOP, SR);
        for t in 0..h.frames {
            let row: Vec<f64> = h
                .row(t)
                .iter()
                .map(|&v| f64::from(v) * (N / 4) as f64)
                .collect();
            stage.push(&row);
        }
        let want = stage.finish();
        assert!(want.iter().any(|&v| v > 0.0));
        let params = Params::default();
        for block in [1, 7, 17, 256, 5000] {
            for chunk in [137, 4099] {
                let mut b = FrontBuilder::with_candidates(block, &params);
                x.chunks(chunk).for_each(|p| b.push(p));
                let (_, curves) = b.finish_with_candidates();
                let got = curves.expect("made with candidates").superflux_harmonic;
                assert_eq!(got, want, "block {block}, chunk {chunk}");
            }
        }
        // The normal builder runs none of it, and makes the same front.
        let mut plain = FrontBuilder::with_block(256);
        plain.push(&x);
        assert!(plain.finish_with_candidates().1.is_none());
    }

    #[test]
    fn compat_coarse_rows_equal_the_own_stft() {
        // The rows the builder keeps are the ones a second `Stft(CN, CHOP)` over the same samples
        // makes, bit for bit: the last frames over the zeros past the end too. Songs of no sample,
        // of less than a frame and of whole and part frames, pushed in chunks of all sizes.
        let params = Params::default();
        let long = signal(2.5);
        for len in [
            0usize,
            1,
            100,
            CN / 2 - 1,
            CN / 2,
            CN,
            CHOP,
            CHOP + 1,
            12_345,
            long.len(),
        ] {
            let x = &long[..len];
            let mut own: Vec<Vec<f32>> = vec![];
            let mut stft = Stft::new(CN, CHOP);
            stft.push(x, &mut |row| own.push(row.to_vec()));
            stft.finish(&mut |row| own.push(row.to_vec()));
            for chunk in [1usize, 137, 4099, PUSH, PUSH + 1, 100_000] {
                let mut b = FrontBuilder::with_params(BLOCK, &params).with_coarse_rows();
                x.chunks(chunk).for_each(|p| b.push(p));
                let (front, rows) = b.finish_with_coarse();
                assert_eq!(rows.len(), own.len(), "length {len}, chunk {chunk}");
                for (i, (a, b)) in rows.iter().zip(&own).enumerate() {
                    let bits = |r: &[f32]| r.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
                    assert_eq!(bits(a), bits(b), "length {len}, chunk {chunk}, row {i}");
                }
                // Keeping the rows changes nothing in the front.
                let mut plain = FrontBuilder::with_params(BLOCK, &params);
                x.chunks(chunk).for_each(|p| plain.push(p));
                assert_same(&front, &plain.finish());
            }
        }
        // A builder not asked to keep them keeps none.
        let mut b = FrontBuilder::with_params(BLOCK, &params);
        b.push(&long[..5000]);
        assert!(b.finish_with_coarse().1.is_empty());
    }

    #[test]
    fn the_two_medians_have_their_own_sizes() {
        let x = signal(3.0);
        let base = front_with(&x, &Params::default());
        // The default is 17 for both, as the one size was.
        assert_eq!(Params::default().median_size, Params::default().median_bins);
        let bins = Params {
            median_bins: 9,
            ..Params::default()
        };
        let time = Params {
            median_size: 9,
            ..Params::default()
        };
        let (b, t) = (front_with(&x, &bins), front_with(&x, &time));
        // Each size moves the front, and not as the other does.
        assert_ne!(b.raw_mid, base.raw_mid);
        assert_ne!(t.raw_mid, base.raw_mid);
        assert_ne!(b.raw_mid, t.raw_mid);
        // Both at 9 is neither of them alone; both back at 17 is the default again.
        let both = Params {
            median_size: 9,
            ..bins.clone()
        };
        assert_ne!(front_with(&x, &both).raw_mid, b.raw_mid);
        assert_eq!(front_with(&x, &Params::default()).raw_mid, base.raw_mid);
    }

    /// The numbers the Semantic Tone features are made from (`C (contract: compat_v1)`): the
    /// shared front end reads them, `tests/compat_v1_parity.rs` pins the features they make, and
    /// this pins the numbers themselves, so that a change is seen at once.
    #[test]
    fn the_contract_constants_of_the_front_are_the_ones_of_the_frozen_features() {
        assert_eq!(HOP, 220);
        assert_eq!(CN, 4096);
        assert_eq!(CHOP, 1102);
        assert_eq!(TIMBRE_BANDS, 24);
        assert_eq!(TIMBRE_COEFFS, 12);
        assert_eq!(EPS, 1e-9);
        assert_eq!(EPS32, 1e-9_f32);
    }

    /// `spectral_flux` compares a frame with the one two frames before: the first two frames are
    /// 0, the third is the positive change from the first.
    #[test]
    fn push_spectral_flux_compares_a_frame_with_the_one_two_before() {
        let mut l = Rows::new(2);
        l.data = vec![1.0, 1.0, 5.0, 5.0, 3.0, 0.0, 9.0, 9.0];
        let (mut out, mut change) = (vec![], vec![]);
        push_spectral_flux(&mut out, &l, 0, 4, &mut change);
        // frame 2 against frame 0: (3-1).max(0) + (0-1).max(0) = 2; frame 3 against 1: 4 + 4.
        assert_eq!(out, vec![0.0, 0.0, 2.0, 8.0]);
    }
}

#[cfg(test)]
mod plan_cache_tests {
    use super::*;

    #[test]
    fn the_plan_cache_keeps_giving_plans_when_it_is_full() {
        // More sizes than the cache holds: the ones past it are planned for the call alone.
        for n in 16..16 + crate::MAX_FFT_PLANS + 8 {
            assert_eq!(cached_stft_plan(n).len(), n);
        }
        for n in 16..16 + crate::MAX_FFT_PLANS + 8 {
            assert_eq!(cached_stft_plan(n).len(), n);
        }
    }
}
