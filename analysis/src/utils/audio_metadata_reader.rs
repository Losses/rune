use std::{
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};
use symphonia::core::{
    errors::Error,
    formats::{FormatOptions, FormatReader, Track},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    probe::Hint,
    units::TimeBase,
};

use anyhow::{Context, Result};

use ::fsio::{FsIo, OpenMode};
use ::fsio_media_source::FsioMediaSource;
use symphonia::default as symphonia_default;

/// A `MediaSource` that replays a single pre-read header byte at offset 0 so
/// Symphonia probes from the start without issuing an extra rewind seek.
struct PrefixedMediaSource<S> {
    inner: S,
    first_byte: Option<u8>,
    pos: u64,
    inner_pos: u64,
    is_seekable: bool,
    byte_len: Option<u64>,
}

impl<S: MediaSource> PrefixedMediaSource<S> {
    fn new(inner: S, first_byte: Option<u8>) -> Self {
        let is_seekable = inner.is_seekable();
        let byte_len = inner.byte_len();
        let inner_pos = u64::from(first_byte.is_some());
        Self {
            inner,
            first_byte,
            pos: 0,
            inner_pos,
            is_seekable,
            byte_len,
        }
    }
}

impl<S: Read + Seek> Read for PrefixedMediaSource<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.pos == 0
            && self.inner_pos == 1
            && let Some(byte) = self.first_byte
        {
            buf[0] = byte;
            self.pos = 1;
            if buf.len() == 1 {
                return Ok(1);
            }
            return match self.inner.read(&mut buf[1..]) {
                Ok(n) => {
                    self.inner_pos += n as u64;
                    self.pos += n as u64;
                    Ok(1 + n)
                }
                Err(_) => Ok(1),
            };
        }
        if self.pos != self.inner_pos {
            self.inner.seek(SeekFrom::Start(self.pos))?;
            self.inner_pos = self.pos;
        }
        let n = self.inner.read(buf)?;
        self.inner_pos += n as u64;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<S: Seek> Seek for PrefixedMediaSource<S> {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        match style {
            SeekFrom::Start(0) if self.first_byte.is_some() && self.inner_pos == 1 => {
                self.pos = 0;
                Ok(0)
            }
            SeekFrom::Current(0) => Ok(self.pos),
            SeekFrom::Current(delta) => {
                let target = self
                    .pos
                    .checked_add_signed(delta)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before 0"))?;
                let new_pos = self.inner.seek(SeekFrom::Start(target))?;
                self.pos = new_pos;
                self.inner_pos = new_pos;
                Ok(new_pos)
            }
            other => {
                let new_pos = self.inner.seek(other)?;
                self.pos = new_pos;
                self.inner_pos = new_pos;
                Ok(new_pos)
            }
        }
    }
}

impl<S: MediaSource> MediaSource for PrefixedMediaSource<S> {
    fn is_seekable(&self) -> bool {
        self.is_seekable
    }

    fn byte_len(&self) -> Option<u64> {
        self.byte_len
    }
}

pub fn get_format(fsio: &FsIo, file_path: &str) -> Result<Box<dyn FormatReader>> {
    // Open the media source.
    let mut src = fsio
        .open(Path::new(file_path), OpenMode::Read)
        .with_context(|| "failed to open media")?;

    // Trigger the first read before Symphonia probes so I/O failures on lazy
    // remote streams (such as PermissionDenied) surface as typed errors rather
    // than being masked as an unsupported format.
    let mut header_byte = [0; 1];
    let bytes_read = src
        .read(&mut header_byte)
        .with_context(|| "failed to read media header")?;
    let first_byte = (bytes_read == 1).then_some(header_byte[0]);

    // Create the media source stream without rewinding the underlying handle.
    let source = PrefixedMediaSource::new(FsioMediaSource::new(src), first_byte);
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

/// Probe an in-memory audio buffer without reopening the file on disk.
pub fn get_format_from_bytes(
    bytes: Vec<u8>,
    extension: Option<&str>,
) -> Result<Box<dyn FormatReader>> {
    let cursor = io::Cursor::new(bytes);
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = extension
        .map(str::to_ascii_lowercase)
        .filter(|ext| !ext.is_empty())
    {
        hint.with_extension(&ext);
    }

    let meta_opts: MetadataOptions = Default::default();
    let fmt_opts: FormatOptions = Default::default();

    let probed = symphonia_default::get_probe()
        .format(&hint, mss, &fmt_opts, &meta_opts)
        .with_context(|| "unsupported format")?;

    Ok(probed.format)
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

    struct CountingCursor {
        inner: io::Cursor<Vec<u8>>,
        seeks: usize,
    }

    impl Read for CountingCursor {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.inner.read(buf)
        }
    }

    impl Seek for CountingCursor {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.seeks += 1;
            self.inner.seek(pos)
        }
    }

    impl MediaSource for CountingCursor {
        fn is_seekable(&self) -> bool {
            true
        }

        fn byte_len(&self) -> Option<u64> {
            Some(self.inner.get_ref().len() as u64)
        }
    }

    #[test]
    fn prefixed_media_source_reads_from_zero_without_rewinding() {
        let data = b"fLaC\x00\x00\x00\x22".to_vec();
        let mut inner = CountingCursor {
            inner: io::Cursor::new(data.clone()),
            seeks: 0,
        };
        let mut first = [0u8; 1];
        assert_eq!(inner.read(&mut first).unwrap(), 1);
        let mut source = PrefixedMediaSource::new(inner, Some(first[0]));

        assert!(source.is_seekable());
        assert_eq!(source.byte_len(), Some(data.len() as u64));

        let mut buf = vec![0u8; data.len()];
        source.read_exact(&mut buf).unwrap();
        assert_eq!(buf, data);
        assert_eq!(source.inner.seeks, 0);
    }

    #[test]
    fn prefixed_media_source_handles_seek_to_start_and_current() {
        let data = b"OggS123456".to_vec();
        let mut inner = CountingCursor {
            inner: io::Cursor::new(data.clone()),
            seeks: 0,
        };
        let mut first = [0u8; 1];
        assert_eq!(inner.read(&mut first).unwrap(), 1);
        let mut source = PrefixedMediaSource::new(inner, Some(first[0]));

        assert_eq!(source.seek(SeekFrom::Start(0)).unwrap(), 0);
        assert_eq!(source.inner.seeks, 0);
        assert_eq!(source.stream_position().unwrap(), 0);

        let mut single = [0u8; 1];
        source.read_exact(&mut single).unwrap();
        assert_eq!(single[0], b'O');
        assert_eq!(source.stream_position().unwrap(), 1);

        assert_eq!(source.seek(SeekFrom::Current(3)).unwrap(), 4);
        let mut tail = vec![0u8; 6];
        source.read_exact(&mut tail).unwrap();
        assert_eq!(tail, b"123456");
    }

    #[test]
    fn prefixed_media_source_handles_empty_stream() {
        let inner = CountingCursor {
            inner: io::Cursor::new(Vec::new()),
            seeks: 0,
        };
        let mut source = PrefixedMediaSource::new(inner, None);
        assert_eq!(source.byte_len(), Some(0));
        let mut buf = [0u8; 4];
        assert_eq!(source.read(&mut buf).unwrap(), 0);
    }
}
