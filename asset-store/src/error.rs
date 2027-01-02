//! Error types returned by `asset-store` operations.

use std::io;

use thiserror::Error;

/// Errors produced by manifest validation, transport, extraction, and storage operations.
#[derive(Debug, Error)]
pub enum AssetStoreError {
    /// An asset identifier failed format or path-safety validation.
    #[error("Invalid asset id '{id}': {reason}")]
    InvalidAssetId { id: String, reason: String },

    /// A manifest failed schema or entry validation.
    #[error("Invalid asset manifest: {reason}")]
    InvalidManifest { reason: String },

    /// A manifest or asset URL was invalid or violated the transport security policy.
    #[error("Invalid asset URL '{url}': {reason}")]
    InvalidUrl { url: String, reason: String },

    /// The requested asset id does not exist in the active manifest.
    #[error("Asset '{id}' not found in manifest")]
    AssetNotFound { id: String },

    /// A remote manifest operation was requested without configuring a manifest URL.
    #[error("Asset manifest URL is not configured")]
    ManifestNotConfigured,

    /// A transport-level error occurred before or during transfer.
    #[error("Asset transport error: {message}")]
    Transport { message: String },

    /// The remote server returned an unexpected HTTP status code.
    #[error("HTTP {status} for '{url}': {message}")]
    HttpStatus {
        url: String,
        status: u16,
        message: String,
    },

    /// The downloaded byte count did not match the declared manifest size.
    #[error("Asset size mismatch: expected {expected} bytes, got {actual} bytes")]
    SizeMismatch { expected: u64, actual: u64 },

    /// A manifest or asset stream exceeded the configured byte ceiling.
    #[error("Payload exceeds maximum allowed size of {max_bytes} bytes (got {actual_bytes} bytes)")]
    PayloadTooLarge { max_bytes: u64, actual_bytes: u64 },

    /// The SHA-256 digest of the downloaded payload did not match the manifest.
    #[error("Asset SHA-256 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },

    /// A `tar.gz` archive contained a disallowed entry type or unsafe path.
    #[error("Unsafe archive rejected: {reason}")]
    UnsafeArchive { reason: String },

    /// A declared `entry_filename` or `required_files` entry was missing after extraction.
    #[error("Required asset file missing: {path}")]
    MissingRequiredFile { path: String },

    /// An archive exceeded its maximum extracted size or file count limit.
    #[error("Archive exceeds safety limits: {reason}")]
    ArchiveTooLarge { reason: String },

    /// A consumer-provided pre-commit validation check rejected the staged artifact.
    #[error("Asset validation failed for '{id}': {detail}")]
    ValidationFailed { id: String, detail: String },

    /// An in-flight download was cancelled.
    #[error("Download cancelled for asset '{id}'")]
    Cancelled { id: String },

    /// A filesystem I/O error occurred.
    #[error("Asset store I/O error: {0}")]
    Io(#[from] io::Error),
}

impl AssetStoreError {
    /// Clone this error while preserving its exact variant and context.
    pub(crate) fn clone_error(&self) -> Self {
        match self {
            Self::InvalidAssetId { id, reason } => Self::InvalidAssetId {
                id: id.clone(),
                reason: reason.clone(),
            },
            Self::InvalidManifest { reason } => Self::InvalidManifest {
                reason: reason.clone(),
            },
            Self::InvalidUrl { url, reason } => Self::InvalidUrl {
                url: url.clone(),
                reason: reason.clone(),
            },
            Self::AssetNotFound { id } => Self::AssetNotFound { id: id.clone() },
            Self::ManifestNotConfigured => Self::ManifestNotConfigured,
            Self::Transport { message } => Self::Transport {
                message: message.clone(),
            },
            Self::HttpStatus {
                url,
                status,
                message,
            } => Self::HttpStatus {
                url: url.clone(),
                status: *status,
                message: message.clone(),
            },
            Self::SizeMismatch { expected, actual } => Self::SizeMismatch {
                expected: *expected,
                actual: *actual,
            },
            Self::PayloadTooLarge {
                max_bytes,
                actual_bytes,
            } => Self::PayloadTooLarge {
                max_bytes: *max_bytes,
                actual_bytes: *actual_bytes,
            },
            Self::ChecksumMismatch { expected, actual } => Self::ChecksumMismatch {
                expected: expected.clone(),
                actual: actual.clone(),
            },
            Self::UnsafeArchive { reason } => Self::UnsafeArchive {
                reason: reason.clone(),
            },
            Self::MissingRequiredFile { path } => Self::MissingRequiredFile { path: path.clone() },
            Self::ArchiveTooLarge { reason } => Self::ArchiveTooLarge {
                reason: reason.clone(),
            },
            Self::ValidationFailed { id, detail } => Self::ValidationFailed {
                id: id.clone(),
                detail: detail.clone(),
            },
            Self::Cancelled { id } => Self::Cancelled { id: id.clone() },
            Self::Io(err) => Self::Io(io::Error::new(err.kind(), err.to_string())),
        }
    }
}
