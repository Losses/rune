//! A tap that copies every decoded sample, as interleaved `f32` in `-1..1`, into a lock-free
//! single-producer single-consumer ring buffer for a consumer such as the visualizer.
//!
//! The audio thread never blocks and never allocates here. A new source is created per track
//! while the ring has to outlive the tracks, so the producer sits in a shared holder behind a
//! `Mutex` that the audio thread only touches with `try_lock()`. Nothing else contends for it
//! (a second holder exists only while an old source is being dropped), so `try_lock()` is an
//! uncontended atomic operation in practice, and when it does fail the samples are dropped
//! instead of waited for. The same goes for a full ring: the newest samples are dropped.
//!
//! To keep the cost per sample low, samples are staged in a small fixed-size array and moved to
//! the ring in batches. Batches hold whole frames and go into the ring whole or not at all, and
//! staging only starts at a frame boundary, so the consumer always sees aligned interleaved frames.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use rodio::source::SeekError;
use rodio::{ChannelCount, Sample, SampleRate, Source};
use rtrb::{Consumer, Producer, RingBuffer};

/// Capacity of the ring in samples (about 1.4 s of 48 kHz stereo).
pub const PCM_TAP_CAPACITY: usize = 1 << 17;

/// Samples staged on the audio thread before they are moved to the ring.
const BATCH: usize = 1024;

/// Most track starts the log holds at once. It is allocated up front, because the audio thread
/// writes to it; a consumer that does not read for this many track changes loses batches.
const MARKS_CAPACITY: usize = 64;

/// Where each source (track) starts in the ring, counted in samples that went into the ring.
///
/// The ring carries no tag of its own, so a consumer that wants to know which track a sample
/// belongs to reads this log: the producer notes a mark before the first batch of every new
/// source, and the consumer asks for the marks of the samples it has just popped
/// ([`PcmMarks::consume`]). With it a consumer can tell the tail of one track from the head of
/// the next even when both are in the ring at once.
pub struct PcmMarks {
    log: Mutex<MarkLog>,
}

struct MarkLog {
    /// Samples that went into the ring, in total.
    written: u64,
    /// Samples the consumer has taken out, in total.
    read: u64,
    /// The source the last batch came from (0 when none yet or after a new ring).
    last_source: u64,
    /// `(first sample, source)` for each source start not yet taken.
    marks: VecDeque<(u64, u64)>,
}

impl PcmMarks {
    fn new() -> Self {
        Self {
            log: Mutex::new(MarkLog {
                written: 0,
                read: 0,
                last_source: 0,
                marks: VecDeque::with_capacity(MARKS_CAPACITY),
            }),
        }
    }

    /// Audio thread: note a batch of `len` samples of `source` that is about to go into the ring.
    /// Returns false (the batch must be dropped) when the log is busy or full.
    fn note(&self, source: u64, len: usize) -> bool {
        let Some(mut log) = try_lock_recovering(&self.log) else {
            return false;
        };
        if source != log.last_source {
            if log.marks.len() >= MARKS_CAPACITY {
                return false;
            }
            let at = log.written;
            log.marks.push_back((at, source));
            log.last_source = source;
        }
        log.written += len as u64;
        true
    }

    /// Consumer: the consumer has just taken `count` samples out of the ring. Fills `out` with
    /// `(index of the first sample, source)` for each source that starts among them, in order.
    pub fn consume(&self, count: usize, out: &mut Vec<(usize, u64)>) {
        out.clear();
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        let start = log.read;
        let end = start + count as u64;
        debug_assert!(
            end <= log.written,
            "the consumer took {end} samples of {} written",
            log.written
        );
        while let Some(&(at, source)) = log.marks.front() {
            if at >= end {
                break;
            }
            log.marks.pop_front();
            out.push((at.saturating_sub(start) as usize, source));
        }
        log.read = end;
    }
}

/// Audio thread: the guard of `mutex` unless another thread holds it now (`None`: skip this
/// batch, never wait). A lock a panicking thread poisoned is used all the same, as the consumer
/// side does: the data under it is plain counters and a ring, and a tap that stopped for good
/// would silence the visualizer until restart.
fn try_lock_recovering<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

struct ProducerState {
    producer: Option<Producer<f32>>,
    /// The marks of the current ring: every ring has marks of its own, so a consumer of an old
    /// ring can never move the reading place of the new one.
    marks: Arc<PcmMarks>,
}

pub struct PcmTap {
    next_source: AtomicU64,
    enabled: AtomicBool,
    capacity: usize,
    channels: Arc<AtomicU32>,
    sample_rate: Arc<AtomicU32>,
    /// Generation counter - increments on each ring replacement
    generation: Arc<AtomicU64>,
    producer: Mutex<ProducerState>,
    consumer: Mutex<Option<Consumer<f32>>>,
}

impl PcmTap {
    pub fn new() -> Arc<Self> {
        Self::with_capacity(PCM_TAP_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            next_source: AtomicU64::new(1),
            enabled: AtomicBool::new(false),
            capacity,
            channels: Arc::new(AtomicU32::new(0)),
            sample_rate: Arc::new(AtomicU32::new(0)),
            generation: Arc::new(AtomicU64::new(1)),
            producer: Mutex::new(ProducerState {
                producer: None,
                marks: Arc::new(PcmMarks::new()),
            }),
            consumer: Mutex::new(None),
        })
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Current generation of the ring buffer. Increments on each recreation.
    pub fn generation(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.generation)
    }

    /// Where each track starts in the ring (see [`PcmMarks`]).
    pub fn marks(&self) -> Arc<PcmMarks> {
        Arc::clone(
            &self
                .producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .marks,
        )
    }

    /// [`Self::take_consumer`], with the marks of the same ring.
    ///
    /// Allocates the ring (and starts its marks) lazily on the first checkout, as
    /// [`Self::take_consumer`] does. Lock order: consumer, producer.
    pub fn take_consumer_with_marks(&self) -> Option<(Consumer<f32>, Arc<PcmMarks>)> {
        // The ring is replaced under this lock, so the marks are those of this consumer's ring.
        let mut consumer_guard = self.consumer.lock().ok()?;
        let mut producer_guard = self.producer.lock().ok()?;
        if let Some(consumer) = consumer_guard.take() {
            return Some((consumer, Arc::clone(&producer_guard.marks)));
        }
        if producer_guard.producer.is_some() {
            return None;
        }
        let (new_producer, new_consumer) = RingBuffer::new(self.capacity);
        let fresh = Arc::new(PcmMarks::new());
        producer_guard.producer = Some(new_producer);
        producer_guard.marks = Arc::clone(&fresh);
        Some((new_consumer, fresh))
    }

    /// Channel count of the current source (0 before the first track).
    pub fn channels(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.channels)
    }

    /// Sample rate of the current source (0 before the first track).
    pub fn sample_rate(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.sample_rate)
    }

    /// Take the consumer end. There is only one; give it back with [`Self::restore_consumer`].
    /// Allocates the ring buffer lazily on first checkout when unallocated.
    /// Returns `None` if a consumer is already checked out.
    pub fn take_consumer(&self) -> Option<Consumer<f32>> {
        // One path for both: a ring allocated here starts its marks, as the one with marks does.
        self.take_consumer_with_marks()
            .map(|(consumer, _)| consumer)
    }

    pub fn restore_consumer(&self, consumer: Consumer<f32>) {
        if let Ok(mut consumer_guard) = self.consumer.lock() {
            if !self.is_enabled() {
                let mut producer_guard =
                    self.producer.lock().unwrap_or_else(PoisonError::into_inner);
                producer_guard.producer = None;
                *consumer_guard = None;
                // The ring is gone: its marks mean nothing to the next one.
                producer_guard.marks = Arc::new(PcmMarks::new());
                drop(consumer);
                return;
            }
            // Only restore if this consumer belongs to the current generation
            // to avoid overwriting a pending replacement with a stale consumer
            if !consumer.is_abandoned() {
                *consumer_guard = Some(consumer);
            }
            // If the consumer is abandoned, it means the ring was recreated,
            // so we intentionally do NOT restore it to avoid stale state
        }
    }

    /// Recreate the ring buffer, dropping all queued samples.
    /// Any existing consumer (such as the one held by the visualizer) will see its consumer
    /// as abandoned and can request a new one via the tap. The replacement is atomic: both
    /// producer and consumer are swapped together to avoid inconsistent state.
    ///
    /// When the ring is currently unallocated, this skips allocation and only advances the
    /// generation counter.
    fn recreate_ring(&self) {
        // Lock consumer first as it's less likely to be held during audio playback.
        let mut consumer_guard = self.consumer.lock().unwrap_or_else(PoisonError::into_inner);
        let mut producer_guard = self.producer.lock().unwrap_or_else(PoisonError::into_inner);

        if producer_guard.producer.is_none() && consumer_guard.is_none() {
            producer_guard.marks = Arc::new(PcmMarks::new());
            self.generation.fetch_add(1, Ordering::AcqRel);
            return;
        }

        let (new_producer, new_consumer) = RingBuffer::new(self.capacity);

        // Both locks acquired - replace atomically
        let old_producer = producer_guard.producer.replace(new_producer);
        let old_consumer = consumer_guard.replace(new_consumer);
        // The new ring starts at 0: the old marks mean nothing to it.
        producer_guard.marks = Arc::new(PcmMarks::new());
        drop(old_producer);
        drop(old_consumer);

        // Increment generation to invalidate old sources
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Take on the format of a new source, and return the generation its samples belong to.
    fn begin_format(&self, channels: ChannelCount, sample_rate: SampleRate) -> u64 {
        let new_channels = u32::from(channels.get());
        let new_sample_rate = sample_rate.get();
        let old_channels = self.channels.load(Ordering::Acquire);
        let old_sample_rate = self.sample_rate.load(Ordering::Acquire);

        // If the format changed from a previous non-zero format, recreate the ring buffer
        // to drop all queued samples. This prevents old samples from being interpreted
        // with the new format. We skip the initial transition from 0 (no format yet).
        let format_changed = old_channels != 0 && old_channels != new_channels
            || old_sample_rate != 0 && old_sample_rate != new_sample_rate;

        if format_changed {
            // Replace the ring first, then publish the new format.
            // This ensures we never have new-format metadata with an old-format ring.
            // recreate_ring now uses blocking locks, so it always succeeds and never spins.
            self.recreate_ring();
            // Now ring is replaced and generation is incremented, publish the new format
            self.channels.store(new_channels, Ordering::Release);
            self.sample_rate.store(new_sample_rate, Ordering::Release);
        } else {
            // No format change, just update the format
            self.channels.store(new_channels, Ordering::Release);
            self.sample_rate.store(new_sample_rate, Ordering::Release);
        }

        self.generation.load(Ordering::Acquire)
    }

    /// Wrap `source` so that its samples are copied into the ring while the tap is enabled.
    pub fn wrap<S: Source>(self: &Arc<Self>, source: S) -> PcmTapSource<S> {
        let source_generation = self.begin_format(source.channels(), source.sample_rate());
        let cached_channels = source.channels().get().max(1);
        let cached_sample_rate = source.sample_rate().get();
        let remaining_in_span = source.current_span_len();
        PcmTapSource {
            inner: source,
            tap: Arc::clone(self),
            staged: [0.0; BATCH],
            len: 0,
            position: 0,
            channels: cached_channels,
            sample_rate: cached_sample_rate,
            remaining_in_span,
            active: false,
            source_generation,
            source_id: self.next_source.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Start a source whose samples do not come through the player, such as audio captured from
    /// another process, and return the writer that copies them into the ring.
    ///
    /// The ring takes one source at a time: stop the previous one first. Only a change of format
    /// shuts out a source that still writes.
    pub fn begin(
        self: &Arc<Self>,
        channels: ChannelCount,
        sample_rate: SampleRate,
    ) -> PcmTapWriter {
        PcmTapWriter {
            source_generation: self.begin_format(channels, sample_rate),
            source_id: self.next_source.fetch_add(1, Ordering::Relaxed),
            tap: Arc::clone(self),
            channels: usize::from(channels.get()),
        }
    }

    /// Move staged samples to the ring, dropping all of them if the producer is busy or the ring
    /// cannot take them all (a partial batch would split a frame and shift the channels).
    fn push(&self, samples: &[f32], source_generation: u64, source_id: u64) {
        if let Some(mut producer_guard) = try_lock_recovering(&self.producer)
            && let state = &mut *producer_guard
            && let Some(producer) = state.producer.as_mut()
            && let Ok(mut chunk) = producer.write_chunk_uninit(samples.len())
        {
            // Check generation while holding the producer lock to prevent stale writes.
            // If the ring was replaced (via recreate_ring which uses blocking locks), this source's
            // generation won't match and we discard the batch, preventing old-format samples
            // from reaching the new-format consumer.
            if source_generation != self.generation.load(Ordering::Acquire) {
                return;
            }
            // The mark goes in before the samples, so a consumer never pops samples whose
            // source it cannot find.
            if !state.marks.note(source_id, samples.len()) {
                return;
            }
            let (first, second) = chunk.as_mut_slices();
            let (head, tail) = samples.split_at(first.len());
            // SAFETY: `head` and `tail` have the same lengths as `first` and `second`, do not
            // overlap the ring buffer, and every slot of both slices is initialized before
            // `commit_all()`.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    head.as_ptr(),
                    first.as_mut_ptr().cast::<f32>(),
                    head.len(),
                );
                std::ptr::copy_nonoverlapping(
                    tail.as_ptr(),
                    second.as_mut_ptr().cast::<f32>(),
                    tail.len(),
                );
                chunk.commit_all();
            }
        }
    }
}

/// Copies interleaved samples into the ring of a [`PcmTap`]. Made by [`PcmTap::begin`].
pub struct PcmTapWriter {
    tap: Arc<PcmTap>,
    channels: usize,
    /// The generation when this writer was made; it writes nothing once the ring was replaced.
    source_generation: u64,
    /// Which source this is, for [`PcmMarks`] (never 0).
    source_id: u64,
}

impl PcmTapWriter {
    /// Copy `samples` into the ring while the tap is enabled. They start at a frame boundary, and
    /// a frame that is cut off at their end is dropped. Never blocks and never allocates. As with
    /// [`PcmTap::wrap`], frames wider than a batch are not copied.
    pub fn write(&self, samples: &[f32]) {
        if !self.tap.is_enabled() || self.channels > BATCH {
            return;
        }
        let whole_frames = samples.len() - samples.len() % self.channels;
        for batch in samples[..whole_frames].chunks(BATCH - BATCH % self.channels) {
            self.tap.push(batch, self.source_generation, self.source_id);
        }
    }
}

pub struct PcmTapSource<S: Source> {
    inner: S,
    tap: Arc<PcmTap>,
    staged: [f32; BATCH],
    len: usize,
    /// Index of the next sample within its frame (0 = first channel).
    position: u16,
    /// Cached channel count of the current span to avoid per-sample virtual/trait calls.
    channels: u16,
    /// Cached sample rate of the current span.
    sample_rate: u32,
    /// Remaining samples in the current span (`None` when the format is constant).
    remaining_in_span: Option<usize>,
    /// Staging has started at a frame boundary since the tap was enabled.
    active: bool,
    /// The generation when this source was created - if this doesn't match current generation,
    /// this source should not write to the ring
    source_generation: u64,
    /// Which source this is, for [`PcmMarks`] (never 0).
    source_id: u64,
}

impl<S: Source> PcmTapSource<S> {
    #[inline]
    fn refresh_span(&mut self) {
        if let Some(remaining) = &mut self.remaining_in_span {
            if *remaining == 0 {
                let new_channels = self.inner.channels().get().max(1);
                let new_sample_rate = self.inner.sample_rate().get();
                if new_channels != self.channels || new_sample_rate != self.sample_rate {
                    if self.active && self.position == 0 {
                        self.flush();
                    } else {
                        self.len = 0;
                    }
                    self.active = false;
                    self.channels = new_channels;
                    self.sample_rate = new_sample_rate;
                    self.position = 0;
                    if self.source_generation == self.tap.generation.load(Ordering::Acquire) {
                        self.tap
                            .channels
                            .store(u32::from(new_channels), Ordering::Release);
                        self.tap
                            .sample_rate
                            .store(new_sample_rate, Ordering::Release);
                    }
                }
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
        // Only flush if we're still on the current generation
        if self.source_generation == self.tap.generation.load(Ordering::Acquire) {
            self.tap.push(
                &self.staged[..self.len],
                self.source_generation,
                self.source_id,
            );
        }
        self.len = 0;
    }
}

impl<S: Source> Iterator for PcmTapSource<S> {
    type Item = Sample;

    fn next(&mut self) -> Option<Self::Item> {
        let Some(sample) = self.inner.next() else {
            self.flush();
            return None;
        };
        let channels = self.channels;
        if !self.tap.is_enabled() || usize::from(channels) > BATCH {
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
        if self.active || self.position == 0 {
            self.active = true;
            self.staged[self.len] = sample;
            self.len += 1;
            // Flush when the next whole frame would not fit, so batches never split a frame.
            if self.position + 1 == channels && self.len + usize::from(channels) > BATCH {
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

impl<S: Source> Source for PcmTapSource<S> {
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
            let new_channels = self.inner.channels().get().max(1);
            let new_sample_rate = self.inner.sample_rate().get();
            if (new_channels != self.channels || new_sample_rate != self.sample_rate)
                && self.source_generation == self.tap.generation.load(Ordering::Acquire)
            {
                self.tap
                    .channels
                    .store(u32::from(new_channels), Ordering::Release);
                self.tap
                    .sample_rate
                    .store(new_sample_rate, Ordering::Release);
            }
            self.channels = new_channels;
            self.sample_rate = new_sample_rate;
            self.remaining_in_span = self.inner.current_span_len();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;
    use rodio::cpal;
    use std::iter;
    use std::num::NonZero;

    /// 16-bit samples as a source yields them, on the scale of -1 to 1.
    fn scaled(samples: &[i16]) -> Vec<Sample> {
        samples
            .iter()
            .map(|&sample| cpal::Sample::to_sample(sample))
            .collect()
    }

    fn buffer(channels: u16, sample_rate: u32, samples: &[i16]) -> SamplesBuffer {
        SamplesBuffer::new(
            NonZero::new(channels).unwrap(),
            NonZero::new(sample_rate).unwrap(),
            scaled(samples),
        )
    }

    fn source(samples: Vec<i16>) -> SamplesBuffer {
        buffer(2, 48_000, &samples)
    }

    fn begin(tap: &Arc<PcmTap>, channels: u16, sample_rate: u32) -> PcmTapWriter {
        tap.begin(
            NonZero::new(channels).unwrap(),
            NonZero::new(sample_rate).unwrap(),
        )
    }

    fn take_all(consumer: &mut Consumer<f32>) -> Vec<f32> {
        iter::from_fn(|| consumer.pop().ok()).collect()
    }

    #[test]
    fn written_samples_arrive_in_order_with_their_format() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        let writer = begin(&tap, 2, 44_100);
        assert_eq!(tap.channels().load(Ordering::Relaxed), 2);
        assert_eq!(tap.sample_rate().load(Ordering::Relaxed), 44_100);

        // More than one batch, over several writes.
        let input: Vec<f32> = (0..6000u16).map(|i| f32::from(i) / 6000.0).collect();
        for samples in input.chunks(2500) {
            writer.write(samples);
        }
        assert_eq!(take_all(&mut consumer), input);
    }

    #[test]
    fn a_writer_copies_only_while_the_tap_is_enabled() {
        let tap = PcmTap::new();
        let mut consumer = tap.take_consumer().unwrap();
        let writer = begin(&tap, 2, 48_000);
        writer.write(&[0.1; 4]);
        tap.set_enabled(true);
        writer.write(&[0.2; 4]);
        tap.set_enabled(false);
        writer.write(&[0.3; 4]);
        assert_eq!(take_all(&mut consumer), [0.2; 4]);
    }

    #[test]
    fn a_writer_drops_a_frame_that_is_cut_off() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        let writer = begin(&tap, 2, 48_000);
        writer.write(&[0.5, -0.5, 0.5]);
        writer.write(&[0.5]);
        writer.write(&[]);
        writer.write(&[0.5, -0.5]);
        assert_eq!(take_all(&mut consumer), [0.5, -0.5, 0.5, -0.5]);
    }

    #[test]
    fn a_writer_keeps_whole_frames_when_the_ring_is_full() {
        // Neither the batch size nor the ring is a multiple of 3.
        let tap = PcmTap::with_capacity(1500);
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        let writer = begin(&tap, 3, 48_000);
        let input: Vec<f32> = [0.1, 0.2, 0.3].repeat(1000);
        writer.write(&input);
        let got = take_all(&mut consumer);
        // One batch fits, and the next is dropped whole.
        assert_eq!(got, input[..1023]);
        writer.write(&input[..3]);
        assert_eq!(take_all(&mut consumer), input[..3]);
    }

    #[test]
    fn a_writer_skips_frames_wider_than_a_batch() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let consumer = tap.take_consumer().unwrap();
        let channels = u16::try_from(BATCH + 1).unwrap();
        begin(&tap, channels, 48_000).write(&vec![0.5; usize::from(channels) * 2]);
        assert_eq!(consumer.slots(), 0);
    }

    #[test]
    fn a_writer_drops_instead_of_blocking_while_the_producer_is_busy() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let consumer = tap.take_consumer().unwrap();
        let writer = begin(&tap, 2, 48_000);
        let _held = tap.producer.lock().unwrap();
        writer.write(&[0.5; 5000]);
        assert_eq!(consumer.slots(), 0);
    }

    #[test]
    fn a_source_of_another_format_shuts_out_the_writer() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let consumer = tap.take_consumer().unwrap();
        let writer = begin(&tap, 2, 48_000);
        writer.write(&[0.5; 100]);

        let played: Vec<f32> = tap.wrap(buffer(1, 44_100, &[2000; 300])).collect();
        writer.write(&[0.5; 100]);

        assert!(consumer.is_abandoned());
        assert_eq!(take_all(&mut tap.take_consumer().unwrap()), played);
    }

    #[test]
    fn a_writer_of_another_format_shuts_out_the_source() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let consumer = tap.take_consumer().unwrap();
        let mut playing = tap.wrap(buffer(1, 44_100, &[2000; 5000]));
        assert_eq!(playing.by_ref().take(2000).count(), 2000);

        let writer = begin(&tap, 2, 48_000);
        writer.write(&[0.5; 100]);
        assert_eq!(playing.count(), 3000);

        assert!(consumer.is_abandoned());
        assert_eq!(take_all(&mut tap.take_consumer().unwrap()), [0.5; 100]);
    }

    #[test]
    fn a_writer_of_the_same_format_keeps_the_ring() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        let played: Vec<f32> = tap.wrap(source(vec![2000; 100])).collect();
        begin(&tap, 2, 48_000).write(&[0.5; 100]);
        assert!(!consumer.is_abandoned());
        let got = take_all(&mut consumer);
        assert_eq!(got[..100], played);
        assert_eq!(got[100..], [0.5; 100]);
    }

    #[test]
    fn a_writer_marks_where_its_samples_start() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let (mut consumer, marks) = tap.take_consumer_with_marks().unwrap();
        tap.wrap(source(vec![2000; 100])).for_each(drop);
        let writer = begin(&tap, 2, 48_000);
        writer.write(&[0.5; 40]);
        writer.write(&[0.5; 40]);

        let taken = take_all(&mut consumer).len();
        let mut starts = Vec::new();
        marks.consume(taken, &mut starts);
        let places: Vec<usize> = starts.iter().map(|&(at, _)| at).collect();
        assert_eq!(places, [0, 100]);
        assert_ne!(starts[0].1, starts[1].1);
    }

    #[test]
    fn a_writer_waits_for_the_ring_to_be_allocated() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let writer = begin(&tap, 2, 48_000);
        writer.write(&[0.1; 4]);
        let mut consumer = tap.take_consumer().unwrap();
        writer.write(&[0.2; 4]);
        assert_eq!(take_all(&mut consumer), [0.2; 4]);
    }

    #[test]
    fn samples_arrive_in_order_as_f32() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        let input: Vec<i16> = (0..3000).map(|i| (i % 2000 - 1000) as i16 * 16).collect();
        let played: Vec<f32> = tap.wrap(source(input.clone())).collect();
        assert_eq!(played, scaled(&input));

        let mut got = Vec::new();
        while let Ok(sample) = consumer.pop() {
            got.push(sample);
        }
        assert_eq!(got.len(), input.len());
        for (g, i) in got.iter().zip(&input) {
            assert_eq!(*g, f32::from(*i) / 32768.0);
        }
        assert_eq!(tap.channels().load(Ordering::Relaxed), 2);
        assert_eq!(tap.sample_rate().load(Ordering::Relaxed), 48_000);
    }

    #[test]
    fn each_source_starts_a_mark_at_its_first_sample() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        // The lazy checkout starts the marks of its ring: they are read after it.
        let mut consumer = tap.take_consumer().unwrap();
        let marks = tap.marks();
        let _: Vec<f32> = tap.wrap(source(vec![1; 3000])).collect();
        let _: Vec<f32> = tap.wrap(source(vec![2; 1000])).collect();
        let mut taken = 0;
        while consumer.pop().is_ok() {
            taken += 1;
        }
        assert_eq!(taken, 4000);
        let mut starts = Vec::new();
        // Only the first part is taken at first: the second source's mark stays for later.
        marks.consume(2000, &mut starts);
        assert_eq!(starts, [(0, 1)]);
        marks.consume(2000, &mut starts);
        assert_eq!(starts, [(1000, 2)]);
        marks.consume(0, &mut starts);
        assert!(starts.is_empty());
    }

    #[test]
    fn marks_follow_a_lazily_allocated_ring() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        // The ring is not there until a consumer is taken; the taker gets the marks of it.
        let (mut consumer, marks) = tap
            .take_consumer_with_marks()
            .expect("the first checkout allocates the ring");
        let _: Vec<f32> = tap.wrap(source(vec![1; 3000])).collect();
        let _: Vec<f32> = tap.wrap(source(vec![2; 1000])).collect();
        let mut taken = 0;
        while consumer.pop().is_ok() {
            taken += 1;
        }
        assert_eq!(taken, 4000);
        let mut starts = Vec::new();
        marks.consume(4000, &mut starts);
        assert_eq!(starts, [(0, 1), (3000, 2)]);
        // Only one end is out: a second checkout finds none.
        assert!(tap.take_consumer_with_marks().is_none());
        // Disabled, the ring is reclaimed with its marks.
        tap.set_enabled(false);
        tap.restore_consumer(consumer);
        let (_consumer, fresh) = tap
            .take_consumer_with_marks()
            .expect("a reclaimed ring is allocated again");
        // Nothing is written to it yet: no source starts in what is taken (none is).
        fresh.consume(0, &mut starts);
        assert!(starts.is_empty());
        assert!(!Arc::ptr_eq(&marks, &fresh));
    }

    #[test]
    fn disabled_tap_copies_nothing() {
        let tap = PcmTap::new();
        let mut consumer = tap.take_consumer().unwrap();
        let _: Vec<f32> = tap.wrap(source(vec![1; 4000])).collect();
        assert!(consumer.pop().is_err());
    }

    #[test]
    fn full_ring_drops_instead_of_blocking() {
        let tap = PcmTap::with_capacity(1024);
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        // Nobody consumes: playback must still run to the end.
        let played = tap.wrap(source(vec![100; 10_000])).count();
        assert_eq!(played, 10_000);
        assert_eq!(consumer.slots(), 1024);
        // The oldest samples are the ones kept.
        assert_eq!(consumer.pop().unwrap(), 100.0 / 32768.0);
    }

    #[test]
    fn enabling_mid_frame_starts_at_the_next_frame() {
        let tap = PcmTap::new();
        let mut consumer = tap.take_consumer().unwrap();
        // Left samples are positive, right samples negative.
        let input: Vec<i16> = (0..4000)
            .map(|i| if i % 2 == 0 { 1000 } else { -1000 })
            .collect();
        let mut source = tap.wrap(source(input));
        source.next(); // left of frame 0
        tap.set_enabled(true);
        let _: Vec<f32> = source.collect(); // starts on a right sample
        let got: Vec<f32> = iter::from_fn(|| consumer.pop().ok()).collect();
        assert!(!got.is_empty() && got.len().is_multiple_of(2));
        assert!(
            got.as_chunks::<2>()
                .0
                .iter()
                .all(|frame| frame[0] > 0.0 && frame[1] < 0.0)
        );
    }

    #[test]
    fn batches_never_split_frames() {
        // 1024 is not a multiple of 3: every batch must still hold whole frames.
        let tap = PcmTap::with_capacity(1 << 16);
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        let input: Vec<i16> = (0..3 * 2000).map(|i| (i % 3) as i16 * 1000).collect();
        let _: Vec<f32> = tap.wrap(buffer(3, 48_000, &input)).collect();
        let got: Vec<f32> = iter::from_fn(|| consumer.pop().ok()).collect();
        assert!(got.len().is_multiple_of(3));
        assert!(
            got.as_chunks::<3>()
                .0
                .iter()
                .all(|f| f[0] == 0.0 && f[1] > 0.0 && f[2] > f[1])
        );
    }

    #[test]
    fn full_ring_drops_whole_batches() {
        let tap = PcmTap::with_capacity(1500);
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        let input: Vec<i16> = (0..10_000)
            .map(|i| if i % 2 == 0 { 1000 } else { -1000 })
            .collect();
        let _: Vec<f32> = tap.wrap(source(input)).collect();
        // One 1024-sample batch fits; the next would only partly fit and is dropped whole.
        assert_eq!(consumer.slots(), 1024);
        let got: Vec<f32> = iter::from_fn(|| consumer.pop().ok()).collect();
        assert!(
            got.as_chunks::<2>()
                .0
                .iter()
                .all(|frame| frame[0] > 0.0 && frame[1] < 0.0)
        );
    }

    #[test]
    fn busy_producer_drops_instead_of_blocking() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let consumer = tap.take_consumer().unwrap();
        let _held = tap.producer.lock().unwrap();
        let played = tap.wrap(source(vec![100; 5000])).count();
        assert_eq!(played, 5000);
        assert_eq!(consumer.slots(), 0);
    }

    #[test]
    fn format_change_clears_old_samples() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let consumer = tap.take_consumer().unwrap();

        // Fill with samples at one format
        let input1: Vec<i16> = vec![1000; 1000];
        let _: Vec<f32> = tap.wrap(source(input1)).collect();
        assert!(consumer.slots() > 0);

        // Change to a different channel count - should clear the ring
        let input2: Vec<i16> = vec![2000; 1000];
        let mono_source = buffer(1, 44_100, &input2);
        let _: Vec<f32> = tap.wrap(mono_source).collect();

        // Verify the format changed
        assert_eq!(tap.channels().load(Ordering::Relaxed), 1);
        assert_eq!(tap.sample_rate().load(Ordering::Relaxed), 44_100);

        // The ring should have been recreated, so old samples are gone
        // Take a new consumer to get the new ring
        let mut new_consumer = tap.take_consumer().unwrap();
        let mut got = Vec::new();
        while let Ok(sample) = new_consumer.pop() {
            got.push(sample);
        }
        // We should have samples from input2, not input1
        assert_eq!(got.len(), input2.len());
        // All samples should be from the new source (2000 value)
        for &sample in &got {
            assert!((sample - 2000.0 / 32768.0).abs() < 0.0001);
        }
    }

    #[test]
    fn format_change_with_queued_samples_clears_ring() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let consumer = tap.take_consumer().unwrap();

        // Fill ring with samples from one format (stereo, 48kHz)
        let input1: Vec<i16> = vec![1000; 20000];
        let _: Vec<f32> = tap.wrap(source(input1.clone())).collect();
        let initial_slots = consumer.slots();
        assert!(initial_slots > 0);

        // Restore consumer so it can be replaced by recreate_ring
        tap.restore_consumer(consumer);

        // Change to a different format (mono, 44100Hz) - should recreate ring and clear old samples
        let input2: Vec<i16> = vec![2000; 5000];
        let mono_source = buffer(1, 44_100, &input2);
        let _: Vec<f32> = tap.wrap(mono_source).collect();

        // The format atomics should have been updated
        assert_eq!(tap.channels().load(Ordering::Relaxed), 1);
        assert_eq!(tap.sample_rate().load(Ordering::Relaxed), 44_100);

        // The old consumer is now abandoned, get a new one for the new ring
        let mut new_consumer = tap.take_consumer().unwrap();
        let mut got = Vec::new();
        while let Ok(sample) = new_consumer.pop() {
            got.push(sample);
        }
        // Should only have samples from input2, not input1
        for &sample in &got {
            assert!(
                (sample - 2000.0 / 32768.0).abs() < 0.0001,
                "Found old format sample: {}, expected {}",
                sample,
                2000.0 / 32768.0
            );
        }
        assert!(
            got.len() >= input2.len() / 2 && got.len() <= input2.len() * 2,
            "Expected around {} samples, got {}",
            input2.len(),
            got.len()
        );
    }

    #[test]
    fn old_source_cannot_write_to_new_ring() {
        let tap = PcmTap::new();
        tap.set_enabled(true);

        // Create first source (stereo, 48kHz)
        let input1: Vec<i16> = vec![1000; 10000];
        let mut source1 = tap.wrap(source(input1.clone()));

        // Fill with some samples
        let _: Vec<f32> = source1.by_ref().take(1000).collect();

        // Change format to recreate ring (mono, 44100Hz)
        let input2: Vec<i16> = vec![2000; 5000];
        let source2 = tap.wrap(buffer(1, 44_100, &input2));
        let _: Vec<f32> = source2.collect();

        // Continue with old source - it should not write to new ring
        let _: Vec<f32> = source1.collect();

        // Get new consumer and verify only new format samples are there
        let mut new_consumer = tap.take_consumer().unwrap();
        let mut got = Vec::new();
        while let Ok(sample) = new_consumer.pop() {
            got.push(sample);
        }

        // Should only have samples from source2 (input2), not from source1
        for &sample in &got {
            assert!(
                (sample - 2000.0 / 32768.0).abs() < 0.0001,
                "Found old format sample: {}",
                sample
            );
        }
    }

    #[test]
    fn ring_replacement_is_certain_with_contention() {
        let tap = PcmTap::new();
        tap.set_enabled(true);

        // Fill ring with stereo samples
        let input1: Vec<i16> = vec![1000; 20000];
        let _: Vec<f32> = tap.wrap(source(input1.clone())).collect();

        // Get the current generation
        let initial_generation = tap.generation.load(Ordering::Relaxed);

        // Spawn a thread that holds the producer lock while we change format
        let producer_lock = tap.producer.lock().unwrap_or_else(PoisonError::into_inner);

        // In another thread, change to mono format - this should block and wait for the lock
        let input2: Vec<i16> = vec![2000; 5000];
        let handle = std::thread::spawn({
            let tap = Arc::clone(&tap);
            move || {
                let source = buffer(1, 44_100, &input2);
                tap.wrap(source).collect::<Vec<f32>>()
            }
        });

        // Release the lock after a brief moment
        drop(producer_lock);

        // Wait for the format change to complete
        let _ = handle.join();

        // Generation should have increased, confirming ring was replaced
        let new_generation = tap.generation.load(Ordering::Relaxed);
        assert!(
            new_generation > initial_generation,
            "Ring was not replaced: generation {} -> {}",
            initial_generation,
            new_generation
        );

        // The old consumer is now abandoned, get a new one for the new ring
        let mut new_consumer = tap.take_consumer().unwrap();
        let mut got = Vec::new();
        while let Ok(sample) = new_consumer.pop() {
            got.push(sample);
        }

        // Should only have samples from the new source
        for &sample in &got {
            assert!(
                (sample - 2000.0 / 32768.0).abs() < 0.0001,
                "Found old format sample: {}",
                sample
            );
        }
    }

    #[test]
    fn old_source_cannot_write_to_new_ring_with_contention() {
        let tap = PcmTap::new();
        tap.set_enabled(true);

        // Create first source (stereo, 48kHz)
        let input1: Vec<i16> = vec![1000; 10000];
        let mut source1 = tap.wrap(source(input1.clone()));

        // Fill with some samples
        let _: Vec<f32> = source1.by_ref().take(1000).collect();

        // Spawn a thread to hold the producer lock
        let producer_guard = tap.producer.lock().unwrap_or_else(PoisonError::into_inner);

        // In main thread, change format to mono - this will block waiting for the lock
        let input2: Vec<i16> = vec![2000; 5000];
        let handle = std::thread::spawn({
            let tap = Arc::clone(&tap);
            move || {
                let source = buffer(1, 44_100, &input2);
                tap.wrap(source).collect::<Vec<f32>>()
            }
        });

        // Continue with old source while format change is pending
        // This should NOT write to the new ring if format change completes
        let _: Vec<f32> = source1.collect();

        // Release the lock
        drop(producer_guard);

        // Wait for format change to complete
        let _ = handle.join();

        // Get new consumer and verify only new format samples are there
        let mut new_consumer = tap.take_consumer().unwrap();
        let mut got = Vec::new();
        while let Ok(sample) = new_consumer.pop() {
            got.push(sample);
        }

        // Should only have samples from source2 (input2), not from source1
        for &sample in &got {
            assert!(
                (sample - 2000.0 / 32768.0).abs() < 0.0001,
                "Found old format sample: {}",
                sample
            );
        }
    }

    fn stereo_wav_bytes(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
        let channels = 2_u16;
        let sample_bytes = channels * 2;
        let data_len = (samples.len() * 2) as u32;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * u32::from(sample_bytes)).to_le_bytes());
        bytes.extend_from_slice(&sample_bytes.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        bytes
    }

    #[test]
    fn mid_frame_seek_keeps_channel_alignment_and_discards_partial_frame() {
        use crate::decoder::RuneDecoder;
        use std::io::Cursor;

        // Pre-seek frames have +4000 L / -4000 R; post-seek frames (from frame 1000 onward)
        // have +20000 L / -20000 R so channel alignment and discarded staged data are unmistakable.
        let mut raw = Vec::with_capacity(2000 * 2);
        for _ in 0..1000 {
            raw.push(4000_i16);
            raw.push(-4000_i16);
        }
        for _ in 0..1000 {
            raw.push(20000_i16);
            raw.push(-20000_i16);
        }
        let wav = stereo_wav_bytes(1_000, &raw);

        // Verify across SamplesBuffer and raw Symphonia-backed RuneDecoder.
        let sources: [Box<dyn Source>; 2] = [
            Box::new(buffer(2, 1_000, &raw)),
            Box::new(RuneDecoder::new(Cursor::new(wav), Some("wav")).unwrap()),
        ];

        let expected_left = 20000.0_f32 / 32768.0;
        let expected_right = -20000.0_f32 / 32768.0;

        for (case, inner) in sources.into_iter().enumerate() {
            let tap = PcmTap::new();
            tap.set_enabled(true);
            let mut consumer = tap.take_consumer().unwrap();
            let mut wrapped = tap.wrap(inner);

            // Pull 5 samples (2 full frames + left sample of frame 2): staged holds 5 samples and
            // position == 1 (mid-frame), below BATCH so nothing has flushed yet.
            assert_eq!(wrapped.by_ref().take(5).count(), 5, "case {case}");
            assert_eq!(consumer.slots(), 0, "case {case}");

            // Seek to 1.0 s (frame 1000) mid-frame: staged pre-seek samples are discarded, and
            // because phase-preserving sources yield the right sample next, PcmTapSource skips
            // that trailing right sample and resumes on the next complete (L, R) frame.
            wrapped.try_seek(Duration::from_secs(1)).unwrap();
            let _: Vec<f32> = wrapped.collect();

            let got: Vec<f32> = iter::from_fn(|| consumer.pop().ok()).collect();
            assert!(
                !got.is_empty() && got.len().is_multiple_of(2),
                "case {case}"
            );
            assert!(
                got.as_chunks::<2>().0.iter().all(|frame| {
                    (frame[0] - expected_left).abs() < 1e-4
                        && (frame[1] - expected_right).abs() < 1e-4
                }),
                "case {case}: post-seek samples misaligned or leaked pre-seek data: {:?}",
                &got[..got.len().min(8)]
            );
        }
    }

    #[test]
    fn ring_buffer_is_lazily_allocated_and_reclaimed_when_disabled() {
        let tap = PcmTap::new();
        assert!(
            tap.producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .producer
                .is_none(),
            "ring buffer must not be allocated until a consumer is taken"
        );
        assert!(
            tap.consumer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
        );

        // Wrapping sources and changing formats while unallocated must not allocate the ring.
        let _: Vec<f32> = tap.wrap(buffer(1, 44_100, &[1000_i16; 16])).collect();
        let _: Vec<f32> = tap.wrap(buffer(2, 48_000, &[2000_i16; 16])).collect();
        assert!(
            tap.producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .producer
                .is_none(),
            "format change while unallocated must not allocate the ring buffer"
        );

        // Taking the consumer allocates the ring buffer.
        tap.set_enabled(true);
        let consumer = tap.take_consumer().expect("consumer should be allocated");
        assert!(
            tap.producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .producer
                .is_some()
        );

        // Restoring the consumer while still enabled keeps the ring allocated.
        tap.restore_consumer(consumer);
        assert!(
            tap.producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .producer
                .is_some()
        );
        assert!(
            tap.consumer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
        );

        // Disabling and restoring reclaims both ends of the ring buffer.
        let consumer = tap.take_consumer().expect("consumer should be available");
        tap.set_enabled(false);
        tap.restore_consumer(consumer);
        assert!(
            tap.producer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .producer
                .is_none(),
            "producer must be dropped when restoring a disabled consumer"
        );
        assert!(
            tap.consumer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none(),
            "consumer must be dropped when restoring a disabled consumer"
        );

        // A later take_consumer lazily allocates a fresh ring.
        tap.set_enabled(true);
        let mut consumer = tap
            .take_consumer()
            .expect("fresh consumer should be allocated");
        let _: Vec<f32> = tap.wrap(buffer(2, 48_000, &[16384_i16; 64])).collect();
        assert!(consumer.pop().is_ok());
    }

    #[test]
    fn fast_path_caches_channels_and_wraps_multi_channel_frames() {
        struct CountingSource {
            samples: Vec<f32>,
            index: usize,
            channels: u16,
            channel_calls: Arc<AtomicU64>,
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
                self.channel_calls.fetch_add(1, Ordering::Relaxed);
                NonZero::new(self.channels).unwrap()
            }

            fn sample_rate(&self) -> SampleRate {
                NonZero::new(48_000).unwrap()
            }

            fn total_duration(&self) -> Option<Duration> {
                None
            }
        }

        let tap = PcmTap::new();
        let mut consumer = tap.take_consumer().unwrap();
        let channel_calls = Arc::new(AtomicU64::new(0));
        // 5-channel source with 300 frames (1500 samples).
        let samples: Vec<f32> = (0..1500).map(|i| (i % 5) as f32).collect();
        let mut wrapped = tap.wrap(CountingSource {
            samples,
            index: 0,
            channels: 5,
            channel_calls: Arc::clone(&channel_calls),
        });
        let calls_after_wrap = channel_calls.load(Ordering::Relaxed);

        // Disabled fast path: pull 2 samples (mid-frame) with zero extra `channels()` calls.
        assert_eq!(wrapped.next(), Some(0.0));
        assert_eq!(wrapped.next(), Some(1.0));
        assert_eq!(channel_calls.load(Ordering::Relaxed), calls_after_wrap);
        assert!(consumer.pop().is_err());

        // Enable mid-frame: capture must start cleanly at channel 0 of the next frame.
        tap.set_enabled(true);
        let _: Vec<f32> = wrapped.collect();
        assert_eq!(channel_calls.load(Ordering::Relaxed), calls_after_wrap);

        let captured: Vec<f32> = iter::from_fn(|| consumer.pop().ok()).collect();
        assert_eq!(captured.len(), 1500 - 5);
        assert!(
            captured
                .chunks_exact(5)
                .all(|frame| frame == [0.0, 1.0, 2.0, 3.0, 4.0])
        );
    }

    #[test]
    fn excessive_channel_count_skips_staging_without_panicking() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        let channels = (BATCH + 1) as u16;
        let samples = vec![100_i16; usize::from(channels) * 2];
        let played = tap.wrap(buffer(channels, 48_000, &samples)).count();
        assert_eq!(played, samples.len());
        assert!(consumer.pop().is_err());
    }

    struct SpanChangingSource {
        spans: Vec<(u16, Vec<f32>)>,
        span_idx: usize,
        sample_idx: usize,
    }

    impl Iterator for SpanChangingSource {
        type Item = f32;

        fn next(&mut self) -> Option<Self::Item> {
            while self.span_idx < self.spans.len() {
                let span = &self.spans[self.span_idx].1;
                if self.sample_idx < span.len() {
                    let sample = span[self.sample_idx];
                    self.sample_idx += 1;
                    return Some(sample);
                }
                self.span_idx += 1;
                self.sample_idx = 0;
            }
            None
        }
    }

    impl Source for SpanChangingSource {
        fn current_span_len(&self) -> Option<usize> {
            self.spans
                .get(self.span_idx)
                .map(|(_, s)| s.len().saturating_sub(self.sample_idx))
        }

        fn channels(&self) -> ChannelCount {
            let ch = self.spans.get(self.span_idx).map_or(1, |(c, _)| *c);
            NonZero::new(ch).unwrap()
        }

        fn sample_rate(&self) -> SampleRate {
            NonZero::new(48_000).unwrap()
        }

        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }

    #[test]
    fn mid_stream_channel_change_resets_staging_without_panicking() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        // First span fills nearly the whole staging buffer with 2-channel frames, then switches
        // to an 8-channel span whose frame would overflow if staging were not flushed/reset.
        let src = SpanChangingSource {
            spans: vec![(2, vec![0.25; BATCH - 2]), (8, vec![0.5; 64])],
            span_idx: 0,
            sample_idx: 0,
        };
        let played = tap.wrap(src).count();
        assert_eq!(played, (BATCH - 2) + 64);
        let captured: Vec<f32> = iter::from_fn(|| consumer.pop().ok()).collect();
        assert!(!captured.is_empty());
    }

    #[test]
    fn mid_frame_channel_increase_resets_position_to_channel_zero() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();

        // 2-channel span with an odd sample count (5 samples) ends mid-frame with position == 1.
        // The following 4-channel span must start cleanly at channel 0 without skipping or
        // rotating frames.
        let two_ch_span = vec![-0.1, -0.2, -0.1, -0.2, -0.1];
        let four_ch_span: Vec<f32> = (0..12).map(|i| ((i % 4) + 1) as f32 * 0.25).collect();
        let src = SpanChangingSource {
            spans: vec![(2, two_ch_span.clone()), (4, four_ch_span.clone())],
            span_idx: 0,
            sample_idx: 0,
        };

        let played = tap.wrap(src).count();
        assert_eq!(played, two_ch_span.len() + four_ch_span.len());

        let captured: Vec<f32> = iter::from_fn(|| consumer.pop().ok()).collect();
        assert_eq!(captured, four_ch_span);
        assert!(
            captured
                .chunks_exact(4)
                .all(|frame| frame == [0.25, 0.5, 0.75, 1.0])
        );
        assert_eq!(tap.channels().load(Ordering::Acquire), 4);
    }

    #[test]
    fn mid_stream_channel_and_sample_rate_changes_propagate_to_tap_atomics() {
        struct FormatChangingSource {
            spans: Vec<(u16, u32, Vec<f32>)>,
            span_idx: usize,
            sample_idx: usize,
        }

        impl Iterator for FormatChangingSource {
            type Item = f32;

            fn next(&mut self) -> Option<Self::Item> {
                while self.span_idx < self.spans.len() {
                    let span = &self.spans[self.span_idx].2;
                    if self.sample_idx < span.len() {
                        let sample = span[self.sample_idx];
                        self.sample_idx += 1;
                        return Some(sample);
                    }
                    self.span_idx += 1;
                    self.sample_idx = 0;
                }
                None
            }
        }

        impl Source for FormatChangingSource {
            fn current_span_len(&self) -> Option<usize> {
                self.spans
                    .get(self.span_idx)
                    .map(|(_, _, s)| s.len().saturating_sub(self.sample_idx))
            }

            fn channels(&self) -> ChannelCount {
                let ch = self.spans.get(self.span_idx).map_or(1, |(c, _, _)| *c);
                NonZero::new(ch).unwrap()
            }

            fn sample_rate(&self) -> SampleRate {
                let sr = self.spans.get(self.span_idx).map_or(48_000, |(_, r, _)| *r);
                NonZero::new(sr).unwrap()
            }

            fn total_duration(&self) -> Option<Duration> {
                None
            }
        }

        let tap = PcmTap::new();
        tap.set_enabled(true);
        let _consumer = tap.take_consumer().unwrap();

        let src = FormatChangingSource {
            spans: vec![(2, 44_100, vec![0.1; 8]), (4, 96_000, vec![0.2; 16])],
            span_idx: 0,
            sample_idx: 0,
        };
        let mut wrapped = tap.wrap(src);
        assert_eq!(tap.channels().load(Ordering::Acquire), 2);
        assert_eq!(tap.sample_rate().load(Ordering::Acquire), 44_100);

        let played = wrapped.by_ref().count();
        assert_eq!(played, 24);
        assert_eq!(tap.channels().load(Ordering::Acquire), 4);
        assert_eq!(tap.sample_rate().load(Ordering::Acquire), 96_000);
    }

    #[test]
    fn a_poisoned_mark_log_still_notes_and_a_busy_one_is_skipped() {
        let marks = PcmMarks::new();
        assert!(marks.note(1, 4));
        // Busy: the audio thread skips the batch and does not wait.
        {
            let _held = marks.log.lock().unwrap();
            assert!(!marks.note(1, 4));
        }
        // Poisoned: the log is used all the same.
        let shared = Arc::new(PcmMarks::new());
        {
            let held = Arc::clone(&shared);
            let _ = std::thread::spawn(move || {
                let _guard = held.log.lock().unwrap();
                panic!("poison the lock");
            })
            .join();
        }
        assert!(shared.log.is_poisoned());
        assert!(shared.note(7, 8));
        let mut out = vec![];
        shared.consume(8, &mut out);
        assert_eq!(out, vec![(0, 7)]);
    }

    #[test]
    fn a_poisoned_producer_lock_does_not_stop_the_tap() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let mut consumer = tap.take_consumer().unwrap();
        // Poison the tap's merged producer+marks lock the way a panicking audio thread would.
        let poisoned_tap = Arc::clone(&tap);
        let _ = std::thread::spawn(move || {
            let _producer = poisoned_tap.producer.lock().unwrap();
            panic!("poison the lock");
        })
        .join();
        assert!(tap.producer.is_poisoned());
        let played: Vec<f32> = tap.wrap(buffer(2, 48_000, &[1000_i16; 16])).collect();
        assert_eq!(played.len(), 16);
        let mut taken = 0;
        while consumer.pop().is_ok() {
            taken += 1;
        }
        assert_eq!(taken, 16, "a poisoned lock must not drop the batch");
    }

    #[test]
    fn take_consumer_starts_fresh_marks_like_take_consumer_with_marks() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let before = tap.marks();
        let consumer = tap.take_consumer().unwrap();
        // The ring made by the lazy checkout has marks of its own.
        let after = tap.marks();
        assert!(!Arc::ptr_eq(&before, &after));
        // And the checkout of the same ring again (after restoring it) shares them.
        tap.restore_consumer(consumer);
        let (_consumer, again) = tap.take_consumer_with_marks().unwrap();
        assert!(Arc::ptr_eq(&after, &again));
    }

    #[test]
    fn merged_producer_and_marks_preserve_ordering_across_sources_and_recreate() {
        let tap = PcmTap::new();
        tap.set_enabled(true);
        let (mut consumer, marks) = tap.take_consumer_with_marks().unwrap();

        let s1: Vec<f32> = tap.wrap(source(vec![100; 1500])).collect();
        let s2: Vec<f32> = tap.wrap(source(vec![200; 2500])).collect();
        let mut got = take_all(&mut consumer);
        assert_eq!(got.len(), s1.len() + s2.len());
        assert_eq!(&got[..s1.len()], &s1[..]);
        assert_eq!(&got[s1.len()..], &s2[..]);

        let mut starts = Vec::new();
        marks.consume(got.len(), &mut starts);
        assert_eq!(starts.len(), 2);
        assert_eq!(starts[0].0, 0);
        assert_eq!(starts[1].0, s1.len());
        assert_ne!(starts[0].1, starts[1].1);

        // Recreate via format change: consumer is abandoned and new marks start at 0.
        let s3: Vec<f32> = tap.wrap(buffer(1, 44_100, &[300; 600])).collect();
        assert!(consumer.is_abandoned());
        let (mut consumer2, marks2) = tap.take_consumer_with_marks().unwrap();
        assert!(!Arc::ptr_eq(&marks, &marks2));
        got = take_all(&mut consumer2);
        assert_eq!(got, s3);
        marks2.consume(got.len(), &mut starts);
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].0, 0);
    }
}
