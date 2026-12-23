use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use log::{debug, error, info};
use rodio::{ChannelCount, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate, Source};
use tokio::sync::{Notify, broadcast, mpsc};
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;

use crate::decoder::RuneDecoder;

// Maximum time to wait for the audio device callback to pull the first sample before aborting.
const START_TIMEOUT: Duration = Duration::from_secs(5);
// Clock tick cadence while an SFX is actively playing.
const CLOCK_TICK_INTERVAL: Duration = Duration::from_millis(80);
// Maximum number of pre-decoded SFX buffers retained in memory.
const MAX_DECODED_CACHE_ENTRIES: usize = 32;

/// Lifecycle state reported by [`SfxClockEvent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SfxClockState {
    Started,
    Tick,
    Completed,
    Error,
}

/// Sample-accurate playback clock update for an active SFX request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SfxClockEvent {
    pub seq_id: u64,
    pub state: SfxClockState,
    pub position_ms: u64,
}

#[derive(Debug)]
pub enum SfxPlayerCommand {
    Load { path: PathBuf, seq_id: Option<u64> },
    SetVolume(f32),
    Stop,
}

#[derive(Debug, PartialEq)]
enum InternalSfxPlaybackState {
    Playing,
    Stopped,
    Empty,
}

/// Pre-decoded interleaved f32 PCM samples cached in memory so replays never touch disk or decode
/// on the audio callback thread.
#[derive(Clone, Debug)]
pub(crate) struct DecodedSfx {
    pub samples: Arc<Vec<f32>>,
    pub channels: ChannelCount,
    pub sample_rate: SampleRate,
}

/// Zero-copy [`rodio::Source`] backed by a shared `Arc<Vec<f32>>` buffer.
pub(crate) struct ArcSamplesSource {
    samples: Arc<Vec<f32>>,
    index: usize,
    channels: ChannelCount,
    sample_rate: SampleRate,
}

impl Iterator for ArcSamplesSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let sample = *self.samples.get(self.index)?;
        self.index += 1;
        Some(sample)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.samples.len().saturating_sub(self.index);
        (remaining, Some(remaining))
    }
}

impl Source for ArcSamplesSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        let samples_per_sec = u128::from(self.sample_rate.get()) * u128::from(self.channels.get());
        if samples_per_sec == 0 {
            return None;
        }
        let nanos = (self.samples.len() as u128 * 1_000_000_000) / samples_per_sec;
        Some(Duration::from_nanos(nanos as u64))
    }
}

impl DecodedSfx {
    pub(crate) fn to_samples_source(&self) -> ArcSamplesSource {
        ArcSamplesSource {
            samples: Arc::clone(&self.samples),
            index: 0,
            channels: self.channels,
            sample_rate: self.sample_rate,
        }
    }
}

/// Shared atomic handle for reading sample-accurate progress from a [`ClockedSource`].
#[derive(Clone, Debug)]
pub(crate) struct ClockedSourceHandle {
    played_samples: Arc<AtomicU64>,
    started: Arc<AtomicBool>,
    started_notify: Arc<Notify>,
    finished_notify: Arc<Notify>,
    sample_rate: u32,
    channels: u16,
}

impl ClockedSourceHandle {
    pub(crate) fn is_started(&self) -> bool {
        self.started.load(Ordering::Acquire)
    }

    pub(crate) async fn wait_started(&self) {
        let notified = self.started_notify.notified();
        if self.is_started() {
            return;
        }
        notified.await;
    }

    pub(crate) async fn wait_finished(&self) {
        self.finished_notify.notified().await;
    }

    pub(crate) fn played_samples(&self) -> u64 {
        self.played_samples.load(Ordering::Relaxed)
    }

    pub(crate) fn position_ms(&self) -> u64 {
        let samples_per_sec = u128::from(self.sample_rate) * u128::from(self.channels);
        if samples_per_sec == 0 {
            return 0;
        }
        let samples = u128::from(self.played_samples());
        ((samples * 1000) / samples_per_sec) as u64
    }
}

/// Lightweight [`rodio::Source`] wrapper that tracks sample consumption on the audio thread
/// using lock-free atomics and signals start/completion via [`Notify`].
pub(crate) struct ClockedSource<S> {
    inner: S,
    played_samples: Arc<AtomicU64>,
    local_played: u64,
    started: Arc<AtomicBool>,
    started_local: bool,
    started_notify: Arc<Notify>,
    finished_notify: Arc<Notify>,
    finished_local: bool,
}

impl<S> ClockedSource<S>
where
    S: Source<Item = f32>,
{
    pub(crate) fn new(inner: S) -> (Self, ClockedSourceHandle) {
        let played_samples = Arc::new(AtomicU64::new(0));
        let started = Arc::new(AtomicBool::new(false));
        let started_notify = Arc::new(Notify::new());
        let finished_notify = Arc::new(Notify::new());
        let handle = ClockedSourceHandle {
            played_samples: Arc::clone(&played_samples),
            started: Arc::clone(&started),
            started_notify: Arc::clone(&started_notify),
            finished_notify: Arc::clone(&finished_notify),
            sample_rate: inner.sample_rate().get(),
            channels: inner.channels().get(),
        };
        (
            Self {
                inner,
                played_samples,
                local_played: 0,
                started,
                started_local: false,
                started_notify,
                finished_notify,
                finished_local: false,
            },
            handle,
        )
    }
}

impl<S> Iterator for ClockedSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let Some(sample) = self.inner.next() else {
            self.played_samples
                .store(self.local_played, Ordering::Relaxed);
            if !self.finished_local {
                self.finished_local = true;
                self.finished_notify.notify_one();
            }
            return None;
        };
        if !self.started_local {
            self.started_local = true;
            self.started.store(true, Ordering::Release);
            self.started_notify.notify_one();
        }
        self.local_played += 1;
        if self.local_played & 0xFF == 0 {
            self.played_samples
                .store(self.local_played, Ordering::Relaxed);
        }
        Some(sample)
    }
}

impl<S> Source for ClockedSource<S>
where
    S: Source<Item = f32>,
{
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
}

fn decode_sfx_file(path: &Path) -> Result<DecodedSfx> {
    let file = File::open(path).with_context(|| format!("Failed to open file: {path:?}"))?;
    let ext = path.extension().and_then(|e| e.to_str());
    let decoder =
        RuneDecoder::new(BufReader::new(file), ext).with_context(|| "Failed to decode audio")?;
    let channels = decoder.channels();
    let sample_rate = decoder.sample_rate();
    let samples: Vec<f32> = decoder.collect();
    Ok(DecodedSfx {
        samples: Arc::new(samples),
        channels,
        sample_rate,
    })
}

struct ActiveSfxPlayback {
    seq_id: Option<u64>,
    clock: ClockedSourceHandle,
    started_emitted: bool,
    loaded_at: Instant,
    next_poll: Instant,
}

pub(crate) struct SfxPlayerInternal {
    commands: mpsc::UnboundedReceiver<SfxPlayerCommand>,
    clock_sender: broadcast::Sender<SfxClockEvent>,
    current_track_path: Option<PathBuf>,
    decoded_cache: HashMap<PathBuf, DecodedSfx>,
    decoded_cache_order: VecDeque<PathBuf>,
    sink: Option<Player>,
    _stream: Option<MixerDeviceSink>,
    active: Option<ActiveSfxPlayback>,
    state: InternalSfxPlaybackState,
    cancellation_token: CancellationToken,
    volume: f32,
}

impl SfxPlayerInternal {
    pub fn new(
        commands: mpsc::UnboundedReceiver<SfxPlayerCommand>,
        clock_sender: broadcast::Sender<SfxClockEvent>,
        cancellation_token: CancellationToken,
    ) -> Self {
        Self {
            commands,
            clock_sender,
            current_track_path: None,
            decoded_cache: HashMap::new(),
            decoded_cache_order: VecDeque::new(),
            sink: None,
            _stream: None,
            active: None,
            state: InternalSfxPlaybackState::Stopped,
            cancellation_token,
            volume: 1.0,
        }
    }

    pub async fn run(&mut self) -> Result<()> {
        loop {
            if self.cancellation_token.is_cancelled() {
                break;
            }

            let next_poll = self.active.as_ref().map(|active| active.next_poll);
            let started_emitted = self
                .active
                .as_ref()
                .is_some_and(|active| active.started_emitted);
            let clock_handle = self.active.as_ref().map(|active| active.clock.clone());
            let cmd = tokio::select! {
                _ = self.cancellation_token.cancelled() => break,
                _ = async {
                    if let Some(deadline) = next_poll {
                        sleep_until(deadline).await;
                    }
                }, if next_poll.is_some() => {
                    self.poll_active_playback();
                    continue;
                },
                _ = async {
                    if let Some(clock) = &clock_handle {
                        if started_emitted {
                            clock.wait_finished().await;
                        } else {
                            clock.wait_started().await;
                        }
                    }
                }, if clock_handle.is_some() => {
                    self.poll_active_playback();
                    continue;
                },
                cmd = self.commands.recv() => cmd,
            };

            if let Some(cmd) = cmd {
                if self.cancellation_token.is_cancelled() {
                    debug!("Cancellation token triggered, exiting run loop");
                    if let Some(sink) = &self.sink {
                        sink.stop();
                    }
                    break;
                }

                debug!("Received command: {cmd:?}");
                // A failed command, such as an effect whose file cannot be opened or decoded,
                // is logged and dropped; the player lives on for the next command.
                let result = match cmd {
                    SfxPlayerCommand::Load { path, seq_id } => {
                        let res = self.load(path, seq_id).await;
                        if res.is_err()
                            && let Some(id) = seq_id
                        {
                            self.emit_clock(id, SfxClockState::Error, 0);
                        }
                        res
                    }
                    SfxPlayerCommand::SetVolume(volume) => self.set_volume(volume),
                    SfxPlayerCommand::Stop => {
                        self.stop();
                        Ok(())
                    }
                };
                if let Err(e) = result {
                    error!("Sound effect command failed: {e:#}");
                }
            } else {
                break;
            }
        }

        Ok(())
    }

    fn emit_clock(&self, seq_id: u64, state: SfxClockState, position_ms: u64) {
        let _ = self.clock_sender.send(SfxClockEvent {
            seq_id,
            state,
            position_ms,
        });
    }

    fn get_cached_sfx(&mut self, path: &Path) -> Option<DecodedSfx> {
        let cached = self.decoded_cache.get(path)?.clone();
        if let Some(pos) = self.decoded_cache_order.iter().position(|p| p == path) {
            self.decoded_cache_order.remove(pos);
        }
        self.decoded_cache_order.push_back(path.to_path_buf());
        Some(cached)
    }

    fn insert_cached_sfx(&mut self, path: PathBuf, decoded: DecodedSfx) {
        if self.decoded_cache.contains_key(&path) {
            if let Some(pos) = self.decoded_cache_order.iter().position(|p| p == &path) {
                self.decoded_cache_order.remove(pos);
            }
        } else {
            while self.decoded_cache.len() >= MAX_DECODED_CACHE_ENTRIES {
                if let Some(oldest) = self.decoded_cache_order.pop_front() {
                    self.decoded_cache.remove(&oldest);
                } else {
                    break;
                }
            }
        }
        self.decoded_cache_order.push_back(path.clone());
        self.decoded_cache.insert(path, decoded);
    }

    #[cfg(test)]
    pub(crate) fn get_or_decode(&mut self, path: &Path) -> Result<DecodedSfx> {
        if let Some(cached) = self.get_cached_sfx(path) {
            return Ok(cached);
        }
        let decoded = decode_sfx_file(path)?;
        self.insert_cached_sfx(path.to_path_buf(), decoded.clone());
        Ok(decoded)
    }

    async fn get_or_decode_async(&mut self, path: &Path) -> Result<DecodedSfx> {
        if let Some(cached) = self.get_cached_sfx(path) {
            return Ok(cached);
        }
        let path_owned = path.to_path_buf();
        let decoded = tokio::task::spawn_blocking(move || decode_sfx_file(&path_owned))
            .await
            .context("SFX decode task panicked")??;
        self.insert_cached_sfx(path.to_path_buf(), decoded.clone());
        Ok(decoded)
    }

    async fn load(&mut self, path: PathBuf, seq_id: Option<u64>) -> Result<()> {
        if let Some(previous) = self.active.take()
            && let Some(prev_id) = previous.seq_id
        {
            self.emit_clock(
                prev_id,
                SfxClockState::Completed,
                previous.clock.position_ms(),
            );
        }
        if let Some(sink) = &self.sink {
            sink.stop();
        }
        self.sink = None;
        self._stream = None;

        debug!("Loading SFX track: {path:?}");
        let decoded = self.get_or_decode_async(&path).await?;
        let (clocked_source, clock_handle) = ClockedSource::new(decoded.to_samples_source());

        let mut stream =
            DeviceSinkBuilder::open_default_sink().context("Failed to create output stream")?;
        // The output closes once each effect has finished, which is not worth a line on
        // stderr each time.
        stream.log_on_drop(false);
        let sink = Player::connect_new(stream.mixer());

        sink.set_volume(self.volume);
        sink.append(clocked_source);

        self.sink = Some(sink);
        self._stream = Some(stream);
        self.current_track_path = Some(path.clone());
        self.state = InternalSfxPlaybackState::Playing;
        let now = Instant::now();
        self.active = Some(ActiveSfxPlayback {
            seq_id,
            clock: clock_handle,
            started_emitted: false,
            loaded_at: now,
            next_poll: now + START_TIMEOUT,
        });
        info!("SFX track loaded and playing: {path:?}");
        Ok(())
    }

    // Polls the active SFX clock and closes the output once the sound has finished.
    // An open output keeps the device's audio running, and on iOS the system then takes
    // the app for one that plays.
    fn poll_active_playback(&mut self) {
        let is_empty = self.sink.as_ref().is_some_and(Player::empty);
        let Some(active) = self.active.as_mut() else {
            return;
        };

        let is_started = active.clock.is_started();
        let seq_id = active.seq_id;
        let position_ms = active.clock.position_ms();

        if !active.started_emitted && is_started {
            active.started_emitted = true;
            if let Some(id) = seq_id {
                let _ = self.clock_sender.send(SfxClockEvent {
                    seq_id: id,
                    state: SfxClockState::Started,
                    position_ms: 0,
                });
            }
            if !is_empty {
                active.next_poll = Instant::now() + CLOCK_TICK_INTERVAL;
                return;
            }
        }

        if is_empty {
            let final_seq_id = active.seq_id;
            self.active = None;
            self.sink = None;
            self._stream = None;
            self.state = InternalSfxPlaybackState::Empty;
            if let Some(id) = final_seq_id {
                self.emit_clock(id, SfxClockState::Completed, position_ms);
            }
            debug!("SFX finished, so its output is closed");
            return;
        }

        if active.started_emitted {
            if let Some(id) = seq_id {
                let _ = self.clock_sender.send(SfxClockEvent {
                    seq_id: id,
                    state: SfxClockState::Tick,
                    position_ms,
                });
            }
            active.next_poll = Instant::now() + CLOCK_TICK_INTERVAL;
        } else if active.loaded_at.elapsed() >= START_TIMEOUT {
            let failed_seq_id = active.seq_id;
            self.active = None;
            self.sink = None;
            self._stream = None;
            self.state = InternalSfxPlaybackState::Empty;
            if let Some(id) = failed_seq_id {
                self.emit_clock(id, SfxClockState::Error, 0);
            }
            error!("SFX playback timed out waiting for audio output to start");
        } else {
            active.next_poll = active.loaded_at + START_TIMEOUT;
        }
    }

    fn stop(&mut self) {
        self.active = None;
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self._stream = None;
        self.state = InternalSfxPlaybackState::Stopped;
        debug!("SFX playback stopped and output released");
    }

    fn set_volume(&mut self, volume: f32) -> Result<()> {
        if !volume.is_finite() {
            log::warn!("Ignoring non-finite SFX volume: {volume}");
            return Ok(());
        }
        let volume = volume.max(0.0);
        self.volume = volume;
        if let Some(sink) = &self.sink {
            sink.set_volume(volume);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;
    use rodio::source::SineWave;
    use std::io::Write;
    use std::num::NonZero;
    use tokio::task;
    use tokio::time as tokio_time;

    fn make_internal() -> (
        SfxPlayerInternal,
        mpsc::UnboundedSender<SfxPlayerCommand>,
        broadcast::Receiver<SfxClockEvent>,
    ) {
        let (commands_sender, commands) = mpsc::unbounded_channel();
        let (clock_sender, clock_rx) = broadcast::channel(32);
        let internal = SfxPlayerInternal::new(commands, clock_sender, CancellationToken::new());
        (internal, commands_sender, clock_rx)
    }

    // Advances the player's timer through several poll steps.
    async fn run_for_steps(
        internal: &mut SfxPlayerInternal,
        commands_sender: &mpsc::UnboundedSender<SfxPlayerCommand>,
        steps: usize,
        step_duration: Duration,
    ) {
        let cancellation = internal.cancellation_token.clone();
        {
            let run = internal.run();
            tokio::pin!(run);
            for _ in 0..steps {
                assert!(!commands_sender.is_closed());
                tokio::select! {
                    _ = tokio_time::advance(step_duration) => {},
                    result = &mut run => panic!("SFX player stopped unexpectedly: {result:?}"),
                }
                tokio::select! {
                    _ = task::yield_now() => {},
                    result = &mut run => panic!("SFX player stopped unexpectedly: {result:?}"),
                }
            }
            cancellation.cancel();
            run.await.unwrap();
        }
        internal.cancellation_token = CancellationToken::new();
    }

    fn write_minimal_wav(path: &Path, sample_rate: u32, num_samples: usize) {
        let num_channels: u16 = 2;
        let bits_per_sample: u16 = 16;
        let byte_rate = sample_rate * u32::from(num_channels) * u32::from(bits_per_sample / 8);
        let block_align = num_channels * (bits_per_sample / 8);
        let data_size = (num_samples * usize::from(num_channels) * 2) as u32;
        let riff_size = 36 + data_size;

        let mut file = File::create(path).unwrap();
        file.write_all(b"RIFF").unwrap();
        file.write_all(&riff_size.to_le_bytes()).unwrap();
        file.write_all(b"WAVE").unwrap();
        file.write_all(b"fmt ").unwrap();
        file.write_all(&16u32.to_le_bytes()).unwrap();
        file.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        file.write_all(&num_channels.to_le_bytes()).unwrap();
        file.write_all(&sample_rate.to_le_bytes()).unwrap();
        file.write_all(&byte_rate.to_le_bytes()).unwrap();
        file.write_all(&block_align.to_le_bytes()).unwrap();
        file.write_all(&bits_per_sample.to_le_bytes()).unwrap();
        file.write_all(b"data").unwrap();
        file.write_all(&data_size.to_le_bytes()).unwrap();
        for i in 0..(num_samples * usize::from(num_channels)) {
            let sample = ((i % 64) as i16) * 256;
            file.write_all(&sample.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn clocked_source_tracks_first_sample_and_position_ms() {
        let channels = NonZero::new(2u16).unwrap();
        let sample_rate = NonZero::new(48_000u32).unwrap();
        // 100ms of stereo 48kHz PCM = 4800 frames * 2 channels = 9600 samples.
        let samples = vec![0.25f32; 9_600];
        let buffer = SamplesBuffer::new(channels, sample_rate, samples);
        let (mut clocked, handle) = ClockedSource::new(buffer);

        assert!(!handle.is_started());
        assert_eq!(handle.played_samples(), 0);
        assert_eq!(handle.position_ms(), 0);

        // Pulling the first sample flips `started`; played_samples is batched every 256 samples.
        assert_eq!(clocked.next(), Some(0.25));
        assert!(handle.is_started());
        assert_eq!(handle.played_samples(), 0);
        assert_eq!(handle.position_ms(), 0);

        // Pulling to 256 samples publishes the first batch.
        for _ in 1..256 {
            assert!(clocked.next().is_some());
        }
        assert_eq!(handle.played_samples(), 256);

        // Pull up to 50ms (4800 samples total); last published batch is 4608 (18 * 256).
        for _ in 256..4_800 {
            assert!(clocked.next().is_some());
        }
        assert_eq!(handle.played_samples(), 4_608);
        assert_eq!(handle.position_ms(), 48);

        // Drain the rest (100ms total); EOF flushes the exact final count.
        while clocked.next().is_some() {}
        assert_eq!(handle.played_samples(), 9_600);
        assert_eq!(handle.position_ms(), 100);
    }

    #[test]
    fn decoded_sfx_is_predecoded_and_cached_in_memory() {
        let (mut internal, _, _) = make_internal();
        let dir = tempfile::tempdir().unwrap();
        let wav_path = dir.path().join("test_sfx.wav");
        write_minimal_wav(&wav_path, 48_000, 480);

        let first = internal.get_or_decode(&wav_path).unwrap();
        assert_eq!(first.channels.get(), 2);
        assert_eq!(first.sample_rate.get(), 48_000);
        assert_eq!(first.samples.len(), 960);

        // Remove the file from disk; a cached lookup must still succeed without touching disk.
        std::fs::remove_file(&wav_path).unwrap();
        let second = internal.get_or_decode(&wav_path).unwrap();
        assert!(Arc::ptr_eq(&first.samples, &second.samples));
    }

    #[tokio::test(start_paused = true)]
    async fn the_player_survives_a_failed_effect_and_emits_error() {
        let (mut internal, commands_sender, mut clock_rx) = make_internal();

        // A file that does not exist fails before any output device is needed.
        commands_sender
            .send(SfxPlayerCommand::Load {
                path: PathBuf::from("/nonexistent/no-such-effect.ogg"),
                seq_id: Some(7),
            })
            .unwrap();
        run_for_steps(&mut internal, &commands_sender, 3, CLOCK_TICK_INTERVAL).await;

        let event = clock_rx.try_recv().unwrap();
        assert_eq!(
            event,
            SfxClockEvent {
                seq_id: 7,
                state: SfxClockState::Error,
                position_ms: 0,
            }
        );

        // Later commands are still applied.
        commands_sender
            .send(SfxPlayerCommand::SetVolume(0.5))
            .unwrap();
        run_for_steps(&mut internal, &commands_sender, 3, CLOCK_TICK_INTERVAL).await;
        assert_eq!(internal.volume, 0.5);
        assert!(!commands_sender.is_closed());
    }

    #[tokio::test(start_paused = true)]
    async fn the_output_closes_and_emits_clock_lifecycle() {
        let (mut internal, commands_sender, mut clock_rx) = make_internal();
        // A sink without a device, whose queue the test plays by hand.
        let (sink, mut queue) = Player::new();
        let source = SineWave::new(440.0).take_duration(Duration::from_millis(200));
        let (clocked, handle) = ClockedSource::new(source);
        sink.append(clocked);
        internal.sink = Some(sink);
        internal.state = InternalSfxPlaybackState::Playing;
        let now = Instant::now();
        internal.active = Some(ActiveSfxPlayback {
            seq_id: Some(42),
            clock: handle,
            started_emitted: false,
            loaded_at: now,
            next_poll: now + START_TIMEOUT,
        });

        // Before the audio thread pulls any sample, no Started event is emitted.
        run_for_steps(
            &mut internal,
            &commands_sender,
            2,
            Duration::from_millis(10),
        )
        .await;
        assert!(clock_rx.try_recv().is_err());

        // Pull 50ms of samples (48kHz mono SineWave -> 2400 samples).
        for _ in 0..2_400 {
            queue.next();
        }
        run_for_steps(
            &mut internal,
            &commands_sender,
            1,
            Duration::from_millis(10),
        )
        .await;
        assert_eq!(
            clock_rx.try_recv().unwrap(),
            SfxClockEvent {
                seq_id: 42,
                state: SfxClockState::Started,
                position_ms: 0,
            }
        );

        // Advance one tick cadence while still playing -> Tick event with sample-accurate ms.
        run_for_steps(&mut internal, &commands_sender, 1, CLOCK_TICK_INTERVAL).await;
        let tick = clock_rx.try_recv().unwrap();
        assert_eq!(tick.seq_id, 42);
        assert_eq!(tick.state, SfxClockState::Tick);
        assert!(tick.position_ms >= 40);
        assert!(internal.sink.is_some());

        // Drain the rest of the sound -> Completed event and output closed.
        for _ in 0..48_000 {
            queue.next();
        }
        assert!(internal.sink.as_ref().is_some_and(Player::empty));
        run_for_steps(&mut internal, &commands_sender, 2, CLOCK_TICK_INTERVAL).await;
        let completed = clock_rx.try_recv().unwrap();
        assert_eq!(completed.seq_id, 42);
        assert_eq!(completed.state, SfxClockState::Completed);
        assert!(internal.sink.is_none());
        assert!(internal.active.is_none());
        assert_eq!(internal.state, InternalSfxPlaybackState::Empty);
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_sfx_times_out_and_emits_error() {
        let (mut internal, commands_sender, mut clock_rx) = make_internal();
        let (sink, _queue) = Player::new();
        let source = SineWave::new(440.0).take_duration(Duration::from_millis(200));
        let (clocked, handle) = ClockedSource::new(source);
        sink.append(clocked);
        let now = Instant::now();
        internal.sink = Some(sink);
        internal.state = InternalSfxPlaybackState::Playing;
        internal.active = Some(ActiveSfxPlayback {
            seq_id: Some(99),
            clock: handle,
            started_emitted: false,
            loaded_at: now,
            next_poll: now + START_TIMEOUT,
        });

        // Advance past START_TIMEOUT without pulling any samples from the audio queue.
        run_for_steps(
            &mut internal,
            &commands_sender,
            2,
            START_TIMEOUT + Duration::from_millis(10),
        )
        .await;

        assert_eq!(
            clock_rx.try_recv().unwrap(),
            SfxClockEvent {
                seq_id: 99,
                state: SfxClockState::Error,
                position_ms: 0,
            }
        );
        assert!(internal.sink.is_none());
        assert!(internal.active.is_none());
        assert_eq!(internal.state, InternalSfxPlaybackState::Empty);
    }

    #[test]
    fn decoded_cache_evicts_oldest_entries_beyond_capacity() {
        let (mut internal, _, _) = make_internal();
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        for i in 0..=MAX_DECODED_CACHE_ENTRIES {
            let wav_path = dir.path().join(format!("sfx_{i}.wav"));
            write_minimal_wav(&wav_path, 48_000, 16);
            internal.get_or_decode(&wav_path).unwrap();
            paths.push(wav_path);
        }
        assert_eq!(internal.decoded_cache.len(), MAX_DECODED_CACHE_ENTRIES);
        assert!(!internal.decoded_cache.contains_key(&paths[0]));
        assert!(
            internal
                .decoded_cache
                .contains_key(&paths[MAX_DECODED_CACHE_ENTRIES])
        );
    }

    #[test]
    fn set_volume_ignores_non_finite_and_clamps_negative() {
        let (mut internal, _, _) = make_internal();
        internal.set_volume(0.6).unwrap();
        assert_eq!(internal.volume, 0.6);

        internal.set_volume(f32::NAN).unwrap();
        assert_eq!(internal.volume, 0.6);

        internal.set_volume(f32::INFINITY).unwrap();
        assert_eq!(internal.volume, 0.6);

        internal.set_volume(f32::NEG_INFINITY).unwrap();
        assert_eq!(internal.volume, 0.6);

        internal.set_volume(-0.4).unwrap();
        assert_eq!(internal.volume, 0.0);
    }

    #[tokio::test(start_paused = true)]
    async fn stop_command_clears_active_playback_and_sink() {
        let (mut internal, commands_sender, _clock_rx) = make_internal();
        let (sink, _queue) = Player::new();
        let source = SineWave::new(440.0).take_duration(Duration::from_secs(5));
        let (clocked, handle) = ClockedSource::new(source);
        sink.append(clocked);
        let now = Instant::now();
        internal.sink = Some(sink);
        internal.state = InternalSfxPlaybackState::Playing;
        internal.active = Some(ActiveSfxPlayback {
            seq_id: Some(11),
            clock: handle,
            started_emitted: true,
            loaded_at: now,
            next_poll: now + CLOCK_TICK_INTERVAL,
        });

        commands_sender.send(SfxPlayerCommand::Stop).unwrap();
        run_for_steps(
            &mut internal,
            &commands_sender,
            2,
            Duration::from_millis(10),
        )
        .await;

        assert!(internal.active.is_none());
        assert!(internal.sink.is_none());
        assert!(internal._stream.is_none());
        assert_eq!(internal.state, InternalSfxPlaybackState::Stopped);
    }
}
