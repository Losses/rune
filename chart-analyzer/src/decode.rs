//! Decoding a file the player can play into the analysis's input: the file as mono `f32` at
//! 22050 Hz, handed on as it is decoded and resampled (see `decode_with`), so that no more than
//! a packet and the resampler's buffers is held. The file is opened and probed the way `analysis`'s metadata reader does and
//! decoded with the player's codecs (`fsio_media_source::get_codecs`: all of Symphonia's, with
//! FDK-AAC and libopus for AAC and Opus). Analysis rejects files with non-finite or
//! excessively large decoded samples.
//!
//! Resampling is a windowed-sinc interpolator (rubato's `SincFixedIn`: 256 taps, Blackman-Harris
//! window, cubic interpolation between 256 oversampled filters), the cutoff as high as the
//! window allows without a ripple in the pass band.

use std::fmt;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use rubato::{
    Resampler as _, SincFixedIn, SincInterpolationParameters, SincInterpolationType,
    WindowFunction, calculate_cutoff,
};
use symphonia::core::{
    audio::{AudioBuffer, AudioBufferRef, Signal},
    codecs::{CODEC_TYPE_NULL, DecoderOptions},
    conv::IntoSample,
    errors::Error,
    formats::FormatOptions,
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    probe::Hint,
    sample::Sample,
};

use ::fsio::{FsIo, OpenMode};
use ::fsio_media_source::FsioMediaSource;

use crate::front::SR;
use std::error;
use symphonia::default as symphonia_default;

/// How many packets in a row may fail to decode before the file is given up on. One bad frame
/// in the middle of a file is skipped, as the player does.
const MAX_CONSECUTIVE_DECODE_ERRORS: usize = 16;
/// The resampler's filter length (taps) and the number of oversampled filters. Fixed by the
/// `compat_v1` contract; the sinc resampler settings of the rubato 0.16 example.
const SINC_LEN: usize = 256;
const OVERSAMPLING: usize = 256;
/// Frames the resampler takes at a time.
const CHUNK: usize = 4096;
/// The lowest sample rate taken. A lower one is no music, and resampling it up to the analysis
/// rate would make a huge number of samples from a few frames.
const MIN_SAMPLE_RATE: u32 = 1000;
/// Audio is nominally at unit amplitude. This ceiling allows overshoot while leaving ample
/// headroom for resampling and the front end's `f32` spectral power sums.
const MAX_SAMPLE_MAGNITUDE: f32 = 1.0e12;

/// What `decode_with` fails with when its `cancel` flag was set: not a fault of the file, so
/// that a caller can tell it by `error.downcast_ref::<Cancelled>()` and not log it as one.
#[derive(Debug)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("cancelled")
    }
}

impl error::Error for Cancelled {}

/// `decode`: the whole file at `path` as mono `f32` at 22050 Hz (the channels' mean), in one
/// vector. `decode_with` does the same without holding the song.
pub fn decode(fsio: &FsIo, path: &Path) -> Result<Vec<f32>> {
    let mut samples = Vec::new();
    decode_with(fsio, path, &AtomicBool::new(false), &mut |chunk| {
        samples.extend_from_slice(chunk)
    })?;
    Ok(samples)
}

/// The file at `path` as mono `f32` at 22050 Hz (the channels' mean), handed to `sink` in
/// pieces as it is decoded and resampled: only a packet and the resampler's buffers are held.
/// Once `cancel` is set (by another thread), it stops at the next packet with [`Cancelled`].
pub fn decode_with(
    fsio: &FsIo,
    path: &Path,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(&[f32]),
) -> Result<()> {
    decode_with_raw_and_resampled(fsio, path, cancel, &mut |_, _| {}, sink)
}

/// Like [`decode_with`], also invoking `raw_sink(source_sample_rate, mono_samples)` with each
/// decoded mono PCM chunk at the file's native sample rate before resampling to 22050 Hz.
pub fn decode_with_raw_and_resampled(
    fsio: &FsIo,
    path: &Path,
    cancel: &AtomicBool,
    raw_sink: &mut dyn FnMut(u32, &[f32]),
    sink: &mut dyn FnMut(&[f32]),
) -> Result<()> {
    let src = fsio
        .open(path, OpenMode::Read)
        .with_context(|| format!("failed to open {}", path.display()))?;
    decode_source_with_raw_and_resampled(
        Box::new(FsioMediaSource::new(src)),
        path.extension().and_then(|e| e.to_str()),
        cancel,
        raw_sink,
        sink,
    )
}

/// Like [`decode_with_raw_and_resampled`], decoding directly from an in-memory buffer so callers
/// that already read and hashed the file do not reopen or re-read it from disk.
pub fn decode_bytes_with_raw_and_resampled(
    bytes: Vec<u8>,
    extension: Option<&str>,
    cancel: &AtomicBool,
    raw_sink: &mut dyn FnMut(u32, &[f32]),
    sink: &mut dyn FnMut(&[f32]),
) -> Result<()> {
    let len = bytes.len() as u64;
    let source =
        fsio_media_source::ReadSeekSource::with_len(std::io::Cursor::new(bytes), Some(len));
    decode_source_with_raw_and_resampled(Box::new(source), extension, cancel, raw_sink, sink)
}

/// [`decode_with`] of audio that is no file at a path, such as the whole of a streamed track:
/// `source` read from its start, `extension` the file name extension its format goes by (a hint
/// for the probe, which also reads the content).
pub fn decode_source_with(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(&[f32]),
) -> Result<()> {
    decode_source_with_raw_and_resampled(source, extension, cancel, &mut |_, _| {}, sink)
}

/// Like [`decode_source_with`], also forwarding native-rate decoded mono PCM chunks to `raw_sink`.
pub fn decode_source_with_raw_and_resampled(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    cancel: &AtomicBool,
    raw_sink: &mut dyn FnMut(u32, &[f32]),
    sink: &mut dyn FnMut(&[f32]),
) -> Result<()> {
    #[cfg(feature = "count-construction")]
    crate::construction::decode();
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(ext);
    }
    let format_opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let mut format = symphonia_default::get_probe()
        .format(&hint, mss, &format_opts, &MetadataOptions::default())
        .map_err(|e| anyhow!("unsupported format: {e}"))?
        .format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow!("no supported audio track"))?;
    let (mut track_id, mut params) = (track.id, track.codec_params.clone());
    let mut decoder = fsio_media_source::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| anyhow!("no decoder for the codec: {e}"))?;

    if params.sample_rate.unwrap_or(1) == 0 {
        bail!("the file has no sample rate");
    }
    let mut resampler: Option<Resampler> = None;
    let mut source_rate: Option<u32> = None;
    let (mut errors, mut mono) = (0, Vec::with_capacity(4096));
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let packet = match format.next_packet() {
            Ok(p) => p,
            // The end of the stream is an end-of-file error.
            Err(Error::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => break,
            // A chained Ogg file starts a new physical stream here. Symphonia has already
            // replaced the track list; select the new audio track and continue with it.
            Err(Error::ResetRequired) => {
                let Some(track) = format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
                else {
                    bail!("the next stream has no supported audio track");
                };
                let next_params = track.codec_params.clone();
                track_id = track.id;
                decoder = fsio_media_source::get_codecs()
                    .make(&next_params, &DecoderOptions::default())
                    .map_err(|e| anyhow!("no decoder for the codec: {e}"))?;
                params = next_params;
                errors = 0;
                continue;
            }
            Err(e) => bail!("failed to read the file: {e}"),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(Error::DecodeError(e)) => {
                errors += 1;
                #[cfg(test)]
                crate::probe::seen(
                    "MAX_CONSECUTIVE_DECODE_ERRORS",
                    errors > MAX_CONSECUTIVE_DECODE_ERRORS,
                );
                if errors > MAX_CONSECUTIVE_DECODE_ERRORS {
                    bail!("too many undecodable packets: {e}");
                }
                continue;
            }
            Err(e) => bail!("failed to decode the file: {e}"),
        };
        errors = 0;
        let spec = *decoded.spec();
        // The resampler is built for the first stream's rate. A later stream at another rate
        // would be resampled as if it had the first rate, so it is an unsupported transition
        // instead of a silently wrong chart.
        if let Some(rate) = source_rate
            && spec.rate != rate
        {
            bail!(
                "the sample rate changes from {rate} Hz to {} Hz, which is not supported",
                spec.rate
            );
        }
        match decoded {
            AudioBufferRef::U8(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
            AudioBufferRef::U16(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
            AudioBufferRef::U24(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
            AudioBufferRef::U32(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
            AudioBufferRef::S8(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
            AudioBufferRef::S16(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
            AudioBufferRef::S24(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
            AudioBufferRef::S32(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
            AudioBufferRef::F32(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
            AudioBufferRef::F64(buf) => mix_planar_into(buf.as_ref(), &mut mono)?,
        }
        raw_sink(spec.rate, &mono);
        // The rate is the first packet's.
        let r = match &mut resampler {
            Some(r) => r,
            slot => {
                source_rate = Some(spec.rate);
                slot.insert(Resampler::new(spec.rate, SR as u32)?)
            }
        };
        r.push(&mono, sink)?;
    }
    if let Some(r) = resampler {
        r.finish(sink)?;
    } else if params.sample_rate.is_none() {
        bail!("the file has no sample rate");
    }
    Ok(())
}

/// `samples` at `from` Hz as `to` Hz, all of them: the length is `samples.len() * to / from`
/// rounded, and what comes out lines up with what went in (rubato's sinc resampler has no
/// delay to remove, which the impulse test checks). A source rate below 1000 Hz, including
/// 0, is an error.
pub fn resample(samples: Vec<f32>, from: u32, to: u32) -> Result<Vec<f32>> {
    // The rates are checked before the output is sized by them.
    let mut resampler = Resampler::new(from, to)?;
    let mut out = Vec::with_capacity(samples.len() * to as usize / from as usize + CHUNK);
    resampler.push(&samples, &mut |chunk| out.extend_from_slice(chunk))?;
    resampler.finish(&mut |chunk| out.extend_from_slice(chunk))?;
    Ok(out)
}

/// Convert planar samples directly into mono `f32`, validating each raw channel sample against
/// `MAX_SAMPLE_MAGNITUDE` before averaging and preserving the `-0.0` accumulator order of
/// `Iterator::sum::<f32>()`.
fn mix_planar_into<T>(buf: &AudioBuffer<T>, mono: &mut Vec<f32>) -> Result<()>
where
    T: Sample + IntoSample<f32>,
{
    let frames = buf.frames();
    let channels = buf.spec().channels.count();
    mono.clear();
    mono.reserve(frames);
    #[cfg(test)]
    let mut peak = 0.0f64;
    #[cfg(test)]
    let mut out_of_range = false;

    match channels {
        1 => {
            for &raw in &buf.chan(0)[..frames] {
                let s: f32 = raw.into_sample();
                #[cfg(test)]
                {
                    peak = peak.max(f64::from(s.abs()));
                }
                if !(-MAX_SAMPLE_MAGNITUDE..=MAX_SAMPLE_MAGNITUDE).contains(&s) {
                    #[cfg(test)]
                    {
                        out_of_range = true;
                        continue;
                    }
                    #[cfg(not(test))]
                    bail!("audio contains an invalid sample amplitude");
                }
                mono.push(-0.0 + s);
            }
        }
        2 => {
            let c0 = &buf.chan(0)[..frames];
            let c1 = &buf.chan(1)[..frames];
            for (&raw0, &raw1) in c0.iter().zip(c1.iter()) {
                let s0: f32 = raw0.into_sample();
                let s1: f32 = raw1.into_sample();
                #[cfg(test)]
                {
                    peak = peak.max(f64::from(s0.abs())).max(f64::from(s1.abs()));
                }
                if !(-MAX_SAMPLE_MAGNITUDE..=MAX_SAMPLE_MAGNITUDE).contains(&s0)
                    || !(-MAX_SAMPLE_MAGNITUDE..=MAX_SAMPLE_MAGNITUDE).contains(&s1)
                {
                    #[cfg(test)]
                    {
                        out_of_range = true;
                        continue;
                    }
                    #[cfg(not(test))]
                    bail!("audio contains an invalid sample amplitude");
                }
                mono.push(((-0.0 + s0) + s1) / 2.0);
            }
        }
        _ => {
            let denom = channels.max(1) as f32;
            for i in 0..frames {
                let mut sum = -0.0f32;
                #[cfg(test)]
                let mut frame_invalid = false;
                for ch in 0..channels {
                    let s: f32 = buf.chan(ch)[i].into_sample();
                    #[cfg(test)]
                    {
                        peak = peak.max(f64::from(s.abs()));
                    }
                    if !(-MAX_SAMPLE_MAGNITUDE..=MAX_SAMPLE_MAGNITUDE).contains(&s) {
                        #[cfg(test)]
                        {
                            out_of_range = true;
                            frame_invalid = true;
                            continue;
                        }
                        #[cfg(not(test))]
                        bail!("audio contains an invalid sample amplitude");
                    }
                    sum += s;
                }
                #[cfg(test)]
                if !frame_invalid {
                    mono.push(sum / denom);
                }
                #[cfg(not(test))]
                mono.push(sum / denom);
            }
        }
    }

    #[cfg(test)]
    {
        crate::probe::peak("MAX_SAMPLE_MAGNITUDE", peak);
        crate::probe::seen("MAX_SAMPLE_MAGNITUDE", out_of_range);
        if out_of_range {
            bail!("audio contains an invalid sample amplitude");
        }
    }
    Ok(())
}

/// Drop consumed prefix only when the buffer is drained or the cursor reaches half capacity,
/// avoiding per-chunk memmoves.
fn compact_buffer(buf: &mut Vec<f32>, offset: &mut usize) {
    if *offset == buf.len() {
        buf.clear();
        *offset = 0;
    } else if *offset > 0 && *offset * 2 >= buf.capacity() {
        buf.drain(..*offset);
        *offset = 0;
    }
}

/// A sinc resampler fed as the samples come. What it has made is held back by `HELD` samples,
/// which are the only ones the song's end may cut off (the output is exactly
/// `round(input * to / from)` long).
struct Resampler {
    /// `None` when the rates are the same and the samples pass through.
    sinc: Option<SincFixedIn<f32>>,
    ratio: f64,
    /// Input not yet resampled; unread slice starts at `pending_offset`.
    pending: Vec<f32>,
    pending_offset: usize,
    out: Vec<Vec<f32>>,
    /// Output made but not handed on yet; unread slice starts at `held_offset`.
    held: Vec<f32>,
    held_offset: usize,
    /// How many samples came in, and how many were handed on.
    taken: usize,
    given: usize,
    /// How much output is held back until more has come (`HELD` in production).
    #[cfg(test)]
    hold: usize,
}

/// How much output is held back until more has come, so that the end can be trimmed.
const HELD: usize = 2 * CHUNK;

/// Hands on all but the last `keep` unread samples of `held`, counting them in `given`.
fn release(
    held: &mut Vec<f32>,
    held_offset: &mut usize,
    given: &mut usize,
    keep: usize,
    sink: &mut dyn FnMut(&[f32]),
) {
    let avail = held.len() - *held_offset;
    let n = avail.saturating_sub(keep);
    if n > 0 {
        let start = *held_offset;
        sink(&held[start..start + n]);
        *given += n;
        *held_offset = start + n;
        compact_buffer(held, held_offset);
    }
}

// The sizes a test build gives the next `Resampler::new` (`CHUNK` and `HELD` in production). Only
// a test build has it: the production `new` reads the two constants.
#[cfg(test)]
thread_local! {
    static SIZES: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((CHUNK, HELD)) };
}

impl Resampler {
    /// A resampler that takes `chunk` input frames at a time and holds back `hold` output
    /// samples. `HELD` changes buffering only (`held_alone_changes_no_sample_bit_for_bit`);
    /// `CHUNK` does not, for a rate that is not a whole ratio.
    #[cfg(test)]
    fn with_sizes(from: u32, to: u32, chunk: usize, hold: usize) -> Result<Resampler> {
        let before = SIZES.replace((chunk, hold));
        let made = Resampler::new(from, to);
        SIZES.set(before);
        made
    }

    fn new(from: u32, to: u32) -> Result<Resampler> {
        #[cfg(test)]
        let (chunk, hold) = SIZES.get();
        #[cfg(not(test))]
        let chunk = CHUNK;
        #[cfg(test)]
        crate::probe::seen("MIN_SAMPLE_RATE", from < MIN_SAMPLE_RATE);
        if from < MIN_SAMPLE_RATE {
            bail!("the sample rate of {from} Hz is too low");
        }
        let ratio = f64::from(to) / f64::from(from);
        let sinc = if from == to {
            None
        } else {
            let window = WindowFunction::BlackmanHarris2;
            let parameters = SincInterpolationParameters {
                sinc_len: SINC_LEN,
                f_cutoff: calculate_cutoff(SINC_LEN, window),
                oversampling_factor: OVERSAMPLING,
                interpolation: SincInterpolationType::Cubic,
                window,
            };
            Some(
                SincFixedIn::<f32>::new(ratio, 1.0, parameters, chunk, 1)
                    .map_err(|e| anyhow!("cannot resample {from} Hz to {to} Hz: {e}"))?,
            )
        };
        let out = sinc
            .as_ref()
            .map_or_else(Vec::new, |s| s.output_buffer_allocate(true));
        Ok(Resampler {
            sinc,
            ratio,
            pending: Vec::new(),
            pending_offset: 0,
            out,
            held: Vec::new(),
            held_offset: 0,
            taken: 0,
            given: 0,
            #[cfg(test)]
            hold,
        })
    }

    fn push(&mut self, x: &[f32], sink: &mut dyn FnMut(&[f32])) -> Result<()> {
        self.taken += x.len();
        #[cfg(test)]
        let hold = self.hold;
        #[cfg(not(test))]
        let hold = HELD;
        let Some(sinc) = &mut self.sinc else {
            sink(x);
            self.given += x.len();
            return Ok(());
        };
        self.pending.extend_from_slice(x);
        while self.pending.len() - self.pending_offset >= sinc.input_frames_next() {
            let n = sinc.input_frames_next();
            let start = self.pending_offset;
            let (used, written) = sinc
                .process_into_buffer(&[&self.pending[start..start + n]], &mut self.out, None)
                .map_err(|e| anyhow!("resampling failed: {e}"))?;
            self.held.extend_from_slice(&self.out[0][..written]);
            self.pending_offset = start + used;
            release(
                &mut self.held,
                &mut self.held_offset,
                &mut self.given,
                hold,
                sink,
            );
        }
        compact_buffer(&mut self.pending, &mut self.pending_offset);
        Ok(())
    }

    /// The end of the input: the rest of it, then silence until the filter has said everything
    /// it has, and all that is held.
    fn finish(mut self, sink: &mut dyn FnMut(&[f32])) -> Result<()> {
        if let Some(sinc) = &mut self.sinc {
            let wanted = (self.taken as f64 * self.ratio).round() as usize;
            let pending_rest = &self.pending[self.pending_offset..];
            let mut rest = (!pending_rest.is_empty()).then_some(pending_rest);
            while self.given + (self.held.len() - self.held_offset) < wanted {
                let input = rest.take().map(|r| [r]);
                let (_, written) = sinc
                    .process_partial_into_buffer(
                        input.as_ref().map(|i| i.as_slice()),
                        &mut self.out,
                        None,
                    )
                    .map_err(|e| anyhow!("resampling failed: {e}"))?;
                self.held.extend_from_slice(&self.out[0][..written]);
            }
            let keep = wanted.saturating_sub(self.given);
            self.held.truncate(self.held_offset + keep);
        }
        release(
            &mut self.held,
            &mut self.held_offset,
            &mut self.given,
            0,
            sink,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::io;
    use std::process as std_process;

    use super::*;
    use std::f64::consts::{FRAC_1_SQRT_2, PI};

    fn sine(hz: f64, rate: u32, seconds: f64) -> Vec<f32> {
        (0..(rate as f64 * seconds) as usize)
            .map(|i| (2.0 * PI * hz * i as f64 / f64::from(rate)).sin() as f32)
            .collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn resampling_keeps_length_and_passband() {
        let out = resample(sine(1000.0, 44100, 3.0), 44100, 22050).unwrap();
        assert_eq!(out.len(), 66150);
        // A 1 kHz sine keeps its level (rms 1/sqrt 2) away from the edges.
        assert!((rms(&out[2000..64000]) - FRAC_1_SQRT_2).abs() < 0.005);
        // And is in phase with the sine, sampled half an output sample later (see below).
        let want = sine(1000.0, 44100, 3.0);
        let want: Vec<f32> = want.iter().skip(1).step_by(2).copied().collect();
        let err = out[2000..64000]
            .iter()
            .zip(&want[2000..64000])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(err < 0.01, "{err}");
    }

    #[test]
    fn resampling_removes_what_the_new_rate_cannot_hold() {
        // 15 kHz is above 22050 Hz's Nyquist frequency: it must not alias down to 7 kHz.
        let out = resample(sine(15000.0, 44100, 2.0), 44100, 22050).unwrap();
        assert!(rms(&out[2000..40000]) < 0.01);
    }

    #[test]
    fn resampling_adds_no_delay() {
        // An impulse at 10000 of 44100 Hz is at 5000 of 22050 Hz; the peak straddles 4999 and 5000
        // (the output grid sits half an output sample off the input's).
        let mut x = vec![0.0f32; 40000];
        x[10000] = 1.0;
        let out = resample(x, 44100, 22050).unwrap();
        let peak = (0..out.len())
            .max_by(|&a, &b| out[a].total_cmp(&out[b]))
            .unwrap();
        assert!((4999..=5000).contains(&peak), "{peak}");
    }

    fn tone_for_test(rate: u32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                (0.6 * (2.0 * PI * 440.0 * t).sin() + 0.3 * (2.0 * PI * 3333.0 * t).sin()) as f32
            })
            .collect()
    }

    /// The resampler's whole output for `x` fed in slices of `slice` samples, with the given sizes.
    fn resampled(
        x: &[f32],
        from: u32,
        to: u32,
        chunk: usize,
        hold: usize,
        slice: usize,
    ) -> Vec<u32> {
        let mut r = Resampler::with_sizes(from, to, chunk, hold).unwrap();
        let mut out: Vec<f32> = vec![];
        for part in x.chunks(slice.max(1)) {
            r.push(part, &mut |c| out.extend_from_slice(c)).unwrap();
        }
        r.finish(&mut |c| out.extend_from_slice(c)).unwrap();
        out.iter().map(|v| v.to_bits()).collect()
    }

    /// `HELD` only has to hold back as much as the end of the song can cut off (it is `finish`
    /// that trims the total to `round(taken * ratio)`): the PCM that comes out, sample by sample
    /// and bit for bit, is the same for a bigger one, up to all of the output. The row still is
    /// `C (contract: compat_v1)`, because `CHUNK` (below) is not structural and both feed the
    /// scan's `pcm_22k`.
    #[test]
    fn held_alone_changes_no_sample_bit_for_bit() {
        for (from, to) in [
            (44_100u32, 22_050u32),
            (48_000, 22_050),
            (22_050, 22_050),
            (1_000, 22_050),
        ] {
            for len in [0usize, 1, 4097, 9_000] {
                let x = tone_for_test(from, len);
                let want = resampled(&x, from, to, CHUNK, HELD, x.len().max(1));
                for hold in [3 * CHUNK, usize::MAX] {
                    for slice in [513usize, 1_000_000] {
                        assert_eq!(
                            resampled(&x, from, to, CHUNK, hold, slice),
                            want,
                            "{from} -> {to} Hz, {len} samples: HELD {hold}, packets of {slice}"
                        );
                    }
                }
            }
        }
    }

    /// `CHUNK` is not structural: for a rate that is not a whole ratio the resampler's output
    /// positions come from a running sum that restarts every chunk, so another chunk size moves
    /// some samples by their last bits (an input of 4095 samples at 48 kHz, with a chunk of 1024
    /// frames, is the first case that differs). `CHUNK` therefore stays part of the `compat_v1`
    /// contract: `decode` feeds the scan's `pcm_22k` and the Semantic Tone model.
    #[test]
    fn chunk_is_not_structural_it_moves_the_bits_of_a_rate_that_is_not_a_whole_ratio() {
        let x = tone_for_test(48_000, 4095);
        let production = resampled(&x, 48_000, 22_050, CHUNK, HELD, x.len());
        let other = resampled(&x, 48_000, 22_050, 1024, HELD, x.len());
        assert_eq!(production.len(), other.len());
        assert_ne!(production, other, "CHUNK 1024 gave the same bits");
        // The differences are the last bits of a few samples, not a different signal.
        let worst = production
            .iter()
            .zip(&other)
            .map(|(a, b)| (f32::from_bits(*a) - f32::from_bits(*b)).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-4, "{worst}");
    }

    #[test]
    fn a_tiny_sample_rate_is_refused() {
        assert!(resample(vec![0.0; 100], 1, 22050).is_err());
        assert!(resample(vec![0.0; 100], 999, 22050).is_err());
        assert!(resample(vec![0.0; 100], 1000, 22050).is_ok());
    }

    #[test]
    fn a_zero_sample_rate_is_refused() {
        assert!(resample(Vec::new(), 0, 22050).is_err());
        assert!(resample(vec![0.0; 100], 0, 22050).is_err());
    }

    #[test]
    fn same_rate_is_untouched() {
        let x = sine(440.0, 22050, 0.1);
        assert_eq!(resample(x.clone(), 22050, 22050).unwrap(), x);
    }

    /// A 16-bit mono WAV of `samples` at `rate`.
    fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
        let data = samples.len() as u32 * 2;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(36 + data).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 0, 1, 0]);
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 2).to_le_bytes());
        bytes.extend_from_slice(&[2, 0, 16, 0]);
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&((sample * 20000.0) as i16).to_le_bytes());
        }
        bytes
    }

    #[test]
    fn audio_that_is_no_file_decodes_as_its_file_does() {
        let bytes = wav(&sine(440.0, 44100, 1.0), 44100);
        let dir = env::temp_dir().join(format!("chart_analyzer_source_{}", std_process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sine.wav");
        fs::write(&path, &bytes).unwrap();
        let from_file = decode(&FsIo::new(), &path).unwrap();
        fs::remove_dir_all(&dir).ok();

        let mut from_source = Vec::new();
        decode_source_with(
            Box::new(io::Cursor::new(bytes.clone())),
            Some("wav"),
            &AtomicBool::new(false),
            &mut |chunk| from_source.extend_from_slice(chunk),
        )
        .unwrap();
        assert_eq!(from_source, from_file);
        // Without the hint, the probe goes by the content.
        let mut unhinted = Vec::new();
        decode_source_with(
            Box::new(io::Cursor::new(bytes)),
            None,
            &AtomicBool::new(false),
            &mut |chunk| unhinted.extend_from_slice(chunk),
        )
        .unwrap();
        assert_eq!(unhinted, from_file);
    }

    #[test]
    fn a_cancelled_source_stops() {
        let bytes = wav(&sine(440.0, 44100, 1.0), 44100);
        let error = decode_source_with(
            Box::new(io::Cursor::new(bytes)),
            Some("wav"),
            &AtomicBool::new(true),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(error.downcast_ref::<Cancelled>().is_some(), "{error:#}");
    }

    #[test]
    fn a_file_that_is_not_audio_is_an_error() {
        let dir = env::temp_dir().join(format!("chart_analyzer_test_{}", std_process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("noise.flac");
        fs::write(&path, b"this is not a flac file at all, just text").unwrap();
        assert!(decode(&FsIo::new(), &path).is_err());
        assert!(decode(&FsIo::new(), &dir.join("missing.flac")).is_err());
        fs::remove_dir_all(&dir).ok();
    }

    /// The resampler's filter (`C (contract: compat_v1)`): `decode` feeds the Semantic Tone
    /// features, so these numbers are pinned as they are.
    #[test]
    fn the_resampler_filter_is_the_one_of_the_frozen_features() {
        assert_eq!(SINC_LEN, 256);
        assert_eq!(OVERSAMPLING, 256);
    }

    /// A 32-bit float mono WAV of `samples` at `rate`.
    fn wav_f32(samples: &[f32], rate: u32) -> Vec<u8> {
        let data = samples.len() as u32 * 4;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(36 + data).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&[3, 0, 1, 0]);
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 4).to_le_bytes());
        bytes.extend_from_slice(&[4, 0, 32, 0]);
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    /// What `decode_source_with` gives for `bytes`, a WAV.
    fn decoded_wav(bytes: Vec<u8>) -> Result<Vec<f32>> {
        let mut out = Vec::new();
        decode_source_with(
            Box::new(io::Cursor::new(bytes)),
            Some("wav"),
            &AtomicBool::new(false),
            &mut |chunk| out.extend_from_slice(chunk),
        )?;
        Ok(out)
    }

    /// `MIN_SAMPLE_RATE`. Domain: no music file
    /// has a rate under 8 kHz (telephone speech), and a rate under 1 kHz would put the sinc filter
    /// (256 taps) at a ratio of more than 22 to 1; 1000 Hz lies strictly between. The unit end:
    /// the resampler refuses 999 Hz and takes 1000 Hz.
    #[test]
    fn min_sample_rate_is_pinned_at_both_ends() {
        assert!(Resampler::new(MIN_SAMPLE_RATE - 1, 22050).is_err());
        assert!(Resampler::new(MIN_SAMPLE_RATE, 22050).is_ok());
        assert_eq!(MIN_SAMPLE_RATE, 1000);
    }

    /// The consumer: `decode_source_with` on a 999 Hz and a 1000 Hz file (the resampler is made
    /// from the first packet's rate).
    #[test]
    fn min_sample_rate_guard_bounds() {
        let tone = |rate: u32| sine(100.0, rate, 0.5);
        let refused = decoded_wav(wav(&tone(MIN_SAMPLE_RATE - 1), MIN_SAMPLE_RATE - 1));
        assert!(
            format!("{:#}", refused.unwrap_err()).contains("too low"),
            "MIN_SAMPLE_RATE 999 Hz"
        );
        let taken = decoded_wav(wav(&tone(MIN_SAMPLE_RATE), MIN_SAMPLE_RATE)).unwrap();
        assert!(!taken.is_empty(), "MIN_SAMPLE_RATE 1000 Hz");
    }

    /// `MAX_SAMPLE_MAGNITUDE`. Domain: a
    /// float file's samples are within a few times full scale (a 32-bit float master may peak at
    /// 10 or so); a sample of 1e12 can only come from a corrupt or hostile file and would turn the
    /// analysis to infinities. 1e12 is strictly between. Both ends, through `decode_source_with`
    /// on a float WAV: 1e11 is decoded, 1.1e12 and -1.1e12 are refused.
    #[test]
    fn max_sample_magnitude_guard_bounds() {
        assert_eq!(MAX_SAMPLE_MAGNITUDE, 1.0e12);
        let with = |peak: f32| {
            let mut x = sine(440.0, 22050, 0.2);
            x[100] = peak;
            decoded_wav(wav_f32(&x, 22050))
        };
        assert!(with(10.0).is_ok(), "MAX_SAMPLE_MAGNITUDE 10");
        assert!(with(1.0e11).is_ok(), "MAX_SAMPLE_MAGNITUDE 1e11");
        for peak in [1.1e12f32, -1.1e12] {
            let error = with(peak).unwrap_err();
            assert!(
                format!("{error:#}").contains("invalid sample amplitude"),
                "MAX_SAMPLE_MAGNITUDE {peak}: {error:#}"
            );
        }
    }

    /// A 1.6 s Layer III stream (22.05 kHz mono, 16 kbps, 3 kB) whose frames of each run
    /// `(first, count)` have their side information and data overwritten (their headers stay, so
    /// the stream still syncs and each such frame is an undecodable packet).
    fn mp3_with_corrupt_frames(runs: &[(usize, usize)]) -> Vec<u8> {
        let mut bytes = include_bytes!("../tests/data/guard_base.mp3").to_vec();
        let (mut at, mut frame) = (0, 0);
        while at + 4 <= bytes.len() {
            let h = &bytes[at..at + 4];
            assert!(h[0] == 0xFF && h[1] & 0xE0 == 0xE0, "frame {frame} at {at}");
            let mpeg1 = (h[1] >> 3) & 3 == 3;
            let bitrate = [
                0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
            ][usize::from(h[2] >> 4)] as usize;
            let rate = [22_050, 24_000, 16_000][usize::from((h[2] >> 2) & 3)];
            let len =
                if mpeg1 { 144 } else { 72 } * bitrate * 1000 / rate + usize::from((h[2] >> 1) & 1);
            if runs
                .iter()
                .any(|&(first, count)| (first..first + count).contains(&frame))
            {
                bytes[at + 4..at + len].fill(0xFF);
            }
            at += len;
            frame += 1;
        }
        assert!(
            runs.iter().all(|&(first, count)| frame > first + count + 2),
            "the stream has {frame} frames"
        );
        bytes
    }

    fn decoded_mp3(bytes: Vec<u8>) -> Result<Vec<f32>> {
        let mut out = Vec::new();
        decode_source_with(
            Box::new(io::Cursor::new(bytes)),
            Some("mp3"),
            &AtomicBool::new(false),
            &mut |chunk| out.extend_from_slice(chunk),
        )?;
        Ok(out)
    }

    /// `MAX_CONSECUTIVE_DECODE_ERRORS` Domain: a stream that is cut or joined badly loses one to three packets (the bit
    /// reservoir of Layer III needs the frame before), and a damaged file with a few clicks loses
    /// single ones; a file that has lost 17 packets in a row has no music in that part. 16 lies
    /// strictly between. Both ends, through `decode_source_with` on a real stream with 16 and 17
    /// corrupt frames in a row (the 17th is the first over the limit), and with 16 and 16 apart
    /// (a good packet resets the count).
    #[test]
    fn max_consecutive_decode_errors_guard_bounds() {
        assert_eq!(MAX_CONSECUTIVE_DECODE_ERRORS, 16);
        let limit = MAX_CONSECUTIVE_DECODE_ERRORS;
        assert!(decoded_mp3(include_bytes!("../tests/data/guard_base.mp3").to_vec()).is_ok());
        for run in [1, limit] {
            assert!(
                decoded_mp3(mp3_with_corrupt_frames(&[(10, run)])).is_ok(),
                "MAX_CONSECUTIVE_DECODE_ERRORS {run}"
            );
        }
        let error = decoded_mp3(mp3_with_corrupt_frames(&[(10, limit + 1)])).unwrap_err();
        assert!(
            format!("{error:#}").contains("too many undecodable packets"),
            "MAX_CONSECUTIVE_DECODE_ERRORS 17: {error:#}"
        );
        // 16 and 16 with good frames between: the count starts again.
        assert!(
            decoded_mp3(mp3_with_corrupt_frames(&[(4, limit), (limit + 8, limit)])).is_ok(),
            "MAX_CONSECUTIVE_DECODE_ERRORS 16 and 16"
        );
    }

    fn check_planar_downmix_parity<T>(values: &[T])
    where
        T: Sample + IntoSample<f32> + Copy,
    {
        use symphonia::core::audio::{Channels, SampleBuffer, SignalSpec};
        for channels in [1usize, 2, 6] {
            for frames in [1usize, 3, 15, 16, 17, 127, 4096] {
                let spec =
                    SignalSpec::new(44100, Channels::from_bits_truncate((1 << channels) - 1));
                let mut buf = AudioBuffer::<T>::new(frames as u64, spec);
                buf.render_reserved(Some(frames));
                for ch in 0..channels {
                    for (i, v) in buf.chan_mut(ch).iter_mut().enumerate() {
                        *v = values[(i + ch) % values.len()];
                    }
                }
                let mut interleaved = SampleBuffer::<f32>::new(frames as u64, spec);
                interleaved.copy_interleaved_typed(&buf);
                let expected: Vec<u32> = interleaved
                    .samples()
                    .chunks_exact(channels)
                    .map(|f| (f.iter().sum::<f32>() / channels as f32).to_bits())
                    .collect();

                let mut actual = Vec::new();
                mix_planar_into(&buf, &mut actual).unwrap();
                let actual_bits: Vec<u32> = actual.iter().map(|v| v.to_bits()).collect();
                assert_eq!(actual_bits, expected, "channels={channels} frames={frames}");
            }
        }
    }

    #[test]
    fn planar_downmix_matches_interleaved_reference_bit_for_bit() {
        check_planar_downmix_parity(&[0i16, 1, -1, i16::MIN, i16::MAX, 12345]);
        check_planar_downmix_parity(&[0i32, 1, -1, i32::MIN, i32::MAX, 16_777_217, 16_777_219]);
        check_planar_downmix_parity(&[
            0.0f32,
            -0.0,
            1.0,
            -1.0,
            f32::from_bits(1),
            f32::MIN_POSITIVE,
            0.333_333_34,
            -0.125,
        ]);
    }

    #[test]
    fn planar_downmix_rejects_raw_channel_magnitude_before_averaging() {
        use symphonia::core::audio::{Channels, SignalSpec};
        let spec = SignalSpec::new(44100, Channels::from_bits_truncate(0b11));
        let mut buf = AudioBuffer::<f32>::new(4, spec);
        buf.render_reserved(Some(4));
        buf.chan_mut(0).copy_from_slice(&[0.0, 1.1e12, 0.0, 0.0]);
        buf.chan_mut(1).copy_from_slice(&[0.0, -1.1e12, 0.0, 0.0]);
        let mut mono = Vec::new();
        let error = mix_planar_into(&buf, &mut mono).unwrap_err();
        assert!(
            format!("{error:#}").contains("invalid sample amplitude"),
            "{error:#}"
        );
    }

    #[test]
    fn cursor_resampler_matches_single_push_across_compactions() {
        for (from, to) in [(44_100u32, 22_050u32), (48_000, 22_050), (22_050, 22_050)] {
            let input = tone_for_test(from, CHUNK * 6 + 333);
            let want = resampled(&input, from, to, CHUNK, HELD, input.len());
            for slice in [113usize, 1024, 4097] {
                let got = resampled(&input, from, to, CHUNK, HELD, slice);
                assert_eq!(got, want, "{from} -> {to} Hz, slice={slice}");
            }
        }
    }
}
