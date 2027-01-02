//! Real-time `flame_visualization` spectrum analyzer for the playback bar and remote visualizer
//! feed.
//!
//! Decoded PCM is copied on the audio thread through a dedicated lock-free chunk ring
//! ([`FftTapSource`]) with zero copying, allocations, or locks when disabled (only a single
//! relaxed atomic load per sample), and consumed by a single persistent worker thread that reuses
//! one planned 512-point FFT and preallocated buffers.
//!
//! Intentionally preserves Rune 1.0's `flame_visualization` DSP design: one mono-averaged sample
//! is sub-sampled every 12 ms into a 512-sample sliding window (~6.14 s history), transformed with
//! a 512-point complex FFT, weighted in the frequency domain by a symmetric Nuttall bell window,
//! and normalized by the frame peak. Sub-sampling aliases musical energy across all 512 bins so
//! the playback bar renders an organic, conjugate-symmetric flame silhouette rather than a
//! one-sided physical equalizer curve.

use std::{
    f32::consts::PI,
    mem::MaybeUninit,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering, fence},
    },
    thread::{self, JoinHandle, Thread},
    time::Duration,
};

use anyhow::{Context, Result};
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};
use rodio::{ChannelCount, Sample, SampleRate, Source, source::SeekError};
use rtrb::{Consumer, Producer, RingBuffer};
use simple_channel::{SimpleChannel, SimpleReceiver, SimpleSender};

/// Number of sub-sampled mono points in the sliding `flame_visualization` FFT window.
pub const FFT_SIZE: usize = 512;
/// Number of symmetric Nuttall-weighted bins emitted per frame.
pub const SPECTRUM_BANDS: usize = FFT_SIZE;

const DEFAULT_SAMPLE_RATE: u32 = 44_100;
/// Sub-sampling interval matching Rune 1.0's 12 ms `periodic_access` tap (~83.3 Hz).
const SAMPLE_INTERVAL_MS: u64 = 12;
/// Peak magnitude threshold below which a frame is treated as exact silence.
const SILENCE_EPSILON: f32 = 1e-6;
/// Default cadence at which the persistent worker drains the PCM ring while enabled (~62.5 Hz).
const FFT_TICK_INTERVAL: Duration = Duration::from_millis(16);
/// Maximum number of recycled spectrum buffers retained for steady-state zero-alloc emission.
const SPECTRUM_BUFFER_POOL_CAP: usize = 8;

/// Interleaved samples staged per lock-free ring chunk (~5.3 ms at 48 kHz stereo).
const CHUNK_SAMPLES: usize = 512;
/// Number of preallocated chunks in the SPSC ring (~340 ms at 48 kHz stereo).
const RING_CHUNKS: usize = 64;

const NUTTALL_A0: f32 = 0.355768;
const NUTTALL_A1: f32 = 0.487396;
const NUTTALL_A2: f32 = 0.144232;
const NUTTALL_A3: f32 = 0.012604;

/// Builds a symmetric Nuttall window of length `window_size` applied in the frequency domain to
/// shape the 512-point `flame_visualization` spectrum into a centered bell silhouette.
pub fn build_nuttall_window(window_size: usize) -> Vec<f32> {
    if window_size == 0 {
        return Vec::new();
    }
    if window_size == 1 {
        return vec![1.0];
    }
    let denom = (window_size - 1) as f32;
    (0..window_size)
        .map(|n| {
            let factor = 2.0 * PI * n as f32 / denom;
            (NUTTALL_A0 - NUTTALL_A1 * factor.cos() + NUTTALL_A2 * (2.0 * factor).cos()
                - NUTTALL_A3 * (3.0 * factor).cos())
            .max(0.0)
        })
        .collect()
}

#[inline]
fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() { sample } else { 0.0 }
}

/// Fixed-size interleaved PCM batch carrying its own format metadata and epoch tag so the worker
/// never interprets samples under a mismatched format or emits pre-reset/pre-seek/old-track PCM.
struct PcmChunk {
    samples: [MaybeUninit<f32>; CHUNK_SAMPLES],
    len: u16,
    channels: u16,
    sample_rate: u32,
    epoch: u64,
}

impl PcmChunk {
    #[inline]
    fn initialized_samples(&self) -> &[f32] {
        let len = usize::from(self.len).min(CHUNK_SAMPLES);
        // SAFETY: `FftTap::push` initializes `self.samples[..len]` before committing.
        unsafe { std::slice::from_raw_parts(self.samples.as_ptr() as *const f32, len) }
    }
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
    worker_thread: OnceLock<Thread>,
    producer: Mutex<Option<Producer<PcmChunk>>>,
    consumer: Mutex<Option<Consumer<PcmChunk>>>,
}

impl FftTap {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            enabled: AtomicBool::new(false),
            epoch: AtomicU64::new(1),
            source_id: AtomicU64::new(0),
            worker_idle: AtomicBool::new(false),
            worker_thread: OnceLock::new(),
            producer: Mutex::new(None),
            consumer: Mutex::new(None),
        })
    }

    fn ensure_ring(&self) {
        let mut consumer_guard = self.consumer.lock().unwrap_or_else(PoisonError::into_inner);
        let mut producer_guard = self.producer.lock().unwrap_or_else(PoisonError::into_inner);
        if producer_guard.is_none() {
            let (producer, consumer) = RingBuffer::new(RING_CHUNKS);
            *producer_guard = Some(producer);
            *consumer_guard = Some(consumer);
        }
    }

    fn clear_ring(&self) {
        let mut consumer_guard = self.consumer.lock().unwrap_or_else(PoisonError::into_inner);
        let mut producer_guard = self.producer.lock().unwrap_or_else(PoisonError::into_inner);
        *producer_guard = None;
        *consumer_guard = None;
    }

    #[inline]
    fn unpark_worker(&self) {
        if let Some(thread) = self.worker_thread.get() {
            thread.unpark();
        }
    }

    fn wake_if_idle(&self) {
        // Pair with the worker's SeqCst store after setting `worker_idle = true` so a ring push
        // on the audio thread cannot be reordered after the `worker_idle` load, and `unpark()`
        // grants a permit even if the worker has not yet entered `park()` / `park_timeout()`.
        fence(Ordering::SeqCst);
        if self.worker_idle.swap(false, Ordering::SeqCst) {
            self.unpark_worker();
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

    /// Moves up to [`CHUNK_SAMPLES`] samples of whole frames to the ring. Drops them when they are
    /// of an earlier epoch or a superseded source, or when the ring is full or busy.
    fn push(&self, samples: &[f32], channels: u16, sample_rate: u32, epoch: u64, source_id: u64) {
        debug_assert!(samples.len() <= CHUNK_SAMPLES);
        let len = samples.len().min(CHUNK_SAMPLES);
        if len > 0
            && self.is_enabled()
            && source_id == self.current_source_id()
            && epoch == self.current_epoch()
            && let Ok(mut producer_guard) = self.producer.try_lock()
            && let Some(producer) = producer_guard.as_mut()
            && source_id == self.current_source_id()
            && epoch == self.current_epoch()
            && let Ok(mut chunk) = producer.write_chunk_uninit(1)
        {
            let (first, second) = chunk.as_mut_slices();
            let slot = if let Some(slot) = first.first_mut() {
                slot
            } else {
                &mut second[0]
            };
            let ptr = slot.as_mut_ptr();
            // SAFETY: `len` is at most `CHUNK_SAMPLES` and `samples.len()`. The slot's `samples` is
            // `[MaybeUninit<f32>; CHUNK_SAMPLES]`, so only its first `len` elements need
            // initialization before committing; the remaining fields are initialized in place.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    samples.as_ptr(),
                    std::ptr::addr_of_mut!((*ptr).samples) as *mut f32,
                    len,
                );
                std::ptr::addr_of_mut!((*ptr).len).write(len as u16);
                std::ptr::addr_of_mut!((*ptr).channels).write(channels);
                std::ptr::addr_of_mut!((*ptr).sample_rate).write(sample_rate);
                std::ptr::addr_of_mut!((*ptr).epoch).write(epoch);
                chunk.commit_all();
            }
            drop(producer_guard);
            self.wake_if_idle();
        }
    }

    /// Supersedes the source before, and returns the id of the new one and the epoch it starts.
    fn begin_source(&self) -> (u64, u64) {
        let source_id = self.source_id.fetch_add(1, Ordering::AcqRel) + 1;
        (source_id, self.advance_epoch())
    }

    fn wrap<S: Source>(self: &Arc<Self>, source: S) -> FftTapSource<S> {
        let (source_id, epoch) = self.begin_source();
        let channels = source.channels().get().max(1);
        let sample_rate = source.sample_rate().get();
        let remaining_in_span = source.current_span_len();
        FftTapSource {
            staged_channels: channels,
            staged_sample_rate: sample_rate,
            channels,
            sample_rate,
            remaining_in_span,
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

/// Starts sources of a [`RealTimeFFT`] whose samples do not come through the player.
#[cfg(any(test, target_os = "macos"))]
#[derive(Clone)]
pub struct FftFeed {
    tap: Arc<FftTap>,
}

#[cfg(any(test, target_os = "macos"))]
impl FftFeed {
    /// Starts a source, which supersedes the one before as [`RealTimeFFT::wrap_source`] does, and
    /// returns the writer that copies its samples to the analyzer.
    pub fn begin(&self, channels: ChannelCount, sample_rate: SampleRate) -> FftWriter {
        FftWriter {
            source_id: self.tap.begin_source().0,
            tap: Arc::clone(&self.tap),
            channels: channels.get(),
            sample_rate: sample_rate.get(),
        }
    }
}

/// Copies interleaved samples to a [`RealTimeFFT`]. Made by [`FftFeed::begin`].
#[cfg(any(test, target_os = "macos"))]
pub struct FftWriter {
    tap: Arc<FftTap>,
    channels: u16,
    sample_rate: u32,
    source_id: u64,
}

#[cfg(any(test, target_os = "macos"))]
impl FftWriter {
    /// Copies `samples` while capture is enabled. They start at a frame boundary, and a frame that
    /// is cut off at their end is dropped. Never blocks and never allocates. As with
    /// [`RealTimeFFT::wrap_source`], frames wider than a chunk are not copied.
    pub fn write(&self, samples: &[f32]) {
        let channels = usize::from(self.channels);
        if !self.tap.is_enabled() || channels > CHUNK_SAMPLES {
            return;
        }
        let epoch = self.tap.current_epoch();
        let whole_frames = samples.len() - samples.len() % channels;
        for chunk in samples[..whole_frames].chunks(CHUNK_SAMPLES - CHUNK_SAMPLES % channels) {
            self.tap.push(
                chunk,
                self.channels,
                self.sample_rate,
                epoch,
                self.source_id,
            );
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
    /// Cached channel count of the current span.
    channels: u16,
    /// Cached sample rate of the current span.
    sample_rate: u32,
    /// Remaining samples in the current span (`None` when the format is constant).
    remaining_in_span: Option<usize>,
    /// Index of the next sample within its frame (0 = first channel).
    position: u16,
    /// Staging has started at a frame boundary for the current epoch and format.
    active: bool,
    /// Monotonic identifier of this wrapped source; older sources stop pushing once superseded.
    source_id: u64,
}

impl<S: Source> FftTapSource<S> {
    #[inline]
    fn refresh_span(&mut self) {
        if let Some(remaining) = &mut self.remaining_in_span {
            if *remaining == 0 {
                self.channels = self.inner.channels().get().max(1);
                self.sample_rate = self.inner.sample_rate().get();
                self.remaining_in_span = self.inner.current_span_len();
                if self.position >= self.channels {
                    self.position = 0;
                }
            } else {
                *remaining -= 1;
            }
        }
    }

    #[inline]
    fn advance_position(&mut self, channels: u16) {
        self.position += 1;
        if self.position >= channels {
            self.position = 0;
        }
    }

    fn flush(&mut self) {
        if self.len == 0 {
            return;
        }
        let channels = usize::from(self.staged_channels.max(1));
        let whole_len = self.len - (self.len % channels);
        let current_epoch = self.tap.current_epoch();
        self.tap.push(
            &self.staged[..whole_len],
            self.staged_channels,
            self.staged_sample_rate,
            self.staged_epoch,
            self.source_id,
        );
        self.staged_epoch = current_epoch;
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
        let channels = self.channels;
        if !self.tap.is_enabled() || usize::from(channels) > CHUNK_SAMPLES {
            if self.active {
                self.active = false;
                self.len = 0;
            }
            self.advance_position(channels);
            return Some(sample);
        }
        if self.remaining_in_span.is_some() {
            self.refresh_span();
        }
        let channels = self.channels;

        let sample_rate = self.sample_rate;
        if self.active
            && (self.staged_channels != channels || self.staged_sample_rate != sample_rate)
        {
            if self.position == 0 {
                self.flush();
            } else {
                self.len = 0;
            }
            self.active = false;
        }

        if self.active || self.position == 0 {
            if !self.active || self.len == 0 {
                self.active = true;
                self.len = 0;
                self.staged_channels = channels;
                self.staged_sample_rate = sample_rate;
                self.staged_epoch = self.tap.current_epoch();
            }
            self.staged[self.len] = sample;
            self.len += 1;
            // Flush when the next whole frame would not fit, so chunks never split a frame.
            if self.position + 1 == channels && self.len + usize::from(channels) > CHUNK_SAMPLES {
                self.flush();
            }
        }
        self.advance_position(channels);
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
            self.channels = self.inner.channels().get().max(1);
            self.sample_rate = self.inner.sample_rate().get();
            self.remaining_in_span = self.inner.current_span_len();
            if self.source_id == self.tap.current_source_id() {
                self.tap.advance_epoch();
            }
        }
        result
    }
}

/// Synchronous `flame_visualization` DSP core that maintains a 12 ms sub-sampled mono sliding
/// window and computes a 512-point linear magnitude real FFT weighted in the frequency domain by a
/// symmetric Nuttall window without per-frame FFT planning or scratch allocations.
pub(crate) struct SpectrumAnalyzer {
    fft_size: usize,
    sample_rate: u32,
    frame_stride: usize,
    frames_until_sample: usize,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    fft_input: Vec<f32>,
    fft_output: Vec<Complex<f32>>,
    fft_scratch: Vec<Complex<f32>>,
    magnitudes: Vec<f32>,
    ring: Vec<f32>,
    ring_pos: usize,
    ring_filled: usize,
}

impl SpectrumAnalyzer {
    /// Creates an analyzer with the default [`SPECTRUM_BANDS`] (`512`).
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self::with_config(SPECTRUM_BANDS, sample_rate)
    }

    /// Creates an analyzer with a custom FFT window size and initial sample rate.
    pub(crate) fn with_config(fft_size: usize, sample_rate: u32) -> Self {
        let fft_size = fft_size.max(2);
        let sample_rate = sample_rate.max(1);
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(fft_size);
        let fft_input = fft.make_input_vec();
        let fft_output = fft.make_output_vec();
        let fft_scratch = fft.make_scratch_vec();
        let window = build_nuttall_window(fft_size);

        Self {
            fft_size,
            sample_rate,
            frame_stride: Self::stride_for_rate(sample_rate),
            frames_until_sample: 0,
            fft,
            window,
            fft_input,
            fft_output,
            fft_scratch,
            magnitudes: vec![0.0; fft_size],
            ring: vec![0.0; fft_size],
            ring_pos: 0,
            ring_filled: 0,
        }
    }

    #[inline]
    fn stride_for_rate(sample_rate: u32) -> usize {
        ((u64::from(sample_rate) * SAMPLE_INTERVAL_MS) / 1000).max(1) as usize
    }

    /// Updates the sample rate and clears buffered samples from the old rate.
    pub(crate) fn set_sample_rate(&mut self, sample_rate: u32) {
        let rate = sample_rate.max(1);
        if rate != self.sample_rate {
            self.sample_rate = rate;
            self.frame_stride = Self::stride_for_rate(rate);
            self.reset();
        }
    }

    /// Clears the sliding PCM window and sub-sampling phase.
    pub(crate) fn reset(&mut self) {
        self.ring.fill(0.0);
        self.ring_pos = 0;
        self.ring_filled = 0;
        self.frames_until_sample = 0;
    }

    /// Sub-samples interleaved PCM frames at the 12 ms `flame_visualization` cadence, downmixing
    /// each sampled frame to mono and sanitizing non-finite values.
    ///
    /// Returns the number of sub-sampled points appended to the sliding window.
    pub(crate) fn push_interleaved(&mut self, interleaved: &[f32], channels: usize) -> usize {
        let channels = channels.max(1);
        let total_frames = interleaved.len() / channels;
        if total_frames == 0 {
            return 0;
        }
        let inv_channels = 1.0 / channels as f32;
        let stride = self.frame_stride;
        let mut idx = self.frames_until_sample;
        let mut pushed = 0;

        while idx < total_frames {
            let base = idx * channels;
            let mut sum = 0.0_f32;
            for &sample in &interleaved[base..base + channels] {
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
            pushed += 1;
            idx += stride;
        }
        self.frames_until_sample = idx - total_frames;
        pushed
    }

    /// Computes one 512-point `flame_visualization` frame in `0.0..=1.0` from the current sliding
    /// window, writing into `out` to reuse its allocation across frames.
    ///
    /// Returns `true` when the computed frame is exact silence (all zeros).
    pub(crate) fn compute_into(&mut self, out: &mut Vec<f32>) -> bool {
        out.resize(self.fft_size, 0.0);
        if self.ring_filled == 0 {
            out.fill(0.0);
            return true;
        }

        // Order samples oldest to newest, zero-padded at the leading edge while the window fills
        // (matching Rune 1.0's initial zeroed sliding buffer).
        let pad = self.fft_size - self.ring_filled;
        if pad == 0 {
            let tail = &self.ring[self.ring_pos..];
            let head = &self.ring[..self.ring_pos];
            let tail_len = tail.len();
            self.fft_input[..tail_len].copy_from_slice(tail);
            self.fft_input[tail_len..].copy_from_slice(head);
        } else {
            self.fft_input[..pad].fill(0.0);
            self.fft_input[pad..].copy_from_slice(&self.ring[..self.ring_filled]);
        }

        if self
            .fft
            .process_with_scratch(
                &mut self.fft_input,
                &mut self.fft_output,
                &mut self.fft_scratch,
            )
            .is_err()
        {
            out.fill(0.0);
            return true;
        }

        // Compute linear magnitudes on the non-redundant half spectrum (0..=fft_size/2), mirror
        // conjugate-symmetric raw magnitudes before applying the symmetric Nuttall frequency
        // window (window[n - 1 - i] == window[i]), and normalize by the frame peak so the flame
        // rises symmetrically in the center.
        let half = self.fft_size / 2;
        let mirror_end = self.fft_size - half;
        let mut max_value = 0.0_f32;
        for i in 0..=half {
            let raw = self.fft_output[i].norm();
            let finite_raw = if raw.is_finite() { raw } else { 0.0 };
            let weighted = finite_raw * self.window[i];
            self.magnitudes[i] = weighted;
            if weighted > max_value {
                max_value = weighted;
            }
            if i >= 1 && i < mirror_end {
                let mirror_idx = self.fft_size - i;
                let mirror_weighted = finite_raw * self.window[mirror_idx];
                self.magnitudes[mirror_idx] = mirror_weighted;
                if mirror_weighted > max_value {
                    max_value = mirror_weighted;
                }
            }
        }

        if max_value <= SILENCE_EPSILON || !max_value.is_finite() {
            out.fill(0.0);
            return true;
        }

        let inv_max = 1.0 / max_value;
        for (dst, &v) in out.iter_mut().zip(self.magnitudes.iter()) {
            *dst = (v * inv_max).clamp(0.0, 1.0);
        }
        false
    }

    #[cfg(test)]
    pub(crate) fn compute(&mut self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.fft_size);
        self.compute_into(&mut out);
        out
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
    playback_active: AtomicBool,
    shutdown: AtomicBool,
    tick_interval_ns: AtomicU64,
    buffer_pool: Mutex<Vec<Vec<f32>>>,
    #[cfg(test)]
    paused: AtomicBool,
    #[cfg(test)]
    worker_parked: AtomicBool,
    #[cfg(test)]
    disabled_parked: AtomicBool,
    #[cfg(test)]
    emitted_frames: AtomicU64,
    #[cfg(test)]
    completed_ticks: AtomicU64,
}

impl WorkerControl {
    fn take_buffer(&self, fft_size: usize) -> Vec<f32> {
        let mut pool = self
            .buffer_pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(mut buf) = pool.pop() {
            buf.resize(fft_size, 0.0);
            buf
        } else {
            Vec::with_capacity(fft_size)
        }
    }

    fn recycle_buffer(&self, mut buf: Vec<f32>) {
        if buf.capacity() < SPECTRUM_BANDS || buf.capacity() > SPECTRUM_BANDS * 2 {
            return;
        }
        let mut pool = self
            .buffer_pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if pool.len() < SPECTRUM_BUFFER_POOL_CAP {
            buf.clear();
            pool.push(buf);
        }
    }
}

type SubscriberCheck = Arc<dyn Fn() -> bool + Send + Sync>;

/// Real-time spectrum producer driven by a dedicated lock-free chunk ring and a single
/// persistent background worker thread.
pub struct RealTimeFFT {
    tap: Arc<FftTap>,
    fft_result_tx: SimpleSender<SpectrumFrame>,
    subscriber_check: Option<SubscriberCheck>,
    control: Arc<WorkerControl>,
    state_lock: Mutex<()>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl RealTimeFFT {
    /// Creates a new `RealTimeFFT` instance, initially disabled with no worker thread spawned
    /// until enabled.
    pub fn new() -> Self {
        let (fft_result_tx, _) = SimpleChannel::channel(30);
        let control = Arc::new(WorkerControl {
            playback_active: AtomicBool::new(true),
            shutdown: AtomicBool::new(false),
            tick_interval_ns: AtomicU64::new(FFT_TICK_INTERVAL.as_nanos() as u64),
            buffer_pool: Mutex::new(Vec::with_capacity(SPECTRUM_BUFFER_POOL_CAP)),
            #[cfg(test)]
            paused: AtomicBool::new(false),
            #[cfg(test)]
            worker_parked: AtomicBool::new(false),
            #[cfg(test)]
            disabled_parked: AtomicBool::new(false),
            #[cfg(test)]
            emitted_frames: AtomicU64::new(0),
            #[cfg(test)]
            completed_ticks: AtomicU64::new(0),
        });
        Self {
            tap: FftTap::new(),
            fft_result_tx,
            subscriber_check: None,
            control,
            state_lock: Mutex::new(()),
            worker: Mutex::new(None),
        }
    }

    /// Configures an external downstream subscriber check so the worker skips FFT computation
    /// and dispatch when no external consumer is listening.
    pub fn with_subscriber_check(mut self, check: SubscriberCheck) -> Self {
        self.subscriber_check = Some(check);
        self
    }

    /// Wraps a decoded audio [`Source`] so its PCM feeds this spectrum analyzer whenever enabled.
    ///
    /// Installing a new source invalidates any previously wrapped source, discards queued PCM from
    /// the previous track, and resets the analyzer window and peak reference at the track boundary.
    pub fn wrap_source<S: Source>(&self, source: S) -> FftTapSource<S> {
        self.tap.wrap(source)
    }

    /// The way in for samples that do not come through the player, such as audio captured from
    /// another process.
    #[cfg(any(test, target_os = "macos"))]
    pub fn feed(&self) -> FftFeed {
        FftFeed {
            tap: Arc::clone(&self.tap),
        }
    }

    /// Enables or disables realtime FFT capture and computation.
    ///
    /// Returns an error if the OS refuses to spawn the persistent worker thread, leaving capture
    /// disabled rather than panicking. Disabling immediately stops audio-thread tapping,
    /// invalidates any queued PCM, reclaims the PCM ring buffer, and parks the worker thread
    /// after resetting analyzer state.
    pub fn set_enabled(&self, enabled: bool) -> Result<()> {
        let _guard = self
            .state_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if enabled {
            self.ensure_worker_started()?;
        }
        if self.tap.is_enabled() == enabled {
            return Ok(());
        }
        if enabled {
            // Allocate ring and advance epoch BEFORE enabling so any samples from before disable
            // cannot leak into the new session.
            self.tap.ensure_ring();
            self.tap.advance_epoch();
            self.tap.set_enabled(true);
        } else {
            // Disable BEFORE advancing epoch so any in-flight flush carries an older epoch, then
            // reclaim the ring buffer.
            self.tap.set_enabled(false);
            self.tap.advance_epoch();
            self.tap.clear_ring();
        }
        self.tap.unpark_worker();
        Ok(())
    }

    /// Marks whether audio playback is currently active and wakes the worker on transitions.
    pub fn set_playback_active(&self, active: bool) {
        let prev = self.control.playback_active.swap(active, Ordering::AcqRel);
        if prev != active && self.tap.is_enabled() {
            self.tap.unpark_worker();
        }
    }

    /// Synchronizes the worker analysis cadence to the consumer's target FPS / device tier
    /// (for example 30 fps on T0/T1 instead of the default 62.5 Hz).
    #[allow(dead_code)]
    pub fn set_target_fps(&self, fps: u32) {
        let fps = fps.clamp(1, 240);
        let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
        let next_ns = interval.as_nanos() as u64;
        let prev_ns = self
            .control
            .tick_interval_ns
            .swap(next_ns, Ordering::AcqRel);
        if prev_ns != next_ns && self.tap.is_enabled() {
            self.tap.unpark_worker();
        }
    }

    /// Returns a consumed spectrum buffer to the worker's recycle pool so subsequent frames
    /// reuse its heap allocation without allocating a fresh 2 KiB vector.
    pub fn recycle_buffer(&self, buf: Vec<f32>) {
        self.control.recycle_buffer(buf);
    }

    /// Returns whether realtime FFT capture is currently enabled.
    #[cfg(any(test, target_os = "macos"))]
    pub fn is_enabled(&self) -> bool {
        self.tap.is_enabled()
    }

    /// Invalidates queued PCM and requests that the worker clear its sliding window and peak state.
    pub fn reset(&self) {
        self.tap.advance_epoch();
        if self.tap.is_enabled() {
            self.tap.unpark_worker();
        }
    }

    /// Returns whether `epoch` matches the currently active capture epoch while capture is enabled.
    pub fn is_current_epoch(&self, epoch: u64) -> bool {
        self.tap.is_enabled() && self.tap.current_epoch() == epoch
    }

    /// Subscribes to emitted spectrum frames (`SPECTRUM_BANDS` values in `0.0..=1.0`), paired with
    /// their capture epoch.
    pub fn subscribe(&self) -> SimpleReceiver<SpectrumFrame> {
        let rx = self.fft_result_tx.subscribe();
        self.tap.unpark_worker();
        rx
    }

    #[cfg(test)]
    fn hold_worker(&self) {
        self.control.paused.store(true, Ordering::SeqCst);
        self.tap.unpark_worker();
        while !self.control.worker_parked.load(Ordering::SeqCst)
            && !self.control.shutdown.load(Ordering::SeqCst)
        {
            thread::yield_now();
        }
    }

    #[cfg(test)]
    fn release_worker(&self) {
        self.control.paused.store(false, Ordering::SeqCst);
        self.tap.unpark_worker();
    }

    fn ensure_worker_started(&self) -> Result<()> {
        let mut slot = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_some() {
            return Ok(());
        }
        let tap = Arc::clone(&self.tap);
        let tx = self.fft_result_tx.clone();
        let subscriber_check = self.subscriber_check.clone();
        let control = Arc::clone(&self.control);
        let handle = thread::Builder::new()
            .name("rune-realtime-fft".to_string())
            .spawn(move || run_worker(tap, tx, subscriber_check, control))
            .context("Failed to spawn realtime FFT worker thread")?;
        let _ = self.tap.worker_thread.set(handle.thread().clone());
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
        self.tap.clear_ring();
        self.control.shutdown.store(true, Ordering::Release);
        self.tap.unpark_worker();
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

fn run_worker(
    tap: Arc<FftTap>,
    fft_result_tx: SimpleSender<SpectrumFrame>,
    subscriber_check: Option<SubscriberCheck>,
    control: Arc<WorkerControl>,
) {
    let mut consumer: Option<Consumer<PcmChunk>> = None;
    let mut analyzer = SpectrumAnalyzer::new(DEFAULT_SAMPLE_RATE);
    let mut spectrum_buf = Vec::with_capacity(analyzer.fft_size);
    let mut last_epoch: Option<u64> = None;
    let mut last_frame_was_silent = false;

    let has_subscribers =
        || fft_result_tx.has_receivers() && subscriber_check.as_ref().is_none_or(|check| check());

    loop {
        if control.shutdown.load(Ordering::Acquire) {
            return;
        }
        #[cfg(test)]
        if control.paused.load(Ordering::SeqCst) {
            control.worker_parked.store(true, Ordering::SeqCst);
            while control.paused.load(Ordering::SeqCst) && !control.shutdown.load(Ordering::Acquire)
            {
                thread::park();
            }
            control.worker_parked.store(false, Ordering::SeqCst);
            continue;
        }
        if !tap.is_enabled() {
            // Drop our consumer end so the lazily allocated ring buffer is freed while realtime
            // FFT is disabled.
            consumer = None;
            let current_epoch = tap.current_epoch();
            if last_epoch != Some(current_epoch) {
                analyzer.reset();
                last_epoch = Some(current_epoch);
                last_frame_was_silent = false;
            }
            #[cfg(test)]
            control.disabled_parked.store(true, Ordering::SeqCst);
            while !tap.is_enabled() && !control.shutdown.load(Ordering::Acquire) {
                #[cfg(test)]
                if control.paused.load(Ordering::SeqCst) {
                    break;
                }
                thread::park();
            }
            #[cfg(test)]
            control.disabled_parked.store(false, Ordering::SeqCst);
            continue;
        }

        if consumer.as_ref().is_none_or(Consumer::is_abandoned) {
            consumer = tap.take_consumer();
        }

        let mut active_epoch = tap.current_epoch();
        if last_epoch != Some(active_epoch) {
            analyzer.reset();
            last_epoch = Some(active_epoch);
            last_frame_was_silent = false;
        }

        if !has_subscribers() {
            #[cfg(test)]
            control.completed_ticks.fetch_add(1, Ordering::SeqCst);
            tap.worker_idle.store(true, Ordering::SeqCst);
            #[cfg(test)]
            let paused = control.paused.load(Ordering::SeqCst);
            #[cfg(not(test))]
            let paused = false;
            let should_park = !has_subscribers()
                && tap.is_enabled()
                && !control.shutdown.load(Ordering::Acquire)
                && !paused;
            if should_park {
                thread::park();
            }
            tap.worker_idle.store(false, Ordering::SeqCst);
            continue;
        }

        let mut ingested = false;
        if let Some(ring_consumer) = consumer.as_mut() {
            while let Ok(chunk) = ring_consumer.pop() {
                let latest_epoch = tap.current_epoch();
                if latest_epoch > active_epoch {
                    active_epoch = latest_epoch;
                    analyzer.reset();
                    last_epoch = Some(active_epoch);
                    last_frame_was_silent = false;
                    ingested = false;
                }
                if chunk.epoch != active_epoch {
                    continue;
                }
                if chunk.sample_rate > 0 {
                    analyzer.set_sample_rate(chunk.sample_rate);
                }
                let channels = usize::from(chunk.channels).max(1);
                if analyzer.push_interleaved(chunk.initialized_samples(), channels) > 0 {
                    ingested = true;
                }
            }
        }

        if ingested && tap.is_enabled() && tap.current_epoch() == active_epoch && has_subscribers()
        {
            let is_silent = analyzer.compute_into(&mut spectrum_buf);
            if !(is_silent && last_frame_was_silent)
                && tap.is_enabled()
                && tap.current_epoch() == active_epoch
                && has_subscribers()
            {
                last_frame_was_silent = is_silent;
                let values =
                    std::mem::replace(&mut spectrum_buf, control.take_buffer(analyzer.fft_size));
                fft_result_tx.send(SpectrumFrame {
                    epoch: active_epoch,
                    values,
                });
                #[cfg(test)]
                control.emitted_frames.fetch_add(1, Ordering::SeqCst);
            }
        }

        #[cfg(test)]
        control.completed_ticks.fetch_add(1, Ordering::SeqCst);

        if tap.is_enabled() && !control.shutdown.load(Ordering::Acquire) {
            if ingested {
                let tick_interval =
                    Duration::from_nanos(control.tick_interval_ns.load(Ordering::Acquire));
                thread::park_timeout(tick_interval);
            } else {
                tap.worker_idle.store(true, Ordering::SeqCst);
                // `store(..., SeqCst)` pairs with `wake_if_idle`'s `SeqCst` fence so
                // `worker_idle = true` is globally visible before checking the ring.
                let has_pending_chunks = consumer.as_ref().is_some_and(|c| !c.is_empty());
                if has_pending_chunks
                    || !tap.is_enabled()
                    || control.shutdown.load(Ordering::Acquire)
                {
                    tap.worker_idle.store(false, Ordering::SeqCst);
                } else {
                    // Unconditionally park until a wakeup (new samples, config/tier change,
                    // reset, subscribe, or shutdown) unparks this thread.
                    thread::park();
                    tap.worker_idle.store(false, Ordering::SeqCst);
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

    impl RealTimeFFT {
        fn emitted_frames(&self) -> u64 {
            self.control.emitted_frames.load(Ordering::SeqCst)
        }

        fn completed_ticks(&self) -> u64 {
            self.control.completed_ticks.load(Ordering::SeqCst)
        }

        async fn wait_for_emissions(&self, target: u64) {
            tokio_time::timeout(DEADLINE, async {
                while self.emitted_frames() < target {
                    thread::yield_now();
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("timed out waiting for FFT worker to emit frames");
        }

        async fn wait_for_ticks(&self, target: u64) {
            tokio_time::timeout(DEADLINE, async {
                while self.completed_ticks() < target {
                    thread::yield_now();
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("timed out waiting for FFT worker to complete ticks");
        }

        async fn wait_until_idle(&self) {
            tokio_time::timeout(DEADLINE, async {
                while !self.tap.worker_idle.load(Ordering::SeqCst) {
                    thread::yield_now();
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("timed out waiting for FFT worker to become idle");
        }

        async fn wait_until_disabled_parked(&self) {
            tokio_time::timeout(DEADLINE, async {
                while !self.control.disabled_parked.load(Ordering::SeqCst) {
                    thread::yield_now();
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("timed out waiting for disabled FFT worker to park");
        }
    }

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

    /// Waits for an active `flame_visualization` frame with a normalized peak of 1.0, validating
    /// every intermediate frame.
    async fn wait_for_active_flame(receiver: &SimpleReceiver<SpectrumFrame>) -> SpectrumFrame {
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
                let (_, val) = peak_band(&frame.values);
                if val > 0.99 {
                    return frame;
                }
            }
        })
        .await
        .expect("timed out waiting for active flame_visualization frame")
    }

    #[test]
    fn flame_visualization_produces_symmetric_nuttall_bell_normalized_to_one() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);
        let stride = SpectrumAnalyzer::stride_for_rate(48_000);
        // Feed a full 512-sample (6.14 s) window of a non-harmonic multi-tone signal.
        let total_frames = FFT_SIZE * stride;
        let mut pcm = Vec::with_capacity(total_frames * 2);
        for i in 0..total_frames {
            let t = i as f32 / 48_000.0;
            let sample = 0.4 * (TAU * 440.0 * t).sin()
                + 0.3 * (TAU * 733.0 * t).sin()
                + 0.2 * (TAU * 1_618.0 * t).sin();
            pcm.push(sample);
            pcm.push(sample);
        }
        let pushed = analyzer.push_interleaved(&pcm, 2);
        assert_eq!(pushed, FFT_SIZE);

        let spectrum = analyzer.compute();
        assert_eq!(spectrum.len(), SPECTRUM_BANDS);
        assert!(
            spectrum
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        );

        let (_, peak_val) = peak_band(&spectrum);
        assert!(
            (peak_val - 1.0).abs() < 1e-5,
            "peak must normalize to 1.0, got {peak_val}"
        );
        // Frequency-domain Nuttall window tapers outer edges to zero.
        assert!(spectrum[0] < 1e-6, "left edge should be 0: {}", spectrum[0]);
        assert!(
            spectrum[SPECTRUM_BANDS - 1] < 1e-6,
            "right edge should be 0: {}",
            spectrum[SPECTRUM_BANDS - 1]
        );
        // Energy is concentrated in the interior under the Nuttall bell.
        let edge_avg: f32 = spectrum[..32].iter().sum::<f32>() / 32.0;
        let center_avg: f32 = spectrum[192..320].iter().sum::<f32>() / 128.0;
        assert!(
            center_avg > edge_avg * 5.0,
            "center ({center_avg}) should strongly exceed outer edges ({edge_avg})"
        );
    }

    #[test]
    fn subsampling_cadence_adapts_across_sample_rates() {
        let mut analyzer = SpectrumAnalyzer::new(44_100);
        for rate in [8_000_u32, 44_100, 48_000, 96_000] {
            analyzer.set_sample_rate(rate);
            let stride = SpectrumAnalyzer::stride_for_rate(rate);
            let pcm = sine_interleaved(440.0, rate, 2, stride * 32, 0.5);
            let pushed = analyzer.push_interleaved(&pcm, 2);
            assert_eq!(pushed, 32, "rate {rate} should push 32 sub-samples");
            let spectrum = analyzer.compute();
            assert_eq!(spectrum.len(), SPECTRUM_BANDS);
            let (_, peak) = peak_band(&spectrum);
            assert!(
                (peak - 1.0).abs() < 1e-5,
                "rate {rate}: expected peak 1.0, got {peak}"
            );
        }
    }

    #[test]
    fn silence_dc_and_non_finite_samples_emit_zeros_without_nan() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);
        let stride = SpectrumAnalyzer::stride_for_rate(48_000);

        // Exact silence yields all zeros.
        analyzer.push_interleaved(&vec![0.0; stride * 8 * 2], 2);
        let silence = analyzer.compute();
        assert_eq!(silence.len(), SPECTRUM_BANDS);
        assert!(silence.iter().all(|&v| v == 0.0), "{silence:?}");

        // Full-window pure DC offset yields all zeros because Nuttall[0] == 0 zeroes the DC bin.
        analyzer.reset();
        analyzer.push_interleaved(&vec![0.5; stride * FFT_SIZE * 2], 2);
        let dc = analyzer.compute();
        assert!(
            dc.iter().all(|&v| v == 0.0),
            "pure DC leaked into flame_visualization: {dc:?}"
        );

        // Non-finite samples mixed into audio do not panic or emit NaN.
        analyzer.reset();
        let mut corrupted = sine_interleaved(440.0, 48_000, 2, stride * 16, 0.5);
        corrupted[0] = f32::NAN;
        corrupted[1] = f32::INFINITY;
        corrupted[stride * 2] = f32::NEG_INFINITY;
        analyzer.push_interleaved(&corrupted, 2);
        let spectrum = analyzer.compute();
        assert_eq!(spectrum.len(), SPECTRUM_BANDS);
        assert!(
            spectrum
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
            "non-finite or out-of-range spectrum: {spectrum:?}"
        );

        // All non-finite input yields all zeros without panicking.
        analyzer.reset();
        analyzer.push_interleaved(&vec![f32::NAN; stride * 8 * 2], 2);
        let all_nan = analyzer.compute();
        assert!(all_nan.iter().all(|&v| v == 0.0));
    }

    #[tokio::test]
    async fn disabled_fft_emits_nothing_and_does_no_tap_work() {
        let fft = RealTimeFFT::new();
        assert!(!fft.is_enabled());
        let _receiver = fft.subscribe();

        let pcm = sine_interleaved(440.0, 48_000, 2, 8_192, 0.5);
        let played: Vec<f32> = fft
            .wrap_source(pcm_source(2, 48_000, pcm.clone()))
            .collect();
        assert_eq!(played, pcm);
        assert!(
            fft.worker
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none(),
            "disabled FFT must not spawn a worker thread"
        );
        assert!(
            fft.tap
                .producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none(),
            "disabled FFT must not allocate a PCM ring buffer"
        );
        assert_eq!(
            fft.emitted_frames(),
            0,
            "disabled FFT must not emit spectrum frames"
        );
    }

    #[tokio::test]
    async fn worker_emits_ordered_spectra_handles_format_change_and_stops_when_idle() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();

        // 440 Hz stereo at 48 kHz: hold worker while feeding so all chunks drain in one pass.
        fft.hold_worker();
        let pcm_440 = sine_interleaved(440.0, 48_000, 2, 4_096, 0.5);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, pcm_440)).collect();
        fft.release_worker();

        let _ = wait_for_active_flame(&receiver).await;
        fft.wait_until_idle().await;
        assert_eq!(fft.emitted_frames(), 1);

        // Waking an idle worker with no new PCM must emit nothing.
        let ticks_at_idle = fft.completed_ticks();
        let emitted_at_idle = fft.emitted_frames();
        fft.tap.unpark_worker();
        fft.wait_for_ticks(ticks_at_idle + 1).await;
        fft.wait_until_idle().await;
        assert_eq!(
            fft.emitted_frames(),
            emitted_at_idle,
            "idle FFT should stop emitting once PCM stops arriving"
        );

        // Format change to 733 Hz mono at 44.1 kHz.
        fft.hold_worker();
        let pcm_733 = sine_interleaved(733.0, 44_100, 1, 4_096, 0.5);
        let _: Vec<f32> = fft.wrap_source(pcm_source(1, 44_100, pcm_733)).collect();
        fft.release_worker();
        let _ = wait_for_active_flame(&receiver).await;
        fft.wait_until_idle().await;
        assert_eq!(fft.emitted_frames(), emitted_at_idle + 1);

        // Disabling stops emissions and clears stale state before re-enabling.
        fft.set_enabled(false).unwrap();
        fft.wait_until_disabled_parked().await;
        let emitted_when_disabled = fft.emitted_frames();

        let pcm_ignored = sine_interleaved(500.0, 48_000, 2, 4_096, 0.5);
        let _: Vec<f32> = fft
            .wrap_source(pcm_source(2, 48_000, pcm_ignored))
            .collect();
        assert_eq!(
            fft.emitted_frames(),
            emitted_when_disabled,
            "FFT must not emit while disabled"
        );

        // Re-enable and feed short silence so any un-cleared pre-disable audio would be detected.
        fft.set_enabled(true).unwrap();
        fft.hold_worker();
        let short_silence = vec![0.0_f32; 512 * 2];
        let _: Vec<f32> = fft
            .wrap_source(pcm_source(2, 48_000, short_silence))
            .collect();
        fft.release_worker();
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

    fn feed_writer(fft: &RealTimeFFT, channels: u16, sample_rate: u32) -> FftWriter {
        fft.feed().begin(
            NonZero::new(channels).unwrap(),
            NonZero::new(sample_rate).unwrap(),
        )
    }

    #[tokio::test]
    async fn fed_samples_give_the_spectrum_that_a_source_of_them_gives() {
        let pcm = sine_interleaved(440.0, 48_000, 2, 4_096, 0.5);
        let mut spectra = Vec::new();
        for fed in [false, true] {
            let fft = RealTimeFFT::new();
            // As while a host plays: the player's own output is not active.
            fft.set_playback_active(false);
            let receiver = fft.subscribe();
            fft.set_enabled(true).unwrap();
            fft.hold_worker();
            if fed {
                let writer = feed_writer(&fft, 2, 48_000);
                // Not in the sizes of the chunks.
                for samples in pcm.chunks(1_000) {
                    writer.write(samples);
                }
            } else {
                fft.wrap_source(pcm_source(2, 48_000, pcm.clone()))
                    .for_each(drop);
            }
            fft.release_worker();
            spectra.push(wait_for_active_flame(&receiver).await.values);
        }
        assert_eq!(spectra[0], spectra[1]);
    }

    fn queued_samples(fft: &RealTimeFFT) -> usize {
        let mut consumer = fft.tap.consumer.lock().unwrap();
        let mut samples = 0;
        while let Ok(chunk) = consumer.as_mut().unwrap().pop() {
            assert_eq!(chunk.epoch, fft.tap.current_epoch());
            samples += chunk.initialized_samples().len();
        }
        samples
    }

    #[test]
    fn a_feed_writer_copies_whole_frames_until_another_source_begins() {
        // No worker, so that what is queued stays.
        let fft = RealTimeFFT::new();
        let writer = feed_writer(&fft, 3, 48_000);
        writer.write(&[0.5; 9]);
        fft.tap.ensure_ring();
        assert_eq!(queued_samples(&fft), 0, "a disabled analyzer takes nothing");

        fft.tap.set_enabled(true);
        writer.write(&[0.5; 10]);
        writer.write(&[0.5; 2]);
        assert_eq!(queued_samples(&fft), 9);
        writer.write(&[0.5; 3 * 500]);
        assert_eq!(queued_samples(&fft), 1_500);

        // A reset only drops what is queued.
        fft.tap.advance_epoch();
        writer.write(&[0.5; 3]);
        assert_eq!(queued_samples(&fft), 3);

        let wide = feed_writer(&fft, u16::try_from(CHUNK_SAMPLES + 1).unwrap(), 48_000);
        wide.write(&[0.5; CHUNK_SAMPLES + 1]);
        writer.write(&[0.5; 3]);
        assert_eq!(queued_samples(&fft), 0);
    }

    #[tokio::test]
    async fn same_format_track_switch_resets_analyzer_and_discards_queued_pcm() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();

        // Warm analyzer with a loud 440 Hz stereo 48 kHz track.
        fft.hold_worker();
        let track1 = sine_interleaved(440.0, 48_000, 2, 4_096, 0.8);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, track1)).collect();
        fft.release_worker();
        let _ = wait_for_active_flame(&receiver).await;
        fft.wait_until_idle().await;
        assert_eq!(fft.emitted_frames(), 1);

        // Install a same-format 48 kHz stereo track with short silence:
        // previous track audio must NOT carry over into the new track's spectrum.
        fft.hold_worker();
        let track2_silence = vec![0.0_f32; 512 * 2];
        let _: Vec<f32> = fft
            .wrap_source(pcm_source(2, 48_000, track2_silence))
            .collect();
        fft.release_worker();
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

        // First half: 440 Hz tone (0.1 s = 4800 frames); second half: silence (0.1 s = 4800 frames).
        // Uses rodio's real phase-preserving SamplesBuffer.
        let mut pcm = sine_interleaved(440.0, 48_000, 2, 4_800, 0.8);
        pcm.extend(std::iter::repeat_n(0.0_f32, 4_800 * 2));
        let mut source = fft.wrap_source(pcm_source(2, 48_000, pcm));

        // Pull the first 3000 frames (440 Hz tone) and confirm the analyzer emits an active flame.
        fft.hold_worker();
        let _: Vec<f32> = source.by_ref().take(3_000 * 2).collect();
        fft.release_worker();
        let _ = wait_for_active_flame(&receiver).await;
        fft.wait_until_idle().await;
        assert_eq!(fft.emitted_frames(), 1);

        // Hold the worker deterministically before enqueuing a pre-seek loud batch + 1 extra
        // sample (mid-frame seek), then seek into the silent second half and enqueue short silence
        // frames before releasing the worker.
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
        let ticks_before_reset = fft.completed_ticks();
        let emitted_before_reset = fft.emitted_frames();
        let loud = sine_interleaved(440.0, 48_000, 2, 1_024, 0.8);
        let mut reset_source = fft.wrap_source(pcm_source(2, 48_000, loud));
        let _: Vec<f32> = reset_source.by_ref().take(512 * 2).collect();
        fft.reset();
        fft.release_worker();

        fft.wait_for_ticks(ticks_before_reset + 1).await;
        fft.wait_until_idle().await;
        assert_eq!(
            fft.emitted_frames(),
            emitted_before_reset,
            "reset did not discard queued PCM"
        );

        // Feed loud PCM and short silence through the SAME wrapped source while the worker is
        // held, toggling disable -> re-enable between the two batches so `set_enabled` is the
        // ONLY epoch change between them.
        let mut combined = sine_interleaved(440.0, 48_000, 2, 1_024, 0.8);
        combined.extend(std::iter::repeat_n(0.0_f32, 512 * 2));
        let mut same_source = fft.wrap_source(pcm_source(2, 48_000, combined));

        fft.hold_worker();
        let ticks_before_toggle = fft.completed_ticks();
        let emitted_before_toggle = fft.emitted_frames();
        let _: Vec<f32> = same_source.by_ref().take(1_024 * 2).collect();
        fft.set_enabled(false).unwrap();
        fft.set_enabled(true).unwrap();
        let _: Vec<f32> = same_source.collect();
        fft.release_worker();

        fft.wait_for_ticks(ticks_before_toggle + 1).await;
        fft.wait_until_idle().await;
        let emitted_count = fft.emitted_frames() - emitted_before_toggle;
        assert!(
            emitted_count >= 1,
            "expected post-reenable silence spectrum"
        );

        for _ in 0..emitted_count {
            let frame = tokio_time::timeout(DEADLINE, receiver.recv())
                .await
                .expect("timed out reading post-reenable silence spectrum")
                .expect("channel closed");
            assert!(fft.is_current_epoch(frame.epoch));
            assert!(
                frame.values.iter().all(|&v| v == 0.0),
                "stale queued PCM survived rapid disable/re-enable: {:?}",
                frame.values
            );
        }
    }

    #[tokio::test]
    async fn stale_queued_spectrum_frame_is_rejected_by_epoch_check() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();

        // Produce a valid Track A spectrum frame and confirm the channel is drained afterward.
        fft.hold_worker();
        let track_a = sine_interleaved(440.0, 48_000, 2, 4_096, 0.8);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, track_a)).collect();
        fft.release_worker();
        let frame_a = wait_for_active_flame(&receiver).await;
        assert!(fft.is_current_epoch(frame_a.epoch));
        fft.wait_until_idle().await;
        assert_eq!(fft.emitted_frames(), 1);

        // Enqueue another Track A frame and wait deterministically until the worker has published
        // exactly one frame into SimpleChannel, then install Track B BEFORE the consumer reads it.
        fft.hold_worker();
        let emitted_before_a2 = fft.emitted_frames();
        let track_a_more = sine_interleaved(440.0, 48_000, 2, 2_048, 0.8);
        let mut src_a2 = fft.wrap_source(pcm_source(2, 48_000, track_a_more));
        let _: Vec<f32> = src_a2.by_ref().collect();
        fft.release_worker();
        fft.wait_for_emissions(emitted_before_a2 + 1).await;
        fft.wait_until_idle().await;
        assert_eq!(fft.emitted_frames(), emitted_before_a2 + 1);

        // Installing Track B advances the epoch without draining SimpleChannel.
        fft.hold_worker();
        let track_b = sine_interleaved(733.0, 48_000, 2, 4_096, 0.8);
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
        fft.release_worker();
        let frame_b = wait_for_active_flame(&receiver).await;
        assert!(fft.is_current_epoch(frame_b.epoch));

        fft.reset();
        assert!(
            !fft.is_current_epoch(frame_b.epoch),
            "frame should be rejected after reset"
        );
    }

    #[test]
    fn fft_tap_fast_path_caches_format_and_wraps_channels() {
        struct CountingSource {
            samples: Vec<f32>,
            index: usize,
            channels: u16,
            format_calls: Arc<AtomicU64>,
        }

        impl Iterator for CountingSource {
            type Item = f32;

            fn next(&mut self) -> Option<Self::Item> {
                let sample = *self.samples.get(self.index)?;
                self.index += 1;
                Some(sample)
            }
        }

        impl Source for CountingSource {
            fn current_span_len(&self) -> Option<usize> {
                None
            }

            fn channels(&self) -> ChannelCount {
                self.format_calls.fetch_add(1, Ordering::Relaxed);
                std::num::NonZero::new(self.channels).unwrap()
            }

            fn sample_rate(&self) -> SampleRate {
                self.format_calls.fetch_add(1, Ordering::Relaxed);
                std::num::NonZero::new(48_000).unwrap()
            }

            fn total_duration(&self) -> Option<Duration> {
                None
            }
        }

        let tap = FftTap::new();
        tap.ensure_ring();
        let mut consumer = tap.take_consumer().unwrap();
        let format_calls = Arc::new(AtomicU64::new(0));
        // 3-channel source: 300 frames (900 samples).
        let samples: Vec<f32> = (0..900).map(|i| (i % 3) as f32).collect();
        let mut wrapped = tap.wrap(CountingSource {
            samples,
            index: 0,
            channels: 3,
            format_calls: Arc::clone(&format_calls),
        });
        let calls_after_wrap = format_calls.load(Ordering::Relaxed);

        // Pull 1 sample while disabled -> zero extra format calls, nothing queued.
        assert_eq!(wrapped.next(), Some(0.0));
        assert_eq!(format_calls.load(Ordering::Relaxed), calls_after_wrap);
        assert!(consumer.pop().is_err());

        // Enable mid-frame -> capture starts cleanly on channel 0 of the next frame with zero
        // extra format calls.
        tap.set_enabled(true);
        let _: Vec<f32> = wrapped.collect();
        assert_eq!(format_calls.load(Ordering::Relaxed), calls_after_wrap);

        let mut captured = Vec::new();
        while let Ok(chunk) = consumer.pop() {
            assert_eq!(chunk.channels, 3);
            assert_eq!(chunk.sample_rate, 48_000);
            captured.extend_from_slice(chunk.initialized_samples());
        }
        assert_eq!(captured.len(), 900 - 3);
        assert!(
            captured
                .chunks_exact(3)
                .all(|frame| frame == [0.0, 1.0, 2.0])
        );
    }

    #[tokio::test]
    async fn ring_buffer_is_lazily_allocated_and_reclaimed_and_subscriber_gated() {
        let subscribed = Arc::new(AtomicBool::new(false));
        let subscribed_check = Arc::clone(&subscribed);
        let fft = RealTimeFFT::new()
            .with_subscriber_check(Arc::new(move || subscribed_check.load(Ordering::Acquire)));

        // Ring is unallocated before enabling.
        assert!(
            fft.tap
                .producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
        );

        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();
        assert!(
            fft.tap
                .producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
        );

        // With external subscriber_check returning false, no frames are emitted.
        fft.hold_worker();
        let ticks_before_unsubscribed = fft.completed_ticks();
        let emitted_before_unsubscribed = fft.emitted_frames();
        let pcm = sine_interleaved(440.0, 48_000, 2, 4_096, 0.5);
        let _: Vec<f32> = fft
            .wrap_source(pcm_source(2, 48_000, pcm.clone()))
            .collect();
        fft.release_worker();
        fft.wait_for_ticks(ticks_before_unsubscribed + 1).await;
        fft.wait_until_idle().await;
        assert_eq!(
            fft.emitted_frames(),
            emitted_before_unsubscribed,
            "FFT should not emit when external subscriber_check is false"
        );

        // Once an external subscriber attaches, frames are emitted.
        subscribed.store(true, Ordering::Release);
        fft.hold_worker();
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, pcm)).collect();
        fft.release_worker();
        let _ = wait_for_active_flame(&receiver).await;

        // Disabling reclaims the producer ring slot.
        fft.set_enabled(false).unwrap();
        assert!(
            fft.tap
                .producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
        );
    }

    #[tokio::test]
    async fn idle_worker_wakes_without_lost_wakeup_when_playback_inactive() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_playback_active(false);
        fft.set_enabled(true).unwrap();

        // Wait until the worker has drained the empty ring and parked indefinitely.
        fft.wait_until_idle().await;

        // Feed audio while playback_active is false so only `wake_if_idle` (`unpark`) can wake it.
        let pcm = sine_interleaved(440.0, 48_000, 2, 4_096, 0.5);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, pcm)).collect();
        let _ = wait_for_active_flame(&receiver).await;
    }

    #[tokio::test]
    async fn consecutive_silent_frames_in_same_epoch_emit_only_once() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();

        let silence_batch = vec![0.0_f32; 512 * 2];
        let mut source = fft.wrap_source(pcm_source(2, 48_000, vec![0.0_f32; 512 * 2 * 3]));

        // First silent batch in the epoch emits one all-zero frame.
        fft.hold_worker();
        let _: Vec<f32> = source.by_ref().take(silence_batch.len()).collect();
        fft.release_worker();
        let first = tokio_time::timeout(DEADLINE, receiver.recv())
            .await
            .expect("timed out waiting for initial silence frame")
            .expect("channel closed");
        assert!(first.values.iter().all(|&v| v == 0.0));
        fft.wait_until_idle().await;
        assert_eq!(fft.emitted_frames(), 1);

        // Second silent batch in the same epoch is suppressed.
        fft.hold_worker();
        let ticks_before = fft.completed_ticks();
        let _: Vec<f32> = source.by_ref().take(silence_batch.len()).collect();
        fft.release_worker();
        fft.wait_for_ticks(ticks_before + 1).await;
        fft.wait_until_idle().await;
        assert_eq!(fft.emitted_frames(), 1);

        // Non-silent audio in the same epoch resumes emission immediately.
        fft.hold_worker();
        let loud = sine_interleaved(440.0, 48_000, 2, 4_096, 0.8);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, loud)).collect();
        fft.release_worker();
        let _ = wait_for_active_flame(&receiver).await;
        assert_eq!(fft.emitted_frames(), 2);
    }

    #[test]
    fn realfft_spectrum_matches_complex_rustfft_reference() {
        use rustfft::FftPlanner;

        fn reference_compute(analyzer: &SpectrumAnalyzer) -> Vec<f32> {
            let fft_size = analyzer.fft_size;
            let mut out = vec![0.0_f32; fft_size];
            if analyzer.ring_filled == 0 {
                return out;
            }
            let mut planner = FftPlanner::<f32>::new();
            let fft = planner.plan_fft_forward(fft_size);
            let mut fft_buf = vec![Complex::new(0.0, 0.0); fft_size];
            let pad = fft_size - analyzer.ring_filled;
            if pad == 0 {
                let tail = &analyzer.ring[analyzer.ring_pos..];
                let head = &analyzer.ring[..analyzer.ring_pos];
                let mut idx = 0;
                for &sample in tail {
                    fft_buf[idx] = Complex::new(sample, 0.0);
                    idx += 1;
                }
                for &sample in head {
                    fft_buf[idx] = Complex::new(sample, 0.0);
                    idx += 1;
                }
            } else {
                for i in 0..analyzer.ring_filled {
                    fft_buf[pad + i] = Complex::new(analyzer.ring[i], 0.0);
                }
            }
            let mut scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len()];
            fft.process_with_scratch(&mut fft_buf, &mut scratch);

            let mut magnitudes = vec![0.0_f32; fft_size];
            let mut max_value = 0.0_f32;
            for i in 0..fft_size {
                let raw = fft_buf[i].norm();
                let weighted = if raw.is_finite() {
                    raw * analyzer.window[i]
                } else {
                    0.0
                };
                magnitudes[i] = weighted;
                if weighted > max_value {
                    max_value = weighted;
                }
            }
            if max_value <= SILENCE_EPSILON || !max_value.is_finite() {
                return out;
            }
            let inv_max = 1.0 / max_value;
            for (dst, &v) in out.iter_mut().zip(magnitudes.iter()) {
                *dst = (v * inv_max).clamp(0.0, 1.0);
            }
            out
        }

        let sample_rate = 48_000;
        let stride = SpectrumAnalyzer::stride_for_rate(sample_rate);
        let mut cases: Vec<(&str, Vec<f32>)> = Vec::new();
        cases.push((
            "sine_partial_fill",
            sine_interleaved(440.0, sample_rate, 1, stride * 128, 0.6),
        ));
        cases.push((
            "sine_full_ring",
            sine_interleaved(1_000.0, sample_rate, 1, stride * 700, 0.8),
        ));
        let mut multi_tone = Vec::with_capacity(stride * 600);
        for i in 0..(stride * 600) {
            let t = i as f32 / sample_rate as f32;
            multi_tone.push(
                0.35 * (TAU * 110.0 * t).sin()
                    + 0.25 * (TAU * 440.0 * t).sin()
                    + 0.2 * (TAU * 2_500.0 * t).sin()
                    + 0.1 * (TAU * 11_000.0 * t).sin(),
            );
        }
        cases.push(("multi_tone_wrapped", multi_tone));
        let mut impulse = vec![0.0_f32; stride * 512];
        impulse[stride * 200] = 1.0;
        cases.push(("impulse", impulse));
        cases.push(("silence", vec![0.0_f32; stride * 512]));

        let mut analyzer = SpectrumAnalyzer::new(sample_rate);
        let mut actual = Vec::new();
        let mut overall_max_diff = 0.0_f32;
        for (name, pcm) in cases {
            analyzer.reset();
            analyzer.push_interleaved(&pcm, 1);
            let actual_silent = analyzer.compute_into(&mut actual);
            let expected = reference_compute(&analyzer);
            let expected_silent = expected.iter().all(|&v| v == 0.0);
            assert_eq!(
                actual_silent, expected_silent,
                "silence flag mismatch on {name}"
            );
            let max_diff = actual
                .iter()
                .zip(expected.iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0_f32, f32::max);
            overall_max_diff = overall_max_diff.max(max_diff);
            assert!(
                max_diff < 1e-5,
                "case {name} exceeded parity tolerance: max_abs_diff={max_diff:e}"
            );
        }
        assert!(overall_max_diff < 1e-5);
    }

    #[tokio::test]
    async fn buffer_pool_reuses_allocation_across_frames_without_realloc() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_enabled(true).unwrap();

        // Warm pool with one preallocated buffer and verify steady-state pointer reuse.
        let seeded = vec![0.0_f32; SPECTRUM_BANDS];
        let seeded_ptr = seeded.as_ptr();
        fft.recycle_buffer(seeded);

        let mut seen_ptrs = std::collections::HashSet::new();
        let pcm = sine_interleaved(440.0, 48_000, 2, 4_096, 0.8);

        for _ in 0..6 {
            fft.hold_worker();
            let _: Vec<f32> = fft
                .wrap_source(pcm_source(2, 48_000, pcm.clone()))
                .collect();
            fft.release_worker();
            let frame = wait_for_active_flame(&receiver).await;
            seen_ptrs.insert(frame.values.as_ptr());
            fft.recycle_buffer(frame.values);
            fft.wait_until_idle().await;
        }
        assert!(
            seen_ptrs.contains(&seeded_ptr),
            "worker should take recycled buffer from pool"
        );
        assert_eq!(
            seen_ptrs.len(),
            2,
            "worker should ping-pong between initial spectrum_buf and pooled buffer with zero new heap allocations; saw {:?}",
            seen_ptrs
        );

        // Verify pool cap is enforced.
        for _ in 0..(SPECTRUM_BUFFER_POOL_CAP + 4) {
            fft.recycle_buffer(Vec::with_capacity(SPECTRUM_BANDS));
        }
        let pool_len = fft
            .control
            .buffer_pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        assert_eq!(pool_len, SPECTRUM_BUFFER_POOL_CAP);

        // Undersized and oversized buffers are rejected cleanly.
        fft.control
            .buffer_pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        fft.recycle_buffer(Vec::with_capacity(16));
        fft.recycle_buffer(Vec::with_capacity(SPECTRUM_BANDS * 2 + 1));
        let pool_len_after = fft
            .control
            .buffer_pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        assert_eq!(pool_len_after, 0);
    }

    #[test]
    fn target_fps_sync_updates_interval_and_clamps_bounds() {
        let fft = RealTimeFFT::new();
        assert_eq!(
            Duration::from_nanos(fft.control.tick_interval_ns.load(Ordering::Acquire)),
            FFT_TICK_INTERVAL
        );

        fft.set_target_fps(30);
        let at_30 = Duration::from_nanos(fft.control.tick_interval_ns.load(Ordering::Acquire));
        assert!(
            (at_30.as_secs_f64() - (1.0 / 30.0)).abs() < 1e-6,
            "expected ~33.33 ms at 30 fps, got {at_30:?}"
        );

        fft.set_target_fps(0);
        let at_min = Duration::from_nanos(fft.control.tick_interval_ns.load(Ordering::Acquire));
        assert!((at_min.as_secs_f64() - 1.0).abs() < 1e-6);

        fft.set_target_fps(500);
        let at_max = Duration::from_nanos(fft.control.tick_interval_ns.load(Ordering::Acquire));
        assert!((at_max.as_secs_f64() - (1.0 / 240.0)).abs() < 1e-6);
    }

    #[tokio::test]
    async fn unconditional_idle_park_wakes_on_samples_tier_reset_and_drop() {
        let fft = RealTimeFFT::new();
        let receiver = fft.subscribe();
        fft.set_playback_active(true);
        fft.set_enabled(true).unwrap();

        // Worker must park unconditionally when enabled with active playback and empty ring.
        fft.wait_until_idle().await;
        let ticks_before = fft.completed_ticks();

        // Changing target FPS wakes the parked worker promptly.
        fft.set_target_fps(30);
        fft.wait_for_ticks(ticks_before + 1).await;
        fft.wait_until_idle().await;

        // Reset wakes the parked worker promptly.
        let ticks_before_reset = fft.completed_ticks();
        fft.reset();
        fft.wait_for_ticks(ticks_before_reset + 1).await;
        fft.wait_until_idle().await;

        // New PCM samples wake the parked worker and emit a valid spectrum.
        let pcm = sine_interleaved(440.0, 48_000, 2, 4_096, 0.8);
        let _: Vec<f32> = fft.wrap_source(pcm_source(2, 48_000, pcm)).collect();
        let _ = wait_for_active_flame(&receiver).await;
        fft.wait_until_idle().await;

        // Dropping while parked unconditionally must unpark and join cleanly without hanging.
        tokio_time::timeout(DEADLINE, async {
            drop(fft);
        })
        .await
        .expect("drop hung waiting for unconditionally parked FFT worker");
    }
}
