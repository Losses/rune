use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};
use symphonia::core::{
    errors::Error,
    formats::{FormatOptions, FormatReader, Track},
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
    units::TimeBase,
};

use anyhow::{Context, Result};

use ::fsio::{FsIo, OpenMode};
use ::fsio_media_source::FsioMediaSource;
use symphonia::default as symphonia_default;

pub fn get_format(fsio: &FsIo, file_path: &str) -> Result<Box<dyn FormatReader>> {
    // Open the media source.
    let mut src = fsio
        .open(Path::new(file_path), OpenMode::Read)
        .with_context(|| "failed to open media")?;

    // Trigger the first read before Symphonia probes so I/O failures on lazy
    // remote streams (such as PermissionDenied) surface as typed errors rather
    // than being masked as an unsupported format.
    let mut header_byte = [0; 1];
    src.read(&mut header_byte)
        .with_context(|| "failed to read media header")?;
    src.seek(SeekFrom::Start(0))
        .with_context(|| "failed to rewind media after header read")?;

    // Create the media source stream.
    let source = FsioMediaSource::new(src);
    let mss = MediaSourceStream::new(Box::new(source), Default::default());

    // Create a probe hint using the file's extension.
    let mut hint = Hint::new();
    if let Some(ext) = Path::new(file_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|ext| !ext.is_empty())
    {
        hint.with_extension(&ext);
    }

    // Use the default options for metadata and format readers.
    let meta_opts: MetadataOptions = Default::default();
    let fmt_opts: FormatOptions = Default::default();

    // Probe the media source.
    let probed = symphonia_default::get_probe()
        .format(&hint, mss, &fmt_opts, &meta_opts)
        .with_context(|| "unsupported format")?;

    // Get the instantiated format reader.
    let format = probed.format;

    Ok(format)
}

pub fn get_codec_information(track: &Track) -> Result<(u32, f64), Error> {
    let sample_rate = track
        .codec_params
        .sample_rate
        .ok_or(Error::Unsupported("No sample rate found"))?;
    // Some containers do not record a frame count; the analyzer derives the
    // duration from the decoded sample count in that case.
    let Some(n_frames) = track.codec_params.n_frames else {
        return Ok((sample_rate, 0.0));
    };

    let time_base = track
        .codec_params
        .time_base
        .unwrap_or_else(|| TimeBase::new(1, sample_rate));
    let duration_in_seconds =
        time_base.calc_time(n_frames).seconds as f64 + time_base.calc_time(n_frames).frac;

    Ok((sample_rate, duration_in_seconds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use symphonia::core::codecs::CodecParameters;

    fn track_with_frames(n_frames: Option<u64>) -> Track {
        Track {
            id: 0,
            codec_params: CodecParameters {
                sample_rate: Some(44100),
                n_frames,
                ..Default::default()
            },
            language: None,
        }
    }

    #[test]
    fn codec_information_succeeds_without_a_frame_count() {
        let (sample_rate, duration) =
            get_codec_information(&track_with_frames(None)).expect("missing frame count");
        assert_eq!(sample_rate, 44100);
        assert_eq!(duration, 0.0);
    }

    #[test]
    fn codec_information_computes_duration_from_the_frame_count() {
        let (sample_rate, duration) =
            get_codec_information(&track_with_frames(Some(44100))).expect("frame count present");
        assert_eq!(sample_rate, 44100);
        assert_eq!(duration, 1.0);
    }
}
