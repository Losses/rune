//! Storage implementations for reading and writing to a temporary file. If the content length is
//! known, the buffer size will be initialized to the content length, but the buffer will expand
//! beyond that if required.

use std::ffi::OsString;
use std::fmt::Debug;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::path::PathBuf;
use std::sync::Arc;

use educe::Educe;
pub use tempfile;
use tempfile::{NamedTempFile, TempPath};

use super::StorageProvider;
use crate::WrapIoResult;

type TempfileFnType = Arc<dyn Fn() -> io::Result<NamedTempFile> + Send + Sync + 'static>;

#[derive(Clone, Educe)]
#[educe(Debug)]
struct TempfileFn(#[educe(Debug = false)] TempfileFnType);

/// Creates a [`TempStorageReader`] backed by a temporary file
#[derive(Default, Clone, Debug)]
pub struct TempStorageProvider {
    storage_dir: Option<PathBuf>,
    prefix: Option<OsString>,
    tempfile_fn: Option<TempfileFn>,
}

impl TempStorageProvider {
    /// Creates a new [`TempStorageProvider`] that creates temporary files in the OS-specific
    /// default location.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a new [`TempStorageProvider`] that creates temporary files in the specified
    /// location.
    pub fn new_in<T>(path: T) -> Self
    where
        T: Into<PathBuf>,
    {
        Self {
            storage_dir: Some(path.into()),
            tempfile_fn: None,
            prefix: None,
        }
    }

    /// Creates a new [`TempStorageProvider`] that creates temporary files using the specified
    /// filename prefix.
    pub fn with_prefix<T>(prefix: T) -> Self
    where
        T: Into<OsString>,
    {
        Self {
            storage_dir: None,
            tempfile_fn: None,
            prefix: Some(prefix.into()),
        }
    }

    /// Creates a new [`TempStorageProvider`] that creates temporary files in the specified location
    /// using the specified filename prefix.
    pub fn with_prefix_in<S, P>(prefix: S, path: P) -> Self
    where
        S: Into<OsString>,
        P: Into<PathBuf>,
    {
        Self {
            storage_dir: Some(path.into()),
            tempfile_fn: None,
            prefix: Some(prefix.into()),
        }
    }

    /// Creates a new [`TempStorageProvider`] with a custom [`tempfile::NamedTempFile`]
    /// builder.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use stream_download::storage::temp::{TempStorageProvider, tempfile};
    ///
    /// TempStorageProvider::with_tempfile_builder(|| {
    ///     tempfile::Builder::new().suffix("testfile").tempfile()
    /// });
    /// ```
    pub fn with_tempfile_builder<F: Fn() -> io::Result<NamedTempFile> + Send + Sync + 'static>(
        builder: F,
    ) -> Self {
        Self {
            storage_dir: None,
            prefix: None,
            tempfile_fn: Some(TempfileFn(Arc::new(builder))),
        }
    }
}

impl StorageProvider for TempStorageProvider {
    type Reader = TempStorageReader;
    type Writer = TempStorageWriter;

    fn into_reader_writer(
        self,
        _content_length: Option<u64>,
    ) -> io::Result<(Self::Reader, Self::Writer)> {
        let tempfile = if let Some(tempfile_fn) = self.tempfile_fn {
            (tempfile_fn.0)()
        } else {
            let mut builder = tempfile::Builder::new();
            let mut builder_mut = &mut builder;
            if let Some(prefix) = &self.prefix {
                builder_mut = builder_mut.prefix(prefix);
            }
            self.storage_dir.map_or_else(
                || builder_mut.tempfile(),
                |dir| builder_mut.tempfile_in(dir),
            )
        }
        .wrap_err("error creating temp file")?;

        let writer_file = tempfile.reopen().wrap_err("error reopening temp file")?;
        let (reader_file, temp_path) = tempfile.into_parts();
        let temp_path = Arc::new(temp_path);
        let reader = TempStorageReader {
            reader: BufReader::with_capacity(64 * 1024, reader_file),
            position: 0,
            _temp_path: temp_path.clone(),
        };
        let writer = TempStorageWriter {
            writer: BufWriter::with_capacity(64 * 1024, writer_file),
            position: 0,
            _temp_path: temp_path,
        };
        Ok((reader, writer))
    }
}

/// Reader created by a [`TempStorageProvider`]. Reads from a temporary file.
#[derive(Debug)]
pub struct TempStorageReader {
    reader: BufReader<File>,
    position: u64,
    _temp_path: Arc<TempPath>,
}

/// Writer created by a [`TempStorageProvider`]. Writes to a temporary file.
#[derive(Debug)]
pub struct TempStorageWriter {
    writer: BufWriter<File>,
    position: u64,
    _temp_path: Arc<TempPath>,
}

impl Write for TempStorageWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.writer.write(buf)?;
        self.position += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

impl Seek for TempStorageWriter {
    fn seek(&mut self, position: io::SeekFrom) -> io::Result<u64> {
        if position == io::SeekFrom::Current(0) {
            return Ok(self.position);
        }
        let new_pos = self.writer.seek(position)?;
        self.position = new_pos;
        Ok(new_pos)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.position)
    }
}

impl Read for TempStorageReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let bytes_read = self.reader.read(buf)?;
        self.position += bytes_read as u64;
        Ok(bytes_read)
    }
}

impl Seek for TempStorageReader {
    fn seek(&mut self, position: io::SeekFrom) -> io::Result<u64> {
        if position == io::SeekFrom::Current(0) {
            return Ok(self.position);
        }
        let new_pos = self.reader.seek(position)?;
        self.position = new_pos;
        Ok(new_pos)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek, SeekFrom, Write};

    use super::TempStorageProvider;
    use crate::storage::StorageProvider;

    #[test]
    #[expect(clippy::seek_from_current)]
    fn temp_storage_reader_tracks_stream_position_across_reads_and_seeks() {
        let (mut reader, mut writer) = TempStorageProvider::new()
            .into_reader_writer(None)
            .expect("create temp storage");
        let payload: Vec<u8> = (0u8..=199).collect();
        writer.write_all(&payload).expect("write payload");
        writer.flush().expect("flush payload");

        assert_eq!(reader.stream_position().expect("initial position"), 0);

        let mut buf = [0u8; 32];
        reader.read_exact(&mut buf).expect("read first chunk");
        assert_eq!(&buf, &payload[0..32]);
        assert_eq!(reader.stream_position().expect("after read"), 32);

        assert_eq!(reader.seek(SeekFrom::Start(100)).expect("seek start"), 100);
        assert_eq!(reader.stream_position().expect("after seek start"), 100);
        reader.read_exact(&mut buf[..10]).expect("read at 100");
        assert_eq!(&buf[..10], &payload[100..110]);
        assert_eq!(reader.stream_position().expect("after read at 100"), 110);

        assert_eq!(
            reader.seek(SeekFrom::Current(-20)).expect("seek current"),
            90
        );
        assert_eq!(reader.stream_position().expect("after seek current"), 90);
        assert_eq!(
            reader.seek(SeekFrom::Current(0)).expect("seek current 0"),
            90
        );
        reader.read_exact(&mut buf[..10]).expect("read at 90");
        assert_eq!(&buf[..10], &payload[90..100]);
        assert_eq!(reader.stream_position().expect("after read at 90"), 100);

        assert_eq!(reader.seek(SeekFrom::End(-15)).expect("seek end"), 185);
        assert_eq!(reader.stream_position().expect("after seek end"), 185);
        let mut tail = Vec::new();
        reader.read_to_end(&mut tail).expect("read tail");
        assert_eq!(tail, payload[185..]);
        assert_eq!(reader.stream_position().expect("after eof"), 200);
    }

    #[test]
    #[expect(clippy::seek_from_current)]
    fn temp_storage_writer_tracks_position_across_buffered_writes_and_seeks() {
        let (mut reader, mut writer) = TempStorageProvider::new()
            .into_reader_writer(None)
            .expect("create temp storage");

        assert_eq!(writer.stream_position().expect("initial position"), 0);
        writer.write_all(b"abcdef").expect("write initial");
        assert_eq!(writer.stream_position().expect("after write"), 6);
        assert_eq!(
            writer.seek(SeekFrom::Current(0)).expect("seek current 0"),
            6
        );

        assert_eq!(writer.seek(SeekFrom::Start(2)).expect("seek start 2"), 2);
        assert_eq!(writer.stream_position().expect("after seek start"), 2);
        writer.write_all(b"XY").expect("overwrite");
        assert_eq!(writer.stream_position().expect("after overwrite"), 4);
        writer.flush().expect("flush");

        let mut out = Vec::new();
        reader.read_to_end(&mut out).expect("read back");
        assert_eq!(&out, b"abXYef");
    }
}
