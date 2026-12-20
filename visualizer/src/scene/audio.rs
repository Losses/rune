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

/// How fast the music sounds, as the chart analyzer measures it (`feel` in the prototype): the
/// log-frequency centroid of the modulation spectrum (0.5 to 12 Hz) of the spectrum's positive
/// change over the last 8 s. About 3 Hz for a ballad, 5 for pop, 7 for drum and bass. The song's
/// own speed is the average since the song began, weighted by how much the music moves, as the
/// chart weighs it: a quiet intro counts for little.
struct FeelMeter {
    last: Vec<f32>,
    /// (seconds since the frame before, change) per frame, oldest first.
    change: VecDeque<(f32, f32)>,
    since: f32,
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    output: Vec<realfft_num_complex::Complex<f32>>,
    now: f32,
    song: f32,
    /// The weighted sum of the measures since the song began, and their weight.
    sum: f32,
    weight: f32,
}

impl FeelMeter {
    fn new() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FEEL_FFT);
        Self {
            last: Vec::new(),
            change: VecDeque::new(),
            since: 0.0,
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            fft,
            now: 0.0,
            song: 0.0,
            sum: 0.0,
            weight: 0.0,
        }
    }

    /// A new song: forget the old one.
    fn restart(&mut self) {
        self.change.clear();
        self.since = 0.0;
        self.now = 0.0;
        self.song = 0.0;
        self.sum = 0.0;
        self.weight = 0.0;
    }

    /// One frame: the magnitudes up to the top frequency, `dt` seconds after the last.
    fn push(&mut self, magnitudes: impl Iterator<Item = f32>, dt: f32) {
        let now: Vec<f32> = magnitudes.map(|m| (1.0 + 1000.0 * m).ln()).collect();
        if self.last.len() == now.len() {
            let change: f32 = now
                .iter()
                .zip(&self.last)
                .map(|(a, b)| (a - b).max(0.0))
                .sum();
            self.change.push_back((dt.max(1e-4), change));
        }
        self.last = now;
        let mut span: f32 = self.change.iter().map(|(dt, _)| dt).sum();
        while span > FEEL_WINDOW && self.change.len() > 1 {
            span -= self.change.pop_front().map_or(0.0, |(dt, _)| dt);
        }
        self.since += dt;
        if self.since >= FEEL_EVERY && span >= 0.5 * FEEL_WINDOW {
            self.since = 0.0;
            self.measure(span);
        }
    }

    fn measure(&mut self, span: f32) {
        // Resample at a steady rate (frames come as fast as the screen draws).
        let n = ((span * FEEL_RATE) as usize).min(FEEL_FFT);
        let mut t = 0.0;
        let mut samples = Vec::with_capacity(n);
        let mut frames = self.change.iter().peekable();
        let mut at = 0.0;
        let mut value = 0.0;
        for i in 0..n {
            t = i as f32 / FEEL_RATE;
            while let Some(&&(dt, change)) = frames.peek() {
                if at + dt > t {
                    break;
                }
                at += dt;
                value = change;
                frames.next();
            }
            samples.push(value);
        }
        let _ = t;
        let mean = samples.iter().sum::<f32>() / n.max(1) as f32;
        let spread =
            (samples.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n.max(1) as f32).sqrt();
        if spread < 1e-4 {
            // Silence or a held note: no news about the speed.
            return;
        }
        self.input.iter_mut().for_each(|x| *x = 0.0);
        for (i, v) in samples.iter().enumerate() {
            let hann = 0.5 - 0.5 * (TAU * i as f32 / n as f32).cos();
            self.input[i] = (v - mean) * hann;
        }
        // How much the music moves in this window: the weight of its measure in the song's.
        let activity = (self.input[..n].iter().map(|x| x * x).sum::<f32>() / n as f32).sqrt();
        let _ = self.fft.process(&mut self.input, &mut self.output);
        let hz_per_bin = FEEL_RATE / FEEL_FFT as f32;
        let (mut weighted, mut total) = (0.0f32, 0.0f32);
        for (k, c) in self.output.iter().enumerate() {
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

pub struct Analyzer {
    sample_rate: f32,
    /// The latest stereo frames, oldest first.
    recent: VecDeque<[f32; 2]>,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    input: Vec<f32>,
    output: Vec<realfft_num_complex::Complex<f32>>,
    /// Row-major, row 0 the newest.
    pub spectrum: Vec<f32>,
    pub waveform: Vec<[f32; 2]>,
    peak_db: f32,
    level: [f32; 3],
    average: [f32; 3],
    feel: FeelMeter,
    feed_spectrum: Option<Vec<f32>>,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        let window = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (TAU * i as f32 / FFT_SIZE as f32).cos())
            .collect();
        Self {
            sample_rate: sample_rate.max(1) as f32,
            recent: VecDeque::with_capacity(FFT_SIZE),
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            fft,
            window,
            spectrum: vec![0.0; SPECTRUM_WIDTH * SPECTRUM_ROWS],
            waveform: vec![[0.0; 2]; WAVEFORM_WIDTH],
            peak_db: -60.0,
            level: [0.0; 3],
            average: [0.0; 3],
            feel: FeelMeter::new(),
            feed_spectrum: None,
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
        self.recent.clear();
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
    }

    pub fn clear_feed_spectrum(&mut self) {
        self.feed_spectrum = None;
    }

    /// One frame `dt` seconds after the last: a new spectrum row, the waveform and the levels.
    pub fn update(&mut self, dt: f32) -> Levels {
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
        let _ = self.fft.process(&mut self.input, &mut self.output);
        // Power per bin, scaled so a full-scale sine is about 0 dB.
        let norm = 4.0 / (FFT_SIZE as f32 * FFT_SIZE as f32 * 0.25);
        let power: Vec<f32> = self.output.iter().map(|c| c.norm_sqr() * norm).collect();
        let hz_per_bin = self.sample_rate / FFT_SIZE as f32;
        let top = ((FEEL_TOP_HZ / hz_per_bin) as usize).min(self.output.len());
        // Magnitudes on the chart analyzer's scale: a full-scale sine is about 1.
        let scale = 4.0 / FFT_SIZE as f32;
        self.feel
            .push(self.output[..top].iter().map(|c| c.norm() * scale), dt);

        self.spectrum
            .copy_within(0..SPECTRUM_WIDTH * (SPECTRUM_ROWS - 1), SPECTRUM_WIDTH);
        let mut row = [0.0f32; SPECTRUM_WIDTH];
        let mut frame_peak = f32::MIN;
        for (k, value) in row.iter_mut().enumerate() {
            let edge = |k: f32| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(k / SPECTRUM_WIDTH as f32);
            let (lo, hi) = (
                edge(k as f32) / hz_per_bin,
                edge(k as f32 + 1.0) / hz_per_bin,
            );
            let (a, b) = (lo.ceil() as usize, hi.floor() as usize);
            let p = if b > a && b < power.len() {
                power[a..b].iter().sum::<f32>() / (b - a) as f32
            } else {
                // Narrower than a bin: interpolate at the middle.
                let x = (0.5 * (lo + hi)).min(power.len() as f32 - 1.001);
                let i = x as usize;
                let f = x - i as f32;
                power[i] * (1.0 - f) + power[i + 1] * f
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
        }

        let start = self.recent.len().saturating_sub(WAVEFORM_WIDTH);
        let pad = WAVEFORM_WIDTH - (self.recent.len() - start);
        for (i, w) in self.waveform.iter_mut().enumerate() {
            *w = if i < pad {
                [0.0; 2]
            } else {
                self.recent[start + i - pad]
            };
        }

        let mut levels = [0.0f32; 3];
        for (band, (lo, hi)) in BANDS.iter().enumerate() {
            let a = (lo / hz_per_bin).ceil() as usize;
            let b = ((hi / hz_per_bin).floor() as usize).min(power.len());
            let now: f32 = power[a.min(b)..b].iter().sum();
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
}
