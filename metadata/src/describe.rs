use std::{
    ffi::OsStr,
    fmt,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use ::fsio::{FsIo, FsNode, OpenMode};

use media_compute::checksum::MediaCrc;

fn to_unix_path_string(path_buf: PathBuf) -> Option<String> {
    let path = path_buf.as_path();
    path.to_str().map(|path_str| {
        if cfg!(windows) || path_str.contains('\\') {
            path_str.replace('\\', "/")
        } else {
            path_str.to_owned()
        }
    })
}

#[derive(Debug, Clone)]
pub struct FileDescription {
    pub lib_path: Option<PathBuf>,
    /// This is only for debug purpose, to show a shorter path
    pub rel_path: PathBuf,
    /// This is the path which is not normalized.
    pub raw_path: String,
    /// This is the path which is normalized by fsio!
    pub actual_path: PathBuf,
    pub file_name: String,
    pub directory: String,
    pub extension: String,
    pub file_hash: Option<String>,
    codec_information: Option<(u32, f64)>,
    pub last_modified: String,
    pub change_token: Option<String>,
    pub raw_node: FsNode,
}

impl FileDescription {
    /// Reads the file once in chunks, updating the cached CRC (`file_hash`)
    /// while streaming every read chunk to `on_chunk` (e.g. a BLAKE3 hasher).
    /// Returns the total byte length read.
    pub fn compute_crc_streaming(
        &mut self,
        fsio: &FsIo,
        mut on_chunk: impl FnMut(&[u8]),
    ) -> Result<u64> {
        let mut reader = fsio.open(&self.raw_node.path, OpenMode::Read)?;
        let mut buffer = [0u8; READ_BUFFER_SIZE];
        let mut crc = MediaCrc::new();
        let mut total_bytes: u64 = 0;

        loop {
            let bytes_read = reader.read(&mut buffer)?;
            if bytes_read == 0 {
                break;
            }
            let chunk = &buffer[..bytes_read];
            crc.update(chunk);
            on_chunk(chunk);
            total_bytes += bytes_read as u64;
        }

        self.file_hash = Some(format!("{:08x}", crc.finalize()));
        Ok(total_bytes)
    }

    pub fn get_crc(&mut self, fsio: &FsIo) -> Result<String> {
        let full_path = match &self.lib_path {
            Some(root_path) => root_path.join(&self.directory).join(&self.file_name),
            None => Path::new(&self.directory).join(&self.file_name),
        };

        if self.file_hash.is_none() {
            let mut reader = fsio.open(&full_path, OpenMode::Read)?;
            let mut buffer = [0u8; READ_BUFFER_SIZE];
            let mut crc = MediaCrc::new();

            loop {
                let bytes_read = reader.read(&mut buffer)?;
                if bytes_read == 0 {
                    break;
                }
                crc.update(&buffer[..bytes_read]);
            }

            let result = format!("{:08x}", crc.finalize());
            self.file_hash = Some(result.clone());
            Ok(result)
        } else if let Some(result) = self.file_hash.clone() {
            Ok(result)
        } else {
            bail!("No file hash found")
        }
    }

    pub fn get_codec_information(&mut self, fsio: &FsIo) -> Result<(u32, f64)> {
        if let Some(info) = self.codec_information {
            return Ok(info);
        }
        let info = get_codec_information_from_node(fsio, &self.raw_node)?;
        self.codec_information = Some(info);
        Ok(info)
    }

    /// Reuse the stream properties collected while reading the track's tags.
    pub fn set_codec_information(&mut self, sample_rate: u32, duration: f64) {
        self.codec_information = Some((sample_rate, duration));
    }
}

pub fn get_codec_information_from_node(fsio: &FsIo, fs_node: &FsNode) -> Result<(u32, f64)> {
    let snapshot = crate::taglib::read_file(fsio, &fs_node.path, crate::taglib::ReadFields::Tags)?;
    let rate = snapshot
        .sample_rate
        .context("Audio stream has no sample rate")?;
    Ok((
        rate,
        snapshot.duration_ms.unwrap_or_default() as f64 / 1000.0,
    ))
}

const READ_BUFFER_SIZE: usize = 64 * 1024;

pub fn describe_file(
    fsio: &FsIo,
    fs_node: &FsNode,
    lib_path: &Option<PathBuf>,
) -> Result<FileDescription> {
    let file_path = fs_node.path.clone();

    let rel_path: PathBuf = match lib_path {
        Some(x) => file_path.strip_prefix(x)?.to_path_buf(),
        None => file_path.to_path_buf(),
    };

    // Get directory
    let directory = match to_unix_path_string(
        rel_path
            .parent()
            .and_then(Path::to_str)
            .map(String::from)
            .unwrap_or_else(|| String::from(""))
            .into(),
    ) {
        Some(x) => x,
        _none => bail!("Failed to convert path to UNIX style: {:#?}", file_path),
    };

    // Get file extension
    let extension = file_path
        .extension()
        .and_then(OsStr::to_str)
        .map(String::from)
        .unwrap_or_else(|| String::from(""));

    // Reuse traversal metadata when the backend already provided it during
    // listing; fall back to backend lookups only for missing fields.
    let last_modified = match fs_node.modified_time {
        Some(seconds) => seconds.to_string(),
        None => fsio.modified_time(&file_path)?.to_string(),
    };
    let change_token = match &fs_node.change_token {
        Some(token) => Some(token.clone()),
        None => fsio.change_token(&file_path)?,
    };

    Ok(FileDescription {
        lib_path: lib_path.clone(),
        rel_path: rel_path.to_path_buf(),
        raw_path: fs_node.raw_path.clone(),
        actual_path: file_path.to_path_buf(),
        file_name: fs_node.filename.clone(),
        directory,
        extension,
        file_hash: None,
        codec_information: None,
        last_modified,
        change_token,
        raw_node: fs_node.clone(),
    })
}

// Helper function to format errors
impl fmt::Display for FileDescription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FileDescription {{ file_name: {}, directory: {}, extension: {}, last_modified: {} }}",
            self.file_name, self.directory, self.extension, self.last_modified
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn compute_crc_streaming_matches_get_crc_across_multiple_chunks() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rune-describe-crc-test-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("sample.flac");
        let payload: Vec<u8> = (0..(READ_BUFFER_SIZE * 3 + 12_345))
            .map(|i| ((i.wrapping_mul(31)) ^ (i >> 3)) as u8)
            .collect();
        fs::write(&path, &payload).expect("write sample");

        let fsio = FsIo::new();
        let node = fsio
            .walk_dir(&dir, false, None)
            .expect("walk temp dir")
            .nodes
            .into_iter()
            .find(|n| n.is_file && n.filename == "sample.flac")
            .expect("sample node");
        let root = Some(dir.clone());
        let mut single_pass = describe_file(&fsio, &node, &root).expect("describe");
        let mut legacy = single_pass.clone();

        let mut streamed = Vec::with_capacity(payload.len());
        let total = single_pass
            .compute_crc_streaming(&fsio, |chunk| streamed.extend_from_slice(chunk))
            .expect("streaming hash");
        let legacy_crc = legacy.get_crc(&fsio).expect("legacy crc");

        let _ = fs::remove_dir_all(&dir);

        assert_eq!(total as usize, payload.len());
        assert_eq!(single_pass.file_hash.as_deref(), Some(legacy_crc.as_str()));
        assert_eq!(streamed, payload);
    }

    #[test]
    fn to_unix_path_string_normalizes_backslashes_only_when_present() {
        assert_eq!(
            to_unix_path_string(PathBuf::from("Artist/Album/Track.flac")).as_deref(),
            Some("Artist/Album/Track.flac")
        );
        assert_eq!(
            to_unix_path_string(PathBuf::from(r"Artist\Album\Track.flac")).as_deref(),
            Some("Artist/Album/Track.flac")
        );
        assert_eq!(to_unix_path_string(PathBuf::from("")).as_deref(), Some(""));
    }

    #[test]
    fn describe_file_skips_backend_stat_when_node_carries_metadata() {
        use ::fsio::{FileIo, FileIoError, FileStream, OpenMode, StorageLocation};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        struct CountingMetaFs {
            modified_calls: Arc<AtomicUsize>,
            token_calls: Arc<AtomicUsize>,
        }

        #[async_trait::async_trait]
        impl FileIo for CountingMetaFs {
            fn name(&self) -> &'static str {
                "CountingMeta"
            }
            fn storage(&self) -> StorageLocation {
                StorageLocation::Remote
            }
            fn open(&self, _: &Path, _: OpenMode) -> Result<Box<dyn FileStream>, FileIoError> {
                Err(FileIoError::NotSupported("open".into()))
            }
            async fn open_async(
                &self,
                _: &Path,
                _: OpenMode,
            ) -> Result<Box<dyn FileStream>, FileIoError> {
                Err(FileIoError::NotSupported("open".into()))
            }
            fn read(&self, _: &Path) -> Result<Vec<u8>, FileIoError> {
                Err(FileIoError::NotSupported("read".into()))
            }
            fn read_to_string(&self, _: &Path) -> Result<String, FileIoError> {
                Err(FileIoError::NotSupported("read".into()))
            }
            async fn write(&self, _: &Path, _: &[u8]) -> Result<(), FileIoError> {
                Err(FileIoError::NotSupported("write".into()))
            }
            async fn write_string(&self, _: &Path, _: &str) -> Result<(), FileIoError> {
                Err(FileIoError::NotSupported("write".into()))
            }
            async fn create_dir(&self, _: &Path, _: &str) -> Result<PathBuf, FileIoError> {
                Err(FileIoError::NotSupported("create_dir".into()))
            }
            fn create_dir_all(&self, _: &Path) -> Result<(), FileIoError> {
                Err(FileIoError::NotSupported("create_dir_all".into()))
            }
            async fn read_dir(&self, _: &Path) -> Result<Vec<FsNode>, FileIoError> {
                Ok(Vec::new())
            }
            async fn remove_file(&self, _: &Path) -> Result<(), FileIoError> {
                Err(FileIoError::NotSupported("remove_file".into()))
            }
            async fn remove_dir_all(&self, _: &Path) -> Result<(), FileIoError> {
                Err(FileIoError::NotSupported("remove_dir_all".into()))
            }
            fn walk_dir(
                &self,
                _: &Path,
                _: bool,
                _: Option<&tokio_util::sync::CancellationToken>,
            ) -> Result<::fsio::DirWalk, FileIoError> {
                Ok(::fsio::DirWalk::default())
            }
            fn exists(&self, _: &Path) -> Result<bool, FileIoError> {
                Ok(false)
            }
            async fn is_file(&self, _: &Path) -> Result<bool, FileIoError> {
                Ok(false)
            }
            async fn is_dir(&self, _: &Path) -> Result<bool, FileIoError> {
                Ok(false)
            }
            fn canonicalize_path(&self, p: &Path) -> Result<PathBuf, FileIoError> {
                Ok(p.to_path_buf())
            }
            fn canonicalize_path_str(&self, p: &str) -> Result<PathBuf, FileIoError> {
                Ok(PathBuf::from(p))
            }
            fn canonicalize(&self, p: &Path) -> Result<FsNode, FileIoError> {
                Err(FileIoError::PathNotFound(p.display().to_string()))
            }
            fn canonicalize_str(&self, p: &str) -> Result<FsNode, FileIoError> {
                Err(FileIoError::PathNotFound(p.to_string()))
            }
            fn modified_time(&self, _: &Path) -> Result<u64, FileIoError> {
                self.modified_calls.fetch_add(1, Ordering::SeqCst);
                Ok(1700000000)
            }
            fn change_token(&self, _: &Path) -> Result<Option<String>, FileIoError> {
                self.token_calls.fetch_add(1, Ordering::SeqCst);
                Ok(Some("fallback-etag".into()))
            }
            async fn ensure_file(&self, p: &Path) -> Result<FsNode, FileIoError> {
                Err(FileIoError::PathNotFound(p.display().to_string()))
            }
            async fn ensure_directory(&self, p: &Path) -> Result<FsNode, FileIoError> {
                Err(FileIoError::PathNotFound(p.display().to_string()))
            }
        }

        let modified_calls = Arc::new(AtomicUsize::new(0));
        let token_calls = Arc::new(AtomicUsize::new(0));
        let fsio = FsIo::from_inner(Arc::new(CountingMetaFs {
            modified_calls: Arc::clone(&modified_calls),
            token_calls: Arc::clone(&token_calls),
        }));
        let node = FsNode {
            filename: "track.flac".into(),
            path: PathBuf::from("album/track.flac"),
            raw_path: "album/track.flac".into(),
            is_dir: false,
            is_file: true,
            size: 1234,
            modified_time: Some(1735689600),
            change_token: Some("etag-123".into()),
        };

        let desc = describe_file(&fsio, &node, &None).expect("describe");
        assert_eq!(desc.last_modified, "1735689600");
        assert_eq!(desc.change_token.as_deref(), Some("etag-123"));
        assert_eq!(modified_calls.load(Ordering::SeqCst), 0);
        assert_eq!(token_calls.load(Ordering::SeqCst), 0);
    }
}
