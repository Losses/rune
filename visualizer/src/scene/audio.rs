//! The spectrum, waveform and live levels a scene reads, from the PCM that plays.

use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::Arc;

use realfft::{RealFftPlanner, RealToComplex};

use super::inputs::Levels;
use realfft::num_complex as realfft_num_complex;

/// Spectrum columns: 30 Hz to 16 kHz on a log scale.
pub const SPECTRUM_WIDTH: usize = 256;
/// Spectrum rows: the newest first, one per frame.
pub const SPECTRUM_ROWS: usize = 128;
pub const WAVEFORM_WIDTH: usize = 1024;
const FFT_SIZE: usize = 2048;
const LOW_HZ: f32 = 30.0;
const HIGH_HZ: f32 = 16_000.0;
/// The range of decibels shown, under the recent peak.
const RANGE_DB: f32 = 70.0;
/// How fast the peak the spectrum is scaled to falls, in dB per second.
const PEAK_FALL_DB: f32 = 3.0;
/// Bands of the live levels, in Hz.
const BANDS: [(f32, f32); 3] = [(20.0, 250.0), (250.0, 4_000.0), (4_000.0, 16_000.0)];
/// Time constants of the levels: rising, falling (`LEVEL_RELEASE` is the IEC 61672-1 F time weighting, 125 ms), and the long average they are measured against.
const LEVEL_ATTACK: f32 = 0.03;
const LEVEL_RELEASE: f32 = 0.125;
const LEVEL_AVERAGE: f32 = 5.0;
/// The perceived speed: the spectrum's change over this many seconds, measured this often, up to
/// this frequency (the chart analyzer's 22.05 kHz audio ends there).
const FEEL_WINDOW: f32 = 8.0;
const FEEL_EVERY: f32 = 0.5;
const FEEL_TOP_HZ: f32 = 11_025.0;
/// The change is resampled at this rate for its modulation spectrum.
const FEEL_RATE: f32 = chart_analyzer::front::FPS as f32;
const FEEL_FFT: usize = 1024;

/// Periodic recalibration interval for `FeelMeter::span_total` to bound floating-point drift.
const FEEL_SPAN_RECALIBRATE_EVERY: u32 = 1024;

/// How fast the music sounds, as the chart analyzer measures it (`feel` in the prototype): the
/// log-frequency centroid of the modulation spectrum (0.5 to 12 Hz) of the spectrum's positive
/// change over the last 8 s. About 3 Hz for a ballad, 5 for pop, 7 for drum and bass. The song's
/// own speed is the average since the song began, weighted by how much the music moves, as the
/// chart weighs it: a quiet intro counts for little.
struct FeelMeter {
    last: Vec<f32>,
    log_mags: Vec<f32>,
    /// (seconds since the frame before, change) per frame, oldest first.
    change: VecDeque<(f32, f32)>,
    /// Running sum of `dt` values in `change`, maintained in O(1) with periodic recalibration.
    span_total: f64,
    span_ops: u32,
    since: f32,
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    output: Vec<realfft_num_complex::Complex<f32>>,
    fft_scratch: Vec<realfft_num_complex::Complex<f32>>,
    samples: Vec<f32>,
    hann: Vec<f32>,
    now: f32,
    song: f32,
    /// The weighted sum of the measures since the song began, and their weight.
    sum: f32,
    weight: f32,
}

impl FeelMeter {
    fn new() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FEEL_FFT);
        let input = fft.make_input_vec();
        let output = fft.make_output_vec();
        let fft_scratch = fft.make_scratch_vec();
        Self {
            last: Vec::new(),
            log_mags: Vec::new(),
            change: VecDeque::new(),
            span_total: 0.0,
            span_ops: 0,
            since: 0.0,
            fft,
            input,
            output,
            fft_scratch,
            samples: Vec::with_capacity(FEEL_FFT),
            hann: Vec::new(),
            now: 0.0,
            song: 0.0,
            sum: 0.0,
            weight: 0.0,
        }
    }

    /// A new song: forget the old one.
    fn restart(&mut self) {
        self.change.clear();
        self.span_total = 0.0;
        self.span_ops = 0;
        self.since = 0.0;
        self.now = 0.0;
        self.song = 0.0;
        self.sum = 0.0;
        self.weight = 0.0;
    }

    /// One frame: the magnitudes up to the top frequency, `dt` seconds after the last.
    fn push(&mut self, magnitudes: impl Iterator<Item = f32>, dt: f32) {
        self.log_mags.clear();
        self.log_mags
            .extend(magnitudes.map(|m| (1.0 + 1000.0 * m).ln()));
        let safe_dt = if dt.is_finite() { dt.max(1e-4) } else { 1e-4 };
        if self.last.len() == self.log_mags.len() {
            let change: f32 = self
                .log_mags
                .iter()
                .zip(&self.last)
                .map(|(a, b)| (a - b).max(0.0))
                .sum();
            self.change.push_back((safe_dt, change));
            self.span_total += f64::from(safe_dt);
            self.span_ops = self.span_ops.wrapping_add(1);
        }
        std::mem::swap(&mut self.last, &mut self.log_mags);
        if !self.span_total.is_finite()
            || self.span_total < 0.0
            || (self.span_ops > 0 && self.span_ops.is_multiple_of(FEEL_SPAN_RECALIBRATE_EVERY))
        {
            self.span_total = self.change.iter().map(|(d, _)| f64::from(*d)).sum();
        }
        let window = f64::from(FEEL_WINDOW);
        while self.span_total > window && self.change.len() > 1 {
            if let Some((old_dt, _)) = self.change.pop_front() {
                self.span_total -= f64::from(old_dt);
            }
        }
        let span = self.span_total.max(0.0) as f32;
        self.since += safe_dt;
        if self.since >= FEEL_EVERY && span >= 0.5 * FEEL_WINDOW {
            self.since = 0.0;
            self.measure(span);
        }
    }

    fn measure(&mut self, span: f32) {
        // Resample at a steady rate (frames come as fast as the screen draws).
        let n = ((span * FEEL_RATE) as usize).min(FEEL_FFT);
        self.samples.clear();
        let mut frames = self.change.iter().peekable();
        let mut at = 0.0;
        let mut value = 0.0;
        for i in 0..n {
            let t = i as f32 / FEEL_RATE;
            while let Some(&&(dt, change)) = frames.peek() {
                if at + dt > t {
                    break;
                }
                at += dt;
                value = change;
                frames.next();
            }
            self.samples.push(value);
        }
        let mean = self.samples.iter().sum::<f32>() / n.max(1) as f32;
        let spread =
            (self.samples.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n.max(1) as f32).sqrt();
        if spread < 1e-4 {
            // Silence or a held note: no news about the speed.
            return;
        }
        if self.hann.len() != n {
            self.hann.clear();
            self.hann
                .extend((0..n).map(|i| 0.5 - 0.5 * (TAU * i as f32 / n as f32).cos()));
        }
        for ((dst, v), &w) in self.input[..n]
            .iter_mut()
            .zip(&self.samples)
            .zip(&self.hann)
        {
            *dst = (v - mean) * w;
        }
        self.input[n..].fill(0.0);
        // How much the music moves in this window: the weight of its measure in the song's.
        let activity = (self.input[..n].iter().map(|x| x * x).sum::<f32>() / n as f32).sqrt();
        let _ =
            self.fft
                .process_with_scratch(&mut self.input, &mut self.output, &mut self.fft_scratch);
        let hz_per_bin = FEEL_RATE / FEEL_FFT as f32;
        let min_bin = (0.5 / hz_per_bin).floor() as usize;
        let max_bin = ((12.0 / hz_per_bin).ceil() as usize + 1).min(self.output.len());
        let (mut weighted, mut total) = (0.0f32, 0.0f32);
        for (offset, c) in self.output[min_bin.min(max_bin)..max_bin]
            .iter()
            .enumerate()
        {
            let k = min_bin + offset;
            let f = k as f32 * hz_per_bin;
            if (0.5..=12.0).contains(&f) {
                let p = c.norm_sqr();
                weighted += p * f.ln();
                total += p;
            }
        }
        if total <= 0.0 {
            return;
        }
        self.now = (weighted / total).exp();
        self.sum += self.now * activity;
        self.weight += activity;
        self.song = self.sum / self.weight.max(1e-9);
    }
}

#[derive(Clone, Copy)]
enum SpectrumBand {
    Range { start: usize, end: usize },
    Interp { index: usize, frac: f32 },
}

fn build_spectrum_bands(sample_rate: f32, power_len: usize) -> [SpectrumBand; SPECTRUM_WIDTH] {
    let hz_per_bin = sample_rate / FFT_SIZE as f32;
    let edge = |k: f32| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(k / SPECTRUM_WIDTH as f32);
    std::array::from_fn(|k| {
        let (lo, hi) = (
            edge(k as f32) / hz_per_bin,
            edge(k as f32 + 1.0) / hz_per_bin,
        );
        let (a, b) = (lo.ceil() as usize, hi.floor() as usize);
        if b > a && b < power_len {
            SpectrumBand::Range { start: a, end: b }
        } else {
            // Narrower than a bin: interpolate at the middle.
            let x = (0.5 * (lo + hi)).min(power_len as f32 - 1.001);
            let i = x as usize;
            let f = x - i as f32;
            SpectrumBand::Interp { index: i, frac: f }
        }
    })
}

pub struct Analyzer {
    sample_rate: f32,
    /// The latest stereo frames, oldest first.
    recent: VecDeque<[f32; 2]>,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    input: Vec<f32>,
    output: Vec<realfft_num_complex::Complex<f32>>,
    fft_scratch: Vec<realfft_num_complex::Complex<f32>>,
    power: Vec<f32>,
    bands: [SpectrumBand; SPECTRUM_WIDTH],
    /// Row-major, row 0 the newest.
    pub spectrum: Vec<f32>,
    pub waveform: Vec<[f32; 2]>,
    peak_db: f32,
    level: [f32; 3],
    average: [f32; 3],
    feel: FeelMeter,
    feed_spectrum: Option<Vec<f32>>,
    /// Set when new PCM frames arrive via `push` so pure `feed_spectrum` frames can skip the
    /// 2048-point FFT, `ln()` loop, and spectrum shift when no new PCM is present.
    pcm_dirty: bool,
    /// Set when `set_feed_spectrum` supplies a new feed row.
    feed_dirty: bool,
    #[cfg(test)]
    fft_runs: u64,
    #[cfg(test)]
    spectrum_shifts: u64,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Self {
        let sample_rate = sample_rate.max(1) as f32;
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        let input = fft.make_input_vec();
        let output = fft.make_output_vec();
        let fft_scratch = fft.make_scratch_vec();
        let power = vec![0.0; output.len()];
        let bands = build_spectrum_bands(sample_rate, power.len());
        let window = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (TAU * i as f32 / FFT_SIZE as f32).cos())
            .collect();
        Self {
            sample_rate,
            recent: VecDeque::with_capacity(FFT_SIZE),
            fft,
            window,
            input,
            output,
            fft_scratch,
            power,
            bands,
            spectrum: vec![0.0; SPECTRUM_WIDTH * SPECTRUM_ROWS],
            waveform: vec![[0.0; 2]; WAVEFORM_WIDTH],
            peak_db: -60.0,
            level: [0.0; 3],
            average: [0.0; 3],
            feel: FeelMeter::new(),
            feed_spectrum: None,
            pcm_dirty: false,
            feed_dirty: false,
            #[cfg(test)]
            fft_runs: 0,
            #[cfg(test)]
            spectrum_shifts: 0,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate as u32
    }

    /// The samples that arrive are at `sample_rate` from now on (the track changed its format):
    /// the bins the spectrum is read from move with it. The samples already heard were at the
    /// rate before, so they would read at the wrong frequencies; they are forgotten as a scene
    /// that takes over the music from one of another rate forgets them (see
    /// `Scene::take_music_from`).
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sample_rate = sample_rate.max(1) as f32;
        if sample_rate == self.sample_rate {
            return;
        }
        self.sample_rate = sample_rate;
        self.bands = build_spectrum_bands(sample_rate, self.power.len());
        self.recent.clear();
        self.pcm_dirty = false;
    }

    /// A new song began (or the song went back): its perceived speed is measured afresh.
    pub fn new_song(&mut self) {
        self.feel.restart();
    }

    pub fn push(&mut self, interleaved: &[f32], channels: usize) {
        let channels = channels.max(1);
        for frame in interleaved.chunks_exact(channels) {
            let left = frame[0];
            let right = if channels > 1 { frame[1] } else { left };
            if self.recent.len() == FFT_SIZE {
                self.recent.pop_front();
            }
            self.recent.push_back([left, right]);
            self.pcm_dirty = true;
        }
    }

    /// Use the renderer feed's normalized FFT bins for the newest spectrum row.
    pub fn set_feed_spectrum(&mut self, values: &[f32]) {
        self.feed_spectrum = Some(
            values
                .iter()
                .map(|value| {
                    if value.is_finite() {
                        value.clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                })
                .collect(),
        );
        self.feed_dirty = true;
    }

    pub fn clear_feed_spectrum(&mut self) {
        self.feed_spectrum = None;
        self.feed_dirty = false;
    }

    /// One frame `dt` seconds after the last: a new spectrum row, the waveform and the levels.
    pub fn update(&mut self, dt: f32) -> Levels {
        let hz_per_bin = self.sample_rate / FFT_SIZE as f32;
        let has_feed = self.feed_spectrum.as_ref().is_some_and(|f| !f.is_empty());
        let skip_pcm_dsp = has_feed && !self.pcm_dirty;

        if !skip_pcm_dsp {
            let pad = FFT_SIZE - self.recent.len();
            for (i, x) in self.input.iter_mut().enumerate() {
                let s = if i < pad {
                    0.0
                } else {
                    let [l, r] = self.recent[i - pad];
                    0.5 * (l + r)
                };
                *x = s * self.window[i];
            }
            let _ = self.fft.process_with_scratch(
                &mut self.input,
                &mut self.output,
                &mut self.fft_scratch,
            );
            #[cfg(test)]
            {
                self.fft_runs += 1;
            }
            // Power per bin, scaled so a full-scale sine is about 0 dB.
            let norm = 4.0 / (FFT_SIZE as f32 * FFT_SIZE as f32 * 0.25);
            for (p, c) in self.power.iter_mut().zip(&self.output) {
                *p = c.norm_sqr() * norm;
            }
            let top = ((FEEL_TOP_HZ / hz_per_bin) as usize).min(self.output.len());
            // Magnitudes on the chart analyzer's scale: a full-scale sine is about 1.
            let scale = 4.0 / FFT_SIZE as f32;
            self.feel
                .push(self.output[..top].iter().map(|c| c.norm() * scale), dt);
        }

        let shift_spectrum = !skip_pcm_dsp || self.feed_dirty;
        if shift_spectrum {
            self.spectrum
                .copy_within(0..SPECTRUM_WIDTH * (SPECTRUM_ROWS - 1), SPECTRUM_WIDTH);
            #[cfg(test)]
            {
                self.spectrum_shifts += 1;
            }
            if let Some(feed) = &self.feed_spectrum
                && !feed.is_empty()
            {
                for (index, value) in self.spectrum[..SPECTRUM_WIDTH].iter_mut().enumerate() {
                    let at = index as f32 * (feed.len().saturating_sub(1)) as f32
                        / SPECTRUM_WIDTH.saturating_sub(1) as f32;
                    let lower = at.floor() as usize;
                    let upper = (lower + 1).min(feed.len() - 1);
                    *value = feed[lower] + (feed[upper] - feed[lower]) * at.fract();
                }
            } else {
                let mut row = [0.0f32; SPECTRUM_WIDTH];
                let mut frame_peak = f32::MIN;
                let power = &self.power;
                for (value, band) in row.iter_mut().zip(&self.bands) {
                    let p = match *band {
                        SpectrumBand::Range { start, end } => {
                            power[start..end].iter().sum::<f32>() / (end - start) as f32
                        }
                        SpectrumBand::Interp { index, frac } => {
                            power[index] * (1.0 - frac) + power[index + 1] * frac
                        }
                    };
                    let db = 10.0 * (p + 1e-12).log10();
                    frame_peak = frame_peak.max(db);
                    *value = db;
                }
                self.peak_db = frame_peak.max(self.peak_db - PEAK_FALL_DB * dt).max(-60.0);
                let floor = self.peak_db - RANGE_DB;
                for (cell, db) in self.spectrum[..SPECTRUM_WIDTH].iter_mut().zip(row) {
                    *cell = ((db - floor) / RANGE_DB).clamp(0.0, 1.0);
                }
            }
        }

        if !skip_pcm_dsp {
            let start = self.recent.len().saturating_sub(WAVEFORM_WIDTH);
            let pad = WAVEFORM_WIDTH - (self.recent.len() - start);
            for (i, w) in self.waveform.iter_mut().enumerate() {
                *w = if i < pad {
                    [0.0; 2]
                } else {
                    self.recent[start + i - pad]
                };
            }
        }

        self.pcm_dirty = false;
        self.feed_dirty = false;

        let mut levels = [0.0f32; 3];
        for (band, (lo, hi)) in BANDS.iter().enumerate() {
            let a = (lo / hz_per_bin).ceil() as usize;
            let b = ((hi / hz_per_bin).floor() as usize).min(self.power.len());
            let now: f32 = self.power[a.min(b)..b].iter().sum();
            let tau = if now > self.level[band] {
                LEVEL_ATTACK
            } else {
                LEVEL_RELEASE
            };
            self.level[band] += (now - self.level[band]) * (1.0 - (-dt / tau).exp());
            self.average[band] +=
                (self.level[band] - self.average[band]) * (1.0 - (-dt / LEVEL_AVERAGE).exp());
            levels[band] = if self.average[band] > 1e-9 {
                (self.level[band] / self.average[band]).min(4.0)
            } else {
                0.0
            };
        }
        Levels {
            bass: levels[0],
            mids: levels[1],
            treble: levels[2],
            feel: self.feel.now,
            song_feel: self.feel.song,
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use std::f32::consts::TAU;

    /// `FEEL_FFT` is a derivation (`C (derivation: ...)`): the smallest power of two that holds
    /// the `FEEL_WINDOW` seconds at `FEEL_RATE` samples a second without truncating them
    /// (`measure` caps the span at it).
    #[test]
    fn feel_fft_is_the_smallest_power_of_two_that_holds_the_window() {
        let samples = (FEEL_WINDOW * FEEL_RATE) as usize;
        assert_eq!(samples, 801);
        assert_eq!(FEEL_FFT, samples.next_power_of_two());
        assert!(FEEL_FFT >= samples && FEEL_FFT / 2 < samples);
    }

    /// The spectrum column `hz` lands on (see `Analyzer::update`'s edges).
    fn column_of(hz: f32) -> f32 {
        SPECTRUM_WIDTH as f32 * (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln()
    }

    /// Play `channels`-channel samples of a sum of `frequencies` at `rate` through the analyzer
    /// (which hears the rate change) for a few frames, and read the columns the peaks are on.
    fn peak_columns_after_switch(
        frequencies: &[f32],
        rate: u32,
        channels: usize,
    ) -> Vec<(usize, f32)> {
        let mut analyzer = Analyzer::new(44_100);
        // Warm up on one rate, then switch, as a track change does.
        let warm = tones(frequencies, 44_100, channels, 3_000);
        for frame in warm.chunks(800 * channels) {
            analyzer.push(frame, channels);
            analyzer.update(1.0 / 60.0);
        }
        analyzer.set_sample_rate(rate);
        let pcm = tones(frequencies, rate, channels, 4_096);
        for frame in pcm.chunks(800 * channels) {
            analyzer.push(frame, channels);
            analyzer.update(1.0 / 60.0);
        }
        peak_columns(&analyzer)
    }

    /// The same, without telling the analyzer of the rate: the way the analyzer behaved before it
    /// could be told (the visualizer's loop only ever told it the rate it started with).
    fn peak_columns_at_stale_rate(
        frequencies: &[f32],
        rate: u32,
        channels: usize,
    ) -> Vec<(usize, f32)> {
        let mut analyzer = Analyzer::new(44_100);
        let pcm = tones(frequencies, rate, channels, 4_096);
        for frame in pcm.chunks(800 * channels) {
            analyzer.push(frame, channels);
            analyzer.update(1.0 / 60.0);
        }
        peak_columns(&analyzer)
    }

    fn peak_columns(analyzer: &Analyzer) -> Vec<(usize, f32)> {
        let row = &analyzer.spectrum[..SPECTRUM_WIDTH];
        (1..SPECTRUM_WIDTH - 1)
            .filter(|&k| row[k] >= row[k - 1] && row[k] > row[k + 1] && row[k] > 0.5)
            .map(|k| (k, row[k]))
            .collect()
    }

    /// Interleaved `channels`-channel samples of a sum of sines at `frequencies` and `rate`.
    fn tones(frequencies: &[f32], rate: u32, channels: usize, n: usize) -> Vec<f32> {
        (0..n)
            .flat_map(|i| {
                let mono = frequencies
                    .iter()
                    .map(|&hz| (TAU * hz * i as f32 / rate as f32).sin() * 0.25)
                    .sum::<f32>();
                std::iter::repeat_n(mono, channels)
            })
            .collect()
    }

    /// The issue's case: stereo tones of 2 and 3 kHz at 44.1 kHz and 48 kHz. Before the rate
    /// could be set the peaks moved columns (171/187 to 168/184 in the real run, past the
    /// two-column tolerance); told of the rate they hold. The column a tone is read on can sit
    /// one column off its exact one across rates (the bins align with it a little differently),
    /// so the tolerance is the issue's two columns.
    #[test]
    fn a_tone_holds_its_column_across_sample_rates() {
        for (channels, frequencies) in [(1, &[2_000.0][..]), (2, &[2_000.0, 3_000.0][..])] {
            let mut reference: Vec<usize> = Vec::new();
            for rate in [44_100, 48_000, 44_100] {
                let columns = peak_columns_after_switch(frequencies, rate, channels);
                assert_eq!(
                    columns.len(),
                    frequencies.len(),
                    "{channels}ch at {rate}: peaks {columns:?}"
                );
                for (&hz, &(k, _)) in frequencies.iter().zip(&columns) {
                    assert!(
                        (k as f32 - column_of(hz)).abs() <= 2.0,
                        "{channels}ch {hz} Hz at {rate}: peak column {k}, expected {}",
                        column_of(hz)
                    );
                }
                let got: Vec<usize> = columns.iter().map(|&(k, _)| k).collect();
                if reference.is_empty() {
                    reference = got;
                } else {
                    for (&before, &now) in reference.iter().zip(&got) {
                        assert!(
                            before.abs_diff(now) <= 2,
                            "{channels}ch at {rate}: columns {got:?} moved from {reference:?}"
                        );
                    }
                }
            }
        }
    }

    /// What the regression above pins down: with the rate the analyzer started at instead of
    /// the rate the samples are at, the 48 kHz peaks sit off their columns (the failure the
    /// regression test showed before the fix). 2 kHz moves about 4 columns.
    #[test]
    fn a_stale_rate_shifts_the_columns() {
        let columns = peak_columns_at_stale_rate(&[2_000.0, 3_000.0], 48_000, 2);
        let drifted = columns
            .iter()
            .zip([2_000.0, 3_000.0])
            .filter(|&((k, _), hz)| (*k as f32 - column_of(hz)).abs() > 2.0)
            .count();
        assert!(
            drifted > 0,
            "a stale rate is expected to shift at least one peak: {columns:?}"
        );
    }

    fn sine(hz: f32, rate: f32, n: usize) -> Vec<f32> {
        (0..n)
            .flat_map(|i| {
                let s = (TAU * hz * i as f32 / rate).sin() * 0.5;
                [s, s]
            })
            .collect()
    }

    #[test]
    fn a_tone_lights_its_column() {
        let mut a = Analyzer::new(48_000);
        a.push(&sine(1_000.0, 48_000.0, 4096), 2);
        a.update(1.0 / 60.0);
        let row = &a.spectrum[..SPECTRUM_WIDTH];
        let top = (0..SPECTRUM_WIDTH)
            .max_by(|&i, &j| row[i].total_cmp(&row[j]))
            .unwrap();
        let expected =
            (SPECTRUM_WIDTH as f32 * (1_000.0f32 / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln()) as usize;
        assert!(
            top.abs_diff(expected) <= 2,
            "peak at {top}, expected {expected}"
        );
        assert!(row[top] > 0.95);
        assert!(row[10] < 0.3, "far from the tone: {}", row[10]);
        // The newest row moves down a row on the next frame.
        a.update(1.0 / 60.0);
        assert!(a.spectrum[SPECTRUM_WIDTH + top] > 0.95);
        assert_eq!(
            a.waveform[WAVEFORM_WIDTH - 1][0],
            a.waveform[WAVEFORM_WIDTH - 1][1]
        );
    }

    #[test]
    fn a_renderer_feed_spectrum_reaches_the_spectrum_texture_row() {
        let mut analyzer = Analyzer::new(44_100);
        analyzer.set_feed_spectrum(&[0.0, 0.2, 1.0]);
        analyzer.update(1.0 / 60.0);
        let row = &analyzer.spectrum[..SPECTRUM_WIDTH];
        assert!(row[0] < 0.01);
        assert!(row[SPECTRUM_WIDTH / 2] > 0.2);
        assert!(row[SPECTRUM_WIDTH - 1] > 0.99);
    }

    /// Clicks of noise every `period` seconds, with a little noise between.
    fn clicks(period: f32, seconds: f32) -> Vec<f32> {
        let rate = 48_000.0;
        let mut seed = 1u32;
        (0..(seconds * rate) as usize)
            .flat_map(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let noise = (seed as f32 / u32::MAX as f32) * 2.0 - 1.0;
                let t = i as f32 / rate;
                let phase = t % period;
                let s = noise * ((-phase * 60.0).exp() * 0.8 + 0.002);
                [s, s]
            })
            .collect()
    }

    fn feel_of(period: f32) -> Levels {
        let mut a = Analyzer::new(48_000);
        let pcm = clicks(period, 12.0);
        let mut levels = Levels::default();
        for frame in pcm.chunks(800 * 2) {
            a.push(frame, 2);
            levels = a.update(1.0 / 60.0);
        }
        levels
    }

    #[test]
    fn busier_music_sounds_faster() {
        let slow = feel_of(0.6);
        let fast = feel_of(0.15);
        assert!(slow.feel > 0.0 && fast.feel > 0.0, "{slow:?} {fast:?}");
        assert!(
            fast.feel > slow.feel + 0.5,
            "slow {} fast {}",
            slow.feel,
            fast.feel
        );
        assert!(slow.song_feel > 0.0);
    }

    /// The song's feel after a fast song and then a slow one, told of the new song or not.
    fn after_a_fast_song(told: bool) -> f32 {
        let mut a = Analyzer::new(48_000);
        for frame in clicks(0.1, 30.0).chunks(800 * 2) {
            a.push(frame, 2);
            a.update(1.0 / 60.0);
        }
        if told {
            a.new_song();
        }
        let mut levels = Levels::default();
        for frame in clicks(0.6, 12.0).chunks(800 * 2) {
            a.push(frame, 2);
            levels = a.update(1.0 / 60.0);
        }
        levels.song_feel
    }

    #[test]
    fn a_new_song_forgets_the_last() {
        let alone = feel_of(0.6).song_feel;
        let told = after_a_fast_song(true);
        let untold = after_a_fast_song(false);
        assert!(
            (told - alone).abs() < 0.2 && (untold - alone).abs() > 0.5,
            "alone {alone} told {told} untold {untold}"
        );
    }

    #[test]
    fn levels_are_measured_against_their_average() {
        let mut a = Analyzer::new(48_000);
        let mut levels = Levels::default();
        for _ in 0..600 {
            a.push(&sine(80.0, 48_000.0, 800), 2);
            levels = a.update(1.0 / 60.0);
        }
        assert!(
            (levels.bass - 1.0).abs() < 0.2,
            "steady bass is about 1: {}",
            levels.bass
        );
    }

    /// `FEEL_RATE` is the analyzer's frame rate (`C (mirror: chart_analyzer::front::FPS)`).
    #[test]
    fn the_feel_rate_mirrors_the_analyzer() {
        assert_eq!(
            f64::from(FEEL_RATE),
            chart_analyzer::front::FPS as f32 as f64
        );
    }

    /// `LEVEL_RELEASE` is the time constant of the IEC 61672-1 F (fast) time weighting, 125 ms.
    /// `LEVEL_ATTACK` is not the standard's I (35 ms): on its own that was worse than 0.03 s on
    /// real recordings.
    #[test]
    fn the_level_release_is_the_iec_fast_fall() {
        assert_eq!(LEVEL_RELEASE, 0.125);
        assert_eq!(LEVEL_ATTACK, 0.03);
    }

    #[test]
    fn precomputed_bands_and_cached_hann_match_reference_bit_for_bit() {
        let mut a = Analyzer::new(44_100);
        let mut peak_db = -60.0f32;
        let dt = 1.0 / 60.0;

        for (phase, rate) in [(0usize, 44_100u32), (1usize, 48_000u32)] {
            if phase > 0 {
                a.set_sample_rate(rate);
            }
            let pcm = clicks(0.25, 6.0);
            for (step, frame) in pcm.chunks(800 * 2).enumerate() {
                a.push(frame, 2);
                let _levels = a.update(dt);
                let hz_per_bin = rate as f32 / FFT_SIZE as f32;
                let mut ref_row = [0.0f32; SPECTRUM_WIDTH];
                let mut frame_peak = f32::MIN;
                for (k, value) in ref_row.iter_mut().enumerate() {
                    let edge = |k: f32| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(k / SPECTRUM_WIDTH as f32);
                    let (lo, hi) = (
                        edge(k as f32) / hz_per_bin,
                        edge(k as f32 + 1.0) / hz_per_bin,
                    );
                    let (lo_bin, hi_bin) = (lo.ceil() as usize, hi.floor() as usize);
                    let p = if hi_bin > lo_bin && hi_bin < a.power.len() {
                        a.power[lo_bin..hi_bin].iter().sum::<f32>() / (hi_bin - lo_bin) as f32
                    } else {
                        let x = (0.5 * (lo + hi)).min(a.power.len() as f32 - 1.001);
                        let i = x as usize;
                        let f = x - i as f32;
                        a.power[i] * (1.0 - f) + a.power[i + 1] * f
                    };
                    let db = 10.0 * (p + 1e-12).log10();
                    frame_peak = frame_peak.max(db);
                    *value = db;
                }
                peak_db = frame_peak.max(peak_db - PEAK_FALL_DB * dt).max(-60.0);
                let floor = peak_db - RANGE_DB;
                for (k, (&got, db)) in a.spectrum[..SPECTRUM_WIDTH].iter().zip(ref_row).enumerate()
                {
                    let want = ((db - floor) / RANGE_DB).clamp(0.0, 1.0);
                    assert_eq!(
                        got.to_bits(),
                        want.to_bits(),
                        "rate {rate} step {step} col {k}: got {got} want {want}"
                    );
                }
            }
            if !a.feel.hann.is_empty() {
                let n = a.feel.hann.len();
                for (i, &got) in a.feel.hann.iter().enumerate() {
                    let want = 0.5 - 0.5 * (TAU * i as f32 / n as f32).cos();
                    assert_eq!(got.to_bits(), want.to_bits(), "hann[{i}] mismatch");
                }
            }
        }
        assert!(a.feel.now > 0.0 && a.feel.song > 0.0);

        // Verify feed_spectrum skips the band loop without breaking levels or feel.
        a.set_feed_spectrum(&[0.0, 0.5, 1.0]);
        let before_levels = a.update(dt);
        assert!(before_levels.bass >= 0.0 && before_levels.mids >= 0.0);
        assert!(a.spectrum[0] < 0.01 && a.spectrum[SPECTRUM_WIDTH - 1] > 0.99);
    }

    #[test]
    fn pure_feed_spectrum_skips_fft_feel_and_spectrum_shift_when_pcm_clean() {
        let mut a = Analyzer::new(48_000);
        a.set_feed_spectrum(&[0.0, 0.5, 1.0]);
        for _ in 0..60 {
            let _ = a.update(1.0 / 60.0);
        }
        assert_eq!(
            a.fft_runs, 0,
            "pure feed_spectrum frames without PCM must skip the 2048-pt FFT"
        );
        assert_eq!(
            a.spectrum_shifts, 1,
            "repeated unchanged feed_spectrum frames must skip 127 KiB copy_within"
        );

        // New feed row shifts once and still skips the 2048-pt FFT.
        a.set_feed_spectrum(&[1.0, 0.5, 0.0]);
        let _ = a.update(1.0 / 60.0);
        assert_eq!(a.fft_runs, 0);
        assert_eq!(a.spectrum_shifts, 2);
        assert!(a.spectrum[0] > 0.99 && a.spectrum[SPECTRUM_WIDTH - 1] < 0.01);

        // Pushing real PCM marks pcm_dirty and runs the FFT once.
        a.push(&sine(440.0, 48_000.0, 1024), 2);
        let _ = a.update(1.0 / 60.0);
        assert_eq!(a.fft_runs, 1);
        assert_eq!(a.spectrum_shifts, 3);
    }

    #[test]
    fn feel_meter_running_span_and_clamped_measure_match_reference() {
        let mut meter = FeelMeter::new();
        let mut seed = 0x1234_5678u32;
        let bins = 128usize;

        let mut weight_at_502 = 0.0_f32;
        for step in 0..2_500usize {
            let dt = if step == 500 {
                f32::NAN
            } else if step == 501 {
                -0.1
            } else {
                1.0 / 60.0 + (step % 5) as f32 * 0.001
            };
            let phase = step as f32 * 0.23;
            let mags = (0..bins).map(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let noise = (seed as f32 / u32::MAX as f32) * 0.05;
                ((phase + i as f32 * 0.1).sin() * 0.5 + 0.5) * 0.2 + noise
            });
            meter.push(mags, dt);
            let ref_span: f64 = meter.change.iter().map(|(d, _)| f64::from(*d)).sum();
            assert!(
                (meter.span_total - ref_span).abs() < 1e-6,
                "step {step}: span_total={} ref_span={ref_span}",
                meter.span_total
            );
            assert!(meter.span_total.is_finite() && meter.span_total >= 0.0);
            assert!(
                meter.since.is_finite() && meter.since >= 0.0,
                "step {step}: since poisoned: {}",
                meter.since
            );
            if step == 502 {
                weight_at_502 = meter.weight;
            }
        }
        assert!(
            meter.weight > weight_at_502,
            "measure() must continue running after NaN/negative dt (weight {} -> {})",
            weight_at_502,
            meter.weight
        );

        // Verify clamped 0.5..=12.0 Hz bin loop matches full-slice loop bit-for-bit.
        let hz_per_bin = FEEL_RATE / FEEL_FFT as f32;
        let (mut full_w, mut full_t) = (0.0f32, 0.0f32);
        for (k, c) in meter.output.iter().enumerate() {
            let f = k as f32 * hz_per_bin;
            if (0.5..=12.0).contains(&f) {
                let p = c.norm_sqr();
                full_w += p * f.ln();
                full_t += p;
            }
        }
        let min_bin = (0.5 / hz_per_bin).floor() as usize;
        let max_bin = ((12.0 / hz_per_bin).ceil() as usize + 1).min(meter.output.len());
        let (mut clamp_w, mut clamp_t) = (0.0f32, 0.0f32);
        for (offset, c) in meter.output[min_bin.min(max_bin)..max_bin]
            .iter()
            .enumerate()
        {
            let k = min_bin + offset;
            let f = k as f32 * hz_per_bin;
            if (0.5..=12.0).contains(&f) {
                let p = c.norm_sqr();
                clamp_w += p * f.ln();
                clamp_t += p;
            }
        }
        assert_eq!(clamp_w.to_bits(), full_w.to_bits());
        assert_eq!(clamp_t.to_bits(), full_t.to_bits());
        assert!(
            max_bin - min_bin < meter.output.len() / 3,
            "clamped range {}..{} should skip >2/3 of {} bins",
            min_bin,
            max_bin,
            meter.output.len()
        );
        assert!(meter.now > 0.0 && meter.song > 0.0);
    }
}
