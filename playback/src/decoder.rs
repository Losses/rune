use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use rodio::Decoder as RodioDecoder;
use rodio::decoder::DecoderBuilder;
use rodio::source::{self, SeekError};
use rodio::{ChannelCount, Sample, SampleRate, Source};
use std::io;
use symphonia::core::{
    audio::{AudioBufferRef, SampleBuffer, SignalSpec},
    codecs::{CODEC_TYPE_NULL, Decoder, DecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, SeekedTo},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    probe::{Instantiate, QueryDescriptor},
    units::{self, Time},
};
use symphonia::default as symphonia_default;
use symphonia_default::formats::OggReader;

use crate::player::UnavailableReason;

const MAX_DECODE_RETRIES: usize = 3;

/// The result of refilling the decoder's sample buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FillOutcome {
    /// A non-empty packet was decoded.
    Filled,
    /// The container reported ordinary EOF during this refill.
    EndOfStream,
    /// The refill failed for another reason, such as a read error or exhausted decode retries.
    Failed,
}

/// Probes the container and reports whether Symphonia selected its Ogg reader. The extension hint
/// is deliberately not used: a file can have no extension, a misleading one, or `ogv`.
fn probe_format(
    mut mss: MediaSourceStream,
    format_opts: &FormatOptions,
    metadata_opts: &MetadataOptions,
) -> Result<(Box<dyn FormatReader>, bool)> {
    let probe = symphonia_default::get_probe();
    let ogg = OggReader::query()[0].inst;
    loop {
        match probe
            .next(&mut mss)
            .map_err(|e| anyhow::Error::new(e).context("Failed to probe audio stream"))?
        {
            Instantiate::Format(format) => {
                let is_ogg = match ogg {
                    Instantiate::Format(ogg) => std::ptr::fn_addr_eq(format, ogg),
                    _ => false,
                };
                let format = format(mss, format_opts).map_err(|e| {
                    anyhow::Error::new(e).context("Failed to instantiate audio format")
                })?;
                return Ok((format, is_ogg));
            }
            Instantiate::Metadata(metadata) => {
                let mut reader = metadata(metadata_opts);
                reader
                    .read_all(&mut mss)
                    .context("Failed to read audio metadata")?;
            }
        }
    }
}

/// Controls whether an Ogg container's physical-stream layout may be probed lazily
/// when an end-bound seek occurs before EOF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OggLayoutMode {
    /// Assume a chained Ogg layout until EOF confirms the final stream; never scan the source.
    AssumeChained,
    /// Defer Ogg page-header scanning until an end-bound seek needs to know whether the
    /// container is single-stream, then cache the result.
    LazyProbe,
}

/// Scans the Ogg page headers of `reader` to tell an ordinary single-stream Ogg from a chained
/// one, restoring the original stream position before returning. Symphonia 0.5.5 does not expose
/// the physical-stream count. A BOS page after the first non-BOS page starts another physical
/// stream; all BOS pages of a multiplexed single stream come first.
fn detect_ogg_layout_reader<R: Read + Seek>(reader: &mut R) -> bool {
    let saved_pos = reader.stream_position().ok();
    let result = (|| -> bool {
        if reader.seek(SeekFrom::Start(0)).is_err() {
            return false;
        }
        let mut is_ogg = false;
        let mut saw_bos = false;
        let mut saw_non_bos = false;
        let mut single_stream = true;
        loop {
            let mut header = [0u8; 27];
            match reader.read_exact(&mut header) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::UnexpectedEof => break,
                Err(_) => {
                    single_stream = false;
                    break;
                }
            }
            if &header[0..4] != b"OggS" {
                single_stream = false;
                break;
            }
            is_ogg = true;
            let header_type = header[5];
            let segments = header[26] as usize;
            let mut table = [0u8; 255];
            if reader.read_exact(&mut table[..segments]).is_err() {
                single_stream = false;
                break;
            }
            let data_len: usize = table[..segments].iter().map(|&size| size as usize).sum();
            if header_type & 0x02 != 0 {
                if saw_non_bos {
                    single_stream = false;
                    break;
                }
                saw_bos = true;
            } else {
                saw_non_bos = true;
            }
            if reader.seek(SeekFrom::Current(data_len as i64)).is_err() {
                single_stream = false;
                break;
            }
        }
        is_ogg && saw_bos && single_stream
    })();
    if let Some(pos) = saved_pos {
        let _ = reader.seek(SeekFrom::Start(pos));
    }
    result
}

enum MediaSourceInner<R> {
    Shared(Arc<Mutex<R>>),
    Owned(R),
    Transitioning,
}

struct SharedSourceMedia<R> {
    inner: MediaSourceInner<R>,
    io_error: Arc<Mutex<Option<ErrorKind>>>,
    len: Option<u64>,
    /// Signaled once probing succeeds and no external `Arc<Mutex<R>>` clone remains, allowing
    /// `SharedSourceMedia` to unwrap into direct unguarded ownership on the next read or seek.
    release_shared: Arc<AtomicBool>,
}

impl<R: Read + Seek> SharedSourceMedia<R> {
    fn new(
        inner: Arc<Mutex<R>>,
        io_error: Arc<Mutex<Option<ErrorKind>>>,
        known_len: Option<u64>,
        release_shared: Arc<AtomicBool>,
    ) -> Self {
        let len = known_len.or_else(|| {
            let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
            let current = match guard.stream_position() {
                Ok(position) => Some(position),
                Err(error) => {
                    if let Ok(mut slot) = io_error.lock() {
                        *slot = Some(error.kind());
                    }
                    None
                }
            };
            let end = match guard.seek(SeekFrom::End(0)) {
                Ok(position) => Some(position),
                Err(error) => {
                    if let Ok(mut slot) = io_error.lock() {
                        *slot = Some(error.kind());
                    }
                    None
                }
            };
            if let Some(pos) = current {
                let _ = guard.seek(SeekFrom::Start(pos));
            }
            end
        });
        Self {
            inner: MediaSourceInner::Shared(inner),
            io_error,
            len,
            release_shared,
        }
    }

    #[inline]
    fn try_unwrap_if_released(&mut self) {
        if let MediaSourceInner::Shared(shared) = &self.inner
            && self.release_shared.load(Ordering::Acquire)
            && Arc::strong_count(shared) == 1
            && let MediaSourceInner::Shared(shared) =
                std::mem::replace(&mut self.inner, MediaSourceInner::Transitioning)
        {
            match Arc::try_unwrap(shared) {
                Ok(mutex) => {
                    let reader = mutex.into_inner().unwrap_or_else(PoisonError::into_inner);
                    self.inner = MediaSourceInner::Owned(reader);
                }
                Err(shared) => {
                    self.inner = MediaSourceInner::Shared(shared);
                }
            }
        }
    }

    #[inline]
    fn record_error(&self, error: &io::Error) {
        if let Ok(mut slot) = self.io_error.lock() {
            *slot = Some(error.kind());
        }
    }
}

impl<R: Read + Seek + Send + Sync> MediaSource for SharedSourceMedia<R> {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

impl<R: Read + Seek + Send + Sync> Read for SharedSourceMedia<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.try_unwrap_if_released();
        let result = match &mut self.inner {
            MediaSourceInner::Owned(reader) => reader.read(buf),
            MediaSourceInner::Shared(shared) => shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .read(buf),
            MediaSourceInner::Transitioning => {
                return Err(io::Error::other("media source in invalid state"));
            }
        };
        if let Err(error) = &result {
            self.record_error(error);
        }
        result
    }
}

impl<R: Read + Seek + Send + Sync> Seek for SharedSourceMedia<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.try_unwrap_if_released();
        let result = match &mut self.inner {
            MediaSourceInner::Owned(reader) => reader.seek(pos),
            MediaSourceInner::Shared(shared) => shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .seek(pos),
            MediaSourceInner::Transitioning => {
                return Err(io::Error::other("media source in invalid state"));
            }
        };
        if let Err(error) = &result {
            self.record_error(error);
        }
        result
    }
}

pub struct SymphoniaDecoder {
    decoder: Box<dyn Decoder>,
    current_frame_offset: usize,
    format: Box<dyn FormatReader>,
    /// The duration of the physical streams selected so far, when all of their durations are
    /// known.
    total_duration: Option<Time>,
    /// Where the current physical stream starts in the chained file.
    stream_start: Option<Time>,
    /// The duration of the current physical stream, when known.
    stream_duration: Option<Time>,
    /// How many physical streams have been selected. The first stream is zero.
    stream_index: usize,
    /// Whether the container is Ogg, where a reset starts a new physical stream whose duration
    /// adds to the file's duration. Other containers may report a changed track list instead.
    is_ogg: bool,
    /// Whether the Ogg container has one physical stream, resolved lazily on an end-bound seek
    /// before EOF. `None` means the layout has not been probed yet.
    single_ogg: Option<bool>,
    /// Optional lazy layout probe invoked at most once if an end-bound seek hits an Ogg stream
    /// boundary before EOF.
    ogg_layout_probe: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    /// Signaled once `ogg_layout_probe` is dropped so `SharedSourceMedia` can unwrap into direct
    /// unguarded ownership.
    release_shared: Option<Arc<AtomicBool>>,
    /// Whether the container has reported ordinary EOF. For Ogg, this confirms that the current
    /// physical stream is the last one, so a seek at its end can be clamped instead of rejected.
    at_end: bool,
    /// Set when a reset could not be continued. The reader and decoder may then be on different
    /// streams, so the source must not be read or seeked again.
    broken: bool,
    /// Where a decoder failure is recorded for the player's progress reporting.
    failure: Option<Arc<Mutex<Option<UnavailableReason>>>>,
    buffer: SampleBuffer<Sample>,
    spec: SignalSpec,
    track_id: u32,
}

impl SymphoniaDecoder {
    pub fn new(mss: MediaSourceStream, extension: Option<&str>) -> Result<Self> {
        Self::new_with_ogg_layout(mss, extension, None)
    }

    fn new_with_ogg_layout(
        mss: MediaSourceStream,
        _extension: Option<&str>,
        ogg_layout_probe: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    ) -> Result<Self> {
        let format_opts = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let metadata_opts = MetadataOptions::default();

        let (mut format, is_ogg) = probe_format(mss, &format_opts, &metadata_opts)?;
        let (single_ogg, ogg_layout_probe) = if is_ogg {
            match ogg_layout_probe {
                Some(probe) => (None, Some(probe)),
                None => (Some(false), None),
            }
        } else {
            (Some(false), None)
        };

        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| anyhow!("No supported audio track found"))?;

        let track_id = track.id;
        let track_params = track.codec_params.clone();

        let mut decoder = fsio_media_source::get_codecs()
            .make(&track_params, &DecoderOptions::default())
            .map_err(|e| anyhow!("Failed to create decoder for codec: {e}"))?;

        let total_duration = track_params
            .time_base
            .zip(track_params.n_frames)
            .map(|(base, frames)| base.calc_time(frames));
        let stream_duration = total_duration;

        let mut decode_errors = 0;
        let decoded = loop {
            let current_frame = match format.next_packet() {
                Ok(packet) => packet,
                Err(Error::IoError(_)) => break decoder.last_decoded(),
                Err(e) => bail!("Failed to read initial packet: {e}"),
            };

            if current_frame.track_id() != track_id {
                continue;
            }

            match decoder.decode(&current_frame) {
                Ok(decoded) => break decoded,
                Err(e) => match e {
                    Error::DecodeError(_) => {
                        decode_errors += 1;
                        if decode_errors > MAX_DECODE_RETRIES {
                            bail!("Exceeded max decode retries: {e}");
                        } else {
                            continue;
                        }
                    }
                    _ => bail!("Decode error: {e}"),
                },
            }
        };

        let spec = decoded.spec().to_owned();
        let buffer = Self::get_buffer(decoded, &spec);

        let mut this = Self {
            decoder,
            current_frame_offset: 0,
            format,
            total_duration,
            stream_start: Some(Time::default()),
            stream_duration,
            stream_index: 0,
            is_ogg,
            single_ogg,
            ogg_layout_probe,
            release_shared: None,
            at_end: false,
            broken: false,
            buffer,
            spec,
            track_id,
            failure: None,
        };
        // Some codecs (e.g. Vorbis) emit an empty first packet; an empty
        // buffer would make `current_span_len` report end of stream.
        if this.buffer.is_empty() {
            this.decode_next_buffer();
        }

        Ok(this)
    }

    #[inline]
    fn get_buffer(decoded: AudioBufferRef, spec: &SignalSpec) -> SampleBuffer<Sample> {
        let duration = units::Duration::from(decoded.capacity() as u64);
        let mut buffer = SampleBuffer::<Sample>::new(duration, *spec);
        buffer.copy_interleaved_ref(decoded);
        buffer
    }

    #[inline]
    fn fill_buffer(
        buffer: &mut SampleBuffer<Sample>,
        spec: &mut SignalSpec,
        decoded: AudioBufferRef,
    ) {
        let new_spec = *decoded.spec();
        let required_samples = decoded.frames() * new_spec.channels.count();
        if *spec == new_spec && required_samples <= buffer.capacity() {
            buffer.copy_interleaved_ref(decoded);
        } else {
            *spec = new_spec;
            *buffer = Self::get_buffer(decoded, spec);
        }
    }

    fn refine_position(&mut self, seek_res: SeekedTo) -> Result<(), source::SeekError> {
        let mut samples_to_pass = seek_res.required_ts.saturating_sub(seek_res.actual_ts);
        let packet = loop {
            let candidate = loop {
                match self.format.next_packet() {
                    Ok(pkt) if pkt.track_id() == self.track_id => break pkt,
                    Ok(_) => continue,
                    Err(Error::ResetRequired) => {
                        if !self.switch_stream() {
                            self.mark_broken();
                            return Err(unsupported_seek());
                        }
                        samples_to_pass = 0;
                    }
                    Err(e) => return Err(source::SeekError::Other(Arc::new(e))),
                }
            };
            if candidate.dur() > samples_to_pass {
                break candidate;
            } else {
                samples_to_pass -= candidate.dur();
            }
        };

        let mut decoded = self.decoder.decode(&packet);
        let mut decode_errors = 0;
        while decoded.is_err() && decode_errors < MAX_DECODE_RETRIES {
            let packet = loop {
                match self.format.next_packet() {
                    Ok(pkt) if pkt.track_id() == self.track_id => break pkt,
                    Ok(_) => continue,
                    Err(Error::ResetRequired) => {
                        if !self.switch_stream() {
                            self.mark_broken();
                            return Err(unsupported_seek());
                        }
                        samples_to_pass = 0;
                        // The new stream gets its own retry budget.
                        decode_errors = 0;
                    }
                    Err(e) => return Err(source::SeekError::Other(Arc::new(e))),
                }
            };
            decoded = self.decoder.decode(&packet);
            if decoded.is_err() {
                decode_errors += 1;
            }
        }

        let decoded = decoded.map_err(|e| source::SeekError::Other(Arc::new(e)))?;
        Self::fill_buffer(&mut self.buffer, &mut self.spec, decoded);
        self.current_frame_offset = samples_to_pass as usize * self.channels().get() as usize;
        // Some codecs (e.g. Vorbis) emit an empty first packet after a reset. Mid-track, a seek
        // that stops on it would report success with an empty buffer, which consumers treat as
        // the end, so decode the next packet. Only EOF from this refill is a valid empty result;
        // a read error or exhausted decode retries must not be hidden by an earlier EOF.
        if self.buffer.is_empty() {
            match self.decode_next_buffer() {
                FillOutcome::Filled => {}
                FillOutcome::EndOfStream => {}
                FillOutcome::Failed => return Err(unsupported_seek()),
            }
        }
        Ok(())
    }

    /// The position within the current physical stream for a file-relative `pos`. A position in
    /// another physical stream is an explicit error: this decoder cannot select that stream.
    fn seek_position(&mut self, pos: Duration) -> Result<Duration, source::SeekError> {
        if self.broken {
            return Err(unsupported_seek());
        }
        let Some(start) = self.stream_start else {
            return Err(unsupported_seek());
        };
        let start = Duration::from(start);
        if pos < start {
            return Err(unsupported_seek());
        }
        let Some(duration) = self.stream_duration else {
            // Without a declared duration there is no safe upper bound. For an Ogg chain the
            // requested position may belong to a stream this decoder cannot select.
            if self.is_ogg {
                return Err(unresolved_ogg_seek());
            }
            if self.stream_index > 0 {
                return Err(unsupported_seek());
            }
            // A non-chained format without a declared duration keeps the old unconstrained
            // seek.
            return Ok(pos);
        };
        let duration = Duration::from(duration);
        let end = start.saturating_add(duration);
        if pos >= end {
            // For Ogg, the current stream may be followed by another physical stream, so its
            // end is a boundary this decoder cannot resolve until the container has reported
            // EOF or a lazy layout probe confirms a single physical stream.
            if self.is_ogg && !self.at_end {
                let is_single = match self.single_ogg {
                    Some(cached) => cached,
                    None => {
                        let probed = self
                            .ogg_layout_probe
                            .as_mut()
                            .map(|probe| probe())
                            .unwrap_or(false);
                        self.single_ogg = Some(probed);
                        self.ogg_layout_probe = None;
                        if let Some(release_shared) = self.release_shared.take() {
                            release_shared.store(true, Ordering::Release);
                        }
                        probed
                    }
                };
                if !is_single {
                    return Err(unresolved_ogg_seek());
                }
            }
            if self.total_duration.map(Duration::from) != Some(end) {
                return Err(unsupported_seek());
            }
            return Ok(duration.saturating_sub(Duration::from_micros(100)));
        }
        Ok(pos - start)
    }
}

impl SymphoniaDecoder {
    /// Marks the source as no longer readable after a reset that cannot be continued. The player
    /// observes the recorded reason when the output runs dry and reports the track as unavailable
    /// instead of advancing the playlist as if it had ended normally.
    fn mark_broken(&mut self) {
        self.broken = true;
        self.current_frame_offset = self.buffer.len();
        // The rest of the chain is unknown now, so do not keep reporting the duration of the
        // part that happened to play.
        self.total_duration = None;
        if let Some(failure) = &self.failure
            && let Ok(mut reason) = failure.lock()
        {
            reason.get_or_insert(UnavailableReason::Unreadable);
        }
    }

    /// After a reset, Symphonia has replaced the track list. Continue with its first supported
    /// audio track if it can feed the same output format; otherwise log why and stop.
    fn switch_stream(&mut self) -> bool {
        let Some(track) = self
            .format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        else {
            log::error!("the next stream has no supported audio track");
            return false;
        };
        let track_id = track.id;
        let params = track.codec_params.clone();
        if params.sample_rate != Some(self.spec.rate) {
            log::error!(
                "the next stream changes the sample rate from {} Hz to {:?}, which is not supported",
                self.spec.rate,
                params.sample_rate
            );
            return false;
        }
        if params.channels != Some(self.spec.channels) {
            // The count matching is not enough: a different layout with the same count would
            // send each sample to the wrong channel.
            log::error!(
                "the next stream changes the channel layout from {:?} to {:?}, which is not supported",
                self.spec.channels,
                params.channels
            );
            return false;
        }
        let next_duration = params
            .time_base
            .zip(params.n_frames)
            .map(|(base, frames)| base.calc_time(frames));
        let (next_start, next_total) = if self.is_ogg {
            let next_start = match (self.stream_start, self.stream_duration) {
                (Some(start), Some(duration)) => Some(add_time(start, duration)),
                _ => None,
            };
            let next_total = match (self.total_duration, next_duration) {
                (Some(total), Some(duration)) => Some(add_time(total, duration)),
                _ => None,
            };
            (next_start, next_total)
        } else {
            // A compatible reset in a non-chained container does not move the file's start, so
            // keep the offset that lets the current stream be seeked within.
            (self.stream_start, None)
        };
        match fsio_media_source::get_codecs().make(&params, &DecoderOptions::default()) {
            Ok(decoder) => {
                self.decoder = decoder;
                self.track_id = track_id;
                self.stream_start = next_start;
                self.stream_duration = next_duration;
                self.stream_index += 1;
                self.total_duration = next_total;
                true
            }
            Err(e) => {
                log::error!("failed to create a decoder for the next stream: {e}");
                false
            }
        }
    }

    /// Decodes the next non-empty packet of the selected track into `buffer`.
    fn decode_next_buffer(&mut self) -> FillOutcome {
        if self.broken {
            return FillOutcome::Failed;
        }
        let mut decode_errors = 0;
        loop {
            let packet = loop {
                match self.format.next_packet() {
                    Ok(pkt) if pkt.track_id() == self.track_id => break pkt,
                    Ok(_) => continue,
                    Err(Error::ResetRequired) => {
                        if !self.switch_stream() {
                            self.mark_broken();
                            return FillOutcome::Failed;
                        }
                        // The new stream gets its own retry budget.
                        decode_errors = 0;
                    }
                    Err(Error::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => {
                        self.at_end = true;
                        return FillOutcome::EndOfStream;
                    }
                    Err(e) => {
                        log::error!("failed to read the next packet: {e}");
                        // A failed read must not pass as the end of the track: the stream can no
                        // longer be read, so the sink running dry reports the track as
                        // unavailable rather than advancing the queue as a normal end.
                        self.mark_broken();
                        return FillOutcome::Failed;
                    }
                }
            };

            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    if decoded.frames() == 0 {
                        continue;
                    }
                    Self::fill_buffer(&mut self.buffer, &mut self.spec, decoded);
                    self.current_frame_offset = 0;
                    return FillOutcome::Filled;
                }
                Err(_) => {
                    decode_errors += 1;
                    if decode_errors > MAX_DECODE_RETRIES {
                        self.mark_broken();
                        return FillOutcome::Failed;
                    }
                }
            }
        }
    }
}

fn add_time(a: Time, b: Time) -> Time {
    let mut seconds = a.seconds.saturating_add(b.seconds);
    let mut frac = a.frac + b.frac;
    if frac >= 1.0 {
        frac -= 1.0;
        seconds = seconds.saturating_add(1);
    }
    Time::new(seconds, frac)
}

/// A seek that would leave the current physical stream. The decoder cannot select another
/// physical stream, so the caller gets an explicit error instead of a wrong position.
fn unsupported_seek() -> source::SeekError {
    source::SeekError::NotSupported {
        underlying_source: "a different physical stream",
    }
}

/// A seek at the end of an Ogg stream before the container has reported EOF. The reader may still
/// find another physical stream, so this is not yet a confirmed final end.
fn unresolved_ogg_seek() -> source::SeekError {
    source::SeekError::NotSupported {
        underlying_source: "an unresolved Ogg physical-stream boundary",
    }
}

impl Source for SymphoniaDecoder {
    #[inline]
    fn current_span_len(&self) -> Option<usize> {
        if self.broken {
            return Some(0);
        }
        Some(
            self.buffer
                .samples()
                .len()
                .saturating_sub(self.current_frame_offset),
        )
    }

    #[inline]
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(self.spec.channels.count() as u16)
            .expect("a decoded stream has at least one channel")
    }

    #[inline]
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(self.spec.rate).expect("a decoded stream has a sample rate")
    }

    #[inline]
    fn total_duration(&self) -> Option<Duration> {
        self.total_duration.map(Duration::from)
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), source::SeekError> {
        let relative = self.seek_position(pos)?;
        let time = Time::from(relative);

        let channels = self.channels().get() as usize;
        let to_skip = if channels > 0 {
            self.current_frame_offset % channels
        } else {
            0
        };

        let seek_res = match self.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time,
                track_id: None,
            },
        ) {
            Ok(seek_res) => seek_res,
            // The seek crossed into a new physical stream while Symphonia was reading pages.
            // The reader and decoder no longer agree, so the source must not report success or
            // keep reading.
            Err(Error::ResetRequired) => {
                self.mark_broken();
                return Err(unsupported_seek());
            }
            Err(e) => return Err(source::SeekError::Other(Arc::new(e))),
        };

        // A seek is discontinuous with the last decoded packet. Stateful codecs keep overlap or
        // reservoir data from the old position, so Symphonia requires a reset before the
        // decoder sees packets from the new one.
        self.decoder.reset();

        let was_at_end = self.at_end;
        self.at_end = false;
        if let Err(err) = self.refine_position(seek_res) {
            self.at_end = was_at_end;
            return Err(err);
        }
        self.current_frame_offset += to_skip;

        Ok(())
    }
}

impl Iterator for SymphoniaDecoder {
    type Item = Sample;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.broken || self.at_end {
            return None;
        }
        let mut samples = self.buffer.samples();
        if self.current_frame_offset >= samples.len() {
            if self.decode_next_buffer() != FillOutcome::Filled {
                return None;
            }
            samples = self.buffer.samples();
        }

        let sample = *samples.get(self.current_frame_offset)?;
        let len = samples.len();
        self.current_frame_offset += 1;

        // Refill eagerly so `current_span_len` never reports `Some(0)` at a
        // packet boundary, which downstream consumers treat as end of stream.
        if self.current_frame_offset >= len {
            self.decode_next_buffer();
        }

        Some(sample)
    }
}

pub struct RuneDecoder<R: Read + Seek + Send + Sync + 'static> {
    inner: DecoderInner<R>,
}

enum DecoderInner<R: Read + Seek + Send + Sync + 'static> {
    Symphonia(SymphoniaDecoder),
    Rodio(Box<RodioDecoder<R>>),
}

impl<R: Read + Seek + Send + Sync + 'static> RuneDecoder<R> {
    pub fn new(reader: R, extension: Option<&str>) -> Result<Self> {
        Self::new_with_options(reader, extension, None, OggLayoutMode::LazyProbe)
    }

    /// Creates a decoder while preserving streaming reads when the container
    /// length is already known by the remote source. Remote/streamed sources
    /// default to `OggLayoutMode::AssumeChained` so startup never scans to EOF.
    pub fn new_with_length(
        reader: R,
        extension: Option<&str>,
        known_len: Option<u64>,
    ) -> Result<Self> {
        Self::new_with_options(reader, extension, known_len, OggLayoutMode::AssumeChained)
    }

    /// Creates a decoder with explicit known length and Ogg layout probing policy.
    pub fn new_with_options(
        reader: R,
        extension: Option<&str>,
        known_len: Option<u64>,
        ogg_layout_mode: OggLayoutMode,
    ) -> Result<Self> {
        let shared = Arc::new(Mutex::new(reader));
        let io_error = Arc::new(Mutex::new(None));
        let release_shared = Arc::new(AtomicBool::new(false));
        let media_source = SharedSourceMedia::new(
            shared.clone(),
            io_error.clone(),
            known_len,
            release_shared.clone(),
        );
        let mss = MediaSourceStream::new(Box::new(media_source), Default::default());
        let ogg_probe: Option<Box<dyn Fn() -> bool + Send + Sync>> = match ogg_layout_mode {
            OggLayoutMode::AssumeChained => None,
            OggLayoutMode::LazyProbe => {
                let probe_reader = shared.clone();
                Some(Box::new(move || {
                    let mut guard = probe_reader.lock().unwrap_or_else(PoisonError::into_inner);
                    detect_ogg_layout_reader(&mut *guard)
                }))
            }
        };

        match SymphoniaDecoder::new_with_ogg_layout(mss, extension, ogg_probe) {
            Ok(mut decoder) => {
                drop(shared);
                if decoder.ogg_layout_probe.is_none() {
                    release_shared.store(true, Ordering::Release);
                } else {
                    decoder.release_shared = Some(release_shared);
                }
                Ok(Self {
                    inner: DecoderInner::Symphonia(decoder),
                })
            }
            Err(e) => {
                log::debug!("SymphoniaDecoder failed: {e:?}, falling back to rodio::Decoder");
                if let Some(kind) = *io_error.lock().unwrap_or_else(PoisonError::into_inner) {
                    return Err(e.context(format!("audio source I/O failed: {kind}")));
                }
                // Reset seek position
                let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
                let _ = guard.seek(SeekFrom::Start(0));
                drop(guard);

                let unwrapped = Arc::try_unwrap(shared)
                    .map(|mutex| mutex.into_inner().unwrap_or_else(PoisonError::into_inner))
                    .map_err(|_| anyhow!("Failed to unwrap shared reader"))?;
                // The reader can seek. rodio's decoders no longer take that for granted, and
                // without it Symphonia cannot seek back or read a container whose index is at
                // the end.
                let decoder = DecoderBuilder::new()
                    .with_data(unwrapped)
                    .with_seekable(true)
                    .build()
                    .map_err(|err| anyhow!("All decoders failed: {err}"))?;
                Ok(Self {
                    inner: DecoderInner::Rodio(Box::new(decoder)),
                })
            }
        }
    }

    /// Records a decoder failure where the player's progress reporting can see it.
    pub(crate) fn set_failure_sink(&mut self, failure: Arc<Mutex<Option<UnavailableReason>>>) {
        if let DecoderInner::Symphonia(decoder) = &mut self.inner {
            decoder.failure = Some(failure);
        }
    }
}

impl<R: Read + Seek + Send + Sync + 'static> Iterator for RuneDecoder<R> {
    type Item = Sample;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.inner {
            DecoderInner::Symphonia(s) => s.next(),
            DecoderInner::Rodio(r) => r.next(),
        }
    }
}

impl<R: Read + Seek + Send + Sync + 'static> Source for RuneDecoder<R> {
    #[inline]
    fn current_span_len(&self) -> Option<usize> {
        match &self.inner {
            DecoderInner::Symphonia(s) => s.current_span_len(),
            DecoderInner::Rodio(r) => r.current_span_len(),
        }
    }

    #[inline]
    fn channels(&self) -> ChannelCount {
        match &self.inner {
            DecoderInner::Symphonia(s) => s.channels(),
            DecoderInner::Rodio(r) => r.channels(),
        }
    }

    #[inline]
    fn sample_rate(&self) -> SampleRate {
        match &self.inner {
            DecoderInner::Symphonia(s) => s.sample_rate(),
            DecoderInner::Rodio(r) => r.sample_rate(),
        }
    }

    #[inline]
    fn total_duration(&self) -> Option<Duration> {
        match &self.inner {
            DecoderInner::Symphonia(s) => s.total_duration(),
            DecoderInner::Rodio(r) => r.total_duration(),
        }
    }

    #[inline]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        match &mut self.inner {
            DecoderInner::Symphonia(s) => s.try_seek(pos),
            DecoderInner::Rodio(r) => r.try_seek(pos),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::UnavailableReason;
    use std::borrow::Cow;
    use std::fs::File;
    use std::io;
    use std::io::Cursor;
    use std::io::{BufReader, Error as IoError};
    use std::panic;
    use std::path::{Path, PathBuf};
    use symphonia::core::audio::{AudioBuffer, Channels, Signal};
    use symphonia::core::codecs::{CodecDescriptor, CodecParameters, FinalizeResult};
    use symphonia::core::formats::Packet;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/chained_ogg")
            .join(name)
    }

    /// Writes `parts` one after another into a temporary Ogg file, as a chained physical
    /// stream, and returns its path. `remove` deletes the folder again.
    fn chained_ogg(name: &str, parts: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rune_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chained.ogg");
        let mut bytes = Vec::new();
        for part in parts {
            bytes.extend_from_slice(&std::fs::read(fixture(part)).unwrap());
        }
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn remove(path: &Path) {
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    /// The frequency of `samples` at `rate`, from rising zero crossings.
    fn frequency(samples: &[f32], rate: u32) -> f64 {
        let crossings = samples
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count();
        crossings as f64 * f64::from(rate) / samples.len() as f64
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum DecoderCall {
        Decode,
        Reset,
    }

    /// A decoder that records the calls made to it, so a test can check that a seek resets it
    /// before the first post-seek decode.
    struct RecordingDecoder {
        calls: Arc<Mutex<Vec<DecoderCall>>>,
        params: CodecParameters,
        last: AudioBuffer<f32>,
    }

    impl Decoder for RecordingDecoder {
        fn try_new(_: &CodecParameters, _: &DecoderOptions) -> std::result::Result<Self, Error> {
            Err(Error::Unsupported(
                "the recording decoder is built directly",
            ))
        }

        fn supported_codecs() -> &'static [CodecDescriptor] {
            &[]
        }

        fn reset(&mut self) {
            self.calls.lock().unwrap().push(DecoderCall::Reset);
        }

        fn codec_params(&self) -> &CodecParameters {
            &self.params
        }

        fn decode(&mut self, _packet: &Packet) -> std::result::Result<AudioBufferRef<'_>, Error> {
            self.calls.lock().unwrap().push(DecoderCall::Decode);
            Ok(AudioBufferRef::F32(Cow::Borrowed(&self.last)))
        }

        fn finalize(&mut self) -> FinalizeResult {
            FinalizeResult { verify_ok: None }
        }

        fn last_decoded(&self) -> AudioBufferRef<'_> {
            AudioBufferRef::F32(Cow::Borrowed(&self.last))
        }
    }

    /// A decoder whose first post-reset decode is an empty priming buffer and whose later decodes
    /// fail, so a failed refill can be told apart from a real end of stream.
    struct EmptyThenErrorDecoder {
        params: CodecParameters,
        empty: AudioBuffer<f32>,
        decodes: usize,
    }

    impl Decoder for EmptyThenErrorDecoder {
        fn try_new(_: &CodecParameters, _: &DecoderOptions) -> std::result::Result<Self, Error> {
            Err(Error::Unsupported("the empty decoder is built directly"))
        }

        fn supported_codecs() -> &'static [CodecDescriptor] {
            &[]
        }

        fn reset(&mut self) {
            self.decodes = 0;
        }

        fn codec_params(&self) -> &CodecParameters {
            &self.params
        }

        fn decode(&mut self, _packet: &Packet) -> std::result::Result<AudioBufferRef<'_>, Error> {
            self.decodes += 1;
            if self.decodes == 1 {
                Ok(AudioBufferRef::F32(Cow::Borrowed(&self.empty)))
            } else {
                Err(Error::DecodeError("test decode failure"))
            }
        }

        fn finalize(&mut self) -> FinalizeResult {
            FinalizeResult { verify_ok: None }
        }

        fn last_decoded(&self) -> AudioBufferRef<'_> {
            AudioBufferRef::F32(Cow::Borrowed(&self.empty))
        }
    }

    /// Builds a `SymphoniaDecoder` over a real Ogg file, with a recording decoder in place of the
    /// codec so the test can see the calls a seek makes.
    fn recording_decoder(calls: Arc<Mutex<Vec<DecoderCall>>>) -> SymphoniaDecoder {
        let file = File::open(fixture("tone_440_44100.ogg")).expect("open ogg file");
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut decoder =
            SymphoniaDecoder::new(mss, Some("ogg")).expect("create symphonia decoder");

        let spec = SignalSpec::new(44_100, Channels::FRONT_LEFT);
        let mut last = AudioBuffer::<f32>::new(units::Duration::from(4u64), spec);
        last.render_reserved(Some(4));
        for (index, sample) in last.chan_mut(0).iter_mut().enumerate() {
            *sample = index as f32 / 4.0;
        }
        decoder.decoder = Box::new(RecordingDecoder {
            calls,
            params: CodecParameters::default(),
            last,
        });
        decoder
    }

    struct RevokedReader;
    impl Read for RevokedReader {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(IoError::new(
                ErrorKind::PermissionDenied,
                "audio access revoked",
            ))
        }
    }
    impl Seek for RevokedReader {
        fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
            Err(IoError::new(
                ErrorKind::PermissionDenied,
                "audio access revoked",
            ))
        }
    }

    #[test]
    fn revoked_reader_io_error_does_not_panic_during_decoder_fallback() {
        let result = panic::catch_unwind(|| RuneDecoder::new(RevokedReader, Some("ogg")));
        assert!(
            result.is_ok(),
            "revoked stream must not panic in decoder fallback"
        );
        assert!(result.unwrap().is_err(), "revoked stream must fail to load");
    }

    #[test]
    fn non_audio_file_is_classified_as_unreadable() {
        let error = RuneDecoder::new(Cursor::new(b"plain text, not audio"), Some("ogg"))
            .err()
            .expect("non-audio data must fail probing");
        assert_eq!(
            UnavailableReason::classify(&error),
            UnavailableReason::Unreadable
        );
    }

    #[test]
    fn test_decode_and_seek_opus() {
        let path = "/tmp/test_startup.opus";
        if !Path::new(path).exists() {
            return;
        }

        let file = File::open(path).expect("open opus file");
        let mut decoder = RuneDecoder::new(BufReader::new(file), Some("opus"))
            .expect("create rune decoder for opus");

        assert_eq!(decoder.channels().get(), 2);
        assert_eq!(decoder.sample_rate().get(), 48000);
        assert!(decoder.total_duration().is_some());

        // Read initial samples
        for _ in 0..10 {
            assert!(decoder.next().is_some());
        }

        // Read more samples
        let mut count = 10;
        for _ in 0..990 {
            if decoder.next().is_some() {
                count += 1;
            }
        }
        assert_eq!(count, 1000);

        // Test seek
        let seek_res = decoder.try_seek(Duration::from_secs(2));
        assert!(seek_res.is_ok(), "Opus seek failed: {:?}", seek_res.err());

        // Read after seek
        let mut count_after = 0;
        for _ in 0..1000 {
            if decoder.next().is_some() {
                count_after += 1;
            }
        }
        assert_eq!(count_after, 1000);
    }

    #[test]
    fn test_decode_and_seek_aac() {
        let path = "/tmp/test_startup.m4a";
        if !Path::new(path).exists() {
            return;
        }

        let file = File::open(path).expect("open m4a file");
        let mut decoder = RuneDecoder::new(BufReader::new(file), Some("m4a"))
            .expect("create rune decoder for aac");

        assert_eq!(decoder.channels().get(), 2);
        assert_eq!(decoder.sample_rate().get(), 44100);
        assert!(decoder.total_duration().is_some());

        // Read initial samples
        for _ in 0..10 {
            assert!(decoder.next().is_some());
        }

        // Read more samples
        let mut count = 10;
        for _ in 0..990 {
            if decoder.next().is_some() {
                count += 1;
            }
        }
        assert_eq!(count, 1000);

        // Test seek
        let seek_res = decoder.try_seek(Duration::from_secs(2));
        assert!(seek_res.is_ok(), "AAC seek failed: {:?}", seek_res.err());

        // Read after seek
        let mut count_after = 0;
        for _ in 0..1000 {
            if decoder.next().is_some() {
                count_after += 1;
            }
        }
        assert_eq!(count_after, 1000);
    }

    #[test]
    fn test_decoder_decodes_past_first_packet() {
        let path = "../assets/startup_0.ogg";
        if !Path::new(path).exists() {
            return;
        }

        let file = File::open(path).expect("open ogg file");
        let decoder = RuneDecoder::new(BufReader::new(file), Some("ogg"))
            .expect("create rune decoder for ogg");
        let expected = decoder.total_duration().expect("duration").as_secs_f64()
            * decoder.sample_rate().get() as f64
            * decoder.channels().get() as f64;

        let decoded = decoder.count() as f64;
        assert!(
            (decoded - expected).abs() / expected < 0.01,
            "decoded {decoded} samples, expected about {expected}"
        );
    }

    #[test]
    fn test_decode_vorbis() {
        let path = "../assets/startup_0.ogg";
        if !Path::new(path).exists() {
            return;
        }

        let file = File::open(path).expect("open ogg file");
        let mut decoder = RuneDecoder::new(BufReader::new(file), Some("ogg"))
            .expect("create rune decoder for ogg");

        assert_eq!(decoder.channels().get(), 2);
        assert_eq!(decoder.sample_rate().get(), 44100);
        assert!(decoder.next().is_some());
    }

    #[test]
    fn a_chained_ogg_plays_both_streams() {
        let path = chained_ogg(
            "chained_ogg_two_streams",
            &["tone_440_44100.ogg", "tone_660_44100.ogg"],
        );
        let file = File::open(&path).expect("open chained ogg");
        let mut source =
            RuneDecoder::new(BufReader::new(file), Some("ogg")).expect("create chained decoder");
        let samples: Vec<f32> = source.by_ref().collect();
        assert_eq!(source.next(), None, "the chained file must end at EOF");
        remove(&path);

        // The first stream is 2 s of 440 Hz and the second 2 s of 660 Hz. Vorbis trims a
        // few samples at the stream edges, so leave the boundary and the very end out of the
        // measured windows.
        assert!(
            samples.len() > 150_000,
            "decoded {} samples, so the second stream was not reached",
            samples.len()
        );
        let first = frequency(&samples[..20_000], 44_100);
        let second = frequency(&samples[samples.len() - 20_000..], 44_100);
        assert!((first - 440.0).abs() < 10.0, "first stream is {first} Hz");
        assert!(
            (second - 660.0).abs() < 10.0,
            "second stream is {second} Hz"
        );
    }

    #[test]
    fn a_single_stream_ogg_ends_at_eof() {
        let path = fixture("tone_440_44100.ogg");
        let file = File::open(&path).expect("open single-stream ogg");
        let mut source =
            RuneDecoder::new(BufReader::new(file), Some("ogg")).expect("create single decoder");
        let samples: Vec<f32> = source.by_ref().collect();
        assert_eq!(source.next(), None, "a single stream must end at EOF");

        assert!(
            (samples.len() as f64 - 88_200.0).abs() < 2_000.0,
            "decoded {} samples",
            samples.len()
        );
        let tone = frequency(&samples[..20_000], 44_100);
        assert!((tone - 440.0).abs() < 10.0, "stream is {tone} Hz");
    }

    #[test]
    fn a_chained_ogg_with_a_different_sample_rate_stops_at_the_reset() {
        let path = chained_ogg(
            "chained_ogg_rate_change",
            &["tone_440_44100.ogg", "tone_660_48000.ogg"],
        );
        let file = File::open(&path).expect("open rate-changing chained ogg");
        let failure = Arc::new(Mutex::new(None));
        let mut source =
            RuneDecoder::new(BufReader::new(file), Some("ogg")).expect("create chained decoder");
        source.set_failure_sink(failure.clone());
        let samples: Vec<f32> = source.by_ref().collect();
        assert_eq!(source.next(), None, "the unsupported file must end");
        remove(&path);

        // The second stream cannot continue this source's output rate. Playback stops after the
        // first stream instead of decoding the second one at the wrong rate, reports a decoder
        // failure, and does not claim a complete duration.
        assert!(
            (samples.len() as f64 - 88_200.0).abs() < 2_000.0,
            "decoded {} samples",
            samples.len()
        );
        let tone = frequency(&samples[..20_000], 44_100);
        assert!((tone - 440.0).abs() < 10.0, "stream is {tone} Hz");
        assert_eq!(
            *failure.lock().unwrap(),
            Some(UnavailableReason::Unreadable),
            "an unsupported chained stream must reach the player as a failure"
        );
        assert!(
            source.total_duration().is_none(),
            "an unsupported chain must not report the first stream's duration as complete"
        );
    }

    #[test]
    fn a_three_segment_ogg_with_a_repeated_serial_is_not_single_stream() {
        let path = chained_ogg(
            "chained_ogg_three_segments",
            &[
                "tone_440_44100.ogg",
                "tone_660_44100.ogg",
                "tone_440_44100.ogg",
            ],
        );
        let file = File::open(&path).expect("open three-segment chained ogg");
        let mut decoder =
            RuneDecoder::new(BufReader::new(file), None).expect("create chained decoder");

        let error = decoder
            .try_seek(Duration::from_secs(3))
            .expect_err("the middle stream is behind an unresolved physical-stream boundary");
        assert!(
            matches!(error, SeekError::NotSupported { .. }),
            "unexpected seek error: {error:?}"
        );

        let samples: Vec<f32> = decoder.by_ref().collect();
        remove(&path);
        assert!(
            samples.len() > 250_000,
            "decoded {} samples, so the third stream was not reached",
            samples.len()
        );
        let duration = decoder
            .total_duration()
            .expect("the three-stream chain has a duration");
        assert!(
            (duration.as_secs_f64() - 6.0).abs() < 0.1,
            "the three-stream chain reports {duration:?}, not 6 s"
        );
    }

    #[test]
    fn a_single_stream_ogg_clamps_an_end_bound_seek() {
        let path = fixture("tone_440_44100.ogg");
        let file = File::open(&path).expect("open single-stream ogg");
        let mut source =
            RuneDecoder::new(BufReader::new(file), Some("ogg")).expect("create single decoder");
        let duration = source.total_duration().expect("single stream duration");

        source
            .try_seek(duration)
            .expect("an ordinary single-stream Ogg clamps a seek at its end");
        source
            .try_seek(duration + Duration::from_secs(1))
            .expect("an ordinary single-stream Ogg clamps a seek past its end");
        source
            .try_seek(Duration::ZERO)
            .expect("the single stream can be seeked back to its start");

        let samples: Vec<f32> = source.by_ref().collect();
        assert!(
            (samples.len() as f64 - 88_200.0).abs() < 2_000.0,
            "decoded {} samples",
            samples.len()
        );

        source
            .try_seek(duration)
            .expect("the confirmed end still clamps after EOF");
    }

    #[test]
    fn a_chained_ogg_is_recognized_without_a_helpful_extension() {
        for extension in [None, Some("audio"), Some("ogv"), Some("mp3")] {
            let path = chained_ogg(
                "chained_ogg_container_detection",
                &["tone_440_44100.ogg", "tone_660_44100.ogg"],
            );
            let file = File::open(&path).expect("open chained ogg");
            let mut decoder =
                RuneDecoder::new(BufReader::new(file), extension).expect("create chained decoder");

            let error = decoder.try_seek(Duration::from_secs(3)).expect_err(
                "a cross-stream seek must be rejected regardless of the extension hint",
            );
            assert!(
                matches!(error, SeekError::NotSupported { .. }),
                "unexpected seek error for {extension:?}: {error:?}"
            );

            let samples: Vec<f32> = decoder.by_ref().collect();
            remove(&path);
            assert!(
                samples.len() > 150_000,
                "decoded {} samples for {extension:?}, so the second stream was not reached",
                samples.len()
            );
            let duration = decoder
                .total_duration()
                .expect("the detected Ogg chain has a duration");
            assert!(
                (duration.as_secs_f64() - 4.0).abs() < 0.05,
                "the chain opened as {extension:?} reports {duration:?}, not 4 s"
            );
        }
    }

    #[test]
    fn a_chained_ogg_reports_the_whole_duration() {
        let path = chained_ogg(
            "chained_ogg_duration",
            &["tone_440_44100.ogg", "tone_660_44100.ogg"],
        );
        let file = File::open(&path).expect("open chained ogg");
        let mut source =
            RuneDecoder::new(BufReader::new(file), Some("ogg")).expect("create chained decoder");
        let samples: Vec<f32> = source.by_ref().collect();
        remove(&path);

        assert!(
            samples.len() > 150_000,
            "decoded {} samples, so the second stream was not reached",
            samples.len()
        );
        let duration = source.total_duration().expect("the chain has a duration");
        assert!(
            (duration.as_secs_f64() - 4.0).abs() < 0.05,
            "the chained file reports {duration:?}, not 4 s"
        );
    }

    #[test]
    fn a_seek_into_a_later_physical_stream_is_a_controlled_error() {
        let path = chained_ogg(
            "chained_ogg_cross_stream_seek",
            &["tone_440_44100.ogg", "tone_660_44100.ogg"],
        );
        let file = File::open(&path).expect("open chained ogg");
        let mut decoder =
            RuneDecoder::new(BufReader::new(file), Some("ogg")).expect("create chained decoder");

        let error = decoder
            .try_seek(Duration::from_secs(3))
            .expect_err("a seek into the second physical stream cannot be satisfied yet");
        match error {
            SeekError::NotSupported { underlying_source } => assert_eq!(
                underlying_source, "an unresolved Ogg physical-stream boundary",
                "a chained boundary must not be reported as a different stream before it is parsed"
            ),
            other => panic!("unexpected seek error: {other:?}"),
        }

        let error = decoder
            .try_seek(Duration::from_secs(2))
            .expect_err("the boundary between the two physical streams must not report success");
        remove(&path);
        assert!(
            matches!(error, SeekError::NotSupported { .. }),
            "unexpected seek error: {error:?}"
        );
    }

    #[test]
    fn a_seek_back_across_a_switched_boundary_is_a_controlled_error() {
        let path = chained_ogg(
            "chained_ogg_back_seek",
            &["tone_440_44100.ogg", "tone_660_44100.ogg"],
        );
        let file = File::open(&path).expect("open chained ogg");
        let mut source =
            RuneDecoder::new(BufReader::new(file), Some("ogg")).expect("create chained decoder");
        let samples: Vec<f32> = source.by_ref().collect();
        assert!(
            samples.len() > 150_000,
            "decoded {} samples, so the second stream was not reached",
            samples.len()
        );

        let error = source
            .try_seek(Duration::from_secs(1))
            .expect_err("a seek back into the first physical stream must not report success");
        assert!(
            matches!(error, SeekError::NotSupported { .. }),
            "unexpected seek error: {error:?}"
        );

        source
            .try_seek(Duration::from_secs(3))
            .expect("a seek within the current physical stream is supported");
        let samples: Vec<f32> = source.by_ref().take(20_000).collect();
        remove(&path);
        let tone = frequency(&samples, 44_100);
        assert!((tone - 660.0).abs() < 10.0, "second stream is {tone} Hz");
    }

    #[test]
    fn a_seek_past_the_current_stream_switches_the_decoder() {
        let path = chained_ogg(
            "chained_ogg_refine_boundary",
            &["tone_440_44100.ogg", "tone_660_44100.ogg"],
        );
        let file = File::open(&path).expect("open chained ogg");
        let mut decoder =
            RuneDecoder::new(BufReader::new(file), Some("ogg")).expect("create chained decoder");
        let DecoderInner::Symphonia(s) = &mut decoder.inner else {
            panic!("the fixture must use the Symphonia decoder");
        };

        let track_id = s.track_id;
        s.refine_position(SeekedTo {
            track_id,
            actual_ts: 0,
            required_ts: u64::MAX,
        })
        .expect("a position past the first stream crosses into the second");

        let samples: Vec<f32> = s.by_ref().take(20_000).collect();
        remove(&path);
        let tone = frequency(&samples, 44_100);
        assert!((tone - 660.0).abs() < 10.0, "second stream is {tone} Hz");
    }

    #[test]
    fn a_seek_resets_the_decoder_before_decoding_at_the_new_position() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut decoder = recording_decoder(calls.clone());

        // Consume the packet decoded during construction, then decode one more packet so the
        // seek is discontinuous with a packet this decoder produced.
        let initial = decoder.buffer.len();
        for _ in 0..initial {
            assert!(decoder.next().is_some(), "the initial packet must decode");
        }
        calls.lock().unwrap().clear();

        decoder
            .try_seek(Duration::from_secs(1))
            .expect("seek within the tone");

        assert_eq!(
            *calls.lock().unwrap(),
            vec![DecoderCall::Reset, DecoderCall::Decode],
            "a discontinuous seek must reset the decoder before the first post-seek decode"
        );
    }

    #[test]
    fn a_failed_refill_after_a_priming_packet_is_not_the_end_of_stream() {
        let file = File::open(fixture("tone_440_44100.ogg")).expect("open ogg file");
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut decoder =
            SymphoniaDecoder::new(mss, Some("ogg")).expect("create symphonia decoder");
        while decoder.next().is_some() {}
        assert!(decoder.at_end, "the fixture must have reached EOF");

        let spec = SignalSpec::new(44_100, Channels::FRONT_LEFT);
        let empty = AudioBuffer::<f32>::new(units::Duration::from(4u64), spec);
        decoder.decoder = Box::new(EmptyThenErrorDecoder {
            params: CodecParameters::default(),
            empty,
            decodes: 0,
        });

        let error = decoder
            .try_seek(Duration::from_secs(1))
            .expect_err("a failed refill must not be reported as a successful seek");
        assert!(
            matches!(error, SeekError::NotSupported { .. }),
            "a failed refill must report a seek error: {error:?}"
        );
    }

    #[test]
    fn a_channel_swapped_offset_is_not_a_match() {
        let channels = 2usize;
        let expected_start = 100usize;
        let reference: Vec<f32> = (0..5_000)
            .map(|index| if index % channels == 0 { 100.0 } else { -100.0 })
            .collect();
        let actual: Vec<f32> = (0..4_096)
            .map(|index| if index % channels == 0 { -100.0 } else { 100.0 })
            .collect();

        let matched = panic::catch_unwind(|| {
            matching_offset(&actual, &reference, expected_start, 8, channels, "test")
        });
        assert!(
            matched.is_err(),
            "a channel-swapped offset must not be accepted"
        );
    }

    fn decode_all(path: &str) -> Vec<f32> {
        let file = File::open(path).expect("open ogg file");
        RuneDecoder::new(BufReader::new(file), Some("ogg"))
            .expect("create rune decoder for ogg")
            .collect()
    }

    /// Finds where `actual` resumes in `reference` near `expected_start`. A decoder reset makes
    /// the first decoded packet prime the codec's overlap, so the resumed position can be up to
    /// one packet later. The samples themselves must still match exactly.
    fn matching_offset(
        actual: &[f32],
        reference: &[f32],
        expected_start: usize,
        max_shift: usize,
        channels: usize,
        context: &str,
    ) -> usize {
        let window = 2_048 * channels;
        assert!(
            actual.len() >= window,
            "{context}: only {} samples after the seek",
            actual.len()
        );
        assert!(channels > 0, "{context}: channels must be positive");
        let low = expected_start.saturating_sub(max_shift);
        let high = (expected_start + max_shift).min(reference.len().saturating_sub(window));
        // A shifted interleaved window can only match at an odd offset by swapping channels.
        // Keep candidates on the expected channel phase.
        let alignment = expected_start % channels;
        let first = low + (alignment + channels - low % channels) % channels;
        let mut best = (f64::INFINITY, expected_start);
        for start in (first..=high).step_by(channels) {
            let difference: f64 = actual[..window]
                .iter()
                .zip(&reference[start..start + window])
                .map(|(actual, expected)| f64::from((actual - expected).abs()))
                .sum();
            if difference < best.0 {
                best = (difference, start);
            }
        }
        assert_eq!(
            best.0,
            0.0,
            "{context}: no exact match within {max_shift} samples of the requested position \
             (best offset {}, mean difference {})",
            best.1 as i64 - expected_start as i64,
            best.0 / window as f64
        );
        best.1
    }

    fn assert_seek_resumes(
        reference: &[f32],
        seek_to: Duration,
        target: usize,
        take: Option<usize>,
        context: &str,
    ) {
        let path = "../assets/startup_0.ogg";
        let channels = 2usize;
        let rate = 44_100usize;
        let file = File::open(path).expect("open ogg file");
        let mut decoder = RuneDecoder::new(BufReader::new(file), Some("ogg"))
            .expect("create rune decoder for ogg");
        assert_eq!(decoder.channels().get() as usize, channels);
        assert_eq!(decoder.sample_rate().get() as usize, rate);

        for _ in 0..rate * channels / 2 {
            assert!(
                decoder.next().is_some(),
                "the first half second must decode"
            );
        }

        decoder.try_seek(seek_to).expect("seek within the track");
        // Leave one maximum Vorbis block so the comparison starts after the packet that primes
        // the reset decoder.
        let settle = 8_192 * channels;
        let after: Vec<f32> = match take {
            Some(frames) => decoder.by_ref().take(settle + frames * channels).collect(),
            None => decoder.by_ref().collect(),
        };
        assert!(
            after.len() > settle,
            "the seek must leave samples to compare"
        );

        let resumed = matching_offset(
            &after[settle..],
            reference,
            target + settle,
            8_192 * channels,
            channels,
            context,
        );
        assert_eq!(
            &after[settle..],
            &reference[resumed..resumed + after.len() - settle],
            "{context} must match the same position decoded from the start"
        );
    }

    #[test]
    fn a_seek_resumes_with_correct_samples_and_channel_phase() {
        let reference = decode_all("../assets/startup_0.ogg");
        assert_seek_resumes(
            &reference,
            Duration::from_secs(5),
            5 * 44_100 * 2,
            Some(4_096),
            "samples after a seek",
        );
    }

    #[test]
    fn a_near_end_seek_resumes_with_correct_samples_and_channel_phase() {
        let reference = decode_all("../assets/startup_0.ogg");
        assert_seek_resumes(
            &reference,
            Duration::from_millis(8_500),
            8_500 * 44_100 / 1_000 * 2,
            None,
            "samples after a near-end seek",
        );
    }

    #[test]
    fn stereo_mid_frame_seek_preserves_channel_phase() {
        // Stereo PCM WAV where left is always +16000 and right is always -16000.
        let sample_rate = 1_000_u32;
        let channels = 2_u16;
        let frames = 2_000_usize;
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for _ in 0..frames {
            samples.push(16_000_i16);
            samples.push(-16_000_i16);
        }
        let sample_bytes = channels * 2;
        let data_len = (samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_len as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * u32::from(sample_bytes)).to_le_bytes());
        wav.extend_from_slice(&sample_bytes.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.extend(samples.iter().flat_map(|s| s.to_le_bytes()));

        let mut decoder =
            RuneDecoder::new(Cursor::new(wav), Some("wav")).expect("create stereo wav decoder");

        // Consume an odd number of samples so we are mid-frame (between L and R).
        let first = decoder.next().expect("left sample");
        assert!(first > 0.0, "expected positive left sample, got {first}");

        // Seek mid-frame: phase-preserving RuneDecoder should resume on the right channel next.
        decoder.try_seek(Duration::from_secs(1)).expect("seek");
        let after_seek_right = decoder.next().expect("right sample after mid-frame seek");
        let after_seek_left = decoder.next().expect("left sample after mid-frame seek");
        assert!(
            after_seek_right < 0.0 && after_seek_left > 0.0,
            "channel phase flipped after mid-frame seek: right={after_seek_right}, left={after_seek_left}"
        );
    }

    #[test]
    fn ogg_layout_is_probed_lazily_and_skipped_for_assume_chained() {
        let bytes = std::fs::read(fixture("tone_440_44100.ogg")).expect("read ogg fixture");
        let known_len = bytes.len() as u64;

        // LazyProbe must not scan at open time; single_ogg remains None until an end-bound seek.
        let mut lazy = RuneDecoder::new_with_options(
            Cursor::new(bytes.clone()),
            Some("ogg"),
            Some(known_len),
            OggLayoutMode::LazyProbe,
        )
        .expect("open lazy ogg");
        {
            let DecoderInner::Symphonia(s) = &lazy.inner else {
                panic!("expected Symphonia decoder");
            };
            assert_eq!(
                s.single_ogg, None,
                "LazyProbe must not eagerly scan Ogg layout during open"
            );
            assert!(s.ogg_layout_probe.is_some());
        }

        let duration = lazy.total_duration().expect("single stream duration");
        lazy.try_seek(duration)
            .expect("lazy probe should detect single-stream Ogg and clamp end-bound seek");
        {
            let DecoderInner::Symphonia(s) = &lazy.inner else {
                panic!("expected Symphonia decoder");
            };
            assert_eq!(s.single_ogg, Some(true));
            assert!(
                s.ogg_layout_probe.is_none(),
                "probe closure should be dropped once cached"
            );
        }

        // AssumeChained (used for remote/streamed sources) never scans and rejects end-bound
        // seeks before EOF.
        let mut streamed =
            RuneDecoder::new_with_length(Cursor::new(bytes), Some("ogg"), Some(known_len))
                .expect("open streamed ogg");
        let err = streamed
            .try_seek(duration)
            .expect_err("AssumeChained must not scan remote streams on end-bound seek before EOF");
        assert!(matches!(err, SeekError::NotSupported { .. }));
    }

    #[test]
    fn shared_source_media_unwraps_to_owned_when_released() {
        let data = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
        let shared = Arc::new(Mutex::new(Cursor::new(data)));
        let io_error = Arc::new(Mutex::new(None));
        let release_shared = Arc::new(AtomicBool::new(false));
        let mut media =
            SharedSourceMedia::new(shared.clone(), io_error, Some(8), release_shared.clone());
        assert!(matches!(media.inner, MediaSourceInner::Shared(_)));

        let mut buf = [0u8; 2];
        assert_eq!(media.read(&mut buf).unwrap(), 2);
        assert_eq!(buf, [1, 2]);
        assert!(matches!(media.inner, MediaSourceInner::Shared(_)));

        drop(shared);
        release_shared.store(true, Ordering::Release);
        assert_eq!(media.read(&mut buf).unwrap(), 2);
        assert_eq!(buf, [3, 4]);
        assert!(
            matches!(media.inner, MediaSourceInner::Owned(_)),
            "media source should transition to direct unguarded ownership once released"
        );
    }

    #[test]
    fn symphonia_decoder_short_circuits_at_eof_and_resumes_after_seek() {
        let file = File::open(fixture("tone_440_44100.ogg")).expect("open ogg file");
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut decoder =
            SymphoniaDecoder::new(mss, Some("ogg")).expect("create symphonia decoder");

        while decoder.next().is_some() {}
        assert!(decoder.at_end);
        // Repeated next() calls at EOF short-circuit immediately.
        assert_eq!(decoder.next(), None);
        assert_eq!(decoder.next(), None);

        // Seeking back clears at_end and resumes yielding samples.
        decoder
            .try_seek(Duration::from_millis(100))
            .expect("seek after EOF");
        assert!(!decoder.at_end);
        assert!(decoder.next().is_some());
    }
}
