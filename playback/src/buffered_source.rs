//! Decouples audio decoding from the real-time audio callback thread using a lock-free
//! single-producer, single-consumer (SPSC) ring buffer.
//!
//! The decoder runs on a dedicated thread and parks when the ring buffer is full (e.g. paused
//! or suspended) or at EOF. Mid-stream format changes from chained sources are communicated
//! through a companion SPSC span-marker ring so [`Source::current_span_len`], [`Source::channels`],
//! and [`Source::sample_rate`] switch at the exact sample offset.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rodio::source::SeekError;
use rodio::{ChannelCount, Sample, SampleRate, Source};
use rtrb::{Consumer, Producer, RingBuffer};

const SPAN_RING_CAPACITY: usize = 64;
const MIN_BUFFER_SAMPLES: usize = 32_768;
const MAX_BUFFER_SAMPLES: usize = 262_144;
const UNPARK_CHECK_INTERVAL: usize = 2048;
const SMALL_BUFFER_UNPARK_THRESHOLD: usize = 512;
const PRODUCER_CHUNK_SIZE: usize = 512;
const CONSUMER_SCRATCH_SIZE: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SpanMarker {
    sample_offset: u64,
    channels: ChannelCount,
    sample_rate: SampleRate,
}

#[derive(Clone, Copy, Debug)]
struct SeekCommand {
    pos: Duration,
}

struct ControlState {
    command: Option<SeekCommand>,
    reply: Option<Result<(ChannelCount, SampleRate), SeekError>>,
    drain_done: bool,
    shutdown: bool,
}

struct SharedState {
    control: Mutex<ControlState>,
    cmd_cv: Condvar,
    reply_cv: Condvar,
    decoder_parked: AtomicBool,
    eof: AtomicBool,
}

impl SharedState {
    fn new() -> Self {
        Self {
            control: Mutex::new(ControlState {
                command: None,
                reply: None,
                drain_done: true,
                shutdown: false,
            }),
            cmd_cv: Condvar::new(),
            reply_cv: Condvar::new(),
            decoder_parked: AtomicBool::new(false),
            eof: AtomicBool::new(false),
        }
    }

    fn has_pending_control(&self) -> bool {
        let state = self.control.lock().unwrap_or_else(PoisonError::into_inner);
        state.shutdown || state.command.is_some()
    }
}

/// Wraps a [`Source`] so decoding happens on a dedicated background thread and the audio thread
/// only pops pre-decoded PCM samples from a lock-free SPSC ring buffer.
pub struct BufferedDecoderSource {
    samples_rx: Consumer<Sample>,
    spans_rx: Consumer<SpanMarker>,
    capacity: usize,
    channels: ChannelCount,
    sample_rate: SampleRate,
    total_duration: Option<Duration>,
    consumed_samples: u64,
    samples_since_unpark_check: usize,
    next_span: Option<SpanMarker>,
    scratch: [Sample; CONSUMER_SCRATCH_SIZE],
    scratch_pos: usize,
    scratch_len: usize,
    shared: Arc<SharedState>,
    decoder_handle: Option<JoinHandle<()>>,
}

impl BufferedDecoderSource {
    /// Spawns a decoder thread for `source` with a ring buffer sized to roughly 2 seconds of PCM
    /// (clamped to `[32_768, 262_144]` samples).
    pub fn new<S>(source: S) -> Self
    where
        S: Source<Item = Sample> + Send + 'static,
    {
        let channels = source.channels();
        let sample_rate = source.sample_rate();
        let capacity = (usize::from(channels.get()) * sample_rate.get() as usize * 2)
            .clamp(MIN_BUFFER_SAMPLES, MAX_BUFFER_SAMPLES);
        Self::with_capacity(source, capacity)
    }

    /// Spawns a decoder thread for `source` with an explicit sample ring buffer capacity.
    pub fn with_capacity<S>(source: S, capacity: usize) -> Self
    where
        S: Source<Item = Sample> + Send + 'static,
    {
        let capacity = capacity.max(1);
        let channels = source.channels();
        let sample_rate = source.sample_rate();
        let total_duration = source.total_duration();

        let (samples_tx, samples_rx) = RingBuffer::new(capacity);
        let (spans_tx, spans_rx) = RingBuffer::new(SPAN_RING_CAPACITY);
        let shared = Arc::new(SharedState::new());
        let worker_shared = Arc::clone(&shared);

        let decoder_handle = thread::Builder::new()
            .name("rune-audio-decoder".to_owned())
            .spawn(move || {
                decoder_loop(
                    source,
                    samples_tx,
                    spans_tx,
                    worker_shared,
                    channels,
                    sample_rate,
                );
            })
            .expect("failed to spawn audio decoder thread");

        Self {
            samples_rx,
            spans_rx,
            capacity,
            channels,
            sample_rate,
            total_duration,
            consumed_samples: 0,
            samples_since_unpark_check: 0,
            next_span: None,
            scratch: [0.0; CONSUMER_SCRATCH_SIZE],
            scratch_pos: 0,
            scratch_len: 0,
            shared,
            decoder_handle: Some(decoder_handle),
        }
    }

    #[inline]
    fn refill_scratch(&mut self) {
        let available = self.samples_rx.slots();
        if available == 0 {
            return;
        }
        let to_read = available.min(CONSUMER_SCRATCH_SIZE);
        if let Ok(chunk) = self.samples_rx.read_chunk(to_read) {
            let (first, second) = chunk.as_slices();
            let n1 = first.len();
            self.scratch[..n1].copy_from_slice(first);
            let n2 = second.len();
            if n2 > 0 {
                self.scratch[n1..n1 + n2].copy_from_slice(second);
            }
            chunk.commit_all();
            self.scratch_pos = 0;
            self.scratch_len = n1 + n2;
        }
    }

    #[cfg(test)]
    #[inline]
    fn has_buffered_samples(&self) -> bool {
        self.scratch_pos < self.scratch_len || !self.samples_rx.is_empty()
    }

    #[inline]
    fn poll_next_span(&mut self) {
        if self.next_span.is_none() && !self.spans_rx.is_empty() {
            self.next_span = self.spans_rx.pop().ok();
        }
    }

    #[inline]
    fn apply_due_spans(&mut self) {
        while let Some(marker) = self.next_span {
            if self.consumed_samples >= marker.sample_offset {
                self.channels = marker.channels;
                self.sample_rate = marker.sample_rate;
                self.next_span = self.spans_rx.pop().ok();
            } else {
                break;
            }
        }
    }

    #[inline]
    fn sync_spans(&mut self) {
        self.poll_next_span();
        if self
            .next_span
            .is_some_and(|marker| self.consumed_samples >= marker.sample_offset)
        {
            self.apply_due_spans();
        }
    }

    #[inline]
    fn maybe_unpark_decoder(&mut self, force: bool) {
        let should_check = force
            || self.capacity <= SMALL_BUFFER_UNPARK_THRESHOLD
            || self.samples_since_unpark_check >= UNPARK_CHECK_INTERVAL;
        if !should_check {
            return;
        }
        self.samples_since_unpark_check = 0;
        if self.samples_rx.slots() < self.capacity.div_ceil(2)
            && self.shared.decoder_parked.load(Ordering::SeqCst)
            && let Some(handle) = &self.decoder_handle
        {
            handle.thread().unpark();
        }
    }
}

enum ControlOutcome {
    None,
    Resumed {
        reset: Option<(ChannelCount, SampleRate)>,
    },
    Shutdown,
}

fn process_control<S>(source: &mut S, shared: &SharedState) -> ControlOutcome
where
    S: Source<Item = Sample>,
{
    let cmd = {
        let mut state = shared
            .control
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.shutdown {
            return ControlOutcome::Shutdown;
        }
        state.command.take()
    };

    let Some(cmd) = cmd else {
        return ControlOutcome::None;
    };

    let reply = source
        .try_seek(cmd.pos)
        .map(|()| (source.channels(), source.sample_rate()));
    let reset = reply.as_ref().ok().copied();

    let mut state = shared
        .control
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    state.reply = Some(reply);
    state.drain_done = false;
    shared.reply_cv.notify_one();

    while !state.drain_done && !state.shutdown {
        state = shared
            .cmd_cv
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
    }

    if state.shutdown {
        return ControlOutcome::Shutdown;
    }

    ControlOutcome::Resumed { reset }
}

fn wait_for_eof_command<S>(source: &mut S, shared: &SharedState) -> ControlOutcome
where
    S: Source<Item = Sample>,
{
    loop {
        let cmd = {
            let mut state = shared
                .control
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            while !state.shutdown && state.command.is_none() {
                shared.decoder_parked.store(true, Ordering::SeqCst);
                state = shared
                    .cmd_cv
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
                shared.decoder_parked.store(false, Ordering::SeqCst);
            }
            if state.shutdown {
                return ControlOutcome::Shutdown;
            }
            state.command.take()
        };

        if let Some(cmd) = cmd {
            let reply = source
                .try_seek(cmd.pos)
                .map(|()| (source.channels(), source.sample_rate()));
            let reset = reply.as_ref().ok().copied();

            let mut state = shared
                .control
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.reply = Some(reply);
            state.drain_done = false;
            shared.reply_cv.notify_one();

            while !state.drain_done && !state.shutdown {
                state = shared
                    .cmd_cv
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }

            if state.shutdown {
                return ControlOutcome::Shutdown;
            }

            return ControlOutcome::Resumed { reset };
        }
    }
}

fn park_until_space(shared: &SharedState, is_full: impl Fn() -> bool) {
    shared.decoder_parked.store(true, Ordering::SeqCst);
    if !shared.has_pending_control() && is_full() {
        thread::park();
    }
    shared.decoder_parked.store(false, Ordering::SeqCst);
}

fn decoder_loop<S>(
    mut source: S,
    mut samples_tx: Producer<Sample>,
    mut spans_tx: Producer<SpanMarker>,
    shared: Arc<SharedState>,
    mut last_channels: ChannelCount,
    mut last_sample_rate: SampleRate,
) where
    S: Source<Item = Sample> + Send + 'static,
{
    let mut produced_samples: u64 = 0;
    let mut pending_marker: Option<SpanMarker> = None;
    let mut pending_sample: Option<Sample> = None;

    'outer: loop {
        match process_control(&mut source, &shared) {
            ControlOutcome::Shutdown => break 'outer,
            ControlOutcome::Resumed { reset } => {
                if let Some((ch, sr)) = reset {
                    produced_samples = 0;
                    last_channels = ch;
                    last_sample_rate = sr;
                    pending_marker = None;
                    pending_sample = None;
                    shared.eof.store(false, Ordering::Release);
                }
            }
            ControlOutcome::None => {}
        }

        if pending_marker.is_none() && pending_sample.is_none() {
            while samples_tx.slots() == 0 {
                if shared.has_pending_control() {
                    continue 'outer;
                }
                park_until_space(&shared, || samples_tx.slots() == 0);
            }

            let batch_cap = samples_tx.slots().min(PRODUCER_CHUNK_SIZE);
            let mut hit_eof = false;
            let mut written = 0usize;

            if let Ok(mut chunk) = samples_tx.write_chunk_uninit(batch_cap) {
                let (first, second) = chunk.as_mut_slices();
                'fill: for slice in [first, second] {
                    let mut idx = 0usize;
                    while idx < slice.len() {
                        let span_len = source.current_span_len();
                        if let Some(n) = span_len.filter(|&n| n > 0) {
                            let ch = source.channels();
                            let sr = source.sample_rate();
                            if ch == last_channels && sr == last_sample_rate {
                                let count = n.min(slice.len() - idx);
                                for slot in &mut slice[idx..idx + count] {
                                    let Some(sample) = source.next() else {
                                        hit_eof = true;
                                        break 'fill;
                                    };
                                    slot.write(sample);
                                    written += 1;
                                }
                                idx += count;
                                continue;
                            }
                        }

                        let Some(sample) = source.next() else {
                            hit_eof = true;
                            break 'fill;
                        };
                        let ch = source.channels();
                        let sr = source.sample_rate();
                        if ch != last_channels || sr != last_sample_rate {
                            pending_marker = Some(SpanMarker {
                                sample_offset: produced_samples + written as u64,
                                channels: ch,
                                sample_rate: sr,
                            });
                            pending_sample = Some(sample);
                            last_channels = ch;
                            last_sample_rate = sr;
                            break 'fill;
                        }
                        slice[idx].write(sample);
                        written += 1;
                        idx += 1;
                    }
                }
                // SAFETY: `written` counts exactly the slots initialized via `slot.write(sample)`.
                unsafe { chunk.commit(written) };
                produced_samples += written as u64;
            }

            if hit_eof {
                shared.eof.store(true, Ordering::Release);
                match wait_for_eof_command(&mut source, &shared) {
                    ControlOutcome::Shutdown => break 'outer,
                    ControlOutcome::Resumed { reset } => {
                        if let Some((ch, sr)) = reset {
                            produced_samples = 0;
                            last_channels = ch;
                            last_sample_rate = sr;
                            pending_marker = None;
                            pending_sample = None;
                            shared.eof.store(false, Ordering::Release);
                        }
                        continue 'outer;
                    }
                    ControlOutcome::None => continue 'outer,
                }
            }
        }

        if let Some(marker) = pending_marker {
            while let Err(rtrb::PushError::Full(returned)) = spans_tx.push(marker) {
                pending_marker = Some(returned);
                if shared.has_pending_control() {
                    continue 'outer;
                }
                park_until_space(&shared, || spans_tx.is_full());
            }
            pending_marker = None;
        }

        if let Some(sample) = pending_sample {
            let mut next_sample = sample;
            while let Err(rtrb::PushError::Full(returned)) = samples_tx.push(next_sample) {
                next_sample = returned;
                pending_sample = Some(next_sample);
                if shared.has_pending_control() {
                    continue 'outer;
                }
                park_until_space(&shared, || samples_tx.slots() == 0);
            }
            pending_sample = None;
            produced_samples += 1;
        }
    }
}

impl Iterator for BufferedDecoderSource {
    type Item = Sample;

    fn next(&mut self) -> Option<Self::Item> {
        if self.scratch_pos >= self.scratch_len {
            self.refill_scratch();
        }
        if self.scratch_pos < self.scratch_len {
            let sample = self.scratch[self.scratch_pos];
            self.scratch_pos += 1;
            self.consumed_samples += 1;
            self.samples_since_unpark_check += 1;
            self.maybe_unpark_decoder(false);
            if self.next_span.is_some() || self.samples_since_unpark_check == 0 {
                self.sync_spans();
            }
            Some(sample)
        } else {
            self.sync_spans();
            if self.shared.eof.load(Ordering::Acquire) && self.samples_rx.is_empty() {
                None
            } else {
                self.maybe_unpark_decoder(true);
                Some(0.0)
            }
        }
    }
}

impl Source for BufferedDecoderSource {
    fn current_span_len(&self) -> Option<usize> {
        let marker = self.next_span?;
        let remaining = marker.sample_offset.checked_sub(self.consumed_samples)?;
        if remaining == 0 {
            return None;
        }
        usize::try_from(remaining).ok()
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.total_duration
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let reply = {
            let mut state = self
                .shared
                .control
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Err(SeekError::NotSupported {
                    underlying_source: "buffered decoder shut down",
                });
            }
            state.command = Some(SeekCommand { pos });
            state.reply = None;
            state.drain_done = false;
            self.shared.cmd_cv.notify_one();
            if let Some(handle) = &self.decoder_handle {
                handle.thread().unpark();
            }

            while state.reply.is_none() && !state.shutdown {
                state = self
                    .shared
                    .reply_cv
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            state.reply.take()
        };

        let result = match reply {
            Some(Ok((ch, sr))) => {
                while self.samples_rx.pop().is_ok() {}
                while self.spans_rx.pop().is_ok() {}
                self.scratch_pos = 0;
                self.scratch_len = 0;
                self.consumed_samples = 0;
                self.samples_since_unpark_check = 0;
                self.next_span = None;
                self.channels = ch;
                self.sample_rate = sr;
                self.shared.eof.store(false, Ordering::Release);
                Ok(())
            }
            Some(Err(err)) => Err(err),
            None => Err(SeekError::NotSupported {
                underlying_source: "buffered decoder shut down",
            }),
        };

        {
            let mut state = self
                .shared
                .control
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.drain_done = true;
            self.shared.cmd_cv.notify_one();
        }

        result
    }
}

impl Drop for BufferedDecoderSource {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.control.lock() {
            state.shutdown = true;
            self.shared.cmd_cv.notify_all();
            self.shared.reply_cv.notify_all();
        }
        if let Some(handle) = self.decoder_handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZero;
    use std::sync::atomic::AtomicUsize;

    fn nz_u16(n: u16) -> ChannelCount {
        NonZero::new(n).expect("non-zero channel count")
    }

    fn nz_u32(n: u32) -> SampleRate {
        NonZero::new(n).expect("non-zero sample rate")
    }

    struct SpanChangeSource {
        data: Vec<(Sample, ChannelCount, SampleRate)>,
        index: usize,
        channels: ChannelCount,
        sample_rate: SampleRate,
        seek_target: Option<usize>,
        fail_seek: bool,
        dropped: Option<Arc<AtomicBool>>,
        produced_count: Option<Arc<AtomicUsize>>,
    }

    impl SpanChangeSource {
        fn uniform(samples: Vec<Sample>, channels: u16, sample_rate: u32) -> Self {
            let ch = nz_u16(channels);
            let sr = nz_u32(sample_rate);
            Self {
                data: samples.into_iter().map(|s| (s, ch, sr)).collect(),
                index: 0,
                channels: ch,
                sample_rate: sr,
                seek_target: None,
                fail_seek: false,
                dropped: None,
                produced_count: None,
            }
        }
    }

    impl Drop for SpanChangeSource {
        fn drop(&mut self) {
            if let Some(flag) = &self.dropped {
                flag.store(true, Ordering::Release);
            }
        }
    }

    impl Iterator for SpanChangeSource {
        type Item = Sample;

        fn next(&mut self) -> Option<Self::Item> {
            let &(sample, ch, sr) = self.data.get(self.index)?;
            self.index += 1;
            self.channels = ch;
            self.sample_rate = sr;
            if let Some(counter) = &self.produced_count {
                counter.fetch_add(1, Ordering::Release);
            }
            Some(sample)
        }
    }

    impl Source for SpanChangeSource {
        fn current_span_len(&self) -> Option<usize> {
            let mut count = 0;
            for &(_, ch, sr) in &self.data[self.index..] {
                if ch == self.channels && sr == self.sample_rate {
                    count += 1;
                } else {
                    break;
                }
            }
            if count == 0 { None } else { Some(count) }
        }

        fn channels(&self) -> ChannelCount {
            self.channels
        }

        fn sample_rate(&self) -> SampleRate {
            self.sample_rate
        }

        fn total_duration(&self) -> Option<Duration> {
            Some(Duration::from_secs(10))
        }

        fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
            if self.fail_seek {
                return Err(SeekError::NotSupported {
                    underlying_source: "test",
                });
            }
            let target = self
                .seek_target
                .unwrap_or(pos.as_millis() as usize)
                .min(self.data.len());
            self.index = target;
            if let Some(&(_, ch, sr)) = self.data.get(self.index) {
                self.channels = ch;
                self.sample_rate = sr;
            }
            Ok(())
        }
    }

    fn collect_until_eof(source: &mut BufferedDecoderSource, expected_max: usize) -> Vec<Sample> {
        let mut out = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while out.len() < expected_max && std::time::Instant::now() < deadline {
            match source.next() {
                Some(s) => out.push(s),
                None => break,
            }
            if out.is_empty() {
                thread::yield_now();
            }
        }
        out
    }

    #[test]
    fn plays_samples_and_reaches_eof() {
        let expected: Vec<Sample> = (0..128).map(|i| i as f32 * 0.01).collect();
        let src = SpanChangeSource::uniform(expected.clone(), 2, 48_000);
        let mut buffered = BufferedDecoderSource::with_capacity(src, 256);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !buffered.shared.eof.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "did not reach eof");
            thread::sleep(Duration::from_millis(1));
        }

        let got = collect_until_eof(&mut buffered, 10_000);
        assert_eq!(got.len(), expected.len());
        assert_eq!(got, expected);
        assert_eq!(buffered.next(), None);
    }

    #[test]
    fn parks_when_buffer_is_full_and_resumes_on_drain() {
        let produced = Arc::new(AtomicUsize::new(0));
        let mut src = SpanChangeSource::uniform(vec![0.5; 256], 2, 48_000);
        src.produced_count = Some(Arc::clone(&produced));

        let mut buffered = BufferedDecoderSource::with_capacity(src, 16);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !buffered.shared.decoder_parked.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "decoder did not park");
            thread::sleep(Duration::from_millis(1));
        }
        // One extra sample may be held in `pending` inside `decoder_loop` after `source.next()`.
        assert!(produced.load(Ordering::Acquire) <= 17);

        // Drain past half capacity so the consumer unparks the decoder thread.
        for _ in 0..12 {
            assert_eq!(buffered.next(), Some(0.5));
        }

        let resume_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while produced.load(Ordering::Acquire) <= 17 {
            assert!(
                std::time::Instant::now() < resume_deadline,
                "decoder did not resume after drain"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn propagates_mid_stream_format_change_at_exact_offset() {
        let mut data = Vec::new();
        for i in 0..16 {
            data.push((i as f32, nz_u16(2), nz_u32(44_100)));
        }
        for i in 16..32 {
            data.push((i as f32, nz_u16(1), nz_u32(48_000)));
        }
        let src = SpanChangeSource {
            data,
            index: 0,
            channels: nz_u16(2),
            sample_rate: nz_u32(44_100),
            seek_target: None,
            fail_seek: false,
            dropped: None,
            produced_count: None,
        };
        let mut buffered = BufferedDecoderSource::with_capacity(src, 64);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !buffered.shared.eof.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "did not reach eof");
            thread::sleep(Duration::from_millis(1));
        }

        // First 16 samples are 2ch @ 44.1 kHz.
        for i in 0..16 {
            let sample = buffered.next().expect("expected sample");
            assert_eq!(sample, i as f32);
            if i < 15 {
                assert_eq!(buffered.channels(), nz_u16(2));
                assert_eq!(buffered.sample_rate(), nz_u32(44_100));
                assert_eq!(buffered.current_span_len(), Some(15 - i));
            } else {
                // After consuming sample 15 (consumed_samples == 16), the marker applies.
                assert_eq!(buffered.channels(), nz_u16(1));
                assert_eq!(buffered.sample_rate(), nz_u32(48_000));
                assert_eq!(buffered.current_span_len(), None);
            }
        }

        for i in 16..32 {
            assert_eq!(buffered.next(), Some(i as f32));
            assert_eq!(buffered.channels(), nz_u16(1));
            assert_eq!(buffered.sample_rate(), nz_u32(48_000));
        }
        assert_eq!(buffered.next(), None);
    }

    #[test]
    fn try_seek_drains_ring_and_resets_eof() {
        let samples: Vec<Sample> = (0..100).map(|i| i as f32).collect();
        let mut src = SpanChangeSource::uniform(samples, 2, 48_000);
        src.seek_target = Some(50);

        let mut buffered = BufferedDecoderSource::with_capacity(src, 128);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !buffered.shared.eof.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "did not reach eof");
            thread::sleep(Duration::from_millis(1));
        }

        // Consume everything to EOF.
        let mut drained = Vec::new();
        while let Some(s) = buffered.next() {
            drained.push(s);
        }
        assert_eq!(drained.len(), 100);
        assert_eq!(buffered.next(), None);

        // Seek back to sample 50 and verify playback resumes from 50.
        buffered
            .try_seek(Duration::from_millis(50))
            .expect("seek should succeed");
        let seek_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !buffered.shared.eof.load(Ordering::Acquire) {
            assert!(
                std::time::Instant::now() < seek_deadline,
                "did not reach eof after seek"
            );
            thread::sleep(Duration::from_millis(1));
        }
        let after_seek = collect_until_eof(&mut buffered, 200);
        let expected_tail: Vec<Sample> = (50..100).map(|i| i as f32).collect();
        assert_eq!(after_seek, expected_tail);
    }

    #[test]
    fn drop_joins_decoder_thread_and_drops_source() {
        let dropped = Arc::new(AtomicBool::new(false));
        let mut src = SpanChangeSource::uniform(vec![0.1; 1024], 2, 48_000);
        src.dropped = Some(Arc::clone(&dropped));

        let buffered = BufferedDecoderSource::with_capacity(src, 16);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !buffered.shared.decoder_parked.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "decoder did not park");
            thread::sleep(Duration::from_millis(1));
        }

        drop(buffered);
        assert!(dropped.load(Ordering::Acquire));
    }

    #[test]
    fn failed_try_seek_preserves_pending_sample_and_span_marker() {
        let produced = Arc::new(AtomicUsize::new(0));
        let total = SPAN_RING_CAPACITY + 3;
        let data: Vec<(Sample, ChannelCount, SampleRate)> = (0..total)
            .map(|i| {
                let (ch, sr) = if i % 2 == 0 {
                    (nz_u16(2), nz_u32(44_100))
                } else {
                    (nz_u16(1), nz_u32(48_000))
                };
                ((i + 1) as f32, ch, sr)
            })
            .collect();
        let expected_samples: Vec<Sample> = (0..total).map(|i| (i + 1) as f32).collect();
        let src = SpanChangeSource {
            data,
            index: 0,
            channels: nz_u16(2),
            sample_rate: nz_u32(44_100),
            seek_target: None,
            fail_seek: true,
            dropped: None,
            produced_count: Some(Arc::clone(&produced)),
        };

        // Sample ring has plenty of headroom, so the decoder fills `spans_tx`
        // (64 markers) and parks on sample `SPAN_RING_CAPACITY + 1` with both
        // `pending_marker` and `pending_sample` live in `decoder_loop`.
        let mut buffered = BufferedDecoderSource::with_capacity(src, SPAN_RING_CAPACITY * 2);
        let target_produced = SPAN_RING_CAPACITY + 2;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while produced.load(Ordering::Acquire) < target_produced
            || !buffered.shared.decoder_parked.load(Ordering::SeqCst)
        {
            assert!(
                std::time::Instant::now() < deadline,
                "decoder did not park with pending sample and marker"
            );
            thread::sleep(Duration::from_millis(1));
        }

        assert!(buffered.try_seek(Duration::from_millis(0)).is_err());

        // Drain the stream; wait briefly when the ring empties before EOF so
        // no underrun silence is injected.
        let mut received = Vec::new();
        let mut observed_formats = Vec::new();
        let drain_deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            assert!(
                std::time::Instant::now() < drain_deadline,
                "did not reach eof after failed seek"
            );
            if !buffered.has_buffered_samples() && !buffered.shared.eof.load(Ordering::Acquire) {
                thread::yield_now();
                continue;
            }
            match buffered.next() {
                Some(s) => {
                    received.push(s);
                    observed_formats.push((buffered.channels(), buffered.sample_rate()));
                }
                None => break,
            }
        }

        assert_eq!(received, expected_samples);
        // After consuming the final sample, check that the alternating span
        // markers reached the end without dropping the pending marker.
        let expected_last_format = if (total - 1) % 2 == 0 {
            (nz_u16(2), nz_u32(44_100))
        } else {
            (nz_u16(1), nz_u32(48_000))
        };
        assert_eq!(observed_formats.last().copied(), Some(expected_last_format));
    }

    #[test]
    fn capacity_one_wakes_and_reaches_eof() {
        let expected: Vec<Sample> = (1..=16).map(|i| i as f32).collect();
        let src = SpanChangeSource::uniform(expected.clone(), 2, 48_000);
        let mut buffered = BufferedDecoderSource::with_capacity(src, 1);

        let mut received = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            assert!(
                std::time::Instant::now() < deadline,
                "capacity == 1 decoder failed to wake and reach eof"
            );
            if !buffered.has_buffered_samples() && !buffered.shared.eof.load(Ordering::Acquire) {
                thread::yield_now();
                continue;
            }
            match buffered.next() {
                Some(s) => received.push(s),
                None => break,
            }
        }

        assert_eq!(received, expected);
        assert_eq!(buffered.next(), None);
    }

    #[test]
    fn chunked_read_write_round_trips_across_multiple_batches_and_wrap() {
        let total = PRODUCER_CHUNK_SIZE * 5 + 37;
        let expected: Vec<Sample> = (0..total).map(|i| (i as f32) * 0.25).collect();
        let src = SpanChangeSource::uniform(expected.clone(), 2, 48_000);
        // Capacity smaller than total forces wrap-around across both slice halves in `read_chunk`
        // and `write_chunk_uninit`.
        let mut buffered = BufferedDecoderSource::with_capacity(src, 600);

        let mut received = Vec::with_capacity(total);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            assert!(
                std::time::Instant::now() < deadline,
                "chunked round-trip timed out at {} / {total}",
                received.len()
            );
            if !buffered.has_buffered_samples() && !buffered.shared.eof.load(Ordering::Acquire) {
                buffered.maybe_unpark_decoder(true);
                thread::yield_now();
                continue;
            }
            match buffered.next() {
                Some(s) => received.push(s),
                None => break,
            }
        }

        assert_eq!(received, expected);
        assert_eq!(buffered.next(), None);
    }

    #[test]
    fn chunked_write_preserves_mid_chunk_span_boundary_and_resets_scratch_on_seek() {
        let split = PRODUCER_CHUNK_SIZE - 13;
        let total = PRODUCER_CHUNK_SIZE * 2 + 11;
        let mut data = Vec::with_capacity(total);
        for i in 0..total {
            let (ch, sr) = if i < split {
                (nz_u16(2), nz_u32(44_100))
            } else {
                (nz_u16(1), nz_u32(48_000))
            };
            data.push((i as f32, ch, sr));
        }
        let src = SpanChangeSource {
            data,
            index: 0,
            channels: nz_u16(2),
            sample_rate: nz_u32(44_100),
            seek_target: Some(split + 5),
            fail_seek: false,
            dropped: None,
            produced_count: None,
        };
        let mut buffered = BufferedDecoderSource::with_capacity(src, total + 128);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !buffered.shared.eof.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "did not reach eof");
            thread::sleep(Duration::from_millis(1));
        }

        // Pull a few samples so `buffered.scratch` is populated before seeking.
        for i in 0..10 {
            assert_eq!(buffered.next(), Some(i as f32));
            assert_eq!(buffered.channels(), nz_u16(2));
            assert_eq!(buffered.sample_rate(), nz_u32(44_100));
        }
        assert!(buffered.scratch_pos < buffered.scratch_len);

        buffered
            .try_seek(Duration::from_millis(0))
            .expect("seek should succeed");
        assert_eq!(buffered.scratch_pos, 0);
        assert_eq!(buffered.scratch_len, 0);
        assert_eq!(buffered.channels(), nz_u16(1));
        assert_eq!(buffered.sample_rate(), nz_u32(48_000));

        let seek_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !buffered.shared.eof.load(Ordering::Acquire) {
            assert!(
                std::time::Instant::now() < seek_deadline,
                "did not reach eof after seek"
            );
            thread::sleep(Duration::from_millis(1));
        }
        let tail = collect_until_eof(&mut buffered, total);
        let expected_tail: Vec<Sample> = ((split + 5)..total).map(|i| i as f32).collect();
        assert_eq!(tail, expected_tail);
    }

    struct CountingSpanSource {
        data: Vec<(Sample, ChannelCount, SampleRate)>,
        index: usize,
        channels: ChannelCount,
        sample_rate: SampleRate,
        report_span_len: bool,
        format_queries: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Iterator for CountingSpanSource {
        type Item = Sample;

        fn next(&mut self) -> Option<Sample> {
            let &(sample, ch, sr) = self.data.get(self.index)?;
            self.index += 1;
            self.channels = ch;
            self.sample_rate = sr;
            Some(sample)
        }
    }

    impl Source for CountingSpanSource {
        fn current_span_len(&self) -> Option<usize> {
            if !self.report_span_len {
                return None;
            }
            let mut count = 0;
            for &(_, ch, sr) in &self.data[self.index..] {
                if ch == self.channels && sr == self.sample_rate {
                    count += 1;
                } else {
                    break;
                }
            }
            if count == 0 { None } else { Some(count) }
        }

        fn channels(&self) -> ChannelCount {
            self.format_queries
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.channels
        }

        fn sample_rate(&self) -> SampleRate {
            self.format_queries
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.sample_rate
        }

        fn total_duration(&self) -> Option<Duration> {
            None
        }

        fn try_seek(&mut self, _pos: Duration) -> Result<(), SeekError> {
            Err(SeekError::NotSupported {
                underlying_source: "CountingSpanSource",
            })
        }
    }

    #[test]
    fn decoder_loop_hoists_format_checks_within_span_and_falls_back_on_none() {
        let total = 200usize;
        let split = 123usize;
        let data: Vec<(Sample, ChannelCount, SampleRate)> = (0..total)
            .map(|i| {
                if i < split {
                    (i as f32, nz_u16(2), nz_u32(44_100))
                } else {
                    (i as f32, nz_u16(1), nz_u32(48_000))
                }
            })
            .collect();

        // Hoisted path: `current_span_len()` returns `Some(n)`.
        let hoisted_queries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hoisted_src = CountingSpanSource {
            data: data.clone(),
            index: 0,
            channels: nz_u16(2),
            sample_rate: nz_u32(44_100),
            report_span_len: true,
            format_queries: Arc::clone(&hoisted_queries),
        };
        let mut hoisted_buf = BufferedDecoderSource::with_capacity(hoisted_src, total + 32);
        let mut hoisted_out = Vec::with_capacity(total);
        let mut hoisted_formats = Vec::with_capacity(total);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            assert!(std::time::Instant::now() < deadline, "hoisted timed out");
            if !hoisted_buf.has_buffered_samples() && !hoisted_buf.shared.eof.load(Ordering::Acquire) {
                hoisted_buf.maybe_unpark_decoder(true);
                thread::yield_now();
                continue;
            }
            match hoisted_buf.next() {
                Some(s) => {
                    hoisted_out.push(s);
                    hoisted_formats.push((hoisted_buf.channels(), hoisted_buf.sample_rate()));
                }
                None => break,
            }
        }
        let hoisted_query_count = hoisted_queries.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            hoisted_query_count < 20,
            "expected hoisted format queries to be far below per-sample ({}), got {hoisted_query_count}",
            total * 2
        );

        // Fallback path: `current_span_len()` returns `None`.
        let fallback_queries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fallback_src = CountingSpanSource {
            data: data.clone(),
            index: 0,
            channels: nz_u16(2),
            sample_rate: nz_u32(44_100),
            report_span_len: false,
            format_queries: Arc::clone(&fallback_queries),
        };
        let mut fallback_buf = BufferedDecoderSource::with_capacity(fallback_src, total + 32);
        let mut fallback_out = Vec::with_capacity(total);
        let mut fallback_formats = Vec::with_capacity(total);
        let fallback_deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            assert!(
                std::time::Instant::now() < fallback_deadline,
                "fallback timed out"
            );
            if !fallback_buf.has_buffered_samples()
                && !fallback_buf.shared.eof.load(Ordering::Acquire)
            {
                fallback_buf.maybe_unpark_decoder(true);
                thread::yield_now();
                continue;
            }
            match fallback_buf.next() {
                Some(s) => {
                    fallback_out.push(s);
                    fallback_formats.push((fallback_buf.channels(), fallback_buf.sample_rate()));
                }
                None => break,
            }
        }

        assert_eq!(hoisted_out, fallback_out);
        assert_eq!(hoisted_formats, fallback_formats);
        let expected_out: Vec<Sample> = (0..total).map(|i| i as f32).collect();
        assert_eq!(hoisted_out, expected_out);
        assert_eq!(hoisted_formats[split - 2], (nz_u16(2), nz_u32(44_100)));
        assert_eq!(hoisted_formats[split - 1], (nz_u16(1), nz_u32(48_000)));
        assert_eq!(hoisted_formats[split], (nz_u16(1), nz_u32(48_000)));
    }
}
