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
const PARK_TIMEOUT: Duration = Duration::from_millis(50);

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
    next_span: Option<SpanMarker>,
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
            next_span: None,
            shared,
            decoder_handle: Some(decoder_handle),
        }
    }

    #[inline]
    fn poll_next_span(&mut self) {
        if self.next_span.is_none() {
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
    fn maybe_unpark_decoder(&self) {
        if self.samples_rx.slots() < self.capacity / 2
            && self.shared.decoder_parked.load(Ordering::Acquire)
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
                shared.decoder_parked.store(true, Ordering::Release);
                state = shared
                    .cmd_cv
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
                shared.decoder_parked.store(false, Ordering::Release);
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
    shared.decoder_parked.store(true, Ordering::Release);
    if !shared.has_pending_control() && is_full() {
        thread::park_timeout(PARK_TIMEOUT);
    }
    shared.decoder_parked.store(false, Ordering::Release);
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

    'outer: loop {
        match process_control(&mut source, &shared) {
            ControlOutcome::Shutdown => break 'outer,
            ControlOutcome::Resumed { reset } => {
                if let Some((ch, sr)) = reset {
                    produced_samples = 0;
                    last_channels = ch;
                    last_sample_rate = sr;
                    shared.eof.store(false, Ordering::Release);
                }
            }
            ControlOutcome::None => {}
        }

        while samples_tx.slots() == 0 {
            if shared.has_pending_control() {
                continue 'outer;
            }
            park_until_space(&shared, || samples_tx.slots() == 0);
        }

        let Some(sample) = source.next() else {
            shared.eof.store(true, Ordering::Release);
            match wait_for_eof_command(&mut source, &shared) {
                ControlOutcome::Shutdown => break 'outer,
                ControlOutcome::Resumed { reset } => {
                    if let Some((ch, sr)) = reset {
                        produced_samples = 0;
                        last_channels = ch;
                        last_sample_rate = sr;
                        shared.eof.store(false, Ordering::Release);
                    }
                    continue 'outer;
                }
                ControlOutcome::None => continue 'outer,
            }
        };

        let ch = source.channels();
        let sr = source.sample_rate();
        if ch != last_channels || sr != last_sample_rate {
            let marker = SpanMarker {
                sample_offset: produced_samples,
                channels: ch,
                sample_rate: sr,
            };
            while spans_tx.push(marker).is_err() {
                if shared.has_pending_control() {
                    continue 'outer;
                }
                park_until_space(&shared, || spans_tx.is_full());
            }
            last_channels = ch;
            last_sample_rate = sr;
        }

        let mut pending = sample;
        while let Err(rtrb::PushError::Full(returned)) = samples_tx.push(pending) {
            pending = returned;
            if shared.has_pending_control() {
                continue 'outer;
            }
            park_until_space(&shared, || samples_tx.slots() == 0);
        }
        produced_samples += 1;
    }
}

impl Iterator for BufferedDecoderSource {
    type Item = Sample;

    fn next(&mut self) -> Option<Self::Item> {
        self.poll_next_span();
        self.apply_due_spans();

        match self.samples_rx.pop() {
            Ok(sample) => {
                self.consumed_samples += 1;
                self.maybe_unpark_decoder();
                self.poll_next_span();
                self.apply_due_spans();
                Some(sample)
            }
            Err(_) => {
                if self.shared.eof.load(Ordering::Acquire) && self.samples_rx.is_empty() {
                    None
                } else {
                    self.maybe_unpark_decoder();
                    Some(0.0)
                }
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
                self.consumed_samples = 0;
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
}
