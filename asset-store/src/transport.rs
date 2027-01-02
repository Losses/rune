//! Pluggable asset transport abstraction and streaming HTTP implementation.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{Client, StatusCode, header, redirect};
use tokio::fs::{self, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::error::AssetStoreError;
use crate::manifest::{AssetManifest, AssetManifestEntry, DEFAULT_MAX_ASSET_BYTES, validate_url};

/// Default maximum manifest response size (2 MiB).
pub const DEFAULT_MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_MAX_REDIRECTS: usize = 10;
const MAX_SUBRANGE_REQUESTS: usize = 64;
const PROGRESS_THROTTLE_INTERVAL: Duration = Duration::from_millis(100);

/// Lifecycle phase emitted during an asset download and installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadPhase {
    Connecting,
    Downloading,
    Verifying,
    Extracting,
    Completed,
    Failed,
    Cancelled,
}

/// Progress update emitted for an in-flight asset operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    /// Monotonic identifier of the install task emitting this event (`0` for raw transport events
    /// before the store stamps the owning task ID).
    pub task_id: u64,
    pub asset_id: String,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    pub phase: DownloadPhase,
    /// Terminal error detail carried atomically with [`DownloadPhase::Failed`].
    pub error: Option<String>,
}

/// Callback sink receiving progress updates from transports and store steps.
pub type ProgressSink = Arc<dyn Fn(DownloadProgress) + Send + Sync>;

/// Destination instructions supplied to [`AssetTransport::fetch_asset`].
#[derive(Debug, Clone)]
pub struct TransportDestination {
    /// Local staging file path for downloadable artifacts.
    pub part_path: PathBuf,
    /// Byte offset to resume from when a matching partial file exists (`0` for a fresh download).
    pub resume_from: u64,
    /// Hard maximum total file size allowed for this transfer.
    pub max_bytes: u64,
}

/// Result returned by [`AssetTransport::fetch_asset`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportOutcome {
    /// A file artifact was written to `path` and still requires SHA-256 verification/extraction.
    DownloadedFile { path: PathBuf },
    /// An external platform backend (such as Apple Background Assets) materialized the asset
    /// directory directly at `path`.
    MaterializedDir { path: PathBuf },
}

/// Pluggable backend for fetching manifests and asset payloads.
///
/// Future platform integrations (for example Apple-Hosted Background Assets `AssetPackManager`)
/// can implement this trait and return [`TransportOutcome::MaterializedDir`].
#[async_trait]
pub trait AssetTransport: Send + Sync {
    /// Fetch, parse, and validate a remote asset manifest.
    async fn fetch_manifest(&self, manifest_url: &Url) -> Result<AssetManifest, AssetStoreError>;

    /// Fetch the asset described by `entry` into `dest`, reporting progress and honoring `cancel`.
    async fn fetch_asset(
        &self,
        entry: &AssetManifestEntry,
        resolved_url: &Url,
        dest: &TransportDestination,
        progress: ProgressSink,
        cancel: CancellationToken,
    ) -> Result<TransportOutcome, AssetStoreError>;
}

/// Configuration for [`HttpAssetTransport`].
#[derive(Debug, Clone)]
pub struct HttpTransportConfig {
    /// Allow plain `http://` URLs for non-loopback hosts. Defaults to `false`.
    pub allow_insecure_http: bool,
    /// Maximum manifest response size in bytes.
    pub max_manifest_bytes: usize,
    /// Maximum asset size accepted during manifest validation.
    pub max_asset_bytes: u64,
    /// Maximum number of HTTP redirects followed per request.
    pub max_redirects: usize,
    /// Optional per-request connect timeout.
    pub connect_timeout: Option<Duration>,
    /// Optional read timeout between streamed body chunks.
    pub read_timeout: Option<Duration>,
}

impl Default for HttpTransportConfig {
    fn default() -> Self {
        Self {
            allow_insecure_http: false,
            max_manifest_bytes: DEFAULT_MAX_MANIFEST_BYTES,
            max_asset_bytes: DEFAULT_MAX_ASSET_BYTES,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            connect_timeout: Some(Duration::from_secs(30)),
            read_timeout: Some(Duration::from_secs(60)),
        }
    }
}

/// Streaming HTTP/HTTPS [`AssetTransport`] backed by `reqwest` with rustls.
#[derive(Clone)]
pub struct HttpAssetTransport {
    client: Client,
    config: HttpTransportConfig,
}

impl HttpAssetTransport {
    /// Construct a new [`HttpAssetTransport`] enforcing the configured security policy, including
    /// redirect target validation and disabled transparent gzip decompression.
    pub fn new(config: HttpTransportConfig) -> Result<Self, AssetStoreError> {
        let allow_insecure = config.allow_insecure_http;
        let max_redirects = config.max_redirects;
        let redirect_policy = redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= max_redirects {
                return attempt.error(format!("too many redirects (limit {max_redirects})"));
            }
            if let Err(err) = validate_url(attempt.url(), allow_insecure) {
                return attempt.error(err);
            }
            attempt.follow()
        });

        let mut builder = Client::builder().no_gzip().redirect(redirect_policy);
        if let Some(timeout) = config.connect_timeout {
            builder = builder.connect_timeout(timeout);
        }
        if let Some(timeout) = config.read_timeout {
            builder = builder.read_timeout(timeout);
        }
        let client = builder.build().map_err(|err| AssetStoreError::Transport {
            message: format!("failed to build HTTP client: {err}"),
        })?;
        Ok(Self { client, config })
    }
}

#[async_trait]
impl AssetTransport for HttpAssetTransport {
    async fn fetch_manifest(&self, manifest_url: &Url) -> Result<AssetManifest, AssetStoreError> {
        validate_url(manifest_url, self.config.allow_insecure_http)?;
        let response = self
            .client
            .get(manifest_url.clone())
            .send()
            .await
            .map_err(|err| AssetStoreError::Transport {
                message: format!("manifest request failed: {err}"),
            })?;

        let status = response.status();
        if !status.is_success() {
            return Err(AssetStoreError::HttpStatus {
                url: manifest_url.to_string(),
                status: status.as_u16(),
                message: status
                    .canonical_reason()
                    .unwrap_or("request failed")
                    .to_owned(),
            });
        }

        if let Some(content_len) = response.content_length()
            && content_len > self.config.max_manifest_bytes as u64
        {
            return Err(AssetStoreError::PayloadTooLarge {
                max_bytes: self.config.max_manifest_bytes as u64,
                actual_bytes: content_len,
            });
        }

        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|err| AssetStoreError::Transport {
                message: format!("manifest stream failed: {err}"),
            })?;
            let new_len = bytes.len().saturating_add(chunk.len());
            if new_len > self.config.max_manifest_bytes {
                return Err(AssetStoreError::PayloadTooLarge {
                    max_bytes: self.config.max_manifest_bytes as u64,
                    actual_bytes: new_len as u64,
                });
            }
            bytes.extend_from_slice(&chunk);
        }

        let mut manifest: AssetManifest =
            serde_json::from_slice(&bytes).map_err(|err| AssetStoreError::InvalidManifest {
                reason: format!("failed to parse manifest JSON: {err}"),
            })?;
        manifest.validate(
            Some(manifest_url),
            self.config.max_asset_bytes,
            self.config.allow_insecure_http,
        )?;
        Ok(manifest)
    }

    async fn fetch_asset(
        &self,
        entry: &AssetManifestEntry,
        resolved_url: &Url,
        dest: &TransportDestination,
        progress: ProgressSink,
        cancel: CancellationToken,
    ) -> Result<TransportOutcome, AssetStoreError> {
        validate_url(resolved_url, self.config.allow_insecure_http)?;

        if let Some(parent) = dest.part_path.parent() {
            fs::create_dir_all(parent).await?;
        }

        let mut resume_from = dest.resume_from;
        let mut retried_cleanly = false;
        let mut subrange_fetches: usize = 0;

        loop {
            if cancel.is_cancelled() {
                return Err(AssetStoreError::Cancelled {
                    id: entry.id.clone(),
                });
            }

            progress(DownloadProgress {
                task_id: 0,
                asset_id: entry.id.clone(),
                bytes_downloaded: resume_from,
                total_bytes: Some(entry.size_bytes),
                phase: DownloadPhase::Connecting,
                error: None,
            });

            let mut req = self.client.get(resolved_url.clone());
            if resume_from > 0 {
                req = req.header(header::RANGE, format!("bytes={resume_from}-"));
            }

            let response = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    return Err(AssetStoreError::Cancelled {
                        id: entry.id.clone(),
                    });
                }
                res = req.send() => res.map_err(|err| AssetStoreError::Transport {
                    message: format!("asset request failed: {err}"),
                })?,
            };

            let status = response.status();
            if status == StatusCode::RANGE_NOT_SATISFIABLE && resume_from > 0 && !retried_cleanly {
                retried_cleanly = true;
                let _ = fs::remove_file(&dest.part_path).await;
                resume_from = 0;
                subrange_fetches = 0;
                continue;
            }

            let (mut file, mut written, expected_chunk_len, range_end_opt) = if status
                == StatusCode::PARTIAL_CONTENT
            {
                let valid_range = if resume_from > 0 {
                    response
                        .headers()
                        .get(header::CONTENT_RANGE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| parse_content_range(v).ok())
                        .filter(|(start, end, total_opt)| {
                            *start == resume_from
                                && *end >= *start
                                && *end < entry.size_bytes
                                && total_opt.is_none_or(|t| t == entry.size_bytes)
                        })
                } else {
                    None
                };

                let Some((range_start, range_end, _total_opt)) = valid_range else {
                    if !retried_cleanly {
                        retried_cleanly = true;
                        let _ = fs::remove_file(&dest.part_path).await;
                        resume_from = 0;
                        subrange_fetches = 0;
                        continue;
                    }
                    return Err(AssetStoreError::Transport {
                        message: format!(
                            "unexpected or invalid 206 Content-Range response for resume offset {resume_from}"
                        ),
                    });
                };

                let expected_chunk_len = range_end
                    .checked_sub(range_start)
                    .and_then(|d| d.checked_add(1))
                    .ok_or_else(|| AssetStoreError::Transport {
                        message: format!(
                            "overflow computing 206 range length for {range_start}-{range_end}"
                        ),
                    })?;

                if let Some(content_len) = response.content_length()
                    && content_len != expected_chunk_len
                {
                    if !retried_cleanly {
                        retried_cleanly = true;
                        let _ = fs::remove_file(&dest.part_path).await;
                        resume_from = 0;
                        subrange_fetches = 0;
                        continue;
                    }
                    return Err(AssetStoreError::Transport {
                        message: format!(
                            "206 Content-Length {content_len} does not match Content-Range length {expected_chunk_len}"
                        ),
                    });
                }
                let f = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&dest.part_path)
                    .await?;
                (f, range_start, Some(expected_chunk_len), Some(range_end))
            } else if status.is_success() {
                if let Some(content_len) = response.content_length()
                    && content_len > dest.max_bytes
                {
                    return Err(AssetStoreError::PayloadTooLarge {
                        max_bytes: dest.max_bytes,
                        actual_bytes: content_len,
                    });
                }
                let f = OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&dest.part_path)
                    .await?;
                (f, 0u64, None, None)
            } else {
                return Err(AssetStoreError::HttpStatus {
                    url: resolved_url.to_string(),
                    status: status.as_u16(),
                    message: status
                        .canonical_reason()
                        .unwrap_or("request failed")
                        .to_owned(),
                });
            };

            let mut stream = response.bytes_stream();
            let mut last_progress_emit: Option<Instant> = None;
            let mut chunk_written: u64 = 0;
            loop {
                let next_chunk = tokio::select! {
                    biased;
                    () = cancel.cancelled() => {
                        let _ = file.flush().await;
                        return Err(AssetStoreError::Cancelled {
                            id: entry.id.clone(),
                        });
                    }
                    item = stream.next() => item,
                };
                let Some(chunk_res) = next_chunk else {
                    break;
                };
                let chunk = match chunk_res {
                    Ok(chunk) => chunk,
                    Err(err) => {
                        let _ = file.flush().await;
                        return Err(AssetStoreError::Transport {
                            message: format!("asset stream failed: {err}"),
                        });
                    }
                };
                let next_chunk_written = chunk_written.saturating_add(chunk.len() as u64);
                if let Some(expected_len) = expected_chunk_len
                    && next_chunk_written > expected_len
                {
                    drop(file);
                    let _ = fs::remove_file(&dest.part_path).await;
                    return Err(AssetStoreError::Transport {
                        message: format!(
                            "206 response body exceeded Content-Range length ({next_chunk_written} > {expected_len})"
                        ),
                    });
                }
                let next_written = written.saturating_add(chunk.len() as u64);
                if next_written > dest.max_bytes {
                    drop(file);
                    let _ = fs::remove_file(&dest.part_path).await;
                    return Err(AssetStoreError::PayloadTooLarge {
                        max_bytes: dest.max_bytes,
                        actual_bytes: next_written,
                    });
                }
                file.write_all(&chunk).await?;
                chunk_written = next_chunk_written;
                written = next_written;

                let now = Instant::now();
                let should_emit = written >= entry.size_bytes
                    || last_progress_emit
                        .is_none_or(|prev| now.duration_since(prev) >= PROGRESS_THROTTLE_INTERVAL);
                if should_emit {
                    last_progress_emit = Some(now);
                    progress(DownloadProgress {
                        task_id: 0,
                        asset_id: entry.id.clone(),
                        bytes_downloaded: written,
                        total_bytes: Some(entry.size_bytes),
                        phase: DownloadPhase::Downloading,
                        error: None,
                    });
                }
            }

            if let Some(expected_len) = expected_chunk_len
                && chunk_written != expected_len
            {
                drop(file);
                let _ = fs::remove_file(&dest.part_path).await;
                return Err(AssetStoreError::Transport {
                    message: format!(
                        "206 response body truncated ({chunk_written} != {expected_len})"
                    ),
                });
            }

            file.flush().await?;
            file.sync_all().await?;

            if let Some(range_end) = range_end_opt
                && range_end.saturating_add(1) < entry.size_bytes
            {
                subrange_fetches = subrange_fetches.saturating_add(1);
                if subrange_fetches >= MAX_SUBRANGE_REQUESTS {
                    return Err(AssetStoreError::Transport {
                        message: format!(
                            "exceeded maximum sub-range continuation limit ({MAX_SUBRANGE_REQUESTS})"
                        ),
                    });
                }
                resume_from = written;
                continue;
            }

            return Ok(TransportOutcome::DownloadedFile {
                path: dest.part_path.clone(),
            });
        }
    }
}

/// Parse an HTTP `Content-Range: bytes <start>-<end>/<total|*>` header into
/// `(start, end, total)`.
fn parse_content_range(value: &str) -> Result<(u64, u64, Option<u64>), AssetStoreError> {
    let rest = value
        .trim()
        .strip_prefix("bytes ")
        .ok_or_else(|| AssetStoreError::Transport {
            message: format!("unsupported Content-Range header '{value}'"),
        })?;
    let (range_part, total_part) =
        rest.split_once('/')
            .ok_or_else(|| AssetStoreError::Transport {
                message: format!("malformed Content-Range header '{value}'"),
            })?;
    let (start_str, end_str) =
        range_part
            .split_once('-')
            .ok_or_else(|| AssetStoreError::Transport {
                message: format!("malformed Content-Range range '{value}'"),
            })?;
    let start = start_str
        .trim()
        .parse::<u64>()
        .map_err(|_| AssetStoreError::Transport {
            message: format!("invalid Content-Range start '{value}'"),
        })?;
    let end = end_str
        .trim()
        .parse::<u64>()
        .map_err(|_| AssetStoreError::Transport {
            message: format!("invalid Content-Range end '{value}'"),
        })?;
    let total = match total_part.trim() {
        "*" => None,
        other => Some(
            other
                .parse::<u64>()
                .map_err(|_| AssetStoreError::Transport {
                    message: format!("invalid Content-Range total '{value}'"),
                })?,
        ),
    };
    Ok((start, end, total))
}
