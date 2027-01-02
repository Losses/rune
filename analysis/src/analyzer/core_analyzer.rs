use crate::utils::mixing::append_mixed;
use std::io::ErrorKind;

use anyhow::{Context, Result, anyhow, bail, ensure};
use log::debug;

use fsio_media_source::get_codecs;
use rubato::{FftFixedInOut, Resampler};
use symphonia::core::{
    audio::{AudioBuffer, AudioBufferRef, Signal},
    codecs::{CODEC_TYPE_NULL, Decoder, DecoderOptions},
    conv::IntoSample,
    errors::Error,
    formats::FormatReader,
    sample::Sample,
};
use tokio_util::sync::CancellationToken;

use fsio::FsIo;

use crate::{
    analyzer::{cpu_sub_analyzer::CpuSubAnalyzer, sub_analyzer::SubAnalyzer},
    utils::{audio_description::AudioDescription, audio_metadata_reader::*},
};
use std::iter;
use std::mem;

const MAX_CONSECUTIVE_DECODE_ERRORS: usize = 16;
const MAX_SAMPLE_MAGNITUDE: f32 = 1.0e12;

fn validate_samples(samples: &[f32]) -> Result<()> {
    if samples
        .iter()
        .any(|&s| !s.is_finite() || s.abs() > MAX_SAMPLE_MAGNITUDE)
    {
        bail!("audio contains an invalid sample amplitude");
    }
    Ok(())
}

macro_rules! check_cancellation {
    ($self:expr) => {
        if $self.is_cancelled || ($self.fn_is_cancelled)() {
            $self.is_cancelled = true;
            return;
        }
    };

    ($self:expr,$func:expr) => {{
        if $self.is_cancelled || ($self.fn_is_cancelled)() {
            $self.is_cancelled = true;
            return Ok(());
        }
        $func;
    }};
}

pub struct Analyzer {
    pub window_size: usize,
    overlap_size: usize,
    pub avg_spectrum: Vec<f32>,
    sample_buffer: Vec<f32>,
    sample_offset: usize,
    target_buffer: Vec<f32>,
    target_offset: usize,
    delay_remaining: usize,
    emitted_samples: usize,

    fn_is_cancelled: Box<dyn Fn() -> bool>,
    is_cancelled: bool,

    // Processing state
    pub count: usize,
    total_samples: usize,
    sample_rate: u32,
    duration_in_seconds: f64,
    pub total_rms: f64,
    pub total_zcr: usize,
    pub total_energy: f64,
    pub actual_data_size: usize,
    pub resampler: Option<FftFixedInOut<f32>>,
    pub resampler_output_buffer: Vec<Vec<f32>>,
    sub_analyzer: Option<Box<dyn SubAnalyzer>>,
}

impl Analyzer {
    pub fn new(
        window_size: usize,
        overlap_size: usize,
        cancel_token: Option<CancellationToken>,
    ) -> Self {
        assert!(window_size >= 2 && window_size.is_multiple_of(2));
        assert!(overlap_size < window_size);

        Analyzer {
            window_size,
            overlap_size,
            avg_spectrum: vec![0.0; window_size / 2 + 1],
            sample_buffer: Vec::with_capacity(window_size),
            sample_offset: 0,
            target_buffer: Vec::new(),
            target_offset: 0,
            delay_remaining: 0,
            emitted_samples: 0,

            fn_is_cancelled: Box::new(move || {
                cancel_token
                    .as_ref()
                    .is_some_and(|token| token.is_cancelled())
            }),
            is_cancelled: false,

            count: 0,
            total_samples: 0,
            sample_rate: 0,
            duration_in_seconds: 0.0,
            total_rms: 0.0,
            total_zcr: 0,
            total_energy: 0.0,
            actual_data_size: 0,
            resampler: None,
            resampler_output_buffer: vec![],

            sub_analyzer: Some(Box::new(CpuSubAnalyzer::new(window_size))),
        }
    }

    pub fn process(&mut self, fsio: &FsIo, file_path: &str) -> Result<Option<AudioDescription>> {
        let format = get_format(fsio, file_path)?;
        self.process_format(format)
    }

    /// Analyze an in-memory audio buffer without reopening or re-reading the file.
    pub fn process_bytes(
        &mut self,
        bytes: Vec<u8>,
        extension: Option<&str>,
    ) -> Result<Option<AudioDescription>> {
        let format = get_format_from_bytes(bytes, extension)?;
        self.process_format(format)
    }

    fn process_format(
        &mut self,
        mut format: Box<dyn FormatReader>,
    ) -> Result<Option<AudioDescription>> {
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| anyhow!("no supported audio tracks"))?;

        let (sample_rate, duration_in_seconds) =
            get_codec_information(track).context("read audio codec information")?;
        self.sample_rate = sample_rate;
        self.duration_in_seconds = duration_in_seconds;

        let dec_opts: DecoderOptions = Default::default();
        let mut decoder = get_codecs()
            .make(&track.codec_params, &dec_opts)
            .context("create audio decoder")?;

        let track_id = track.id;

        if self.is_cancelled || (self.fn_is_cancelled)() {
            return Ok(None);
        }

        self.process_audio_stream(&mut format, &mut decoder, track_id)?;

        // Containers without a recorded frame count report a zero duration;
        // derive it from the decoded sample count instead.
        if self.duration_in_seconds <= 0.0 && self.sample_rate > 0 {
            self.duration_in_seconds = self.total_samples as f64 / self.sample_rate as f64;
        }

        if self.is_cancelled || (self.fn_is_cancelled)() || self.count == 0 {
            return Ok(None);
        }

        Ok(Some(AudioDescription {
            sample_rate: self.sample_rate,
            duration: self.duration_in_seconds,
            total_samples: self.total_samples,
            spectrum: mem::take(&mut self.avg_spectrum),
            rms: (self.total_rms / self.count as f64) as f32,
            zcr: self.total_zcr / self.count,
            energy: (self.total_energy / self.count as f64) as f32,
        }))
    }

    /// Feed already-decoded mono `f32` samples at `sample_rate` Hz into this analyzer
    /// without opening or decoding the audio file a second time.
    pub fn push_mono_samples(&mut self, sample_rate: u32, mono: &[f32]) {
        if mono.is_empty() {
            return;
        }
        check_cancellation!(self);
        if self.sample_rate == 0 {
            self.sample_rate = sample_rate;
            if let Err(error) = self.initialize_resampler() {
                log::warn!("failed to initialize analysis resampler: {error:#}");
                self.is_cancelled = true;
                return;
            }
        } else if sample_rate != self.sample_rate {
            log::warn!(
                "sample rate changed from {} Hz to {} Hz in mono stream",
                self.sample_rate,
                sample_rate
            );
            self.is_cancelled = true;
            return;
        }
        if let Err(error) = validate_samples(mono) {
            log::warn!("invalid mono samples: {error:#}");
            self.is_cancelled = true;
            return;
        }
        if self.resampler.is_none() {
            self.total_samples += mono.len();
            self.emitted_samples += mono.len();
            let mut target = mem::take(&mut self.target_buffer);
            target.extend_from_slice(mono);
            if let Err(error) = self.drain_target_windows(&mut target) {
                log::warn!("failed to analyze mono samples: {error:#}");
                self.is_cancelled = true;
            }
            self.target_buffer = target;
            return;
        }
        let mut samples = mem::take(&mut self.sample_buffer);
        samples.extend_from_slice(mono);
        if let Err(error) = self.consume_mixed_samples(samples, mono.len()) {
            log::warn!("failed to analyze mono samples: {error:#}");
            self.is_cancelled = true;
        }
    }

    /// Finalize a streaming mono-PCM analysis started with [`Self::push_mono_samples`].
    pub fn finish_mono_stream(mut self) -> Option<AudioDescription> {
        if self.sample_rate == 0 || self.is_cancelled || (self.fn_is_cancelled)() {
            return None;
        }
        if let Err(error) = self.finish_audio_stream() {
            log::warn!("failed to finalize mono analysis stream: {error:#}");
            return None;
        }
        if self.is_cancelled || (self.fn_is_cancelled)() || self.count == 0 {
            return None;
        }
        for value in self.avg_spectrum.iter_mut() {
            *value = (*value / self.count as f32).sqrt();
        }
        let duration = self.total_samples as f64 / self.sample_rate as f64;
        Some(AudioDescription {
            sample_rate: self.sample_rate,
            duration,
            total_samples: self.total_samples,
            spectrum: self.avg_spectrum,
            rms: (self.total_rms / self.count as f64) as f32,
            zcr: self.total_zcr / self.count,
            energy: (self.total_energy / self.count as f64) as f32,
        })
    }

    fn process_audio_chunk(&mut self, chunk: &[f32], force: bool) -> Result<()> {
        let mut sub_analyzer = self.sub_analyzer.take().context("sub_analyzer missing")?;
        sub_analyzer.process_audio_chunk(self, chunk, force);
        self.sub_analyzer = Some(sub_analyzer);
        Ok(())
    }

    fn process_audio_buffer<T>(&mut self, buf: &AudioBuffer<T>) -> Result<()>
    where
        T: Sample + IntoSample<f32>,
    {
        let frames = buf.frames();
        if self.resampler.is_none() {
            let mut target = mem::take(&mut self.target_buffer);
            let start = target.len();
            append_mixed(buf, &mut target);
            validate_samples(&target[start..])?;
            self.total_samples += frames;
            self.emitted_samples += target.len() - start;
            self.drain_target_windows(&mut target)?;
            self.target_buffer = target;
            return Ok(());
        }
        let mut samples = mem::take(&mut self.sample_buffer);
        let start = samples.len();
        append_mixed(buf, &mut samples);
        validate_samples(&samples[start..])?;
        self.consume_mixed_samples(samples, frames)
    }

    fn drain_target_windows(&mut self, target: &mut Vec<f32>) -> Result<()> {
        let mut consumed = self.target_offset;
        while target.len() - consumed >= self.window_size {
            check_cancellation!(
                self,
                self.process_audio_chunk(&target[consumed..consumed + self.window_size], false)?
            );
            consumed += self.window_size - self.overlap_size;
        }
        self.target_offset = consumed;
        Self::compact_buffer(target, &mut self.target_offset);
        Ok(())
    }

    fn compact_buffer(buf: &mut Vec<f32>, offset: &mut usize) {
        if *offset == buf.len() {
            buf.clear();
            *offset = 0;
        } else if *offset > 0 && *offset * 2 >= buf.capacity() {
            buf.drain(..*offset);
            *offset = 0;
        }
    }

    fn consume_mixed_samples(&mut self, mut samples: Vec<f32>, frames: usize) -> Result<()> {
        self.total_samples += frames;

        if self.resampler.is_none() {
            let unread = &samples[self.sample_offset..];
            self.emitted_samples += unread.len();
            let mut target = mem::take(&mut self.target_buffer);
            target.extend_from_slice(unread);
            samples.clear();
            self.sample_offset = 0;
            self.sample_buffer = samples;
            let mut consumed = self.target_offset;
            while target.len() - consumed >= self.window_size {
                check_cancellation!(
                    self,
                    self.process_audio_chunk(
                        &target[consumed..consumed + self.window_size],
                        false
                    )?
                );
                consumed += self.window_size - self.overlap_size;
            }
            self.target_offset = consumed;
            Self::compact_buffer(&mut target, &mut self.target_offset);
            self.target_buffer = target;
            return Ok(());
        }

        let mut consumed = self.sample_offset;
        while samples.len() - consumed >= self.actual_data_size {
            check_cancellation!(
                self,
                self.resample_source_block(
                    &samples[consumed..consumed + self.actual_data_size],
                    None
                )?
            );
            consumed += self.actual_data_size;
        }
        // Consume each source sample once; overlap is applied after resampling.
        self.sample_offset = consumed;
        Self::compact_buffer(&mut samples, &mut self.sample_offset);
        self.sample_buffer = samples;
        Ok(())
    }

    fn resample_source_block(&mut self, input: &[f32], final_length: Option<usize>) -> Result<()> {
        let resampler = self
            .resampler
            .as_mut()
            .context("resampler not initialized")?;
        let (_, written) = resampler
            .process_into_buffer(&[input], &mut self.resampler_output_buffer, None)
            .context("resample audio block")?;
        let skip = self.delay_remaining.min(written);
        self.delay_remaining -= skip;
        let available = written - skip;
        let keep = final_length.map_or(available, |n| {
            available.min(n.saturating_sub(self.emitted_samples))
        });
        let mut target = mem::take(&mut self.target_buffer);
        target.extend_from_slice(&self.resampler_output_buffer[0][skip..skip + keep]);
        self.emitted_samples += keep;
        let mut consumed = self.target_offset;
        while target.len() - consumed >= self.window_size {
            self.process_audio_chunk(&target[consumed..consumed + self.window_size], false)?;
            consumed += self.window_size - self.overlap_size;
        }
        self.target_offset = consumed;
        Self::compact_buffer(&mut target, &mut self.target_offset);
        self.target_buffer = target;
        Ok(())
    }

    fn initialize_resampler(&mut self) -> Result<()> {
        if self.sample_rate == crate::ANALYSIS_SAMPLE_RATE {
            self.resampler = None;
            self.resampler_output_buffer.clear();
            self.actual_data_size = self.window_size;
            self.delay_remaining = 0;
            return Ok(());
        }

        let resample_ratio = crate::ANALYSIS_SAMPLE_RATE as f64 / self.sample_rate as f64;
        self.actual_data_size = ((self.window_size) as f64 / resample_ratio).ceil() as usize;

        let resampler = FftFixedInOut::<f32>::new(
            self.sample_rate as usize,
            crate::ANALYSIS_SAMPLE_RATE as usize,
            self.actual_data_size,
            1,
        )
        .context("create audio resampler")?;
        self.resampler_output_buffer = resampler.output_buffer_allocate(true);
        self.actual_data_size = resampler.input_frames_max();
        self.delay_remaining = resampler.output_delay();
        self.resampler = Some(resampler);
        Ok(())
    }

    fn finish_audio_stream(&mut self) -> Result<()> {
        if self.resampler.is_some() {
            let expected = (self.total_samples as u64 * crate::ANALYSIS_SAMPLE_RATE as u64)
                .div_ceil(self.sample_rate as u64) as usize;
            let mut padding = mem::take(&mut self.sample_buffer);
            if self.sample_offset < padding.len() {
                if self.sample_offset > 0 {
                    padding.drain(..self.sample_offset);
                }
                padding.resize(self.actual_data_size, 0.0);
                self.resample_source_block(&padding, Some(expected))?;
            }
            self.sample_offset = 0;
            padding.fill(0.0);
            padding.resize(self.actual_data_size, 0.0);
            while self.emitted_samples < expected {
                check_cancellation!(self, self.resample_source_block(&padding, Some(expected))?);
            }
            padding.clear();
            self.sample_buffer = padding;
            ensure!(
                self.emitted_samples == expected,
                "resampler emitted {} samples, expected {}",
                self.emitted_samples,
                expected
            );
        }
        if self.target_offset < self.target_buffer.len() {
            if self.target_offset > 0 {
                self.target_buffer.drain(..self.target_offset);
                self.target_offset = 0;
            }
            // Center an entire short clip so Hann's zero endpoint cannot erase it.
            if self.count == 0 {
                let leading = (self.window_size - self.target_buffer.len()) / 2;
                self.target_buffer
                    .splice(0..0, iter::repeat_n(0.0, leading));
            }
            self.target_buffer.resize(self.window_size, 0.0);
            let chunk = mem::take(&mut self.target_buffer);
            self.process_audio_chunk(&chunk, false)?;
        }
        let mut sub_analyzer = self.sub_analyzer.take().context("sub_analyzer missing")?;
        sub_analyzer.flush(self);
        self.sub_analyzer = Some(sub_analyzer);
        Ok(())
    }

    fn process_audio_stream(
        &mut self,
        format: &mut Box<dyn FormatReader>,
        decoder: &mut Box<dyn Decoder>,
        mut track_id: u32,
    ) -> Result<()> {
        self.initialize_resampler()?;
        let mut consecutive_decode_errors = 0usize;

        // Decode loop.
        loop {
            // Check for cancellation
            if self.is_cancelled || (self.fn_is_cancelled)() {
                self.is_cancelled = true;
                return Ok(());
            }

            // Get the next packet from the media format.
            let packet = match format.next_packet() {
                Ok(packet) => packet,
                Err(Error::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => {
                    debug!("End of stream");
                    break;
                }
                Err(Error::ResetRequired) => {
                    let next_track = format
                        .tracks()
                        .iter()
                        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
                        .ok_or_else(|| anyhow!("the next stream has no supported audio track"))?;
                    track_id = next_track.id;
                    let dec_opts: DecoderOptions = Default::default();
                    *decoder = get_codecs()
                        .make(&next_track.codec_params, &dec_opts)
                        .context("recreate audio decoder after stream reset")?;
                    consecutive_decode_errors = 0;
                    continue;
                }
                Err(err) => return Err(anyhow!(err).context("read audio packet")),
            };
            debug!("Packet received: track_id = {}", packet.track_id());

            // If the packet does not belong to the selected track, skip over it.
            if packet.track_id() != track_id {
                continue;
            }

            // Decode the packet into audio samples.
            let decoded = match decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(Error::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => {
                    debug!("IO Error while decoding");
                    continue;
                }
                Err(Error::DecodeError(err)) => {
                    consecutive_decode_errors += 1;
                    debug!(
                        "Decode Error ({consecutive_decode_errors}/{MAX_CONSECUTIVE_DECODE_ERRORS}): {err}"
                    );
                    if consecutive_decode_errors > MAX_CONSECUTIVE_DECODE_ERRORS {
                        bail!("too many undecodable packets: {err}");
                    }
                    continue;
                }
                Err(err) => return Err(anyhow!(err).context("decode audio packet")),
            };
            consecutive_decode_errors = 0;
            debug!("Packet decoded successfully");

            let spec = *decoded.spec();
            ensure!(
                spec.rate == self.sample_rate,
                "the sample rate changes from {} Hz to {} Hz, which is not supported",
                self.sample_rate,
                spec.rate
            );

            match decoded {
                AudioBufferRef::U8(buf) => {
                    debug!("Decoded buffer type: U8, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
                AudioBufferRef::U16(buf) => {
                    debug!("Decoded buffer type: U16, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
                AudioBufferRef::U24(buf) => {
                    debug!("Decoded buffer type: U24, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
                AudioBufferRef::U32(buf) => {
                    debug!("Decoded buffer type: U32, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
                AudioBufferRef::S8(buf) => {
                    debug!("Decoded buffer type: S8, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
                AudioBufferRef::S16(buf) => {
                    debug!("Decoded buffer type: S16, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
                AudioBufferRef::S24(buf) => {
                    debug!("Decoded buffer type: S24, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
                AudioBufferRef::S32(buf) => {
                    debug!("Decoded buffer type: S32, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
                AudioBufferRef::F32(buf) => {
                    debug!("Decoded buffer type: F32, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
                AudioBufferRef::F64(buf) => {
                    debug!("Decoded buffer type: F64, length: {}", buf.frames());
                    check_cancellation!(self, self.process_audio_buffer(buf.as_ref())?);
                }
            }
        }

        self.finish_audio_stream()?;

        debug!("Total samples: {}", self.total_samples);

        if self.count == 0 {
            return Ok(());
        }

        // Calculate the final average spectrum.
        for value in self.avg_spectrum.iter_mut() {
            // Store RMS magnitude, not the phase-sensitive mean complex FFT.
            *value = (*value / self.count as f32).sqrt();
        }
        debug!("Final average spectrum calculated");
        Ok(())
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn final_window_does_not_retain_track_sized_buffer() {
        let mut analyzer = Analyzer::new(1024, 512, None);
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/startup_0.ogg");
        let result = analyzer.process(&FsIo::new(), path).unwrap().unwrap();
        assert!(result.rms.is_finite());
        assert!(analyzer.total_samples > analyzer.actual_data_size);
        assert!(analyzer.sample_buffer.capacity() <= analyzer.actual_data_size * 2);
    }

    #[test]
    fn cancelled_analysis_does_not_return_partial_results() {
        let mut analyzer = Analyzer::new(1024, 512, None);
        // Cancel after process() enters the decode loop, before its first packet.
        let calls = Cell::new(0);
        analyzer.fn_is_cancelled = Box::new(move || {
            calls.set(calls.get() + 1);
            calls.get() > 1
        });
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/startup_0.ogg");
        assert!(analyzer.process(&FsIo::new(), path).unwrap().is_none());
    }
}

#[cfg(test)]
mod streaming_tests {
    use std::mem;

    use super::*;
    use std::f32::consts::PI;

    fn run(mut a: Analyzer, samples: &[f32], rate: u32, packet: usize) -> Analyzer {
        a.sample_rate = rate;
        a.initialize_resampler().unwrap();
        for chunk in samples.chunks(packet) {
            let mut input = mem::take(&mut a.sample_buffer);
            input.extend_from_slice(chunk);
            a.consume_mixed_samples(input, chunk.len()).unwrap();
        }
        a.finish_audio_stream().unwrap();
        a
    }

    #[test]
    fn streaming_is_independent_of_decoder_packet_boundaries() {
        for rate in [8000, 11025, 44100, 48000, 96000] {
            let samples: Vec<f32> = (0..20003).map(|i| (i as f32 * 0.137).sin()).collect();
            let cpu = || Analyzer::new(1024, 512, None);
            let a = run(cpu(), &samples, rate, 17);
            let b = run(cpu(), &samples, rate, 4096);
            assert_eq!(
                a.emitted_samples,
                (samples.len() as u64 * 11025).div_ceil(rate as u64) as usize
            );
            assert_eq!(a.avg_spectrum, b.avg_spectrum);
            assert_eq!(a.count, b.count);
            assert_eq!(a.total_energy, b.total_energy);
            assert_eq!(a.total_samples, samples.len());
        }
    }

    #[test]
    fn one_sample_clip_is_not_erased_by_hann_endpoint() {
        for rate in [44100, 48000] {
            let cpu = Analyzer::new(1024, 512, None);
            let a = run(cpu, &[1.0], rate, 1);
            assert_eq!(a.count, 1);
            assert!(a.avg_spectrum.iter().any(|&x| x > 0.0));
        }
    }

    #[test]
    fn opposite_phase_frames_do_not_cancel_power() {
        let mut a = Analyzer::new(1024, 512, None);
        let frame: Vec<f32> = (0..1024)
            .map(|i| (2.0 * PI * 21.0 * i as f32 / 1024.0).sin())
            .collect();
        a.process_audio_chunk(&frame, false).unwrap();
        let power = a.avg_spectrum[21];
        a.process_audio_chunk(&frame.iter().map(|x| -x).collect::<Vec<_>>(), true)
            .unwrap();
        assert!(power > 65000.0);
        assert!((a.avg_spectrum[21] - 2.0 * power).abs() < 0.01);
    }

    #[test]
    fn validate_samples_rejects_non_finite_and_excessive_magnitude() {
        assert!(validate_samples(&[0.0, 0.5, -1.0, 1.0e11]).is_ok());
        assert!(validate_samples(&[f32::NAN]).is_err());
        assert!(validate_samples(&[f32::INFINITY]).is_err());
        assert!(validate_samples(&[1.1e12]).is_err());
        assert!(validate_samples(&[-1.1e12]).is_err());
    }
}
