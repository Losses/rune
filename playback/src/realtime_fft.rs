//! Real-time audio spectrum analyzer for the playback bar and remote visualizer feed.
//!
//! Decoded PCM is copied on the audio thread through a dedicated [`PcmTap`] (zero allocations,
//! zero locks when disabled) and consumed by a single persistent worker thread that reuses one
//! planned FFT and preallocated buffers.

use std::{
    f32::consts::PI,
    sync::{Arc, Condvar, Mutex, PoisonError, atomic::Ordering},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use rodio::Source;
use rtrb::Consumer;
use rustfft::{Fft, FftPlanner, num_complex::Complex};
use simple_channel::{SimpleChannel, SimpleReceiver, SimpleSender};

use crate::pcm_tap::{PcmTap, PcmTapSource};

/// Number of mono samples in each sliding FFT window.
pub const FFT_SIZE: usize = 2048;
/// Number of log-spaced positive-frequency spectrum bands emitted per frame.
pub const SPECTRUM_BANDS: usize = 256;
/// Lower edge of the emitted spectrum, in Hz.
pub const LOW_HZ: f32 = 30.0;
/// Upper edge of the emitted spectrum, in Hz.
pub const HIGH_HZ: f32 = 16_000.0;

const DEFAULT_SAMPLE_RATE: u32 = 44_100;
/// Dynamic range shown below the decaying peak reference, in dB.
const RANGE_DB: f32 = 54.0;
/// Minimum peak reference in dB, anchoring the noise floor at `MIN_PEAK_DB - RANGE_DB` (-72 dB).
const MIN_PEAK_DB: f32 = -18.0;
/// Decay rate of the peak reference, in dB per second.
const PEAK_FALL_DB_PER_SEC: f32 = 6.0;
/// Cadence at which the persistent worker drains the PCM tap while enabled (~62.5 Hz).
const FFT_TICK_INTERVAL: Duration = Duration::from_millis(16);

const NUTTALL_A0: f32 = 0.355768;
const NUTTALL_A1: f32 = 0.487396;
const NUTTALL_A2: f32 = 0.144232;
const NUTTALL_A3: f32 = 0.012604;

/// Builds a periodic Nuttall window of length `window_size` for time-domain windowing before FFT.
pub fn build_nuttall_window(window_size: usize) -> Vec<f32> {
    if window_size == 0 {
        return Vec::new();
    }
    if window_size == 1 {
        return vec![1.0];
    }
    let denom = window_size as f32;
    (0..window_size)
        .map(|n| {
            let factor = 2.0 * PI * n as f32 / denom;
            NUTTALL_A0 - NUTTALL_A1 * factor.cos() + NUTTALL_A2 * (2.0 * factor).cos()
                - NUTTALL_A3 * (3.0 * factor).cos()
        })
        .collect()
}

/// Returns the log-spaced band index in `0..bands` containing `hz`, if `hz` lies within
/// `[LOW_HZ, HIGH_HZ]`.
#[cfg(test)]
fn band_for_frequency(hz: f32, bands: usize) -> Option<usize> {
    if bands == 0 || !(LOW_HZ..=HIGH_HZ).contains(&hz) {
        return None;
    }
    let pos = bands as f32 * (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln();
    Some((pos.floor() as usize).min(bands - 1))
}

#[inline]
fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() { sample } else { 0.0 }
}

/// Synchronous DSP core that maintains a sliding mono PCM window and computes log-spaced,
/// dB-normalized positive-frequency spectrum frames without per-frame FFT planning or scratch
/// allocations.
pub(crate) struct SpectrumAnalyzer {
    fft_size: usize,
    bands: usize,
    sample_rate: u32,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    power_scale: f32,
    band_edges_hz: Vec<f32>,
    fft_buf: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    power: Vec<f32>,
    band_db: Vec<f32>,
    ring: Vec<f32>,
    ring_pos: usize,
    ring_filled: usize,
    peak_db: f32,
}

impl SpectrumAnalyzer {
    /// Creates an analyzer with the default [`FFT_SIZE`] and [`SPECTRUM_BANDS`].
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self::with_config(FFT_SIZE, SPECTRUM_BANDS, sample_rate)
    }

    /// Creates an analyzer with custom FFT size and output band count.
    pub(crate) fn with_config(fft_size: usize, bands: usize, sample_rate: u32) -> Self {
        let fft_size = fft_size.max(2);
        let bands = bands.max(1);
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(fft_size);
        let scratch_len = fft.get_inplace_scratch_len();
        let window = build_nuttall_window(fft_size);
        let coherent_gain = window.iter().sum::<f32>() / fft_size as f32;
        let denom = fft_size as f32 * coherent_gain;
        let power_scale = if denom > 0.0 {
            4.0 / (denom * denom)
        } else {
            0.0
        };
        let ratio = HIGH_HZ / LOW_HZ;
        let band_edges_hz = (0..=bands)
            .map(|k| LOW_HZ * ratio.powf(k as f32 / bands as f32))
            .collect();

        Self {
            fft_size,
            bands,
            sample_rate: sample_rate.max(1),
            fft,
            window,
            power_scale,
            band_edges_hz,
            fft_buf: vec![Complex::new(0.0, 0.0); fft_size],
            scratch: vec![Complex::new(0.0, 0.0); scratch_len],
            power: vec![0.0; fft_size / 2 + 1],
            band_db: vec![f32::NEG_INFINITY; bands],
            ring: vec![0.0; fft_size],
            ring_pos: 0,
            ring_filled: 0,
            peak_db: MIN_PEAK_DB,
        }
    }

    /// Updates the sample rate and clears buffered samples from the old rate.
    pub(crate) fn set_sample_rate(&mut self, sample_rate: u32) {
        let rate = sample_rate.max(1);
        if rate != self.sample_rate {
            self.sample_rate = rate;
            self.reset_window();
        }
    }

    /// Clears only the sliding PCM window while keeping the decaying peak reference.
    pub(crate) fn reset_window(&mut self) {
        self.ring.fill(0.0);
        self.ring_pos = 0;
        self.ring_filled = 0;
    }

    /// Clears both the sliding PCM window and the decaying peak reference.
    pub(crate) fn reset(&mut self) {
        self.reset_window();
        self.peak_db = MIN_PEAK_DB;
    }

    /// Appends interleaved PCM frames, downmixing to mono and sanitizing non-finite values.
    ///
    /// When more than `fft_size` frames arrive at once, only the most recent `fft_size` frames
    /// are kept. Returns the number of frames ingested into the sliding window.
    pub(crate) fn push_interleaved(&mut self, interleaved: &[f32], channels: usize) -> usize {
        let channels = channels.max(1);
        let total_frames = interleaved.len() / channels;
        if total_frames == 0 {
            return 0;
        }
        let skip_frames = total_frames.saturating_sub(self.fft_size);
        let slice = &interleaved[skip_frames * channels..total_frames * channels];
        let inv_channels = 1.0 / channels as f32;

        for frame in slice.chunks_exact(channels) {
            let mut sum = 0.0_f32;
            for &sample in frame {
                sum += sanitize_sample(sample);
            }
            self.ring[self.ring_pos] = sum * inv_channels;
            self.ring_pos += 1;
            if self.ring_pos == self.fft_size {
                self.ring_pos = 0;
            }
            if self.ring_filled < self.fft_size {
                self.ring_filled += 1;
            }
        }
        total_frames - skip_frames
    }

    /// Computes one spectrum frame in `0.0..=1.0` from the current sliding window.
    pub(crate) fn compute(&mut self, dt_secs: f32) -> Vec<f32> {
        if self.ring_filled == 0 {
            return vec![0.0; self.bands];
        }

        // Compute window-weighted DC mean so constant DC is removed completely without introducing
        // artificial DC leakage from non-integer-cycle AC tones.
        let pad = self.fft_size - self.ring_filled;
        let (weighted_sum, weight_sum) = if pad == 0 {
            let tail = &self.ring[self.ring_pos..];
            let head = &self.ring[..self.ring_pos];
            let mut w_sample = 0.0_f32;
            let mut w_total = 0.0_f32;
            let mut idx = 0;
            for &sample in tail {
                let w = self.window[idx];
                w_sample += sample * w;
                w_total += w;
                idx += 1;
            }
            for &sample in head {
                let w = self.window[idx];
                w_sample += sample * w;
                w_total += w;
                idx += 1;
            }
            (w_sample, w_total)
        } else {
            let mut w_sample = 0.0_f32;
            let mut w_total = 0.0_f32;
            for i in 0..self.ring_filled {
                let w = self.window[pad + i];
                w_sample += self.ring[i] * w;
                w_total += w;
            }
            (w_sample, w_total)
        };
        let mean = if weight_sum > 0.0 {
            weighted_sum / weight_sum
        } else {
            0.0
        };

        // Apply the Nuttall window in the time domain BEFORE the FFT, ordered oldest to newest.
        if pad == 0 {
            let tail = &self.ring[self.ring_pos..];
            let head = &self.ring[..self.ring_pos];
            let mut idx = 0;
            for &sample in tail {
                self.fft_buf[idx] = Complex::new((sample - mean) * self.window[idx], 0.0);
                idx += 1;
            }
            for &sample in head {
                self.fft_buf[idx] = Complex::new((sample - mean) * self.window[idx], 0.0);
                idx += 1;
            }
        } else {
            for slot in &mut self.fft_buf[..pad] {
                *slot = Complex::new(0.0, 0.0);
            }
            for i in 0..self.ring_filled {
                let dst = pad + i;
                let sample = self.ring[i] - mean;
                self.fft_buf[dst] = Complex::new(sample * self.window[dst], 0.0);
            }
        }

        self.fft
            .process_with_scratch(&mut self.fft_buf, &mut self.scratch);

        // Compute power of positive-frequency bins only (0..=fft_size/2).
        let max_bin = self.fft_size / 2;
        self.power[0] = 0.0;
        for k in 1..max_bin {
            let p = self.fft_buf[k].norm_sqr() * self.power_scale;
            self.power[k] = if p.is_finite() { p } else { 0.0 };
        }
        // Nyquist bin has no conjugate mirror, so its one-sided power has factor 1/4 of interior bins.
        let nyquist_p = self.fft_buf[max_bin].norm_sqr() * self.power_scale * 0.25;
        self.power[max_bin] = if nyquist_p.is_finite() {
            nyquist_p
        } else {
            0.0
        };

        // Map positive-frequency power bins to log-spaced audible bands.
        let sample_rate = self.sample_rate as f32;
        let hz_per_bin = sample_rate / self.fft_size as f32;
        let nyquist = sample_rate * 0.5;
        let max_bin_f = max_bin as f32;

        let mut frame_peak = f32::NEG_INFINITY;
        for k in 0..self.bands {
            let lo_hz = self.band_edges_hz[k];
            let hi_hz = self.band_edges_hz[k + 1];
            let band_power = if lo_hz >= nyquist {
                0.0
            } else {
                let lo_bin = (lo_hz / hz_per_bin).clamp(0.0, max_bin_f);
                let hi_bin = (hi_hz.min(nyquist) / hz_per_bin).clamp(lo_bin, max_bin_f);
                let a = lo_bin.ceil() as usize;
                let b = (hi_bin.floor() as usize).min(max_bin);
                if a <= b {
                    let sum: f32 = self.power[a..=b].iter().sum();
                    sum / (b - a + 1) as f32
                } else {
                    let mid = (0.5 * (lo_bin + hi_bin)).clamp(0.0, max_bin_f);
                    let i = (mid.floor() as usize).min(max_bin.saturating_sub(1));
                    let frac = (mid - i as f32).clamp(0.0, 1.0);
                    self.power[i] * (1.0 - frac) + self.power[i + 1] * frac
                }
            };

            let db = if band_power > 0.0 && band_power.is_finite() {
                10.0 * band_power.log10()
            } else {
                f32::NEG_INFINITY
            };
            if db > frame_peak {
                frame_peak = db;
            }
            self.band_db[k] = db;
        }

        let dt = if dt_secs.is_finite() {
            dt_secs.max(0.0)
        } else {
            0.0
        };
        let decayed_peak = (self.peak_db - PEAK_FALL_DB_PER_SEC * dt).max(MIN_PEAK_DB);
        self.peak_db = if frame_peak.is_finite() {
            frame_peak.max(decayed_peak)
        } else {
            decayed_peak
        };
        let floor_db = self.peak_db - RANGE_DB;

        self.band_db
            .iter()
            .map(|&db| {
                if db.is_finite() {
                    ((db - floor_db) / RANGE_DB).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            })
            .collect()
    }
}

struct WorkerControl {
    enabled: bool,
    shutdown: bool,
    reset_pending: bool,
}

/// Real-time spectrum producer driven by a dedicated lock-free [`PcmTap`] and a single
/// persistent background worker thread.
pub struct RealTimeFFT {
    tap: Arc<PcmTap>,
    fft_result_tx: SimpleSender<Vec<f32>>,
    control: Arc<(Mutex<WorkerControl>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl RealTimeFFT {
    /// Creates a new `RealTimeFFT` instance, initially disabled with no worker thread spawned
    /// until enabled.
    pub fn new() -> Self {
        let (fft_result_tx, _) = SimpleChannel::channel(30);
        Self {
            tap: PcmTap::new(),
            fft_result_tx,
            control: Arc::new((
                Mutex::new(WorkerControl {
                    enabled: false,
                    shutdown: false,
                    reset_pending: false,
                }),
                Condvar::new(),
            )),
            worker: Mutex::new(None),
        }
    }

    /// Wraps a decoded audio [`Source`] so its PCM feeds this spectrum analyzer whenever enabled.
    pub fn wrap_source<S: Source>(&self, source: S) -> PcmTapSource<S> {
        self.tap.wrap(source)
    }

    /// Enables or disables realtime FFT capture and computation.
    ///
    /// Disabling immediately stops audio-thread tapping and parks the worker thread after
    /// draining stale samples and resetting analyzer state.
    pub fn set_enabled(&self, enabled: bool) {
        if enabled {
            self.ensure_worker_started();
        }
        let (lock, cvar) = &*self.control;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.enabled == enabled {
            return;
        }
        state.enabled = enabled;
        if enabled {
            self.tap.set_enabled(true);
        } else {
            self.tap.set_enabled(false);
            state.reset_pending = true;
        }
        cvar.notify_all();
    }

    /// Returns whether realtime FFT capture is currently enabled.
    #[cfg(test)]
    pub fn is_enabled(&self) -> bool {
        self.tap.is_enabled()
    }

    /// Requests that the worker clear its sliding PCM window and decaying peak state.
    pub fn reset(&self) {
        let (lock, cvar) = &*self.control;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        state.reset_pending = true;
        if state.enabled {
            cvar.notify_all();
        }
    }

    /// Subscribes to emitted spectrum frames (`SPECTRUM_BANDS` values in `0.0..=1.0`).
    pub fn subscribe(&self) -> SimpleReceiver<Vec<f32>> {
        self.fft_result_tx.subscribe()
    }

    fn ensure_worker_started(&self) {
        let mut slot = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_some() {
            return;
        }
        let tap = Arc::clone(&self.tap);
        let tx = self.fft_result_tx.clone();
        let control = Arc::clone(&self.control);
        let handle = thread::Builder::new()
            .name("rune-realtime-fft".to_string())
            .spawn(move || run_worker(tap, tx, control))
            .expect("failed to spawn realtime FFT worker thread");
        *slot = Some(handle);
    }
}

impl Default for RealTimeFFT {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for RealTimeFFT {
    fn drop(&mut self) {
        self.tap.set_enabled(false);
        {
            let (lock, cvar) = &*self.control;
            let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
            state.enabled = false;
            state.shutdown = true;
            cvar.notify_all();
        }
        if let Some(handle) = self
            .worker
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = handle.join();
        }
    }
}

fn refresh_consumer(tap: &PcmTap, consumer: &mut Option<Consumer<f32>>) -> bool {
    let needs_new = consumer.as_ref().is_none_or(Consumer::is_abandoned);
    if needs_new {
        *consumer = tap.take_consumer();
        true
    } else {
        false
    }
}

fn drain_consumer(consumer: &mut Consumer<f32>, out: &mut Vec<f32>) {
    let available = consumer.slots();
    if available == 0 {
        return;
    }
    if let Ok(chunk) = consumer.read_chunk(available) {
        let (first, second) = chunk.as_slices();
        out.extend_from_slice(first);
        out.extend_from_slice(second);
        chunk.commit_all();
    }
}

fn discard_consumer(tap: &PcmTap, consumer: &mut Option<Consumer<f32>>) {
    if tap.is_enabled() {
        return;
    }
    let _ = refresh_consumer(tap, consumer);
    if let Some(c) = consumer.as_mut() {
        let available = c.slots();
        if available > 0
            && let Ok(chunk) = c.read_chunk(available)
        {
            chunk.commit_all();
        }
    }
}

fn run_worker(
    tap: Arc<PcmTap>,
    fft_result_tx: SimpleSender<Vec<f32>>,
    control: Arc<(Mutex<WorkerControl>, Condvar)>,
) {
    let mut consumer = tap.take_consumer();
    let mut analyzer = SpectrumAnalyzer::new(DEFAULT_SAMPLE_RATE);
    let mut pcm_scratch = Vec::with_capacity(4096);
    let mut last_frame = Instant::now();

    let (lock, cvar) = &*control;
    loop {
        let needs_reset = {
            let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if state.shutdown {
                    return;
                }
                if !state.enabled {
                    let reset = state.reset_pending;
                    state.reset_pending = false;
                    drop(state);
                    if reset {
                        discard_consumer(&tap, &mut consumer);
                        analyzer.reset();
                    }
                    state = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    while !state.enabled && !state.shutdown {
                        state = cvar.wait(state).unwrap_or_else(PoisonError::into_inner);
                    }
                    last_frame = Instant::now();
                    continue;
                }
                let reset = state.reset_pending;
                state.reset_pending = false;
                break reset;
            }
        };

        if needs_reset {
            analyzer.reset();
            last_frame = Instant::now();
        }

        if refresh_consumer(&tap, &mut consumer) {
            analyzer.reset_window();
        }

        pcm_scratch.clear();
        if let Some(c) = consumer.as_mut() {
            drain_consumer(c, &mut pcm_scratch);
        }

        if !pcm_scratch.is_empty() {
            let sample_rate = tap.sample_rate().load(Ordering::Relaxed);
            if sample_rate > 0 {
                analyzer.set_sample_rate(sample_rate);
            }
            let channels = tap.channels().load(Ordering::Relaxed).max(1) as usize;
            analyzer.push_interleaved(&pcm_scratch, channels);

            let now = Instant::now();
            let dt = now.duration_since(last_frame).as_secs_f32().min(1.0);
            last_frame = now;

            let spectrum = analyzer.compute(dt);
            if tap.is_enabled() {
                fft_result_tx.send(spectrum);
            }
        }

        let state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.enabled && !state.shutdown {
            let _ = cvar
                .wait_timeout(state, FFT_TICK_INTERVAL)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;
    use std::num::NonZero;
    use std::time::Duration;

    use rodio::buffer::SamplesBuffer;
    use tokio::time as tokio_time;

    use super::*;

    const DEADLINE: Duration = Duration::from_secs(5);

    fn sine_interleaved(
        hz: f32,
        sample_rate: u32,
        channels: usize,
        frames: usize,
        amplitude: f32,
    ) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * channels);
        for i in 0..frames {
            let sample = (TAU * hz * i as f32 / sample_rate as f32).sin() * amplitude;
            for _ in 0..channels {
                out.push(sample);
            }
        }
        out
    }

    fn peak_band(spectrum: &[f32]) -> (usize, f32) {
        spectrum
            .iter()
            .copied()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap()
    }

    fn pcm_source(channels: u16, sample_rate: u32, samples: Vec<f32>) -> SamplesBuffer {
        SamplesBuffer::new(
            NonZero::new(channels).unwrap(),
            NonZero::new(sample_rate).unwrap(),
            samples,
        )
    }

    #[test]
    fn pure_tones_land_at_distinct_expected_bands() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);

        let tone_1k = sine_interleaved(1_000.0, 48_000, 2, FFT_SIZE, 0.5);
        analyzer.push_interleaved(&tone_1k, 2);
        let spec_1k = analyzer.compute(1.0 / 60.0);
        let (peak_1k, val_1k) = peak_band(&spec_1k);
        let expected_1k = band_for_frequency(1_000.0, SPECTRUM_BANDS).unwrap();

        analyzer.reset();
        let tone_8k = sine_interleaved(8_000.0, 48_000, 2, FFT_SIZE, 0.5);
        analyzer.push_interleaved(&tone_8k, 2);
        let spec_8k = analyzer.compute(1.0 / 60.0);
        let (peak_8k, val_8k) = peak_band(&spec_8k);
        let expected_8k = band_for_frequency(8_000.0, SPECTRUM_BANDS).unwrap();

        assert_eq!(spec_1k.len(), SPECTRUM_BANDS);
        assert_eq!(spec_8k.len(), SPECTRUM_BANDS);
        assert!(val_1k > 0.95, "1 kHz peak too weak: {val_1k}");
        assert!(val_8k > 0.95, "8 kHz peak too weak: {val_8k}");
        assert!(
            peak_1k.abs_diff(expected_1k) <= 2,
            "1 kHz peak at band {peak_1k}, expected ~{expected_1k}"
        );
        assert!(
            peak_8k.abs_diff(expected_8k) <= 2,
            "8 kHz peak at band {peak_8k}, expected ~{expected_8k}"
        );
        assert!(
            peak_8k > peak_1k + 50,
            "8 kHz ({peak_8k}) should sit well above 1 kHz ({peak_1k})"
        );
    }

    #[test]
    fn single_tone_has_no_symmetric_mirror_peak() {
        for hz in [500.0_f32, 1_000.0, 8_000.0] {
            let mut analyzer = SpectrumAnalyzer::new(48_000);
            let pcm = sine_interleaved(hz, 48_000, 2, FFT_SIZE, 0.5);
            analyzer.push_interleaved(&pcm, 2);
            let spectrum = analyzer.compute(1.0 / 60.0);
            let (peak, peak_val) = peak_band(&spectrum);
            assert!(peak_val > 0.95, "{hz} Hz peak {peak_val}");

            let mirror = SPECTRUM_BANDS - 1 - peak;
            assert!(
                mirror.abs_diff(peak) > 10,
                "choose test tones away from center band"
            );
            assert!(
                spectrum[mirror] < 0.05,
                "{hz} Hz mirrored at band {mirror} (peak {peak}): {}",
                spectrum[mirror]
            );

            // Every band far from the true peak stays near zero (also proves Nuttall window is
            // applied in the time domain before FFT rather than after).
            let far_max = spectrum
                .iter()
                .enumerate()
                .filter(|&(idx, _)| idx.abs_diff(peak) > 12)
                .map(|(_, &v)| v)
                .fold(0.0_f32, f32::max);
            assert!(
                far_max < 0.05,
                "{hz} Hz leaked {far_max} far from peak band {peak}"
            );
        }
    }

    #[test]
    fn tone_holds_band_across_sample_rates_and_respects_nyquist() {
        let expected_2k = band_for_frequency(2_000.0, SPECTRUM_BANDS).unwrap();
        let mut analyzer = SpectrumAnalyzer::new(44_100);
        for rate in [44_100_u32, 48_000, 96_000] {
            analyzer.set_sample_rate(rate);
            let pcm = sine_interleaved(2_000.0, rate, 2, FFT_SIZE, 0.5);
            analyzer.push_interleaved(&pcm, 2);
            let spectrum = analyzer.compute(1.0 / 60.0);
            let (peak, val) = peak_band(&spectrum);
            assert!(val > 0.95, "rate {rate}: peak {val}");
            assert!(
                peak.abs_diff(expected_2k) <= 2,
                "rate {rate}: 2 kHz landed at {peak}, expected ~{expected_2k}"
            );
        }

        // Low sample rate (8 kHz -> Nyquist 4 kHz): 1 kHz lands properly and bands above 4 kHz stay 0.
        analyzer.set_sample_rate(8_000);
        let pcm = sine_interleaved(1_000.0, 8_000, 1, FFT_SIZE, 0.5);
        analyzer.push_interleaved(&pcm, 1);
        let spectrum = analyzer.compute(1.0 / 60.0);
        let (peak, _) = peak_band(&spectrum);
        let expected_1k = band_for_frequency(1_000.0, SPECTRUM_BANDS).unwrap();
        assert!(peak.abs_diff(expected_1k) <= 2);

        let above_nyquist = band_for_frequency(4_500.0, SPECTRUM_BANDS).unwrap();
        assert!(
            spectrum[above_nyquist..].iter().all(|&v| v == 0.0),
            "bands above Nyquist must be zero: {:?}",
            &spectrum[above_nyquist..]
        );
    }

    #[test]
    fn silence_and_quiet_noise_floor_do_not_blow_up() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);

        // Exact silence yields all zeros.
        analyzer.push_interleaved(&vec![0.0; FFT_SIZE * 2], 2);
        let silence = analyzer.compute(1.0 / 60.0);
        assert_eq!(silence.len(), SPECTRUM_BANDS);
        assert!(silence.iter().all(|&v| v == 0.0), "{silence:?}");

        // Pure DC offset yields all zeros (inaudible 0 Hz, no leakage into low bands).
        analyzer.reset();
        analyzer.push_interleaved(&vec![0.5; FFT_SIZE * 2], 2);
        let dc = analyzer.compute(1.0 / 60.0);
        assert!(
            dc.iter().all(|&v| v == 0.0),
            "DC leaked into spectrum: {dc:?}"
        );

        // -80 dB noise floor (amplitude 1e-4) stays at 0 instead of blowing up to 1.0.
        let floor_tone = sine_interleaved(1_000.0, 48_000, 2, FFT_SIZE, 1e-4);
        analyzer.push_interleaved(&floor_tone, 2);
        let floor_spec = analyzer.compute(1.0 / 60.0);
        let (_, floor_peak) = peak_band(&floor_spec);
        assert!(floor_peak < 0.05, "-80 dB floor blew up to {floor_peak}");

        // -54 dB signal stays well below full scale.
        let quiet_tone = sine_interleaved(1_000.0, 48_000, 2, FFT_SIZE, 0.002);
        analyzer.push_interleaved(&quiet_tone, 2);
        let quiet_spec = analyzer.compute(1.0 / 60.0);
        let (_, quiet_peak) = peak_band(&quiet_spec);
        assert!(
            quiet_peak < 0.5,
            "-54 dB tone should stay modest, got {quiet_peak}"
        );

        // Loud tone followed by fade-out decays monotonically rather than staying pinned to 1.0.
        let loud = sine_interleaved(1_000.0, 48_000, 2, FFT_SIZE, 0.8);
        analyzer.push_interleaved(&loud, 2);
        let (_, loud_peak) = peak_band(&analyzer.compute(1.0 / 60.0));
        assert!(loud_peak > 0.95, "loud peak {loud_peak}");

        let mid = sine_interleaved(1_000.0, 48_000, 2, FFT_SIZE, 0.08);
        analyzer.push_interleaved(&mid, 2);
        let (_, mid_peak) = peak_band(&analyzer.compute(1.0 / 60.0));

        let faint = sine_interleaved(1_000.0, 48_000, 2, FFT_SIZE, 0.004);
        analyzer.push_interleaved(&faint, 2);
        let (_, faint_peak) = peak_band(&analyzer.compute(1.0 / 60.0));

        assert!(
            loud_peak > mid_peak && mid_peak > faint_peak,
            "fade-out should decrease smoothly: loud={loud_peak}, mid={mid_peak}, faint={faint_peak}"
        );
    }

    #[test]
    fn non_finite_samples_do_not_panic_or_emit_nan() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);
        let mut corrupted = sine_interleaved(1_000.0, 48_000, 2, FFT_SIZE, 0.5);
        corrupted[0] = f32::NAN;
        corrupted[1] = f32::INFINITY;
        corrupted[10] = f32::NEG_INFINITY;
        analyzer.push_interleaved(&corrupted, 2);
        let spectrum = analyzer.compute(f32::NAN);
        assert_eq!(spectrum.len(), SPECTRUM_BANDS);
        assert!(
            spectrum
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
            "non-finite or out-of-range spectrum: {spectrum:?}"
        );

        // All non-finite input yields all zeros without panicking.
        analyzer.reset();
        analyzer.push_interleaved(&vec![f32::NAN; FFT_SIZE * 2], 2);
        let all_nan = analyzer.compute(1.0 / 60.0);
        assert!(all_nan.iter().all(|&v| v == 0.0));
    }

    #[tokio::test]
    async fn disabled_fft_emits_nothing_and_does_no_tap_work() {
        let fft = RealTimeFFT::new();
        assert!(!fft.is_enabled());
        let receiver = fft.subscribe();

        let pcm = sine_interleaved(1_000.0, 48_000, 2, 8_192, 0.5);
        let played: Vec<f32> = fft
            .wrap_source(pcm_source(2, 48_000, pcm.clone()))
            .collect();
        assert_eq!(played.len(), pcm.len());

        assert!(
            tokio_time::timeout(Duration::from_millis(80), receiver.recv())
                .await
                .is_err(),
            "disabled FFT must not emit spectrum frames"
        );
    }

    #[tokio::test]
    async fn worker_emits_ordered_spectra_handles_format_change_and_stops_when_idle() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true);

        // 1 kHz stereo at 48 kHz.
        let pcm_1k = sine_interleaved(1_000.0, 48_000, 2, 4_096, 0.5);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, pcm_1k)).collect();
        let spec_1k = tokio_time::timeout(DEADLINE, receiver.recv())
            .await
            .expect("timed out waiting for 1 kHz spectrum")
            .expect("channel closed");
        let (peak_1k, val_1k) = peak_band(&spec_1k);
        let expected_1k = band_for_frequency(1_000.0, SPECTRUM_BANDS).unwrap();
        assert!(val_1k > 0.9, "1 kHz peak {val_1k}");
        assert!(
            peak_1k.abs_diff(expected_1k) <= 2,
            "1 kHz at {peak_1k}, expected ~{expected_1k}"
        );

        // Drain any remaining frame from the first burst, then confirm idle emits nothing.
        while tokio_time::timeout(Duration::from_millis(60), receiver.recv())
            .await
            .is_ok()
        {}
        assert!(
            tokio_time::timeout(Duration::from_millis(100), receiver.recv())
                .await
                .is_err(),
            "idle FFT should stop emitting once PCM stops arriving"
        );

        // Format change to 8 kHz mono at 44.1 kHz.
        let pcm_8k = sine_interleaved(8_000.0, 44_100, 1, 4_096, 0.5);
        let _: Vec<f32> = fft.wrap_source(pcm_source(1, 44_100, pcm_8k)).collect();
        let spec_8k = tokio_time::timeout(DEADLINE, receiver.recv())
            .await
            .expect("timed out waiting for 8 kHz spectrum")
            .expect("channel closed");
        let (peak_8k, val_8k) = peak_band(&spec_8k);
        let expected_8k = band_for_frequency(8_000.0, SPECTRUM_BANDS).unwrap();
        assert!(val_8k > 0.9, "8 kHz peak {val_8k}");
        assert!(
            peak_8k.abs_diff(expected_8k) <= 2,
            "8 kHz at {peak_8k}, expected ~{expected_8k}"
        );

        // Disabling stops emissions and clears stale state before re-enabling.
        fft.set_enabled(false);
        tokio_time::sleep(Duration::from_millis(40)).await;
        // Drain any in-flight frame sent right before disable took effect.
        while tokio_time::timeout(Duration::from_millis(30), receiver.recv())
            .await
            .is_ok()
        {}

        let pcm_ignored = sine_interleaved(500.0, 48_000, 2, 4_096, 0.5);
        let _: Vec<f32> = fft
            .wrap_source(pcm_source(2, 48_000, pcm_ignored))
            .collect();
        assert!(
            tokio_time::timeout(Duration::from_millis(80), receiver.recv())
                .await
                .is_err(),
            "FFT must not emit while disabled"
        );

        // Re-enable and feed silence: stale 8 kHz tone from before disable must not leak through.
        fft.set_enabled(true);
        let silence = vec![0.0_f32; 4_096 * 2];
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, silence)).collect();
        let after_reenable = tokio_time::timeout(DEADLINE, receiver.recv())
            .await
            .expect("timed out waiting for post-reenable spectrum")
            .expect("channel closed");
        assert!(
            after_reenable.iter().all(|&v| v == 0.0),
            "stale audio leaked across disable/re-enable: {after_reenable:?}"
        );
    }
}
