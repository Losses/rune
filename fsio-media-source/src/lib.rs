use once_cell::sync::Lazy;
use std::io::{Read, Seek, SeekFrom};
use symphonia::core::codecs::CodecRegistry;
use symphonia::default::codecs::{
    AdpcmDecoder, AlacDecoder, FlacDecoder, MpaDecoder, PcmDecoder, VorbisDecoder,
};

use symphonia::core::io::MediaSource;

use fsio::FileStream;
use once_cell::sync as once_cell_sync;
use std::io;

pub struct FsioMediaSource {
    stream: Box<dyn FileStream>,
    size: Option<u64>,
}

impl FsioMediaSource {
    // Constructor to get the file size
    pub fn new(mut stream: Box<dyn FileStream>) -> Self {
        let size = stream.len().or_else(|| {
            let size = stream.seek(SeekFrom::End(0)).ok();
            // Important: seek back to the beginning
            let _ = stream.seek(SeekFrom::Start(0));
            size
        });
        Self { stream, size }
    }
}

impl Read for FsioMediaSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buf)
    }
}

impl Seek for FsioMediaSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.stream.seek(pos)
    }
}

impl MediaSource for FsioMediaSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.size
    }
}

pub struct ReadSeekSource<T: Read + Seek + Send + Sync> {
    inner: T,
    len: Option<u64>,
}

impl<T: Read + Seek + Send + Sync> ReadSeekSource<T> {
    pub fn new(inner: T) -> Self {
        Self { inner, len: None }
    }

    pub fn with_len(inner: T, len: Option<u64>) -> Self {
        Self { inner, len }
    }

    pub fn into_inner(self) -> T {
        self.inner
    }

    pub fn get_ref(&self) -> &T {
        &self.inner
    }

    pub fn get_mut(&mut self) -> &mut T {
        &mut self.inner
    }
}

impl<T: Read + Seek + Send + Sync> MediaSource for ReadSeekSource<T> {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

impl<T: Read + Seek + Send + Sync> Read for ReadSeekSource<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<T: Read + Seek + Send + Sync> Seek for ReadSeekSource<T> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

static REGISTRY: once_cell_sync::Lazy<CodecRegistry> = Lazy::new(|| {
    let mut registry = CodecRegistry::new();
    register_enabled_codecs(&mut registry);
    registry
});

/// Returns a reference to the global `CodecRegistry` populated with Symphonia's
/// default enabled codecs (excluding native AAC to prevent conflict), plus the
/// external adapters for AAC (via FDK-AAC) and Opus (via libopus).
pub fn get_codecs() -> &'static CodecRegistry {
    &REGISTRY
}

/// Registers all enabled codecs: Symphonia's native decoders (FLAC, MP3, Vorbis, ALAC, PCM, ADPCM)
/// WITHOUT the native AAC decoder, and registers external adapters (FDK-AAC and libopus).
/// This ensures Symphonia's native AAC decoder does not conflict with `symphonia_adapter_fdk_aac`.
pub fn register_enabled_codecs(registry: &mut CodecRegistry) {
    // 1. External adapters
    register_adapters(registry);

    // 2. Symphonia native codecs (excluding native AacDecoder)
    registry.register_all::<FlacDecoder>();
    registry.register_all::<MpaDecoder>();
    registry.register_all::<PcmDecoder>();
    registry.register_all::<VorbisDecoder>();
    registry.register_all::<AlacDecoder>();
    registry.register_all::<AdpcmDecoder>();
}

/// Registers external adapters (FDK AAC and libopus) on the provided registry.
pub fn register_adapters(registry: &mut CodecRegistry) {
    registry.register_all::<symphonia_adapter_fdk_aac::AacDecoder>();
    registry.register_all::<symphonia_adapter_libopus::OpusDecoder>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::path::Path;
    use symphonia::core::codecs::{
        CODEC_TYPE_AAC, CODEC_TYPE_NULL, CODEC_TYPE_OPUS, DecoderOptions,
    };
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;
    use symphonia::default as symphonia_default;

    #[test]
    fn test_registry_contains_adapters() {
        let registry = get_codecs();

        // Check external adapters
        assert!(
            registry.get_codec(CODEC_TYPE_OPUS).is_some(),
            "CodecRegistry should contain OPUS codec (via libopus adapter)"
        );
        let aac_desc = registry.get_codec(CODEC_TYPE_AAC);
        assert!(
            aac_desc.is_some(),
            "CodecRegistry should contain AAC codec (via fdk-aac adapter)"
        );
        assert_eq!(aac_desc.unwrap().short_name, "aac");

        // Check native codecs are still registered
        use symphonia::core::codecs::{
            CODEC_TYPE_ADPCM_MS, CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP3,
            CODEC_TYPE_PCM_S16LE, CODEC_TYPE_VORBIS,
        };
        assert!(
            registry.get_codec(CODEC_TYPE_FLAC).is_some(),
            "FLAC registered"
        );
        assert!(
            registry.get_codec(CODEC_TYPE_VORBIS).is_some(),
            "Vorbis registered"
        );
        assert!(
            registry.get_codec(CODEC_TYPE_MP3).is_some(),
            "MP3 registered"
        );
        assert!(
            registry.get_codec(CODEC_TYPE_ALAC).is_some(),
            "ALAC registered"
        );
        assert!(
            registry.get_codec(CODEC_TYPE_PCM_S16LE).is_some(),
            "PCM registered"
        );
        assert!(
            registry.get_codec(CODEC_TYPE_ADPCM_MS).is_some(),
            "ADPCM registered"
        );
    }

    #[test]
    fn test_decode_opus_file() {
        let file_path = "/tmp/test_startup.opus";
        if !Path::new(file_path).exists() {
            eprintln!("Skipping test_decode_opus_file because {file_path} doesn't exist");
            return;
        }

        let file = File::open(file_path).expect("failed to open opus file");
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("opus");

        let mut probed = symphonia_default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .expect("failed to probe opus file");

        let track = probed
            .format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .expect("no valid track");

        assert_eq!(track.codec_params.codec, CODEC_TYPE_OPUS);
        let track_id = track.id;
        let codec_params = track.codec_params.clone();

        let mut decoder = get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .expect("failed to create opus decoder");

        let mut total_frames = 0;
        while let Ok(packet) = probed.format.next_packet() {
            if packet.track_id() == track_id {
                let decoded = decoder
                    .decode(&packet)
                    .expect("failed to decode opus packet");
                total_frames += decoded.frames();
            }
        }

        assert!(total_frames > 0, "Decoded zero frames from opus file!");
        println!("Successfully decoded {} frames of Opus audio", total_frames);
    }

    #[test]
    fn test_decode_aac_file() {
        let file_path = "/tmp/test_startup.m4a";
        if !Path::new(file_path).exists() {
            eprintln!("Skipping test_decode_aac_file because {file_path} doesn't exist");
            return;
        }

        let file = File::open(file_path).expect("failed to open m4a file");
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("m4a");

        let mut probed = symphonia_default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .expect("failed to probe m4a file");

        let track = probed
            .format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .expect("no valid track");

        assert_eq!(track.codec_params.codec, CODEC_TYPE_AAC);
        let track_id = track.id;
        let codec_params = track.codec_params.clone();

        let mut decoder = get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .expect("failed to create aac decoder");

        let mut total_frames = 0;
        while let Ok(packet) = probed.format.next_packet() {
            if packet.track_id() == track_id {
                let decoded = decoder
                    .decode(&packet)
                    .expect("failed to decode aac packet");
                total_frames += decoded.frames();
            }
        }

        assert!(total_frames > 0, "Decoded zero frames from aac file!");
        println!("Successfully decoded {} frames of AAC audio", total_frames);
    }

    #[test]
    fn read_seek_source_with_len_reports_length() {
        let cursor = std::io::Cursor::new(vec![1u8, 2, 3, 4, 5]);
        let without_len = ReadSeekSource::new(cursor.clone());
        assert_eq!(without_len.byte_len(), None);

        let with_len = ReadSeekSource::with_len(cursor, Some(5));
        assert_eq!(with_len.byte_len(), Some(5));
    }

    #[test]
    fn fsio_media_source_uses_stream_len_without_seeking() {
        struct LenStream {
            inner: std::io::Cursor<Vec<u8>>,
            seeks: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        }
        impl Read for LenStream {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.inner.read(buf)
            }
        }
        impl Seek for LenStream {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                self.seeks
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.inner.seek(pos)
            }
        }
        impl std::io::Write for LenStream {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Ok(0)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl FileStream for LenStream {
            fn sync_all(&mut self) -> Result<(), fsio::FileIoError> {
                Ok(())
            }
            fn len(&self) -> Option<u64> {
                Some(self.inner.get_ref().len() as u64)
            }
        }

        let seeks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = FsioMediaSource::new(Box::new(LenStream {
            inner: std::io::Cursor::new(vec![0u8; 42]),
            seeks: seeks.clone(),
        }));
        assert_eq!(source.byte_len(), Some(42));
        assert_eq!(seeks.load(std::sync::atomic::Ordering::Relaxed), 0);
    }
}
