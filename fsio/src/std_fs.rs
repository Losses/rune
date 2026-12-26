use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use tokio::fs;
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

use super::{
    DirEntryDetails, DirWalk, EntryKind, FileIo, FileIoError, FileStream, FsNode, OpenMode,
    StorageLocation,
};
use std::fs as std_fs;
use std::io::Error;
use std::io::ErrorKind;
use std::time as std_time;
use tokio::task;

fn metadata_times(metadata: &std_fs::Metadata) -> (Option<u64>, Option<String>) {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std_time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs());
    let token = modified.and_then(|secs| {
        let now = std_time::SystemTime::now()
            .duration_since(std_time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        crate::modification_time_token(secs, now)
    });
    (modified, token)
}

/// The canonical form of `path` with its metadata, or `InvalidPath` when that
/// form is not valid Unicode.
fn canonical_node(path: &Path) -> Result<FsNode, FileIoError> {
    let path = dunce::canonicalize(path).map_err(FileIoError::Io)?;
    let metadata = std_fs::metadata(&path)?;
    let (modified_time, change_token) = metadata_times(&metadata);
    Ok(FsNode {
        filename: path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or(FileIoError::InvalidPath)?
            .to_string(),
        raw_path: path.to_str().ok_or(FileIoError::InvalidPath)?.to_string(),
        path,
        is_dir: metadata.is_dir(),
        is_file: metadata.is_file(),
        size: metadata.len(),
        modified_time,
        change_token,
    })
}

/// [`canonical_node`] on a blocking thread, for async callers.
async fn canonical_node_async(path: &Path) -> Result<FsNode, FileIoError> {
    let path = path.to_path_buf();
    task::spawn_blocking(move || canonical_node(&path))
        .await
        .map_err(|error| FileIoError::Io(Error::other(error)))?
}

/// The entries directly inside `dir`, leaving out any whose path is not valid
/// Unicode.
fn list_nodes(dir: &Path) -> Result<Vec<FsNode>, FileIoError> {
    let mut nodes = Vec::new();
    for entry in std_fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_name = entry.file_name();
        let (Some(filename), Some(raw_path)) = (file_name.to_str(), path.to_str()) else {
            log::warn!("Skipped {path:?}: its path is not valid Unicode");
            continue;
        };
        let file_type = entry.file_type()?;
        let (is_dir, is_file, size, modified_time, change_token) = if file_type.is_dir() {
            (true, false, 0, None, None)
        } else if file_type.is_symlink() {
            let metadata = match std_fs::metadata(&path) {
                Ok(metadata) => metadata,
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::NotFound | ErrorKind::PermissionDenied
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let dir = metadata.is_dir();
            let (modified_time, change_token) = metadata_times(&metadata);
            (
                dir,
                metadata.is_file(),
                if dir { 0 } else { metadata.len() },
                modified_time,
                change_token,
            )
        } else {
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::NotFound | ErrorKind::PermissionDenied
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let (modified_time, change_token) = metadata_times(&metadata);
            (
                false,
                metadata.is_file(),
                metadata.len(),
                modified_time,
                change_token,
            )
        };
        nodes.push(FsNode {
            filename: filename.to_string(),
            raw_path: raw_path.to_string(),
            path,
            is_dir,
            is_file,
            size,
            modified_time,
            change_token,
        });
    }
    Ok(nodes)
}

/// The entries of `dir` with their details. A link counts as what it points
/// to; one whose target is gone is listed as [`EntryKind::Other`]. An entry
/// removed while the directory is read is left out.
fn list_details(dir: &Path) -> Result<Vec<DirEntryDetails>, FileIoError> {
    let mut details = Vec::new();
    for entry in std_fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            log::warn!("Skipped {path:?}: its path is not valid Unicode");
            continue;
        };
        if path.to_str().is_none() {
            log::warn!("Skipped {path:?}: its path is not valid Unicode");
            continue;
        }
        let own = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let target = if own.file_type().is_symlink() {
            std_fs::metadata(&path).ok()
        } else {
            None
        };
        let shown = target.as_ref().unwrap_or(&own);
        let kind = if shown.is_dir() {
            EntryKind::Directory
        } else if shown.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        details.push(DirEntryDetails {
            hidden: is_hidden(&name, &own),
            size: if kind == EntryKind::File {
                shown.len()
            } else {
                0
            },
            modified: shown
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std_time::UNIX_EPOCH).ok())
                .map(|age| age.as_secs()),
            name,
            path,
            kind,
        });
    }
    Ok(details)
}

/// Whether the platform's file browser hides an entry: a leading dot on
/// Unix-like systems, the hidden flag on macOS and iOS as well, and the hidden
/// attribute on Windows.
fn is_hidden(name: &str, metadata: &std_fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        let _ = name;
        metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use std::os::darwin::fs::MetadataExt;
        const UF_HIDDEN: u32 = 0x8000;
        name.starts_with('.') || metadata.st_flags() & UF_HIDDEN != 0
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    {
        let _ = metadata;
        name.starts_with('.')
    }
}

pub(crate) struct StdFsIo;

impl StdFsIo {
    pub(crate) fn new() -> Self {
        Self
    }
}

#[async_trait]
impl FileIo for StdFsIo {
    fn name(&self) -> &'static str {
        "Std"
    }

    fn storage(&self) -> StorageLocation {
        StorageLocation::Local
    }

    fn open(&self, path: &Path, open_mode: OpenMode) -> Result<Box<dyn FileStream>, FileIoError> {
        let mut options = OpenOptions::new();
        options.read(open_mode.reads());
        options.write(open_mode.writes());
        options.append(open_mode.appends());
        options.truncate(open_mode.truncates());
        options.create(open_mode.creates());

        let file = options.open(path)?;
        Ok(Box::new(file))
    }

    async fn open_async(
        &self,
        path: &Path,
        open_mode: OpenMode,
    ) -> Result<Box<dyn FileStream>, FileIoError> {
        let mut options = fs::OpenOptions::new();
        options.read(open_mode.reads());
        options.write(open_mode.writes());
        options.append(open_mode.appends());
        options.truncate(open_mode.truncates());
        options.create(open_mode.creates());

        let file = options.open(path).await?;
        Ok(Box::new(file.into_std().await))
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileIoError> {
        std_fs::read(path).map_err(FileIoError::Io)
    }

    fn read_to_string(&self, path: &Path) -> Result<String, FileIoError> {
        std_fs::read_to_string(path).map_err(FileIoError::Io)
    }

    async fn write(&self, path: &Path, contents: &[u8]) -> Result<(), FileIoError> {
        fs::write(path, contents).await.map_err(FileIoError::Io)
    }

    async fn write_string(&self, path: &Path, contents: &str) -> Result<(), FileIoError> {
        fs::write(path, contents).await.map_err(FileIoError::Io)
    }

    async fn create_dir(&self, parent: &Path, name: &str) -> Result<PathBuf, FileIoError> {
        let new_path = parent.join(name);
        fs::create_dir(&new_path).await?;
        Ok(new_path)
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), FileIoError> {
        std_fs::create_dir_all(path).map_err(FileIoError::Io)
    }

    async fn read_dir(&self, path: &Path) -> Result<Vec<FsNode>, FileIoError> {
        let path = path.to_path_buf();
        task::spawn_blocking(move || list_nodes(&path))
            .await
            .map_err(|error| FileIoError::Io(Error::other(error)))?
    }

    async fn read_dir_details(&self, path: &Path) -> Result<Vec<DirEntryDetails>, FileIoError> {
        let path = path.to_path_buf();
        task::spawn_blocking(move || list_details(&path))
            .await
            .map_err(|error| FileIoError::Io(Error::other(error)))?
    }

    async fn remove_file(&self, path: &Path) -> Result<(), FileIoError> {
        fs::remove_file(path).await.map_err(FileIoError::Io)
    }

    async fn rename_file(&self, from: &Path, to: &Path) -> Result<(), FileIoError> {
        if from.parent() != to.parent() || !fs::metadata(from).await?.is_file() {
            return Err(FileIoError::InvalidPath);
        }
        fs::rename(from, to).await?;
        #[cfg(unix)]
        {
            let parent = to.parent().ok_or(FileIoError::InvalidPath)?;
            let directory = fs::File::open(parent).await?;
            directory.sync_all().await?;
        }
        Ok(())
    }

    async fn rename_entry(&self, from: &Path, to: &Path) -> Result<(), FileIoError> {
        if from.parent() != to.parent() {
            return Err(FileIoError::InvalidPath);
        }
        // rename replaces an existing file on Unix, so a taken name is
        // checked first. Another program creating the name in between is
        // the one case this cannot rule out.
        if fs::symlink_metadata(to).await.is_ok() {
            return Err(FileIoError::Io(Error::from(ErrorKind::AlreadyExists)));
        }
        fs::rename(from, to).await.map_err(FileIoError::Io)
    }

    async fn remove_dir_all(&self, path: &Path) -> Result<(), FileIoError> {
        fs::remove_dir_all(path).await.map_err(FileIoError::Io)
    }

    fn walk_dir(
        &self,
        path: &Path,
        follow_links: bool,
        cancel: Option<&CancellationToken>,
    ) -> Result<DirWalk, FileIoError> {
        let mut walk = DirWalk::default();
        let mut entries = WalkDir::new(path).follow_links(follow_links).into_iter();
        while let Some(entry) = entries.next() {
            if cancel.is_some_and(|token| token.is_cancelled()) {
                return Err(FileIoError::Cancelled);
            }
            let entry = match entry {
                Ok(entry) => entry,
                // A root that is missing or cannot be read would otherwise
                // look like an empty folder.
                Err(error) if error.depth() == 0 => return Err(FileIoError::Io(error.into())),
                Err(_) => continue,
            };
            let (filename, raw_path) = match (entry.file_name().to_str(), entry.path().to_str()) {
                (Some(filename), Some(raw_path)) => (filename.to_owned(), raw_path.to_owned()),
                _ => {
                    // walkdir enters a root that links to a directory even without
                    // follow_links, and that entry does not report itself as one.
                    if entry.depth() == 0 || entry.file_type().is_dir() {
                        entries.skip_current_dir();
                    }
                    walk.skipped.push(entry.into_path());
                    continue;
                }
            };
            let (is_dir, is_file, size, modified_time, change_token) = if entry.file_type().is_dir()
            {
                (true, false, 0, None, None)
            } else {
                let metadata = if entry.file_type().is_symlink() {
                    if follow_links {
                        std_fs::metadata(entry.path())
                    } else {
                        std_fs::metadata(entry.path())
                            .and_then(|_| entry.metadata().map_err(Error::from))
                    }
                } else {
                    entry.metadata().map_err(Error::from)
                };
                let metadata = match metadata {
                    Ok(metadata) => metadata,
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::NotFound | ErrorKind::PermissionDenied
                        ) =>
                    {
                        continue;
                    }
                    Err(error) => return Err(FileIoError::Io(error)),
                };
                let dir = metadata.is_dir();
                let (modified_time, change_token) = metadata_times(&metadata);
                (
                    dir,
                    metadata.is_file(),
                    if dir { 0 } else { metadata.len() },
                    modified_time,
                    change_token,
                )
            };
            walk.nodes.push(FsNode {
                filename,
                raw_path,
                path: entry.into_path(),
                is_dir,
                is_file,
                size,
                modified_time,
                change_token,
            });
        }
        Ok(walk)
    }

    fn exists(&self, path: &Path) -> Result<bool, FileIoError> {
        Ok(std_fs::exists(path)?)
    }

    fn entry_exists(&self, path: &Path) -> Result<bool, FileIoError> {
        match std_fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    async fn is_file(&self, path: &Path) -> Result<bool, FileIoError> {
        let metadata = fs::metadata(path).await?;
        Ok(metadata.is_file())
    }

    async fn is_dir(&self, path: &Path) -> Result<bool, FileIoError> {
        let metadata = fs::metadata(path).await?;
        Ok(metadata.is_dir())
    }

    fn canonicalize_path(&self, path: &Path) -> Result<PathBuf, FileIoError> {
        dunce::canonicalize(path).map_err(FileIoError::Io)
    }

    fn canonicalize_path_str(&self, path: &str) -> Result<PathBuf, FileIoError> {
        dunce::canonicalize(path).map_err(FileIoError::Io)
    }

    fn canonicalize(&self, path: &Path) -> Result<FsNode, FileIoError> {
        canonical_node(path)
    }

    fn canonicalize_str(&self, path: &str) -> Result<FsNode, FileIoError> {
        let path = self.canonicalize_path_str(path)?;
        let metadata = std_fs::metadata(&path)?;
        let (modified_time, change_token) = metadata_times(&metadata);
        Ok(FsNode {
            filename: path
                .file_name()
                .and_then(OsStr::to_str)
                .ok_or(FileIoError::InvalidPath)?
                .to_string(),
            raw_path: path.to_str().ok_or(FileIoError::InvalidPath)?.to_string(),
            path,
            is_dir: metadata.is_dir(),
            is_file: metadata.is_file(),
            size: metadata.len(),
            modified_time,
            change_token,
        })
    }

    fn modified_time(&self, path: &Path) -> Result<u64, FileIoError> {
        let modified = std_fs::metadata(path)?
            .modified()?
            .duration_since(std_time::UNIX_EPOCH)
            .unwrap_or_default();
        Ok(modified.as_secs())
    }

    async fn ensure_file(&self, path: &Path) -> Result<FsNode, FileIoError> {
        if !fs::try_exists(path).await? {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).await?;
            }
            self.write(path, &[]).await?;
        }
        canonical_node_async(path).await
    }

    async fn ensure_directory(&self, path: &Path) -> Result<FsNode, FileIoError> {
        if !fs::try_exists(path).await? {
            fs::create_dir_all(path).await?;
        }
        canonical_node_async(path).await
    }
}

#[cfg(test)]
mod tests {
    use super::StdFsIo;
    use crate::{FileIo, FileIoError};
    use std::fs;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn read_dir_and_walk_dir_return_expected_nodes_and_sizes() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("album");
        fs::create_dir(&nested).unwrap();
        let top_file = root.path().join("cover.jpg");
        let track = nested.join("01.flac");
        fs::write(&top_file, b"12345").unwrap();
        fs::write(&track, b"abcdefghij").unwrap();

        let io = StdFsIo::new();

        let mut direct = io.read_dir(root.path()).await.unwrap();
        direct.sort_by(|a, b| a.filename.cmp(&b.filename));
        assert_eq!(direct.len(), 2);
        assert_eq!(direct[0].filename, "album");
        assert!(direct[0].is_dir);
        assert!(!direct[0].is_file);
        assert_eq!(direct[0].path, nested);
        assert_eq!(direct[1].filename, "cover.jpg");
        assert!(direct[1].is_file);
        assert!(!direct[1].is_dir);
        assert_eq!(direct[1].size, 5);
        assert_eq!(direct[1].path, top_file);

        let walk = io.walk_dir(root.path(), false, None).unwrap();
        assert!(walk.skipped.is_empty());
        let album_node = walk
            .nodes
            .iter()
            .find(|node| node.path == nested)
            .expect("album directory listed");
        assert!(album_node.is_dir);
        assert!(!album_node.is_file);
        assert_eq!(album_node.size, 0);

        let track_node = walk
            .nodes
            .iter()
            .find(|node| node.path == track)
            .expect("nested track listed");
        assert!(track_node.is_file);
        assert!(!track_node.is_dir);
        assert_eq!(track_node.size, 10);
        assert_eq!(track_node.raw_path, track.to_str().unwrap());

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            io.walk_dir(root.path(), false, Some(&cancelled)),
            Err(FileIoError::Cancelled)
        ));
    }

    #[test]
    fn list_nodes_reports_zero_size_for_directories_and_file_size_for_files() {
        let root = tempfile::tempdir().unwrap();
        let subdir = root.path().join("subdir");
        fs::create_dir(&subdir).unwrap();
        let file = root.path().join("track.flac");
        fs::write(&file, b"hello").unwrap();

        let mut nodes = super::list_nodes(root.path()).unwrap();
        nodes.sort_by(|a, b| a.filename.cmp(&b.filename));

        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].filename, "subdir");
        assert!(nodes[0].is_dir);
        assert!(!nodes[0].is_file);
        assert_eq!(nodes[0].size, 0);

        assert_eq!(nodes[1].filename, "track.flac");
        assert!(nodes[1].is_file);
        assert!(!nodes[1].is_dir);
        assert_eq!(nodes[1].size, 5);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn read_dir_and_walk_dir_skip_broken_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let target_root = tempfile::tempdir().unwrap();
        let valid = root.path().join("valid.flac");
        fs::write(&valid, b"audio").unwrap();
        let broken = root.path().join("broken.flac");
        std::os::unix::fs::symlink(root.path().join("missing-target.flac"), &broken).unwrap();
        let target_dir = target_root.path().join("linked-dir");
        fs::create_dir(&target_dir).unwrap();
        let dir_link = root.path().join("dir-link");
        std::os::unix::fs::symlink(&target_dir, &dir_link).unwrap();
        let file_link = root.path().join("file-link.flac");
        std::os::unix::fs::symlink(&valid, &file_link).unwrap();

        let io = StdFsIo::new();

        let direct = io.read_dir(root.path()).await.unwrap();
        assert_eq!(direct.len(), 3);
        assert!(direct.iter().any(|node| node.path == valid));
        assert!(direct.iter().any(|node| node.path == dir_link));
        assert!(direct.iter().any(|node| node.path == file_link));
        assert!(!direct.iter().any(|node| node.path == broken));

        let walk = io.walk_dir(root.path(), false, None).unwrap();
        assert!(walk.nodes.iter().any(|node| node.path == valid));
        assert!(!walk.nodes.iter().any(|node| node.path == broken));
        let dir_link_node = walk
            .nodes
            .iter()
            .find(|node| node.path == dir_link)
            .expect("valid dir symlink listed");
        assert!(!dir_link_node.is_dir);
        assert!(!dir_link_node.is_file);
        let file_link_node = walk
            .nodes
            .iter()
            .find(|node| node.path == file_link)
            .expect("valid file symlink listed");
        assert!(!file_link_node.is_dir);
        assert!(!file_link_node.is_file);

        let walk_follow = io.walk_dir(root.path(), true, None).unwrap();
        assert!(walk_follow.nodes.iter().any(|node| node.path == valid));
        assert!(!walk_follow.nodes.iter().any(|node| node.path == broken));
        let dir_link_follow = walk_follow
            .nodes
            .iter()
            .find(|node| node.path == dir_link)
            .expect("followed dir symlink listed");
        assert!(dir_link_follow.is_dir);
        assert!(!dir_link_follow.is_file);
        assert_eq!(dir_link_follow.size, 0);
        let file_link_follow = walk_follow
            .nodes
            .iter()
            .find(|node| node.path == file_link)
            .expect("followed file symlink listed");
        assert!(file_link_follow.is_file);
        assert!(!file_link_follow.is_dir);
        assert_eq!(file_link_follow.size, 5);
    }
}
