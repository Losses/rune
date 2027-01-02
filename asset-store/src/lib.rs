//! Cross-platform external model and asset lazy-loading store.
//!
//! Provides manifest validation, a pluggable [`AssetTransport`] abstraction with a streaming
//! HTTP/HTTPS implementation supporting resumable Range transfers, safe `tar.gz` extraction,
//! content-addressed atomic disk storage, and single-flight download deduplication.

pub mod archive;
pub mod error;
pub mod manifest;
pub mod store;
pub mod transport;

pub use archive::{ArchiveLimits, extract_tar_gz_safely};
pub use error::AssetStoreError;
pub use manifest::{
    ASSET_ID_IPADIC, ASSET_ID_SEMANTIC_TONE_285D, ASSET_ID_SEMANTIC_TONE_CLAP,
    ASSET_ID_SEMANTIC_TONE_SAE, AssetFormat, AssetManifest, AssetManifestEntry,
    DEFAULT_MAX_ASSET_BYTES, DownloadPolicy, MANIFEST_SCHEMA_VERSION, is_loopback_http,
    resolve_and_validate_url, validate_and_normalize_sha256, validate_asset_id,
    validate_relative_path, validate_url,
};
pub use store::{
    AssetActivator, AssetDeactivator, AssetRollback, AssetStore, AssetStoreConfig, AssetValidator,
    InstallHooks, InstalledAsset, atomic_write_file,
};
pub use transport::{
    AssetTransport, DEFAULT_MAX_MANIFEST_BYTES, DownloadPhase, DownloadProgress,
    HttpAssetTransport, HttpTransportConfig, ProgressSink, TransportDestination, TransportOutcome,
};
