//! A real-time onset tracker, so that scenes can move with the music's drums and loudness: the
//! onsets of three drum-like bands and the loudness of the last second against the song so far.
//!
//! The method is the textbook one (Müller, *Fundamentals of Music Processing*, ch. 6):
//!
//! 1. **Onsets.** A short-time spectrum every 10 ms, log-compressed. The positive change of each
//!    bin from two hops before, against the louder of its neighbours then (SuperFlux, Böck and
//!    Widmer 2013), summed over three bands: kick (30 to 160 Hz), snare and the rest (160 Hz to
//!    4 kHz) and hats (5 to 16 kHz). Each band is divided by its own running average, so a quiet
//!    track and a loud one look alike.
//! 2. **Energy.** The K-weighted power of the last second against the loudness integrated since the song began.
//! 3. **Loudness gate.** The K-weighted momentary loudness (400 ms blocks every 100 ms, EBU Tech
//!    3341) of the song so far in a histogram of 0.1 LU bins (libebur128's), for the absolute gate
//!    of BS.1770-5 (-70 LUFS) and the 10th percentile of what is above the relative gate (`audible`).
//!
//! There is no tempo and no beat clock here. Production takes the beat only from the song's chart
//! ([`crate::chart::trusted_rhythm`]: without a chart the tempo, beat and confidence are 0), so a
//! tempo tracker would compute values that are always thrown away.
//!
//! Everything is driven by the samples pushed, not the wall clock, so it pauses with the music
//! and runs the same in tests.

use std::f32::consts::TAU;
use std::sync::Arc;

use chart_analyzer::loudness::{
    FLOOR_LUFS, KWeighting, LRA_LOW_PERCENTILE, LRA_RELATIVE_GATE_LU, LUFS_OFFSET, MOMENTARY_S,
    SHORT_TERM_S, lufs, silent_power,
};
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};

/// What the tracker knows at the last sample pushed.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rhythm {
    /// Beats per minute, 0 until a tempo is found. The tracker does not set it (0): the scenes' value
    /// is the chart's, put there by [`crate::chart::trusted_rhythm`].
    pub bpm: f64,
    /// Beats since the song started: whole beats counted, the fraction is the phase (0 on the
    /// beat). It only ever grows. Not set by the tracker (0); the chart's, as `bpm`.
    pub beat: f64,
    /// How sure the beat is, 0 to 1. Not set by the tracker (0); the chart's, as `bpm`.
    pub confidence: f64,
    /// Onsets of the three bands, 0 to 1: 1 on a hit as strong as the strongest of the last few
    /// seconds, decaying within about 0.1 s.
    pub kick: f64,
    pub snare: f64,
    pub hat: f64,
    /// Loudness of the last second against the song so far (integrated): about 1, more in a chorus or a
    /// drop, less in a break. 0 in silence.
    pub energy: f64,
    /// How much is heard, 0 to 1: the momentary loudness against the song's 10th percentile above
    /// its gate; the absolute gate alone (1 over it, 0 under) until 3 s are above it.
    pub audible: f64,
}

/// Onset strengths per second: the chart analyzer's frame rate (`chart_analyzer::front::FPS`), so that
/// a lag, a time constant or a window counted in hops is the same length of time here and there.
const HOPS_PER_SECOND: f64 = chart_analyzer::front::FPS;
/// The window of the spectrum, in seconds (rounded up to a power of two in samples).
const WINDOW_SECONDS: f64 = 0.02;
/// SuperFlux compares with the spectrum this many hops before: the analyzer's `raw_low` lag.
const FLUX_LAG: usize = 2;
/// Band edges in Hz.
const BANDS: [(f64, f64); 3] = [(30.0, 160.0), (160.0, 4_000.0), (5_000.0, 16_000.0)];
/// `ln(1 + COMPRESSION * amplitude)`: the analyzer's `compression`.
const COMPRESSION: f32 = 1_000.0;
/// Time constant of a band's running average flux, in seconds.
const FLUX_AVERAGE_SECONDS: f64 = 3.0;

/// Decay of the band onsets handed out, in seconds, and of their peak, which scales them.
const ONSET_DECAY_SECONDS: f64 = 0.06;
const PEAK_DECAY_SECONDS: f64 = 5.0;
/// The least peak, in units of the band's average flux: steady music does not make every
/// small change a full hit.
const MIN_PEAK: f32 = 3.0;
/// The short loudness average is the S time weighting of the chart's gate, one number in both
/// crates (seconds); the long one is the integrated loudness since the song began: the blocks over
/// the relative gate, this many LU under the mean of the blocks over the absolute gate (BS.1770).
const ENERGY_SHORT_SECONDS: f64 = chart_analyzer::loudness::S_WEIGHTING_S;
const INTEGRATED_GATE_LU: f64 = -10.0;
/// The momentary blocks overlap by this share (BS.1770-5): one starts every
/// `(1 - BLOCK_OVERLAP) * MOMENTARY_S` seconds, 100 ms.
const BLOCK_OVERLAP: f64 = 0.75;
/// The histogram of the momentary loudness has this many bins of [`BIN_LU`] LU from -70 LUFS: the
/// one of libebur128 (`ebur128.c`: `histogram_energy_boundaries`, 1000 bins at i / 10 - 70 + 0.691).
const BINS: usize = 1000;
const BIN_LU: f64 = 0.1;

/// The power at the lower edge of each bin of the histogram, made once.
fn bin_energies() -> &'static [f64] {
    static TABLE: std::sync::OnceLock<Vec<f64>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        (0..BINS)
            .map(|i| 10f64.powf((FLOOR_LUFS + i as f64 * BIN_LU - LUFS_OFFSET) / 10.0))
            .collect()
    })
}

/// The momentary loudness of what has been played so far, kept in a histogram: every update is
/// O(1) per block and a read is a walk over the bins.
#[derive(Clone)]
struct LiveLoudness {
    filter: KWeighting,
    /// The mean squares of the hops of the last momentary block, a ring.
    ring: Vec<f64>,
    ring_pos: usize,
    ring_sum: f64,
    filled: usize,
    /// Hops between two blocks.
    step: usize,
    since_block: usize,
    /// The K-weighted squares of the hop so far.
    hop_sum: f64,
    /// The momentary power now, and the blocks above the absolute gate: how many, their power
    /// sum and the histogram of their loudness.
    momentary: f64,
    blocks: u64,
    power_sum: f64,
    histogram: Vec<u32>,
    /// The lowest and the highest bin with a block in it (`BINS` and 0 before the first).
    min_bin: usize,
    max_bin: usize,
    /// The loudness of the relative gate and the 10th percentile above it (LUFS) as of the last block.
    gate: f64,
    p10: f64,
    /// The integrated power since the song began (see [`INTEGRATED_GATE_LU`]); 0 before a block.
    integrated: f64,
    /// The power under which a block is under the absolute gate.
    silent: f64,
}

impl LiveLoudness {
    fn new(sample_rate: u32, hops_per_second: f64) -> Self {
        let block = (MOMENTARY_S * hops_per_second).round().max(1.0) as usize;
        let step = ((1.0 - BLOCK_OVERLAP) * MOMENTARY_S * hops_per_second)
            .round()
            .max(1.0) as usize;
        Self {
            filter: KWeighting::new(f64::from(sample_rate)),
            ring: vec![0.0; block],
            ring_pos: 0,
            ring_sum: 0.0,
            filled: 0,
            step,
            since_block: 0,
            hop_sum: 0.0,
            momentary: 0.0,
            blocks: 0,
            power_sum: 0.0,
            histogram: vec![0; BINS],
            min_bin: BINS,
            max_bin: 0,
            gate: FLOOR_LUFS,
            p10: FLOOR_LUFS,
            integrated: 0.0,
            silent: silent_power(),
        }
    }

    /// Samples of the hop being filled.
    fn push(&mut self, x: &[f32]) {
        self.hop_sum = self.filter.add_squares(x, self.hop_sum);
    }

    /// A hop of `samples` samples is over: its mean square goes into the momentary block, and
    /// the block makes a histogram entry every [`BLOCK_OVERLAP`]-th step. Returns the K-weighted
    /// mean square of the hop.
    fn hop(&mut self, samples: usize) -> f64 {
        let power = self.hop_sum / samples as f64;
        self.hop_sum = 0.0;
        self.ring_sum += power - self.ring[self.ring_pos];
        self.ring[self.ring_pos] = power;
        self.ring_pos = (self.ring_pos + 1) % self.ring.len();
        self.filled = (self.filled + 1).min(self.ring.len());
        // The sum is kept by adding and taking away; it must not drift under 0.
        self.momentary = (self.ring_sum / self.filled as f64).max(0.0);
        self.since_block += 1;
        if self.since_block >= self.step {
            self.since_block = 0;
            self.block();
        }
        power
    }

    fn block(&mut self) {
        if self.momentary < self.silent {
            return;
        }
        let bin = (((lufs(self.momentary) - FLOOR_LUFS) / BIN_LU) as usize).min(BINS - 1);
        self.histogram[bin] += 1;
        self.min_bin = self.min_bin.min(bin);
        self.max_bin = self.max_bin.max(bin);
        self.blocks += 1;
        self.power_sum += self.momentary;
        // The relative gate and the 10th percentile above it.
        let mean = lufs(self.power_sum / self.blocks as f64);
        self.gate = (mean + LRA_RELATIVE_GATE_LU).max(FLOOR_LUFS);
        let from = (((self.gate - FLOOR_LUFS) / BIN_LU) as usize).min(BINS - 1);
        let (lo, hi) = (from.max(self.min_bin), self.max_bin);
        let kept: u64 = self.histogram[lo..=hi.max(lo)]
            .iter()
            .map(|&c| u64::from(c))
            .sum();
        let want = (LRA_LOW_PERCENTILE / 100.0 * kept as f64).ceil().max(1.0) as u64;
        let mut seen = 0;
        self.p10 = FLOOR_LUFS + BINS as f64 * BIN_LU;
        for (i, &c) in self.histogram.iter().enumerate().take(hi + 1).skip(lo) {
            seen += u64::from(c);
            if seen >= want {
                self.p10 = FLOOR_LUFS + (i as f64 + 0.5) * BIN_LU;
                break;
            }
        }
        self.integrated = self.integrate();
    }

    /// The integrated power: the mean of the blocks over the relative gate, each at the energy of its
    /// bin's lower edge; until [`SHORT_TERM_S`] of blocks are
    /// over the absolute gate, the mean of those blocks alone.
    fn integrate(&self) -> f64 {
        let mean = self.power_sum / self.blocks as f64;
        if (self.blocks as f64) * (1.0 - BLOCK_OVERLAP) * MOMENTARY_S < SHORT_TERM_S {
            return mean;
        }
        let relative = lufs(mean) + INTEGRATED_GATE_LU;
        let from = (((relative - FLOOR_LUFS) / BIN_LU) as usize).min(BINS - 1);
        let (mut sum, mut n) = (0.0, 0u64);
        let energies = bin_energies();
        let lo = from.max(self.min_bin);
        for (&c, &energy) in self
            .histogram
            .iter()
            .zip(energies)
            .take(self.max_bin + 1)
            .skip(lo)
        {
            if c > 0 {
                sum += f64::from(c) * energy;
                n += u64::from(c);
            }
        }
        if n > 0 { sum / n as f64 } else { mean }
    }

    /// Whether the momentary loudness is under the absolute gate of BS.1770-5 (-70 LUFS).
    fn gated(&self) -> bool {
        self.momentary < self.silent
    }

    /// Reset all mutable state in place without reallocating buffers.
    fn restart(&mut self, sample_rate: u32) {
        self.filter = KWeighting::new(f64::from(sample_rate));
        self.ring.fill(0.0);
        self.ring_pos = 0;
        self.ring_sum = 0.0;
        self.filled = 0;
        self.since_block = 0;
        self.hop_sum = 0.0;
        self.momentary = 0.0;
        self.blocks = 0;
        self.power_sum = 0.0;
        self.histogram.fill(0);
        self.min_bin = BINS;
        self.max_bin = 0;
        self.gate = FLOOR_LUFS;
        self.p10 = FLOOR_LUFS;
        self.integrated = 0.0;
    }

    /// How much is heard: 0 under the absolute gate; from there up to the 10th percentile of the
    /// loudness above the relative gate, 0 to 1 (the loudness of `loud01` made on a chart's
    /// frames); until [`SHORT_TERM_S`] of blocks are above the gate, 1 over it.
    fn audible(&self) -> f64 {
        if self.gated() {
            return 0.0;
        }
        let ready = self.blocks as f64 * (1.0 - BLOCK_OVERLAP) * MOMENTARY_S >= SHORT_TERM_S;
        if !ready || self.p10 <= self.gate {
            return 1.0;
        }
        ((lufs(self.momentary) - self.gate) / (self.p10 - self.gate)).clamp(0.0, 1.0)
    }
}

pub struct BeatTracker {
    sample_rate: u32,
    /// Samples per hop, as a fraction (`sample_rate / HOPS_PER_SECOND`): the hops are cut where the
    /// running sum of it crosses a sample.
    hop_exact: f64,
    /// The running sum of `hop_exact` up to the end of the hop being filled, and its rounding.
    edge_exact: f64,
    edge_samples: usize,
    /// The samples of the hop being filled.
    hop: usize,
    /// Hops per second (`HOPS_PER_SECOND`).
    #[cfg(test)]
    rate: f64,

    // Spectrum
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// The last `window.len()` mono samples, oldest first at `ring_pos`.
    ring: Vec<f32>,
    ring_pos: usize,
    /// Samples since the last hop.
    pending: usize,
    /// The mono samples of the run being pushed (kept to not allocate per push).
    mono: Vec<f32>,
    frame: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    /// Log spectra of the last `FLUX_LAG + 1` hops, the newest at `spectra_pos`.
    spectra: Vec<Vec<f32>>,
    spectra_pos: usize,
    bins: [(usize, usize); 3],
    hops: u64,
    /// Whether 100 Hz SuperFlux onset computation is active (`true` by default).
    onsets_enabled: bool,
    /// Hops processed since onsets were last started or reset.
    onset_hops: u64,
    /// Precomputed exponential smoothing/decay constants for `rate`.
    short_alpha: f64,
    flux_avg_alpha: f64,
    onset_decay: f64,
    peak_decay: f32,

    // Onsets
    flux_average: [f32; 3],
    /// The last few normalised fluxes of each band, for its local threshold.
    recent: [[f32; 8]; 3],
    peak: [f32; 3],
    onset: [f64; 3],

    // Loudness
    power_short: f64,
    loud: LiveLoudness,
    /// The power under which the K-weighted power is silent (BS.1770-5's -70 LUFS).
    silent: f64,
}

impl BeatTracker {
    pub fn new(sample_rate: u32) -> Self {
        let sample_rate = sample_rate.max(8_000);
        let hop_exact = f64::from(sample_rate) / HOPS_PER_SECOND;
        let edge_exact = hop_exact;
        let edge_samples = edge_exact.round() as usize;
        let size = ((f64::from(sample_rate) * WINDOW_SECONDS) as usize).next_power_of_two();
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(size);
        let window = (0..size)
            .map(|i| {
                let x = TAU * i as f32 / size as f32;
                0.5 - 0.5 * x.cos()
            })
            .collect::<Vec<_>>();
        let bin_hz = f64::from(sample_rate) / size as f64;
        let nyquist_bin = size / 2;
        let bins = BANDS.map(|(lo, hi)| {
            let lo = ((lo / bin_hz).round() as usize).clamp(1, nyquist_bin);
            let hi = ((hi / bin_hz).round() as usize).clamp(lo + 1, nyquist_bin + 1);
            (lo, hi)
        });
        let rate = HOPS_PER_SECOND;
        Self {
            sample_rate,
            hop_exact,
            edge_exact,
            edge_samples,
            hop: edge_samples,
            #[cfg(test)]
            rate,
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            frame: vec![0.0; size],
            fft,
            ring: vec![0.0; size],
            ring_pos: 0,
            pending: 0,
            mono: Vec::new(),
            spectra: vec![vec![0.0; nyquist_bin + 1]; FLUX_LAG + 1],
            spectra_pos: 0,
            window,
            bins,
            hops: 0,
            onsets_enabled: true,
            onset_hops: 0,
            short_alpha: 1.0 - (-1.0 / (ENERGY_SHORT_SECONDS * rate)).exp(),
            flux_avg_alpha: 1.0 / (FLUX_AVERAGE_SECONDS * rate),
            onset_decay: (-1.0 / (ONSET_DECAY_SECONDS * rate)).exp(),
            peak_decay: (-1.0 / (PEAK_DECAY_SECONDS * rate)).exp() as f32,
            flux_average: [0.0; 3],
            recent: [[0.0; 8]; 3],
            peak: [MIN_PEAK; 3],
            onset: [0.0; 3],
            power_short: 0.0,
            loud: LiveLoudness::new(sample_rate, rate),
            silent: silent_power(),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Enable or disable 100 Hz SuperFlux onset computation.
    ///
    /// When a trusted chart is active, `scene::inputs::music` takes band onsets from the chart
    /// and only reads `energy` from this tracker, so skipping the per-hop FFT and SuperFlux
    /// loop saves CPU without changing rendered output. Re-enabling clears stale onset state so
    /// the fallback resumes cleanly.
    pub fn set_onsets_enabled(&mut self, enabled: bool) {
        if self.onsets_enabled == enabled {
            return;
        }
        self.onsets_enabled = enabled;
        if enabled {
            for s in &mut self.spectra {
                s.fill(0.0);
            }
            self.spectra_pos = 0;
            self.onset_hops = 0;
            self.flux_average = [0.0; 3];
            self.recent = [[0.0; 8]; 3];
            self.peak = [MIN_PEAK; 3];
            self.onset = [0.0; 3];
        } else {
            self.onset = [0.0; 3];
        }
    }

    /// Feed interleaved samples.
    pub fn push(&mut self, interleaved: &[f32], channels: usize) {
        let channels = channels.max(1);
        let ring_len = self.ring.len();
        let mut frames = interleaved.chunks_exact(channels);
        let mut mono = std::mem::take(&mut self.mono);
        loop {
            // Up to the end of the hop: the filter takes the run in one call.
            mono.clear();
            for frame in frames.by_ref().take(self.hop - self.pending) {
                let m = frame.iter().sum::<f32>() / channels as f32;
                self.ring[self.ring_pos] = m;
                let mut next = self.ring_pos + 1;
                if next == ring_len {
                    next = 0;
                }
                self.ring_pos = next;
                mono.push(m);
            }
            if mono.is_empty() {
                break;
            }
            self.pending += mono.len();
            self.loud.push(&mono);
            if self.pending == self.hop {
                self.step();
            }
        }
        self.mono = mono;
    }

    /// The rhythm at the last sample pushed: the onsets and the energy; `bpm`, `beat` and
    /// `confidence` are 0 (see the head of the file).
    pub fn rhythm(&self) -> Rhythm {
        // `10^((L_S - L_I) / 20)`: the short loudness against the integrated one (the offsets of
        // both cancel). Before the first block the song has no integrated loudness yet: 1 if it
        // is heard at all.
        let energy = if self.loud.integrated > 0.0 {
            (self.power_short / self.loud.integrated).sqrt().min(4.0)
        } else if self.power_short > self.silent {
            1.0
        } else {
            0.0
        };
        Rhythm {
            kick: self.onset[0],
            snare: self.onset[1],
            hat: self.onset[2],
            energy,
            audible: self.loud.audible(),
            ..Rhythm::default()
        }
    }

    /// One hop: spectrum, onsets, loudness.
    fn step(&mut self) {
        let power = self.loud.hop(self.pending);
        self.pending = 0;
        self.edge_exact += self.hop_exact;
        let edge = self.edge_exact.round() as usize;
        self.hop = (edge - self.edge_samples).max(1);
        self.edge_samples = edge;
        self.hops += 1;
        // The exact discrete step of an exponential average of time constant tau over a hop of
        // `1 / rate` seconds: `1 - exp(-dt / tau)`.
        self.power_short += (power - self.power_short) * self.short_alpha;

        if !self.onsets_enabled {
            return;
        }
        self.onset_hops += 1;
        let flux = self.flux();
        // The plain mean of everything so far until there is enough for the running average.
        let average = self.flux_avg_alpha.max(1.0 / self.onset_hops as f64) as f32;
        let onset_decay = self.onset_decay;
        let peak_decay = self.peak_decay;
        for (b, flux) in flux.into_iter().enumerate() {
            self.flux_average[b] += (flux - self.flux_average[b]) * average;
            // Under the absolute gate there is no onset to find; over it the flux is read against
            // the band's own average, whatever that is (it is never 0 for long: the average
            // starts at the first flux).
            let relative = if self.loud.gated() {
                0.0
            } else {
                flux / self.flux_average[b].max(f32::MIN_POSITIVE)
            };
            // A hit stands out from the band's last few hops.
            let recent = &mut self.recent[b];
            let local = recent.iter().sum::<f32>() / recent.len() as f32;
            recent.rotate_right(1);
            recent[0] = relative;
            let hit = (relative - local - 1.0).max(0.0);
            // The peak grows by at most double per hop, so that the first hits after silence do
            // not make the next seconds' look small.
            let peak = self.peak[b];
            self.peak[b] = (peak * peak_decay).max(hit.min(2.0 * peak)).max(MIN_PEAK);
            let level = f64::from((hit / self.peak[b]).min(1.0));
            self.onset[b] = (self.onset[b] * onset_decay).max(level);
        }
    }

    /// SuperFlux of each band: the average positive change per bin.
    fn flux(&mut self) -> [f32; 3] {
        let size = self.ring.len();
        let split = size - self.ring_pos;
        for ((out, &x), &w) in self.frame[..split]
            .iter_mut()
            .zip(&self.ring[self.ring_pos..])
            .zip(&self.window[..split])
        {
            *out = x * w;
        }
        for ((out, &x), &w) in self.frame[split..]
            .iter_mut()
            .zip(&self.ring[..self.ring_pos])
            .zip(&self.window[split..])
        {
            *out = x * w;
        }
        if self
            .fft
            .process_with_scratch(&mut self.frame, &mut self.spectrum, &mut self.scratch)
            .is_err()
        {
            return [0.0; 3];
        }
        // Amplitude of a sine of the bin's frequency: |X| * 2 / sum(window) = |X| * 4 / size.
        let scale = 4.0 / size as f32;
        self.spectra_pos = (self.spectra_pos + 1) % self.spectra.len();
        let now = self.spectra_pos;
        let before = (now + 1) % self.spectra.len();
        for (y, x) in self.spectra[now].iter_mut().zip(&self.spectrum) {
            *y = (1.0 + COMPRESSION * x.norm() * scale).ln();
        }
        if self.onset_hops <= FLUX_LAG as u64 {
            return [0.0; 3];
        }
        let (current, previous) = (&self.spectra[now], &self.spectra[before]);
        let last = previous.len() - 1;
        self.bins.map(|(lo, hi)| {
            let mut sum = 0.0;
            for k in lo..hi {
                let reference = previous[k - 1]
                    .max(previous[k])
                    .max(previous[(k + 1).min(last)]);
                sum += (current[k] - reference).max(0.0);
            }
            sum / (hi - lo) as f32
        })
    }

    /// Start over for another song at the same sample rate: the sample ring, the part of a hop
    /// pushed, the spectra, the flux averages, the peaks, the onsets and the loudness (the short average
    /// and the integrated histogram) all go, so that the next samples give what a tracker made for
    /// them gives, bit for bit. The player does this when `playback.generation` changes (a new
    /// song); without it the integrated loudness and the band averages of the last song would
    /// still weigh on the new song's energy and onsets.
    pub fn restart(&mut self) {
        self.edge_exact = self.hop_exact;
        self.edge_samples = self.edge_exact.round() as usize;
        self.hop = self.edge_samples;
        self.ring.fill(0.0);
        self.ring_pos = 0;
        self.pending = 0;
        self.mono.clear();
        self.frame.fill(0.0);
        self.spectrum.fill(Complex::new(0.0, 0.0));
        self.scratch.fill(Complex::new(0.0, 0.0));
        for s in &mut self.spectra {
            s.fill(0.0);
        }
        self.spectra_pos = 0;
        self.hops = 0;
        self.onsets_enabled = true;
        self.onset_hops = 0;
        self.flux_average = [0.0; 3];
        self.recent = [[0.0; 8]; 3];
        self.peak = [MIN_PEAK; 3];
        self.onset = [0.0; 3];
        self.power_short = 0.0;
        self.loud.restart(self.sample_rate);
    }
}

#[cfg(test)]
mod tests_support {

    use super::*;
    use std::f64::consts::TAU;

    pub const RATE: u32 = 44_100;
    /// Samples per push, a frame of video at 60 fps.
    pub const CHUNK: usize = 735;

    /// A kick drum: a falling sine with a click, `seconds` long, on the beats of `bpm(t)`.
    pub fn drums(seconds: f64, bpm: impl Fn(f64) -> f64, hats: bool) -> (Vec<f32>, Vec<f64>) {
        let total = (seconds * f64::from(RATE)) as usize;
        let mut out = vec![0.0f32; total];
        let mut beats = Vec::new();
        let mut t = 0.25;
        let mut seed = 1u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0
        };
        while t < seconds {
            beats.push(t);
            let period = 60.0 / bpm(t);
            let start = (t * f64::from(RATE)) as usize;
            for i in 0..(0.25 * f64::from(RATE)) as usize {
                if start + i >= total {
                    break;
                }
                let s = i as f64 / f64::from(RATE);
                let freq = 50.0 + 100.0 * (-s * 30.0).exp();
                let body = (TAU * freq * s).sin() * (-s * 12.0).exp();
                let click = f64::from(noise()) * (-s * 400.0).exp() * 0.3;
                out[start + i] += (0.6 * (body + click)) as f32;
            }
            if hats {
                let off = ((t + period / 2.0) * f64::from(RATE)) as usize;
                for i in 0..(0.05 * f64::from(RATE)) as usize {
                    if off + i < total {
                        let s = i as f32 / RATE as f32;
                        out[off + i] += noise() * (-s * 90.0).exp() * 0.15;
                    }
                }
            }
            t += period;
        }
        (out, beats)
    }

    /// Run `samples` through a tracker in video-frame chunks, returning the rhythm after each
    /// chunk with the time of its last sample.
    pub fn track(samples: &[f32]) -> Vec<(f64, Rhythm)> {
        let mut tracker = BeatTracker::new(RATE);
        let mut out = Vec::new();
        let mut done = 0;
        for chunk in samples.chunks(CHUNK) {
            tracker.push(chunk, 1);
            done += chunk.len();
            out.push((done as f64 / f64::from(RATE), tracker.rhythm()));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::*;
    use super::{
        BIN_LU, BINS, BeatTracker, COMPRESSION, ENERGY_SHORT_SECONDS, FLUX_LAG, HOPS_PER_SECOND,
        INTEGRATED_GATE_LU, LiveLoudness,
    };
    use chart_analyzer::loudness::{FLOOR_LUFS, lufs};
    use std::f64::consts::TAU;

    /// What a tracker gives after each chunk, as bits: the onsets and the energy (the rest is 0).
    fn feed(tracker: &mut BeatTracker, samples: &[f32], sizes: &[usize]) -> Vec<[u64; 7]> {
        let mut out = Vec::new();
        let (mut at, mut i) = (0, 0);
        while at < samples.len() {
            let end = (at + sizes[i % sizes.len()]).min(samples.len());
            tracker.push(&samples[at..end], 1);
            at = end;
            i += 1;
            let r = tracker.rhythm();
            out.push([
                r.bpm.to_bits(),
                r.beat.to_bits(),
                r.confidence.to_bits(),
                r.kick.to_bits(),
                r.snare.to_bits(),
                r.hat.to_bits(),
                r.energy.to_bits(),
            ]);
        }
        out
    }

    /// A change of song at the same sample rate (`playback.generation`, `lib.rs`): after
    /// `restart` the second song's whole output is that of a tracker made for it, bit for bit,
    /// however the first ended: here in the middle of a hop, after empty frames, with a loud song
    /// behind a quiet one. Without the restart the integrated loudness of the first song is still
    /// there (the test says so, so that it can fail).
    #[test]
    fn a_new_song_at_the_same_rate_starts_the_tracker_over() {
        // Frames of different sizes, with empty ones: nothing lines up with a hop (441 samples).
        const SIZES: [usize; 8] = [735, 0, 1_100, 17, 735, 0, 0, 2_205];
        let (loud, _) = drums(12.0, |_| 128.0, true);
        let first = &loud[..12 * RATE as usize - 250];
        let (quiet, _) = drums(9.0, |_| 90.0, false);
        let second: Vec<f32> = quiet.iter().map(|x| x * 0.1).collect();

        let fresh = feed(&mut BeatTracker::new(RATE), &second, &SIZES);

        let mut played = BeatTracker::new(RATE);
        feed(&mut played, first, &SIZES);
        assert!(played.pending > 0, "the first song ends inside a hop");
        assert!(played.loud.integrated > 0.0);
        played.restart();
        assert_eq!(feed(&mut played, &second, &SIZES), fresh);

        // A song that ends on an empty frame, and one restart after another.
        let mut again = BeatTracker::new(RATE);
        feed(&mut again, first, &SIZES);
        again.push(&[], 1);
        again.restart();
        again.restart();
        assert_eq!(feed(&mut again, &second, &SIZES), fresh);

        // The restart is what makes it so: the same samples after no restart are not B's.
        let mut stale = BeatTracker::new(RATE);
        feed(&mut stale, first, &SIZES);
        assert_ne!(feed(&mut stale, &second, &SIZES), fresh);
    }

    /// The tracker gives onsets and energy and nothing of a tempo: `bpm`, `beat` and `confidence`
    /// are 0 on any input (the scenes' values are the chart's, `trusted_rhythm`), and the onsets and
    /// the energy are there.
    #[test]
    fn the_tracker_has_onsets_and_energy_and_no_tempo() {
        let (samples, _) = drums(10.0, |_| 120.0, true);
        let run = track(&samples);
        for (_, r) in &run {
            assert_eq!(
                [r.bpm.to_bits(), r.beat.to_bits(), r.confidence.to_bits()],
                [0.0f64.to_bits(); 3],
                "{r:?}"
            );
        }
        assert!(run.iter().any(|(_, r)| r.kick > 0.5 && r.energy > 0.0));
    }

    #[test]
    fn is_silent_on_silence_and_steady_on_noise() {
        let silence = vec![0.0f32; 10 * RATE as usize];
        let (_, last) = *track(&silence).last().unwrap();
        assert_eq!(
            [last.kick, last.snare, last.hat, last.energy],
            [0.0, 0.0, 0.0, 0.0]
        );

        let mut seed = 7u32;
        let noise: Vec<f32> = (0..10 * RATE as usize)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0) * 0.3
            })
            .collect();
        let (_, last) = *track(&noise).last().unwrap();
        assert!((last.energy - 1.0).abs() < 0.2, "{last:?}");
    }

    #[test]
    fn kicks_show_on_the_kick_band() {
        let (samples, beats) = drums(6.0, |_| 120.0, false);
        let run = track(&samples);
        // Right after a kick (two or three frames on, the window being 23 ms) the kick band is up.
        for &b in beats.iter().filter(|&&b| b > 2.0 && b < 5.5) {
            let (_, r) = run.iter().find(|(t, _)| *t > b + 0.04).unwrap();
            assert!(r.kick > 0.5, "kick at {b:.2}: {r:?}");
        }
        let (_, between) = run.iter().find(|(t, _)| *t > beats[6] + 0.3).unwrap();
        assert!(between.kick < 0.1, "{between:?}");
    }

    /// `BLOCK_OVERLAP`, `BINS` and `BIN_LU` are the blocks and the histogram of libebur128: a tone
    /// at -20 dBFS (997 Hz) reads -23 LUFS in the 400 ms window, a block starts every 100 ms
    /// (the overlap of 75 %), and the loudness falls in the bin of tenth of an LU from -70 LUFS
    /// (470 for -23.0, the histogram spans 100 LU).
    #[test]
    fn the_live_loudness_reads_a_tone_in_the_blocks_and_bins_of_ebur128() {
        let mut live = LiveLoudness::new(44_100, 100.0);
        assert_eq!(
            live.step, 10,
            "BLOCK_OVERLAP of 0.75 makes a block every 100 ms"
        );
        assert_eq!(
            live.ring.len(),
            40,
            "a block is MOMENTARY_S, 400 ms, of hops"
        );
        assert_eq!(BINS as f64 * BIN_LU, 100.0, "the bins span 100 LU");
        for n in 0..1500usize {
            for i in 0..441 {
                let t = (n * 441 + i) as f64 / 44_100.0;
                live.push(&[(0.1 * (TAU * 997.0 * t).sin()) as f32]);
            }
            live.hop(441);
        }
        let got = lufs(live.momentary);
        assert!((got + 23.0).abs() < 0.1, "{got}");
        let bin = ((got - FLOOR_LUFS) / BIN_LU) as usize;
        assert!(live.histogram[bin] > 0, "bin {bin}");
        let kept: u32 = live.histogram.iter().sum();
        assert_eq!(kept as u64, live.blocks);
        // The tenth percentile of a steady tone is its own loudness (to a bin) and it is all heard.
        assert!((live.p10 - got).abs() < 0.1, "{} against {got}", live.p10);
        assert_eq!(live.audible(), 1.0);
        // After 400 ms of nothing the window holds nothing: under the absolute gate, nothing heard.
        for _ in 0..40 {
            live.hop(441);
        }
        assert!(live.gated() && live.audible() == 0.0);
    }

    /// The integrated loudness gates as BS.1770 does (the clause is not read, so the row is `C`):
    /// 30 s of a 997 Hz tone at -23 LUFS and then 10 s at about -50 LUFS. The quiet blocks are over
    /// the absolute gate but under the relative one (10 LU under the mean of all), so they are out
    /// of the integrated loudness, which reads -23; the mean over the absolute gate alone reads
    /// about -24.2.
    #[test]
    fn conformance_the_live_integrated_loudness_leaves_out_blocks_under_the_relative_gate() {
        let mut live = LiveLoudness::new(44_100, 100.0);
        for n in 0..4000usize {
            let amplitude = if n < 3000 {
                0.1
            } else {
                0.1 * 10f64.powf(-27.0 / 20.0)
            };
            for i in 0..441 {
                let t = (n * 441 + i) as f64 / 44_100.0;
                live.push(&[(amplitude * (TAU * 997.0 * t).sin()) as f32]);
            }
            live.hop(441);
        }
        assert_eq!(INTEGRATED_GATE_LU, -10.0);
        let integrated = lufs(live.integrated);
        let absolute_only = lufs(live.power_sum / live.blocks as f64);
        assert!((integrated + 23.0).abs() < 0.15, "{integrated}");
        assert!(absolute_only < integrated - 0.8, "{absolute_only}");
    }

    /// `ENERGY_SHORT_SECONDS` is the time constant of the S time weighting: after a second of a
    /// steady power the short average has gone `1 - 1/e` of the way, to the hop (the exact
    /// discrete step `1 - exp(-dt / tau)`, not the `dt / tau` of the first order approximation).
    #[test]
    fn the_short_energy_is_the_s_weighting_with_the_exact_discrete_step() {
        let mut tracker = BeatTracker::new(44_100);
        let tone = |tracker: &mut BeatTracker, hops: usize| {
            for n in 0..hops {
                let block: Vec<f32> = (0..441)
                    .map(|i| {
                        let t = (n * 441 + i) as f64 / 44_100.0;
                        (0.3 * (TAU * 997.0 * t).sin()) as f32
                    })
                    .collect();
                tracker.push(&block, 1);
            }
        };
        tone(&mut tracker, 600);
        let settled = tracker.power_short;
        assert!(settled > 0.0);
        // A step to nothing: after ENERGY_SHORT_SECONDS (100 hops) the average is 1/e of it.
        let rate = tracker.rate;
        let hops = (ENERGY_SHORT_SECONDS * rate).round() as usize;
        let zeros = vec![0.0f32; 441 * hops];
        tracker.push(&zeros, 1);
        let ratio = tracker.power_short / settled;
        // The K-weighted filter rings for a few ms and the tone's last hop is inside the ratio.
        assert!((ratio - (-1.0f64).exp()).abs() < 0.02, "{ratio}");
    }

    /// `FLUX_FLOOR` is gone: under the absolute gate (-70 LUFS) a band has no flux and nothing is
    /// an onset, whatever the band's own average is (noise at -120 dBFS, which the old floor of
    /// 0.02 per bin did not see as silent when the average was as small).
    #[test]
    fn nothing_is_an_onset_under_the_absolute_gate() {
        let mut seed = 3u32;
        let noise: Vec<f32> = (0..4 * RATE as usize)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0) * 1e-6
            })
            .collect();
        for (_, r) in track(&noise) {
            assert_eq!([r.kick, r.snare, r.hat, r.audible], [0.0; 4], "FLUX_FLOOR");
        }
    }

    /// `SILENT_POWER` decides the energy where a song comes out of digital silence: the tracker's
    /// `energy` is 0 while the long power average is under it and `sqrt(short / long)` (at most
    /// 4) once it is over, so the series steps from exactly 0 to a positive value at the hop
    /// where the average crosses it: by about 0.2 in a 6 s fade-in and about 0.1 in a song that
    /// starts at once (the energy of a steady song is about 1). The threshold changes the live
    /// output on normal audio.
    #[test]
    fn silent_power_decides_the_energy_at_a_fade_in() {
        let run = |fade: f64| {
            let mut tracker = BeatTracker::new(44_100);
            let mut energy = vec![];
            for second in 0..8 {
                for chunk in 0..100 {
                    let t0 = f64::from(second) + f64::from(chunk) / 100.0;
                    let gain = if fade > 0.0 {
                        ((t0 - 1.0) / fade).clamp(0.0, 1.0)
                    } else {
                        f64::from(u8::from(t0 >= 1.0))
                    };
                    let block: Vec<f32> = (0..441)
                        .map(|i| {
                            let t = t0 + f64::from(i) / 44_100.0;
                            (gain * 0.5 * (TAU * 220.0 * t).sin()) as f32
                        })
                        .collect();
                    tracker.push(&block, 1);
                    energy.push(tracker.rhythm().energy);
                }
            }
            assert!(energy[..100].iter().all(|&e| e == 0.0), "digital silence");
            energy
                .windows(2)
                .map(|w| w[1] - w[0])
                .fold(0.0f64, f64::max)
        };
        let slow = run(6.0);
        assert!(
            slow > 0.1,
            "SILENT_POWER: the energy steps by {slow} in a fade-in"
        );
        let sudden = run(0.0);
        assert!(
            sudden > 0.05,
            "SILENT_POWER: the energy steps by {sudden} at once"
        );
    }

    /// `HOPS_PER_SECOND`, `FLUX_LAG` and `COMPRESSION` are the analyzer's (`C (mirror: ...)`): a lag, a
    /// time constant or a window counted in hops is the same length of time on both paths.
    #[test]
    fn the_live_constants_mirror_the_analyzer_s() {
        let p = chart_analyzer::Params::default();
        assert_eq!(HOPS_PER_SECOND, chart_analyzer::front::FPS);
        assert_eq!(FLUX_LAG, p.raw_low.lag);
        assert_eq!(COMPRESSION, p.compression);
        assert_eq!(
            ENERGY_SHORT_SECONDS,
            chart_analyzer::loudness::S_WEIGHTING_S
        );
    }

    /// The hops come at `HOPS_PER_SECOND`, whole samples apart: at 48 kHz a hop is 478.9 samples, so
    /// the hops are cut where the running sum of the fraction crosses a sample.
    #[test]
    fn the_hops_come_at_the_frame_rate_of_the_analyzer_at_any_sample_rate() {
        for rate in [44_100u32, 48_000, 96_000] {
            let mut tracker = BeatTracker::new(rate);
            let seconds = 60;
            let block = vec![0.0f32; rate as usize];
            for _ in 0..seconds {
                tracker.push(&block, 1);
            }
            let expected = (f64::from(seconds) * HOPS_PER_SECOND).floor() as u64;
            assert!(
                tracker.hops.abs_diff(expected) <= 1,
                "{rate} Hz: {} hops in {seconds} s, expected {expected}",
                tracker.hops
            );
            assert_eq!(tracker.rate, HOPS_PER_SECOND);
        }
    }

    #[test]
    fn restart_reuses_buffers_and_resets_onsets_enabled() {
        let (samples, _) = drums(4.0, |_| 120.0, true);
        let mut tracker = BeatTracker::new(RATE);
        let ring_ptr = tracker.ring.as_ptr();
        let frame_ptr = tracker.frame.as_ptr();
        let spectrum_ptr = tracker.spectrum.as_ptr();
        let scratch_ptr = tracker.scratch.as_ptr();
        let loud_ring_ptr = tracker.loud.ring.as_ptr();
        let hist_ptr = tracker.loud.histogram.as_ptr();

        tracker.set_onsets_enabled(false);
        tracker.push(&samples[..RATE as usize], 1);
        tracker.restart();

        assert_eq!(tracker.ring.as_ptr(), ring_ptr);
        assert_eq!(tracker.frame.as_ptr(), frame_ptr);
        assert_eq!(tracker.spectrum.as_ptr(), spectrum_ptr);
        assert_eq!(tracker.scratch.as_ptr(), scratch_ptr);
        assert_eq!(tracker.loud.ring.as_ptr(), loud_ring_ptr);
        assert_eq!(tracker.loud.histogram.as_ptr(), hist_ptr);
        assert!(tracker.onsets_enabled);

        const SIZES: [usize; 3] = [735, 1_100, 17];
        let fresh = feed(&mut BeatTracker::new(RATE), &samples, &SIZES);
        assert_eq!(feed(&mut tracker, &samples, &SIZES), fresh);
    }

    #[test]
    fn disabling_onsets_preserves_energy_and_audible_and_resumes_cleanly() {
        let (samples, _) = drums(10.0, |_| 128.0, true);
        let mut full = BeatTracker::new(RATE);
        let mut skipped = BeatTracker::new(RATE);
        skipped.set_onsets_enabled(false);

        for chunk in samples.chunks(CHUNK) {
            full.push(chunk, 1);
            skipped.push(chunk, 1);
            let a = full.rhythm();
            let b = skipped.rhythm();
            assert_eq!(a.energy.to_bits(), b.energy.to_bits());
            assert_eq!(a.audible.to_bits(), b.audible.to_bits());
            assert_eq!([b.kick, b.snare, b.hat], [0.0, 0.0, 0.0]);
        }

        // Switching back to live mode resets stale onset state and detects hits again.
        skipped.set_onsets_enabled(true);
        assert_eq!(skipped.onset_hops, 0);
        let mut saw_kick = false;
        for chunk in samples.chunks(CHUNK) {
            skipped.push(chunk, 1);
            if skipped.rhythm().kick > 0.3 {
                saw_kick = true;
            }
        }
        assert!(saw_kick, "onsets must resume after re-enabling");
    }
}
