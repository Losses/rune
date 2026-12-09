//! Real-time audio spectrum analyzer for the playback bar and remote visualizer feed.
//!
//! Decoded PCM is copied on the audio thread through a dedicated lock-free chunk ring
//! ([`FftTapSource`]) with zero copying, allocations, or locks when disabled (only a single
//! relaxed atomic load per sample), and consumed by a single persistent worker thread that reuses
//! one planned FFT and preallocated buffers.

use std::{
    f32::consts::PI,
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use rodio::{ChannelCount, Sample, SampleRate, Source, source::SeekError};
use rtrb::{Consumer, Producer, RingBuffer};
use rustfft::{Fft, FftPlanner, num_complex::Complex};
use simple_channel::{SimpleChannel, SimpleReceiver, SimpleSender};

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
/// Cadence at which the persistent worker drains the PCM ring while enabled (~62.5 Hz).
const FFT_TICK_INTERVAL: Duration = Duration::from_millis(16);
/// Safety-net wakeup interval while enabled with no incoming PCM (e.g., stopped or paused).
const FFT_IDLE_WAIT: Duration = Duration::from_secs(2);

/// Interleaved samples staged per lock-free ring chunk (~5.3 ms at 48 kHz stereo).
const CHUNK_SAMPLES: usize = 512;
/// Number of preallocated chunks in the SPSC ring (~340 ms at 48 kHz stereo).
const RING_CHUNKS: usize = 64;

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

/// Fixed-size interleaved PCM batch carrying its own format metadata and epoch tag so the worker
/// never interprets samples under a mismatched format or emits pre-reset/pre-seek/old-track PCM.
struct PcmChunk {
    samples: [f32; CHUNK_SAMPLES],
    len: u16,
    channels: u16,
    sample_rate: u32,
    epoch: u64,
}

struct FftTap {
    enabled: AtomicBool,
    /// Monotonically incremented on disable, re-enable, explicit reset, source wrap, and seek.
    /// Any queued chunk with `chunk.epoch != current_epoch` is discarded by the worker.
    epoch: AtomicU64,
    /// Monotonically incremented on each `wrap` so superseded sources stop pushing immediately.
    source_id: AtomicU64,
    /// Set by the worker while parked with an empty ring so the audio thread only notifies on
    /// idle-to-active transitions instead of every chunk.
    worker_idle: AtomicBool,
    /// Set by the audio thread when waking an idle worker to close the check-before-wait window.
    pending_wake: AtomicBool,
    control: Arc<(Mutex<WorkerControl>, Condvar)>,
    producer: Mutex<Producer<PcmChunk>>,
    consumer: Mutex<Option<Consumer<PcmChunk>>>,
}

impl FftTap {
    fn new(control: Arc<(Mutex<WorkerControl>, Condvar)>) -> Arc<Self> {
        let (producer, consumer) = RingBuffer::new(RING_CHUNKS);
        Arc::new(Self {
            enabled: AtomicBool::new(false),
            epoch: AtomicU64::new(1),
            source_id: AtomicU64::new(0),
            worker_idle: AtomicBool::new(false),
            pending_wake: AtomicBool::new(false),
            control,
            producer: Mutex::new(producer),
            consumer: Mutex::new(Some(consumer)),
        })
    }

    fn wake_if_idle(&self) {
        if self.worker_idle.load(Ordering::Acquire) {
            self.pending_wake.store(true, Ordering::Release);
            let (lock, cvar) = &*self.control;
            if let Ok(_guard) = lock.try_lock() {
                self.worker_idle.store(false, Ordering::Release);
                cvar.notify_one();
            } else {
                cvar.notify_one();
            }
        }
    }

    #[inline]
    fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    #[inline]
    fn current_epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    fn advance_epoch(&self) -> u64 {
        self.epoch.fetch_add(1, Ordering::AcqRel) + 1
    }

    #[inline]
    fn current_source_id(&self) -> u64 {
        self.source_id.load(Ordering::Acquire)
    }

    fn take_consumer(&self) -> Option<Consumer<PcmChunk>> {
        self.consumer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn wrap<S: Source>(self: &Arc<Self>, source: S) -> FftTapSource<S> {
        let source_id = self.source_id.fetch_add(1, Ordering::AcqRel) + 1;
        let epoch = self.advance_epoch();
        FftTapSource {
            staged_channels: source.channels().get().max(1),
            staged_sample_rate: source.sample_rate().get(),
            inner: source,
            tap: Arc::clone(self),
            staged: [0.0; CHUNK_SAMPLES],
            len: 0,
            staged_epoch: epoch,
            position: 0,
            active: false,
            source_id,
        }
    }
}

/// A [`Source`] wrapper that copies whole interleaved frames with paired format and epoch metadata
/// into [`RealTimeFFT`]'s lock-free ring while capture is enabled.
///
/// While disabled, `next()` performs only a single relaxed atomic load per sample with zero
/// copying, allocations, or locks.
pub struct FftTapSource<S: Source> {
    inner: S,
    tap: Arc<FftTap>,
    staged: [f32; CHUNK_SAMPLES],
    len: usize,
    staged_channels: u16,
    staged_sample_rate: u32,
    staged_epoch: u64,
    /// Index of the next sample within its frame (0 = first channel).
    position: u16,
    /// Staging has started at a frame boundary for the current epoch and format.
    active: bool,
    /// Monotonic identifier of this wrapped source; older sources stop pushing once superseded.
    source_id: u64,
}

impl<S: Source> FftTapSource<S> {
    fn flush(&mut self) {
        if self.len == 0 {
            return;
        }
        let channels = usize::from(self.staged_channels.max(1));
        let whole_len = self.len - (self.len % channels);
        if whole_len > 0
            && self.tap.is_enabled()
            && self.source_id == self.tap.current_source_id()
            && self.staged_epoch == self.tap.current_epoch()
            && let Ok(mut producer) = self.tap.producer.try_lock()
            && self.source_id == self.tap.current_source_id()
            && self.staged_epoch == self.tap.current_epoch()
            && producer
                .push(PcmChunk {
                    samples: self.staged,
                    len: whole_len as u16,
                    channels: self.staged_channels,
                    sample_rate: self.staged_sample_rate,
                    epoch: self.staged_epoch,
                })
                .is_ok()
        {
            self.tap.wake_if_idle();
        }
        self.len = 0;
    }
}

impl<S: Source> Iterator for FftTapSource<S> {
    type Item = Sample;

    fn next(&mut self) -> Option<Self::Item> {
        let Some(sample) = self.inner.next() else {
            self.flush();
            return None;
        };
        let channels = self.inner.channels().get().max(1);
        if !self.tap.is_enabled() || usize::from(channels) > CHUNK_SAMPLES {
            self.active = false;
            self.len = 0;
        } else {
            let sample_rate = self.inner.sample_rate().get();
            let epoch = self.tap.current_epoch();
            if self.active
                && (self.staged_epoch != epoch
                    || self.staged_channels != channels
                    || self.staged_sample_rate != sample_rate)
            {
                if self.staged_epoch == epoch && self.position == 0 {
                    self.flush();
                } else {
                    self.len = 0;
                }
                self.active = false;
            }
            if self.active || self.position == 0 {
                if !self.active {
                    self.active = true;
                    self.len = 0;
                    self.staged_channels = channels;
                    self.staged_sample_rate = sample_rate;
                    self.staged_epoch = epoch;
                }
                self.staged[self.len] = sample;
                self.len += 1;
                // Flush when the next whole frame would not fit, so chunks never split a frame.
                if self.position + 1 == channels && self.len + usize::from(channels) > CHUNK_SAMPLES
                {
                    self.flush();
                }
            }
        }
        self.position = (self.position + 1) % channels;
        Some(sample)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<S: Source> Source for FftTapSource<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let result = self.inner.try_seek(pos);
        if result.is_ok() {
            // Rodio's seekable sources preserve the sub-frame channel phase (`self.position`),
            // so keep `self.position` intact while discarding staged samples and deactivating
            // capture until the next complete frame starts at channel 0.
            self.len = 0;
            self.active = false;
            if self.source_id == self.tap.current_source_id() {
                self.tap.advance_epoch();
            }
        }
        result
    }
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

/// A computed spectrum frame paired with the capture epoch it was produced under so consumers
/// can drop stale frames already queued across a stop, seek, disable, or track switch.
#[derive(Debug, Clone)]
pub struct SpectrumFrame {
    pub epoch: u64,
    pub values: Vec<f32>,
}

struct WorkerControl {
    enabled: bool,
    shutdown: bool,
    #[cfg(test)]
    paused: bool,
    #[cfg(test)]
    worker_parked: bool,
}

/// Real-time spectrum producer driven by a dedicated lock-free chunk ring and a single
/// persistent background worker thread.
pub struct RealTimeFFT {
    tap: Arc<FftTap>,
    fft_result_tx: SimpleSender<SpectrumFrame>,
    control: Arc<(Mutex<WorkerControl>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl RealTimeFFT {
    /// Creates a new `RealTimeFFT` instance, initially disabled with no worker thread spawned
    /// until enabled.
    pub fn new() -> Self {
        let (fft_result_tx, _) = SimpleChannel::channel(30);
        let control = Arc::new((
            Mutex::new(WorkerControl {
                enabled: false,
                shutdown: false,
                #[cfg(test)]
                paused: false,
                #[cfg(test)]
                worker_parked: false,
            }),
            Condvar::new(),
        ));
        Self {
            tap: FftTap::new(Arc::clone(&control)),
            fft_result_tx,
            control,
            worker: Mutex::new(None),
        }
    }

    /// Wraps a decoded audio [`Source`] so its PCM feeds this spectrum analyzer whenever enabled.
    ///
    /// Installing a new source invalidates any previously wrapped source, discards queued PCM from
    /// the previous track, and resets the analyzer window and peak reference at the track boundary.
    pub fn wrap_source<S: Source>(&self, source: S) -> FftTapSource<S> {
        self.tap.wrap(source)
    }

    /// Enables or disables realtime FFT capture and computation.
    ///
    /// Returns an error if the OS refuses to spawn the persistent worker thread, leaving capture
    /// disabled rather than panicking. Disabling immediately stops audio-thread tapping,
    /// invalidates any queued PCM, and parks the worker thread after resetting analyzer state.
    pub fn set_enabled(&self, enabled: bool) -> Result<()> {
        if enabled {
            self.ensure_worker_started()?;
        }
        let (lock, cvar) = &*self.control;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.enabled == enabled {
            return Ok(());
        }
        state.enabled = enabled;
        if enabled {
            // Advance epoch BEFORE enabling so any samples still queued from before disable carry
            // an older epoch and are discarded by the worker.
            self.tap.advance_epoch();
            self.tap.set_enabled(true);
        } else {
            // Disable BEFORE advancing epoch so any in-flight flush carries an older epoch.
            self.tap.set_enabled(false);
            self.tap.advance_epoch();
        }
        cvar.notify_all();
        Ok(())
    }

    /// Returns whether realtime FFT capture is currently enabled.
    #[cfg(test)]
    pub fn is_enabled(&self) -> bool {
        self.tap.is_enabled()
    }

    /// Invalidates queued PCM and requests that the worker clear its sliding window and peak state.
    pub fn reset(&self) {
        self.tap.advance_epoch();
        let (lock, cvar) = &*self.control;
        let state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.enabled {
            cvar.notify_all();
        }
    }

    /// Returns whether `epoch` matches the currently active capture epoch while capture is enabled.
    pub fn is_current_epoch(&self, epoch: u64) -> bool {
        self.tap.is_enabled() && self.tap.current_epoch() == epoch
    }

    /// Subscribes to emitted spectrum frames (`SPECTRUM_BANDS` values in `0.0..=1.0`), paired with
    /// their capture epoch.
    pub fn subscribe(&self) -> SimpleReceiver<SpectrumFrame> {
        self.fft_result_tx.subscribe()
    }

    #[cfg(test)]
    fn hold_worker(&self) {
        let (lock, cvar) = &*self.control;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        state.paused = true;
        cvar.notify_all();
        while !state.worker_parked && !state.shutdown {
            state = cvar.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    #[cfg(test)]
    fn release_worker(&self) {
        let (lock, cvar) = &*self.control;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        state.paused = false;
        cvar.notify_all();
    }

    fn ensure_worker_started(&self) -> Result<()> {
        let mut slot = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_some() {
            return Ok(());
        }
        let tap = Arc::clone(&self.tap);
        let tx = self.fft_result_tx.clone();
        let control = Arc::clone(&self.control);
        let handle = thread::Builder::new()
            .name("rune-realtime-fft".to_string())
            .spawn(move || run_worker(tap, tx, control))
            .context("Failed to spawn realtime FFT worker thread")?;
        *slot = Some(handle);
        Ok(())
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
        self.tap.advance_epoch();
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

fn discard_stale(consumer: &mut Consumer<PcmChunk>, current_epoch: u64) {
    while let Ok(chunk) = consumer.peek() {
        if chunk.epoch < current_epoch {
            let _ = consumer.pop();
        } else {
            break;
        }
    }
}

fn run_worker(
    tap: Arc<FftTap>,
    fft_result_tx: SimpleSender<SpectrumFrame>,
    control: Arc<(Mutex<WorkerControl>, Condvar)>,
) {
    let Some(mut consumer) = tap.take_consumer() else {
        return;
    };
    let mut analyzer = SpectrumAnalyzer::new(DEFAULT_SAMPLE_RATE);
    let mut last_epoch: Option<u64> = None;
    let mut last_frame = Instant::now();

    let (lock, cvar) = &*control;
    loop {
        {
            let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if state.shutdown {
                    return;
                }
                #[cfg(test)]
                if state.paused {
                    state.worker_parked = true;
                    cvar.notify_all();
                    while state.paused && !state.shutdown {
                        state = cvar.wait(state).unwrap_or_else(PoisonError::into_inner);
                    }
                    state.worker_parked = false;
                    continue;
                }
                if !state.enabled {
                    drop(state);
                    let current_epoch = tap.current_epoch();
                    discard_stale(&mut consumer, current_epoch);
                    if last_epoch != Some(current_epoch) {
                        analyzer.reset();
                        last_epoch = Some(current_epoch);
                    }
                    state = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    while !state.enabled && !state.shutdown {
                        state = cvar.wait(state).unwrap_or_else(PoisonError::into_inner);
                    }
                    last_frame = Instant::now();
                    continue;
                }
                break;
            }
        }

        let mut active_epoch = tap.current_epoch();
        if last_epoch != Some(active_epoch) {
            analyzer.reset();
            last_epoch = Some(active_epoch);
            last_frame = Instant::now();
        }

        let mut ingested = false;
        while let Ok(chunk) = consumer.pop() {
            let latest_epoch = tap.current_epoch();
            if latest_epoch > active_epoch {
                active_epoch = latest_epoch;
                analyzer.reset();
                last_epoch = Some(active_epoch);
                last_frame = Instant::now();
                ingested = false;
            }
            if chunk.epoch != active_epoch {
                continue;
            }
            if chunk.sample_rate > 0 {
                analyzer.set_sample_rate(chunk.sample_rate);
            }
            let len = usize::from(chunk.len).min(CHUNK_SAMPLES);
            let channels = usize::from(chunk.channels).max(1);
            analyzer.push_interleaved(&chunk.samples[..len], channels);
            ingested = true;
        }

        if ingested && tap.is_enabled() && tap.current_epoch() == active_epoch {
            let now = Instant::now();
            let dt = now.duration_since(last_frame).as_secs_f32();
            last_frame = now;

            let spectrum = analyzer.compute(dt);
            if tap.is_enabled() && tap.current_epoch() == active_epoch {
                fft_result_tx.send(SpectrumFrame {
                    epoch: active_epoch,
                    values: spectrum,
                });
            }
        }

        let state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.enabled && !state.shutdown {
            if ingested {
                let _ = cvar
                    .wait_timeout(state, FFT_TICK_INTERVAL)
                    .unwrap_or_else(PoisonError::into_inner);
            } else {
                tap.pending_wake.store(false, Ordering::Release);
                tap.worker_idle.store(true, Ordering::Release);
                if !consumer.is_empty() || tap.pending_wake.load(Ordering::Acquire) {
                    tap.worker_idle.store(false, Ordering::Relaxed);
                } else {
                    let _ = cvar
                        .wait_timeout(state, FFT_IDLE_WAIT)
                        .unwrap_or_else(PoisonError::into_inner);
                    tap.worker_idle.store(false, Ordering::Relaxed);
                }
            }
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

    /// Waits for a spectrum frame peaking near `expected_band`, validating every intermediate frame
    /// so partial early windows cannot make worker tests flaky.
    async fn wait_for_tone_peak(
        receiver: &SimpleReceiver<SpectrumFrame>,
        expected_band: usize,
    ) -> SpectrumFrame {
        tokio_time::timeout(DEADLINE, async {
            loop {
                let frame = receiver.recv().await.expect("channel closed");
                assert_eq!(frame.values.len(), SPECTRUM_BANDS);
                assert!(
                    frame
                        .values
                        .iter()
                        .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
                    "invalid spectrum values: {:?}",
                    frame.values
                );
                let (peak, val) = peak_band(&frame.values);
                if val > 0.9 && peak.abs_diff(expected_band) <= 2 {
                    return frame;
                }
            }
        })
        .await
        .expect("timed out waiting for tone peak")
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
    fn long_pause_decays_peak_reference_back_to_floor() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);
        let loud = sine_interleaved(1_000.0, 48_000, 2, FFT_SIZE, 1.0);
        analyzer.push_interleaved(&loud, 2);
        let (_, loud_peak) = peak_band(&analyzer.compute(1.0 / 60.0));
        assert!(loud_peak > 0.95);

        // After a 10-second pause, peak_db decays all the way back to MIN_PEAK_DB (-18 dB), so a
        // -18 dB tone (~0.125 amplitude) normalizes near full scale instead of being crushed.
        let softer = sine_interleaved(1_000.0, 48_000, 2, FFT_SIZE, 0.125);
        analyzer.push_interleaved(&softer, 2);
        let (_, resumed_peak) = peak_band(&analyzer.compute(10.0));
        assert!(
            resumed_peak > 0.9,
            "peak reference did not decay across long pause: {resumed_peak}"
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
        fft.set_enabled(true).unwrap();

        // 1 kHz stereo at 48 kHz.
        let pcm_1k = sine_interleaved(1_000.0, 48_000, 2, 4_096, 0.5);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, pcm_1k)).collect();
        let expected_1k = band_for_frequency(1_000.0, SPECTRUM_BANDS).unwrap();
        let _ = wait_for_tone_peak(&receiver, expected_1k).await;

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
        let expected_8k = band_for_frequency(8_000.0, SPECTRUM_BANDS).unwrap();
        let _ = wait_for_tone_peak(&receiver, expected_8k).await;

        // Disabling stops emissions and clears stale state before re-enabling.
        fft.set_enabled(false).unwrap();
        tokio_time::sleep(Duration::from_millis(40)).await;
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

        // Re-enable and feed FEWER than FFT_SIZE silence frames so any un-cleared pre-disable
        // 8 kHz samples would still be present in the sliding window and detected.
        fft.set_enabled(true).unwrap();
        let short_silence = vec![0.0_f32; 512 * 2];
        let _: Vec<f32> = fft
            .wrap_source(pcm_source(2, 48_000, short_silence))
            .collect();
        let after_reenable = tokio_time::timeout(DEADLINE, receiver.recv())
            .await
            .expect("timed out waiting for post-reenable spectrum")
            .expect("channel closed");
        assert!(fft.is_current_epoch(after_reenable.epoch));
        assert!(
            after_reenable.values.iter().all(|&v| v == 0.0),
            "stale audio leaked across disable/re-enable: {:?}",
            after_reenable.values
        );
    }

    #[tokio::test]
    async fn same_format_track_switch_resets_analyzer_and_discards_queued_pcm() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();

        // Warm analyzer with a loud 1 kHz stereo 48 kHz track.
        let track1 = sine_interleaved(1_000.0, 48_000, 2, 4_096, 0.8);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, track1)).collect();
        let expected_1k = band_for_frequency(1_000.0, SPECTRUM_BANDS).unwrap();
        let _ = wait_for_tone_peak(&receiver, expected_1k).await;
        while tokio_time::timeout(Duration::from_millis(40), receiver.recv())
            .await
            .is_ok()
        {}

        // Install a same-format 48 kHz stereo track with fewer than FFT_SIZE silence frames:
        // previous track audio must NOT carry over into the new track's spectrum.
        let track2_silence = vec![0.0_f32; 512 * 2];
        let _: Vec<f32> = fft
            .wrap_source(pcm_source(2, 48_000, track2_silence))
            .collect();
        let spec = tokio_time::timeout(DEADLINE, receiver.recv())
            .await
            .expect("timed out waiting for new track spectrum")
            .expect("channel closed");
        assert!(fft.is_current_epoch(spec.epoch));
        assert!(
            spec.values.iter().all(|&v| v == 0.0),
            "previous track leaked across same-format switch: {:?}",
            spec.values
        );
    }

    #[tokio::test]
    async fn seek_clears_queued_pcm_and_analyzer_window() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();

        // First half: 1 kHz tone (0.1 s = 4800 frames); second half: silence (0.1 s = 4800 frames).
        // Uses rodio's real phase-preserving SamplesBuffer.
        let mut pcm = sine_interleaved(1_000.0, 48_000, 2, 4_800, 0.8);
        pcm.extend(std::iter::repeat_n(0.0_f32, 4_800 * 2));
        let mut source = fft.wrap_source(pcm_source(2, 48_000, pcm));

        // Pull the first 3000 frames (1 kHz tone) and confirm the analyzer sees 1 kHz.
        let _: Vec<f32> = source.by_ref().take(3_000 * 2).collect();
        let expected_1k = band_for_frequency(1_000.0, SPECTRUM_BANDS).unwrap();
        let _ = wait_for_tone_peak(&receiver, expected_1k).await;
        while tokio_time::timeout(Duration::from_millis(40), receiver.recv())
            .await
            .is_ok()
        {}

        // Hold the worker deterministically before enqueuing a pre-seek loud batch + 1 extra
        // sample (mid-frame seek), then seek into the silent second half and enqueue fewer than
        // FFT_SIZE silence frames before releasing the worker.
        fft.hold_worker();
        let _: Vec<f32> = source.by_ref().take(512 * 2 + 1).collect();
        source.try_seek(Duration::from_millis(120)).unwrap();
        let _: Vec<f32> = source.by_ref().take(512 * 2 + 1).collect();
        fft.release_worker();

        let post_seek = tokio_time::timeout(DEADLINE, receiver.recv())
            .await
            .expect("timed out waiting for post-seek spectrum")
            .expect("channel closed");
        assert!(fft.is_current_epoch(post_seek.epoch));
        assert!(
            post_seek.values.iter().all(|&v| v == 0.0),
            "pre-seek audio leaked after seek: {:?}",
            post_seek.values
        );
    }

    #[tokio::test]
    async fn reset_and_rapid_disable_reenable_discard_queued_pcm() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();

        // Hold the worker deterministically, enqueue loud PCM, reset, and release -> queued PCM
        // must be discarded with zero emissions.
        fft.hold_worker();
        let loud = sine_interleaved(1_000.0, 48_000, 2, 1_024, 0.8);
        let mut reset_source = fft.wrap_source(pcm_source(2, 48_000, loud));
        let _: Vec<f32> = reset_source.by_ref().take(512 * 2).collect();
        fft.reset();
        fft.release_worker();

        assert!(
            tokio_time::timeout(Duration::from_millis(80), receiver.recv())
                .await
                .is_err(),
            "reset did not discard queued PCM"
        );

        // Feed loud PCM and short (< FFT_SIZE) silence through the SAME wrapped source while the
        // worker is held, toggling disable -> re-enable between the two batches so `set_enabled`
        // is the ONLY epoch change between them.
        let mut combined = sine_interleaved(1_000.0, 48_000, 2, 1_024, 0.8);
        combined.extend(std::iter::repeat_n(0.0_f32, 512 * 2));
        let mut same_source = fft.wrap_source(pcm_source(2, 48_000, combined));

        fft.hold_worker();
        let _: Vec<f32> = same_source.by_ref().take(1_024 * 2).collect();
        fft.set_enabled(false).unwrap();
        fft.set_enabled(true).unwrap();
        let _: Vec<f32> = same_source.collect();
        fft.release_worker();

        let mut received = 0;
        let deadline = tokio_time::Instant::now() + Duration::from_millis(100);
        while let Ok(Ok(frame)) = tokio_time::timeout_at(deadline, receiver.recv()).await {
            assert!(fft.is_current_epoch(frame.epoch));
            assert!(
                frame.values.iter().all(|&v| v == 0.0),
                "stale queued PCM survived rapid disable/re-enable: {:?}",
                frame.values
            );
            received += 1;
        }
        assert!(received >= 1, "expected post-reenable silence spectrum");
    }

    #[tokio::test]
    async fn stale_queued_spectrum_frame_is_rejected_by_epoch_check() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();

        // Produce a valid Track A spectrum frame and leave it queued in SimpleChannel.
        let track_a = sine_interleaved(1_000.0, 48_000, 2, 4_096, 0.8);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, track_a)).collect();
        let expected_1k = band_for_frequency(1_000.0, SPECTRUM_BANDS).unwrap();
        let frame_a = wait_for_tone_peak(&receiver, expected_1k).await;
        assert!(fft.is_current_epoch(frame_a.epoch));

        // Enqueue another Track A frame, wait until the worker has published it into the channel,
        // then install Track B BEFORE the consumer reads it.
        let track_a_more = sine_interleaved(1_000.0, 48_000, 2, 2_048, 0.8);
        let mut src_a2 = fft.wrap_source(pcm_source(2, 48_000, track_a_more));
        let _: Vec<f32> = src_a2.by_ref().collect();
        // Wait for the worker to complete at least one tick and queue Track A's frame.
        tokio_time::sleep(Duration::from_millis(40)).await;

        // Installing Track B advances the epoch without draining SimpleChannel.
        let track_b = sine_interleaved(8_000.0, 48_000, 2, 4_096, 0.8);
        let src_b = fft.wrap_source(pcm_source(2, 48_000, track_b));

        // The already-queued Track A frame must now fail `is_current_epoch`.
        let queued_a = tokio_time::timeout(DEADLINE, receiver.recv())
            .await
            .expect("expected already-queued Track A frame")
            .expect("channel closed");
        assert!(
            !fft.is_current_epoch(queued_a.epoch),
            "stale Track A frame should be rejected after Track B was installed"
        );

        // Track B's own emitted frame passes `is_current_epoch`, then becomes stale on `reset()`.
        let _: Vec<f32> = src_b.collect();
        let expected_8k = band_for_frequency(8_000.0, SPECTRUM_BANDS).unwrap();
        let frame_b = wait_for_tone_peak(&receiver, expected_8k).await;
        assert!(fft.is_current_epoch(frame_b.epoch));

        fft.reset();
        assert!(
            !fft.is_current_epoch(frame_b.epoch),
            "frame should be rejected after reset"
        );
    }
}
