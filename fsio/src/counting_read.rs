//! A standard filesystem that counts bytes read per path, for tests that
//! assert how much of a file body an operation reads. An optional hook runs
//! once when a read stream reaches end of file, so a test can modify the file
//! at the exact moment a full sequential read finishes.
use std::{
    collections::HashMap,
    io::{Read, Result as IoResult, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::{
    DirWalk, FileIo, FileIoError, FileStream, FsIo, FsNode, OpenMode, StdFsIo, StorageLocation,
};

/// Shared read tally and end-of-file hooks for one counting filesystem.
#[derive(Clone, Default)]
pub struct ReadCounter {
    state: Arc<Mutex<CountState>>,
}

#[derive(Default)]
struct CountState {
    bytes: HashMap<PathBuf, u64>,
    hooks: HashMap<PathBuf, Box<dyn FnOnce() + Send>>,
}

impl ReadCounter {
    /// Total bytes read from `path` through streams and whole-file reads.
    pub fn bytes_read(&self, path: &Path) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .bytes
            .get(path)
            .copied()
            .unwrap_or(0)
    }

    /// Run `hook` once, when the next read stream for `path` reaches EOF.
    pub fn arm_eof_hook(&self, path: &Path, hook: impl FnOnce() + Send + 'static) {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .hooks
            .insert(path.to_owned(), Box::new(hook));
    }

    fn add(&self, path: &Path, bytes: u64) {
        *self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .bytes
            .entry(path.to_owned())
            .or_insert(0) += bytes;
    }

    fn take_hook(&self, path: &Path) -> Option<Box<dyn FnOnce() + Send>> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .hooks
            .remove(path)
    }
}

/// The standard filesystem with a [`ReadCounter`] attached.
pub fn counting_reads() -> (FsIo, ReadCounter) {
    let counter = ReadCounter::default();
    let io = CountingIo {
        inner: StdFsIo::new(),
        counter: counter.clone(),
    };
    (
        FsIo {
            inner: Arc::new(io),
        },
        counter,
    )
}

struct CountingIo {
    inner: StdFsIo,
    counter: ReadCounter,
}

impl CountingIo {
    fn wrap(
        &self,
        stream: Box<dyn FileStream>,
        path: &Path,
        mode: OpenMode,
    ) -> Box<dyn FileStream> {
        if !mode.reads() {
            return stream;
        }
        Box::new(CountingStream {
            inner: stream,
            path: path.to_owned(),
            counter: self.counter.clone(),
            reached_eof: false,
        })
    }
}

struct CountingStream {
    inner: Box<dyn FileStream>,
    path: PathBuf,
    counter: ReadCounter,
    reached_eof: bool,
}

impl Read for CountingStream {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        let count = self.inner.read(buf)?;
        self.counter.add(&self.path, count as u64);
        if count == 0 && !self.reached_eof {
            self.reached_eof = true;
            if let Some(hook) = self.counter.take_hook(&self.path) {
                hook();
            }
        }
        Ok(count)
    }
}

impl Seek for CountingStream {
    fn seek(&mut self, pos: SeekFrom) -> IoResult<u64> {
        self.inner.seek(pos)
    }
}

impl Write for CountingStream {
    fn write(&mut self, buf: &[u8]) -> IoResult<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> IoResult<()> {
        self.inner.flush()
    }
}

impl FileStream for CountingStream {
    fn sync_all(&mut self) -> Result<(), FileIoError> {
        self.inner.sync_all()
    }
}

#[async_trait]
impl FileIo for CountingIo {
    fn name(&self) -> &'static str {
        "Std with counted reads"
    }

    fn storage(&self) -> StorageLocation {
        self.inner.storage()
    }

    fn open(&self, path: &Path, open_mode: OpenMode) -> Result<Box<dyn FileStream>, FileIoError> {
        let stream = self.inner.open(path, open_mode)?;
        Ok(self.wrap(stream, path, open_mode))
    }

    fn open_with_size(
        &self,
        path: &Path,
        open_mode: OpenMode,
        known_size: Option<u64>,
    ) -> Result<Box<dyn FileStream>, FileIoError> {
        let stream = self.inner.open_with_size(path, open_mode, known_size)?;
        Ok(self.wrap(stream, path, open_mode))
    }

    async fn open_async(
        &self,
        path: &Path,
        open_mode: OpenMode,
    ) -> Result<Box<dyn FileStream>, FileIoError> {
        let stream = self.inner.open_async(path, open_mode).await?;
        Ok(self.wrap(stream, path, open_mode))
    }

    async fn open_with_size_async(
        &self,
        path: &Path,
        open_mode: OpenMode,
        known_size: Option<u64>,
    ) -> Result<Box<dyn FileStream>, FileIoError> {
        let stream = self
            .inner
            .open_with_size_async(path, open_mode, known_size)
            .await?;
        Ok(self.wrap(stream, path, open_mode))
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileIoError> {
        let bytes = self.inner.read(path)?;
        self.counter.add(path, bytes.len() as u64);
        Ok(bytes)
    }

    fn read_to_string(&self, path: &Path) -> Result<String, FileIoError> {
        let text = self.inner.read_to_string(path)?;
        self.counter.add(path, text.len() as u64);
        Ok(text)
    }

    async fn write(&self, path: &Path, contents: &[u8]) -> Result<(), FileIoError> {
        self.inner.write(path, contents).await
    }

    async fn write_string(&self, path: &Path, contents: &str) -> Result<(), FileIoError> {
        self.inner.write_string(path, contents).await
    }

    async fn create_dir(&self, parent: &Path, name: &str) -> Result<PathBuf, FileIoError> {
        self.inner.create_dir(parent, name).await
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), FileIoError> {
        self.inner.create_dir_all(path)
    }

    async fn read_dir(&self, path: &Path) -> Result<Vec<FsNode>, FileIoError> {
        self.inner.read_dir(path).await
    }

    async fn remove_file(&self, path: &Path) -> Result<(), FileIoError> {
        self.inner.remove_file(path).await
    }

    async fn rename_file(&self, from: &Path, to: &Path) -> Result<(), FileIoError> {
        self.inner.rename_file(from, to).await
    }

    async fn remove_dir_all(&self, path: &Path) -> Result<(), FileIoError> {
        self.inner.remove_dir_all(path).await
    }

    fn walk_dir(
        &self,
        path: &Path,
        follow_links: bool,
        cancel: Option<&CancellationToken>,
    ) -> Result<DirWalk, FileIoError> {
        self.inner.walk_dir(path, follow_links, cancel)
    }

    fn exists(&self, path: &Path) -> Result<bool, FileIoError> {
        self.inner.exists(path)
    }

    fn entry_exists(&self, path: &Path) -> Result<bool, FileIoError> {
        self.inner.entry_exists(path)
    }

    async fn is_file(&self, path: &Path) -> Result<bool, FileIoError> {
        self.inner.is_file(path).await
    }

    async fn is_dir(&self, path: &Path) -> Result<bool, FileIoError> {
        self.inner.is_dir(path).await
    }

    fn canonicalize_path(&self, path: &Path) -> Result<PathBuf, FileIoError> {
        self.inner.canonicalize_path(path)
    }

    fn canonicalize_path_str(&self, path: &str) -> Result<PathBuf, FileIoError> {
        self.inner.canonicalize_path_str(path)
    }

    fn canonicalize(&self, path: &Path) -> Result<FsNode, FileIoError> {
        self.inner.canonicalize(path)
    }

    fn canonicalize_str(&self, path: &str) -> Result<FsNode, FileIoError> {
        self.inner.canonicalize_str(path)
    }

    fn modified_time(&self, path: &Path) -> Result<u64, FileIoError> {
        self.inner.modified_time(path)
    }

    fn change_token(&self, path: &Path) -> Result<Option<String>, FileIoError> {
        self.inner.change_token(path)
    }

    async fn ensure_file(&self, path: &Path) -> Result<FsNode, FileIoError> {
        self.inner.ensure_file(path).await
    }

    async fn ensure_directory(&self, path: &Path) -> Result<FsNode, FileIoError> {
        self.inner.ensure_directory(path).await
    }
}
