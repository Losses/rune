//! Asset manifest schema, well-known asset IDs, and strict validation helpers.

use std::collections::HashSet;
use std::net::Ipv6Addr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::error::AssetStoreError;

/// Supported manifest schema version.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Default maximum permitted size for a single asset payload (4 GiB).
pub const DEFAULT_MAX_ASSET_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Maximum length of an asset identifier in bytes.
const MAX_ASSET_ID_LEN: usize = 64;

/// Well-known asset ID for the Japanese IPADIC Lindera dictionary archive.
pub const ASSET_ID_IPADIC: &str = "ipadic";
/// Well-known asset ID for the Semantic Tone 285-D FP16 student model.
pub const ASSET_ID_SEMANTIC_TONE_285D: &str = "semantic-tone-285d";
/// Well-known asset ID for the Semantic Tone BatchTopK SAE weights.
pub const ASSET_ID_SEMANTIC_TONE_SAE: &str = "semantic-tone-sae";
/// Well-known asset ID for the Semantic Tone CLAP projector weights.
pub const ASSET_ID_SEMANTIC_TONE_CLAP: &str = "semantic-tone-clap";

/// Format of a downloadable asset artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetFormat {
    /// A single standalone file written to `<blob_dir>/<entry_filename>`.
    File,
    /// A gzip-compressed tar archive extracted directly into `<blob_dir>`.
    TarGz,
}

/// Hint describing when a host application may fetch an asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadPolicy {
    /// Fetch only when the feature is requested or explicitly downloaded.
    #[default]
    OnDemand,
    /// Eligible for background prefetch over unmetered Wi-Fi.
    PrefetchWifi,
    /// Expected to ship inside the application bundle.
    Bundled,
}

/// Manifest describing all remotely hosted optional models and assets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetManifest {
    /// Schema version; must equal [`MANIFEST_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Optional RFC 3339 timestamp recording when this manifest was generated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<String>,
    /// Asset entries declared by this manifest.
    pub assets: Vec<AssetManifestEntry>,
}

/// Single asset entry inside an [`AssetManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetManifestEntry {
    /// Unique identifier matching [`validate_asset_id`].
    pub id: String,
    /// Human-readable version string (for example a date or release tag).
    pub version: String,
    /// Binary or directory layout version understood by the consumer crate.
    pub format_version: u32,
    /// Artifact packaging format.
    pub format: AssetFormat,
    /// Absolute URL or URL relative to the manifest URL.
    pub url: String,
    /// Expected lowercase 64-character hex SHA-256 digest of the downloaded payload.
    pub sha256: String,
    /// Expected exact size in bytes of the downloaded payload.
    pub size_bytes: u64,
    /// Primary relative filename inside the asset directory (required for [`AssetFormat::File`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_filename: Option<String>,
    /// Relative file paths that must exist inside the materialized asset directory.
    #[serde(default)]
    pub required_files: Vec<String>,
    /// Download scheduling hint.
    #[serde(default)]
    pub policy: DownloadPolicy,
}

impl AssetManifest {
    /// Validate schema version, uniqueness, and every entry, normalizing SHA-256 digests to
    /// lowercase.
    pub fn validate(
        &mut self,
        base_url: Option<&Url>,
        max_asset_bytes: u64,
        allow_insecure_http: bool,
    ) -> Result<(), AssetStoreError> {
        if self.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(AssetStoreError::InvalidManifest {
                reason: format!(
                    "unsupported schema_version {} (expected {MANIFEST_SCHEMA_VERSION})",
                    self.schema_version
                ),
            });
        }
        let mut seen = HashSet::with_capacity(self.assets.len());
        for entry in &mut self.assets {
            entry.validate(base_url, max_asset_bytes, allow_insecure_http)?;
            if !seen.insert(entry.id.clone()) {
                return Err(AssetStoreError::InvalidManifest {
                    reason: format!("duplicate asset id '{}'", entry.id),
                });
            }
        }
        Ok(())
    }

    /// Look up an asset entry by its identifier.
    pub fn find(&self, id: &str) -> Option<&AssetManifestEntry> {
        self.assets.iter().find(|entry| entry.id == id)
    }
}

impl AssetManifestEntry {
    /// Validate all fields of this entry and normalize `sha256` to lowercase hex.
    pub fn validate(
        &mut self,
        base_url: Option<&Url>,
        max_asset_bytes: u64,
        allow_insecure_http: bool,
    ) -> Result<Url, AssetStoreError> {
        validate_asset_id(&self.id)?;
        if self.version.trim().is_empty() {
            return Err(AssetStoreError::InvalidManifest {
                reason: format!("asset '{}' has empty version", self.id),
            });
        }
        self.sha256 = validate_and_normalize_sha256(&self.sha256)?;
        if self.size_bytes == 0 {
            return Err(AssetStoreError::InvalidManifest {
                reason: format!("asset '{}' has size_bytes == 0", self.id),
            });
        }
        if self.size_bytes > max_asset_bytes {
            return Err(AssetStoreError::PayloadTooLarge {
                max_bytes: max_asset_bytes,
                actual_bytes: self.size_bytes,
            });
        }
        match self.format {
            AssetFormat::File => {
                let filename = self.entry_filename.as_deref().ok_or_else(|| {
                    AssetStoreError::InvalidManifest {
                        reason: format!("file asset '{}' requires entry_filename", self.id),
                    }
                })?;
                validate_relative_path(filename)?;
            }
            AssetFormat::TarGz => {
                if let Some(filename) = self.entry_filename.as_deref() {
                    validate_relative_path(filename)?;
                }
            }
        }
        for req in &self.required_files {
            validate_relative_path(req)?;
        }
        resolve_and_validate_url(&self.url, base_url, allow_insecure_http)
    }
}

/// Validate an asset identifier: 1..=64 ASCII `[a-z0-9._-]`, rejecting `.`, `..`, and any
/// substring containing `..` or path separators.
pub fn validate_asset_id(id: &str) -> Result<(), AssetStoreError> {
    if id.is_empty() {
        return Err(AssetStoreError::InvalidAssetId {
            id: id.to_owned(),
            reason: "must not be empty".to_owned(),
        });
    }
    if id.len() > MAX_ASSET_ID_LEN {
        return Err(AssetStoreError::InvalidAssetId {
            id: id.to_owned(),
            reason: format!("length {} exceeds maximum {MAX_ASSET_ID_LEN}", id.len()),
        });
    }
    if id == "." || id == ".." || id.contains("..") {
        return Err(AssetStoreError::InvalidAssetId {
            id: id.to_owned(),
            reason: "must not contain '..' or equal '.'".to_owned(),
        });
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(AssetStoreError::InvalidAssetId {
            id: id.to_owned(),
            reason: "must contain only ASCII [a-z0-9._-]".to_owned(),
        });
    }
    Ok(())
}

/// Validate a 64-character hex SHA-256 digest and return its lowercase canonical form.
pub fn validate_and_normalize_sha256(sha: &str) -> Result<String, AssetStoreError> {
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AssetStoreError::InvalidManifest {
            reason: format!("invalid sha256 digest '{sha}' (expected 64 hex characters)"),
        });
    }
    Ok(sha.to_ascii_lowercase())
}

/// Validate a relative asset path, rejecting empty strings, NUL bytes, backslashes, absolute
/// roots, Windows drive prefixes, `.` and `..` segments, and trailing/empty segments.
pub fn validate_relative_path(raw: &str) -> Result<PathBuf, AssetStoreError> {
    if raw.is_empty() {
        return Err(AssetStoreError::InvalidManifest {
            reason: "relative path must not be empty".to_owned(),
        });
    }
    if raw.contains('\0') {
        return Err(AssetStoreError::InvalidManifest {
            reason: format!("relative path '{raw}' contains NUL byte"),
        });
    }
    if raw.contains('\\') {
        return Err(AssetStoreError::InvalidManifest {
            reason: format!("relative path '{raw}' must use '/' separators"),
        });
    }
    if raw.starts_with('/') {
        return Err(AssetStoreError::InvalidManifest {
            reason: format!("relative path '{raw}' must not be absolute"),
        });
    }
    if has_windows_drive_prefix(raw) {
        return Err(AssetStoreError::InvalidManifest {
            reason: format!("relative path '{raw}' must not contain a Windows drive prefix"),
        });
    }
    let mut normalized = PathBuf::new();
    for segment in raw.split('/') {
        validate_path_segment(raw, segment)?;
        normalized.push(segment);
    }
    Ok(normalized)
}

pub(crate) fn validate_path_segment(raw: &str, segment: &str) -> Result<(), AssetStoreError> {
    if segment.is_empty() || segment == "." || segment == ".." {
        return Err(AssetStoreError::InvalidManifest {
            reason: format!("relative path '{raw}' contains disallowed segment '{segment}'"),
        });
    }
    if segment.contains(':') {
        return Err(AssetStoreError::InvalidManifest {
            reason: format!("relative path '{raw}' contains disallowed ':' in segment '{segment}'"),
        });
    }
    if segment.ends_with('.') || segment.ends_with(' ') {
        return Err(AssetStoreError::InvalidManifest {
            reason: format!(
                "relative path '{raw}' segment '{segment}' must not end with '.' or space"
            ),
        });
    }
    if is_windows_reserved_name(segment) {
        return Err(AssetStoreError::InvalidManifest {
            reason: format!("relative path '{raw}' uses reserved Windows device name '{segment}'"),
        });
    }
    Ok(())
}

fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub(crate) fn has_windows_drive_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Returns `true` if `url` uses plain `http://` targeting a loopback host (`localhost`,
/// `127.0.0.1`, or `[::1]`).
pub fn is_loopback_http(url: &Url) -> bool {
    if url.scheme() != "http" {
        return false;
    }
    match url.host() {
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(addr)) => addr.is_loopback(),
        Some(Host::Ipv6(addr)) => addr == Ipv6Addr::LOCALHOST,
        None => false,
    }
}

/// Validate an already-parsed URL against the HTTPS / loopback policy.
pub fn validate_url(url: &Url, allow_insecure_http: bool) -> Result<(), AssetStoreError> {
    match url.scheme() {
        "https" => {
            if url.host().is_none() {
                return Err(AssetStoreError::InvalidUrl {
                    url: url.to_string(),
                    reason: "URL must include a host".to_owned(),
                });
            }
            Ok(())
        }
        "http" if allow_insecure_http || is_loopback_http(url) => {
            if url.host().is_none() {
                return Err(AssetStoreError::InvalidUrl {
                    url: url.to_string(),
                    reason: "URL must include a host".to_owned(),
                });
            }
            Ok(())
        }
        "http" => Err(AssetStoreError::InvalidUrl {
            url: url.to_string(),
            reason: "insecure http:// URLs are rejected for non-loopback hosts".to_owned(),
        }),
        scheme => Err(AssetStoreError::InvalidUrl {
            url: url.to_string(),
            reason: format!("unsupported URL scheme '{scheme}'"),
        }),
    }
}

/// Resolve `raw_url` (optionally relative to `base_url`) and validate it against the security
/// policy.
pub fn resolve_and_validate_url(
    raw_url: &str,
    base_url: Option<&Url>,
    allow_insecure_http: bool,
) -> Result<Url, AssetStoreError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(AssetStoreError::InvalidUrl {
            url: raw_url.to_owned(),
            reason: "URL must not be empty".to_owned(),
        });
    }
    let parsed = match Url::parse(trimmed) {
        Ok(url) => url,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            let base = base_url.ok_or_else(|| AssetStoreError::InvalidUrl {
                url: raw_url.to_owned(),
                reason: "relative asset URL requires a manifest base URL".to_owned(),
            })?;
            base.join(trimmed)
                .map_err(|err| AssetStoreError::InvalidUrl {
                    url: raw_url.to_owned(),
                    reason: err.to_string(),
                })?
        }
        Err(err) => {
            return Err(AssetStoreError::InvalidUrl {
                url: raw_url.to_owned(),
                reason: err.to_string(),
            });
        }
    };
    validate_url(&parsed, allow_insecure_http)?;
    Ok(parsed)
}
