//! A standard filesystem whose walk reports entries slowly, like a remote
//! listing over a slow link.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::{
    DirWalk, FileIo, FileIoError, FileStream, FsIo, FsNode, OpenMode, StdFsIo, StorageLocation,
};

/// The standard filesystem, except that a walk yields `entries` synthetic
/// audio files under the walked path, waiting `entry_delay` before each.
pub fn slow_walks(entry_delay: Duration, entries: usize) -> FsIo {
    FsIo {
        inner: Arc::new(SlowWalkIo {
            inner: StdFsIo::new(),
            entry_delay,
            entries,
        }),
    }
}

struct SlowWalkIo {
    inner: StdFsIo,
    entry_delay: Duration,
    entries: usize,
}

#[async_trait]
impl FileIo for SlowWalkIo {
    fn name(&self) -> &'static str {
        "Std with slow walks"
    }

    fn storage(&self) -> StorageLocation {
        self.inner.storage()
    }

    fn open(&self, path: &Path, open_mode: OpenMode) -> Result<Box<dyn FileStream>, FileIoError> {
        self.inner.open(path, open_mode)
    }

    fn open_with_size(
        &self,
        path: &Path,
        open_mode: OpenMode,
        known_size: Option<u64>,
    ) -> Result<Box<dyn FileStream>, FileIoError> {
        self.inner.open_with_size(path, open_mode, known_size)
    }

    async fn open_async(
        &self,
        path: &Path,
        open_mode: OpenMode,
    ) -> Result<Box<dyn FileStream>, FileIoError> {
        self.inner.open_async(path, open_mode).await
    }

    async fn open_with_size_async(
        &self,
        path: &Path,
        open_mode: OpenMode,
        known_size: Option<u64>,
    ) -> Result<Box<dyn FileStream>, FileIoError> {
        self.inner
            .open_with_size_async(path, open_mode, known_size)
            .await
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileIoError> {
        self.inner.read(path)
    }

    fn read_to_string(&self, path: &Path) -> Result<String, FileIoError> {
        self.inner.read_to_string(path)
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

    async fn remove_dir_all(&self, path: &Path) -> Result<(), FileIoError> {
        self.inner.remove_dir_all(path).await
    }

    fn walk_dir(
        &self,
        path: &Path,
        _follow_links: bool,
        cancel: Option<&CancellationToken>,
    ) -> Result<DirWalk, FileIoError> {
        let mut walk = DirWalk::default();
        for index in 0..self.entries {
            thread::sleep(self.entry_delay);
            if cancel.is_some_and(|token| token.is_cancelled()) {
                return Err(FileIoError::Cancelled);
            }
            let filename = format!("track{index}.mp3");
            let node_path = path.join(&filename);
            walk.nodes.push(FsNode {
                raw_path: node_path.to_string_lossy().into_owned(),
                path: node_path,
                filename,
                is_dir: false,
                is_file: true,
                size: 0,
                modified_time: None,
                change_token: None,
            });
        }
        Ok(walk)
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
