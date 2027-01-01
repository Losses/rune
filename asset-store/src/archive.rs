//! Safe streaming `tar.gz` extraction with strict path sanitization, cancellation, and bomb
//! protection across both headers and extracted payloads.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};
use tokio_util::sync::CancellationToken;

use crate::error::AssetStoreError;
use crate::manifest::{has_windows_drive_prefix, validate_path_segment};

/// Default maximum number of extracted entries allowed in a single archive.
pub const DEFAULT_MAX_ARCHIVE_FILES: usize = 10_000;
const MIN_EXTRACTED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EXTRACTED_BYTES_CAP: u64 = 8 * 1024 * 1024 * 1024;
const MAX_HEADER_ALLOWANCE_BYTES: u64 = 16 * 1024 * 1024;
const HEADER_ALLOWANCE_PER_ENTRY: u64 = 4096;
const COPY_BUF_SIZE: usize = 64 * 1024;
const ARCHIVE_TOO_LARGE_MARKER: &str = "asset-store-archive-decompressed-limit-exceeded";

/// Safety limits applied while extracting a `tar.gz` archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLimits {
    /// Maximum total uncompressed bytes written across all files in the archive.
    pub max_extracted_bytes: u64,
    /// Maximum number of entries (files and directories) extracted from the archive.
    pub max_files: usize,
}

impl ArchiveLimits {
    /// Compute default limits derived from the compressed archive byte size:
    /// `clamp(size_bytes * 16, 64 MiB, 8 GiB)` and `10_000` entries.
    pub fn for_compressed_size(size_bytes: u64) -> Self {
        let scaled = size_bytes
            .saturating_mul(16)
            .clamp(MIN_EXTRACTED_BYTES, MAX_EXTRACTED_BYTES_CAP);
        Self {
            max_extracted_bytes: scaled,
            max_files: DEFAULT_MAX_ARCHIVE_FILES,
        }
    }
}

/// Hard-caps total decompressed bytes read from `GzDecoder` so oversized GNU LongName / PAX
/// extension headers cannot bypass extracted file byte limits.
struct BoundedReader<R> {
    inner: R,
    read_so_far: u64,
    max_bytes: u64,
}

impl<R: Read> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.max_bytes.saturating_sub(self.read_so_far);
        let allowed = (buf.len() as u64).min(remaining.saturating_add(1)) as usize;
        if allowed == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                ARCHIVE_TOO_LARGE_MARKER,
            ));
        }
        let n = self.inner.read(&mut buf[..allowed])?;
        self.read_so_far = self.read_so_far.saturating_add(n as u64);
        if self.read_so_far > self.max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                ARCHIVE_TOO_LARGE_MARKER,
            ));
        }
        Ok(n)
    }
}

/// Extract a `.tar.gz` archive at `archive_path` into `dest_dir` while enforcing strict entry
/// type, path containment, entry count (including directories), decompressed header+payload byte
/// limits, and `sync_all()` durability.
pub fn extract_tar_gz_safely(
    archive_path: &Path,
    dest_dir: &Path,
    limits: ArchiveLimits,
) -> Result<u64, AssetStoreError> {
    extract_tar_gz_safely_with_cancel(archive_path, dest_dir, limits, None, "")
}

/// Same as [`extract_tar_gz_safely`], checking `cancel` between entries and read chunks.
pub(crate) fn extract_tar_gz_safely_with_cancel(
    archive_path: &Path,
    dest_dir: &Path,
    limits: ArchiveLimits,
    cancel: Option<&CancellationToken>,
    asset_id: &str,
) -> Result<u64, AssetStoreError> {
    fs::create_dir_all(dest_dir)?;
    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let header_allowance = (limits.max_files as u64)
        .saturating_mul(HEADER_ALLOWANCE_PER_ENTRY)
        .min(MAX_HEADER_ALLOWANCE_BYTES);
    let bounded = BoundedReader {
        inner: decoder,
        read_so_far: 0,
        max_bytes: limits.max_extracted_bytes.saturating_add(header_allowance),
    };
    let mut archive = Archive::new(bounded);
    archive.set_preserve_permissions(false);
    archive.set_preserve_mtime(false);
    archive.set_unpack_xattrs(false);

    let mut total_bytes: u64 = 0;
    let mut entry_count: usize = 0;
    let mut buf = vec![0u8; COPY_BUF_SIZE];

    let entries = archive.entries().map_err(map_tar_io_error)?;

    for entry_result in entries {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(AssetStoreError::Cancelled {
                id: asset_id.to_owned(),
            });
        }
        let mut entry = entry_result.map_err(map_tar_io_error)?;
        let entry_type = entry.header().entry_type();
        let raw_bytes = entry.path_bytes().into_owned();
        let rel_path = sanitize_archive_path(&raw_bytes)?;

        entry_count =
            entry_count
                .checked_add(1)
                .ok_or_else(|| AssetStoreError::ArchiveTooLarge {
                    reason: "archive entry count overflowed".to_owned(),
                })?;
        if entry_count > limits.max_files {
            return Err(AssetStoreError::ArchiveTooLarge {
                reason: format!(
                    "archive exceeds maximum allowed entry count ({})",
                    limits.max_files
                ),
            });
        }

        let Some(rel_path) = rel_path else {
            if entry_type == EntryType::Directory {
                continue;
            }
            return Err(AssetStoreError::UnsafeArchive {
                reason: "non-directory archive entry targets extraction root".to_owned(),
            });
        };

        let target = dest_dir.join(&rel_path);
        if !target.starts_with(dest_dir) {
            return Err(AssetStoreError::UnsafeArchive {
                reason: format!(
                    "archive path '{}' escapes destination root",
                    rel_path.display()
                ),
            });
        }

        match entry_type {
            EntryType::Directory => {
                fs::create_dir_all(&target)?;
            }
            EntryType::Regular => {
                let declared_size = entry.header().size().map_err(map_tar_io_error)?;
                let projected = total_bytes.saturating_add(declared_size);
                if projected > limits.max_extracted_bytes {
                    return Err(AssetStoreError::ArchiveTooLarge {
                        reason: format!(
                            "archive extracted size exceeds limit ({} bytes)",
                            limits.max_extracted_bytes
                        ),
                    });
                }

                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }

                let mut out = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                    .map_err(|err| {
                        if err.kind() == io::ErrorKind::AlreadyExists {
                            AssetStoreError::UnsafeArchive {
                                reason: format!("duplicate archive entry '{}'", rel_path.display()),
                            }
                        } else {
                            AssetStoreError::Io(err)
                        }
                    })?;

                loop {
                    if cancel.is_some_and(CancellationToken::is_cancelled) {
                        drop(out);
                        let _ = fs::remove_file(&target);
                        return Err(AssetStoreError::Cancelled {
                            id: asset_id.to_owned(),
                        });
                    }
                    let read = entry.read(&mut buf).map_err(map_tar_io_error)?;
                    if read == 0 {
                        break;
                    }
                    total_bytes = total_bytes.saturating_add(read as u64);
                    if total_bytes > limits.max_extracted_bytes {
                        drop(out);
                        let _ = fs::remove_file(&target);
                        return Err(AssetStoreError::ArchiveTooLarge {
                            reason: format!(
                                "archive extracted size exceeded limit ({} bytes)",
                                limits.max_extracted_bytes
                            ),
                        });
                    }
                    out.write_all(&buf[..read])?;
                }
                out.flush()?;
                out.sync_all()?;
            }
            other => {
                return Err(AssetStoreError::UnsafeArchive {
                    reason: format!(
                        "disallowed tar entry type {other:?} at '{}'",
                        rel_path.display()
                    ),
                });
            }
        }
    }

    Ok(total_bytes)
}

fn map_tar_io_error(err: io::Error) -> AssetStoreError {
    if err.to_string().contains(ARCHIVE_TOO_LARGE_MARKER) {
        AssetStoreError::ArchiveTooLarge {
            reason: "archive decompressed stream exceeded safety limit".to_owned(),
        }
    } else {
        AssetStoreError::UnsafeArchive {
            reason: format!("archive error: {err}"),
        }
    }
}

/// Sanitize raw tar entry path bytes into a strictly contained relative path.
/// Returns `Ok(None)` for the root directory entry (`.` or `./`).
fn sanitize_archive_path(raw: &[u8]) -> Result<Option<PathBuf>, AssetStoreError> {
    if raw.is_empty() {
        return Err(AssetStoreError::UnsafeArchive {
            reason: "archive entry has empty path".to_owned(),
        });
    }
    if raw.contains(&0) {
        return Err(AssetStoreError::UnsafeArchive {
            reason: "archive entry path contains NUL byte".to_owned(),
        });
    }
    let text = std::str::from_utf8(raw).map_err(|_| AssetStoreError::UnsafeArchive {
        reason: "archive entry path is not valid UTF-8".to_owned(),
    })?;
    if text.contains('\\') {
        return Err(AssetStoreError::UnsafeArchive {
            reason: format!("archive entry path '{text}' contains backslash"),
        });
    }
    if text.starts_with('/') {
        return Err(AssetStoreError::UnsafeArchive {
            reason: format!("archive entry path '{text}' is absolute"),
        });
    }
    if has_windows_drive_prefix(text) {
        return Err(AssetStoreError::UnsafeArchive {
            reason: format!("archive entry path '{text}' has Windows drive prefix"),
        });
    }

    let mut clean = PathBuf::new();
    for segment in text.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        validate_path_segment(text, segment).map_err(|err| AssetStoreError::UnsafeArchive {
            reason: err.to_string(),
        })?;
        clean.push(segment);
    }

    if clean.as_os_str().is_empty() {
        Ok(None)
    } else {
        Ok(Some(clean))
    }
}
