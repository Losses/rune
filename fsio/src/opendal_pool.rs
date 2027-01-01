//! Shared OpenDAL HTTP transport pool, concurrency limiting, and retry policy.
//!
//! All [`crate::opendal_fs::OpenDalFsIo`] and [`crate::opendal_object_store::OpenDalObjectStore`]
//! instances targeting the same normalized endpoint origin share a single
//! `reqwest::Client` connection pool and `ConcurrentLimitLayer` so media scans
//! and share sync do not overwhelm a remote host with independent request bursts.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;

use opendal::layers::{ConcurrentLimitLayer, RetryLayer};
use opendal::{HttpTransporter, OperationContext, Operator};
use opendal_http_transport_reqwest::ReqwestTransport;
use reqwest::{Client, Url};
use tokio::runtime::Handle;

use crate::opendal_fs::shared_tls_config;
use crate::OpenDalConfig;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_CONCURRENT_REQUESTS: usize = 8;
pub(crate) const RETRY_MAX_TIMES: usize = 3;
pub(crate) const RETRY_MIN_DELAY: Duration = Duration::from_millis(200);
pub(crate) const RETRY_MAX_DELAY: Duration = Duration::from_secs(2);

static ENDPOINT_POOL: LazyLock<Mutex<HashMap<String, Weak<EndpointTransport>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Shared HTTP transport and concurrency limiter for one normalized endpoint origin.
pub(crate) struct EndpointTransport {
    http_transport: HttpTransporter,
    concurrent_limit: ConcurrentLimitLayer,
}

impl EndpointTransport {
    fn build(handle: Option<&Handle>) -> Result<Self, reqwest::Error> {
        let client = {
            let _guard = handle.map(Handle::enter);
            Client::builder()
                .tls_backend_preconfigured(shared_tls_config())
                // Per-read inactivity, not a total limit: a large listing may take longer.
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(READ_TIMEOUT)
                .build()?
        };
        Ok(Self {
            http_transport: HttpTransporter::new(ReqwestTransport::new(client)),
            concurrent_limit: ConcurrentLimitLayer::new(MAX_CONCURRENT_REQUESTS),
        })
    }

    pub(crate) fn http_transport(&self) -> HttpTransporter {
        self.http_transport.clone()
    }

    pub(crate) fn concurrent_limit(&self) -> ConcurrentLimitLayer {
        self.concurrent_limit.clone()
    }
}

/// Normalize an endpoint URL to its canonical origin key (`scheme://host[:port]`).
///
/// Scheme and host are lowercased, default ports (`:80` for `http`, `:443` for
/// `https`) are omitted, and paths, queries, or trailing slashes are ignored.
pub(crate) fn normalize_endpoint_origin(endpoint: &str) -> String {
    let trimmed = endpoint.trim();
    if let Ok(url) = Url::parse(trimmed) {
        if matches!(url.scheme(), "http" | "https") && url.host().is_some() {
            return url.origin().ascii_serialization();
        }
    }
    trimmed.trim_end_matches('/').to_ascii_lowercase()
}

/// Derive the shared pool key for an [`OpenDalConfig`].
pub(crate) fn endpoint_origin_key(config: &OpenDalConfig) -> String {
    match config {
        OpenDalConfig::WebDav { endpoint, .. } => normalize_endpoint_origin(endpoint),
        OpenDalConfig::S3 {
            endpoint, region, ..
        } => {
            if endpoint.trim().is_empty() {
                format!("s3://{}", region.trim().to_ascii_lowercase())
            } else {
                normalize_endpoint_origin(endpoint)
            }
        }
    }
}

/// Return the pooled transport and concurrency limiter for `config`, creating it on first use.
pub(crate) fn shared_endpoint_transport(
    config: &OpenDalConfig,
    handle: Option<&Handle>,
) -> Result<Arc<EndpointTransport>, reqwest::Error> {
    let key = endpoint_origin_key(config);
    let mut pool = ENDPOINT_POOL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    pool.retain(|_, entry| entry.strong_count() > 0);
    if let Some(existing) = pool.get(&key).and_then(Weak::upgrade) {
        return Ok(existing);
    }
    let created = Arc::new(EndpointTransport::build(handle)?);
    pool.insert(key, Arc::downgrade(&created));
    Ok(created)
}

/// Build the retry policy for transient remote storage errors.
pub(crate) fn retry_layer() -> RetryLayer {
    RetryLayer::new()
        .with_max_times(RETRY_MAX_TIMES)
        .with_min_delay(RETRY_MIN_DELAY)
        .with_max_delay(RETRY_MAX_DELAY)
        .with_jitter()
}

/// Attach the pooled HTTP transport, shared concurrency limiter, and retry layer
/// for read-only filesystem operations.
///
/// The retry layer sits outside the concurrency limiter so backoff sleeps never
/// hold a request permit against the endpoint budget.
pub(crate) fn apply_read_only_pool(operator: Operator, transport: &EndpointTransport) -> Operator {
    operator
        .with_context(OperationContext::new().with_http_transport(transport.http_transport()))
        .layer(transport.concurrent_limit())
        .layer(retry_layer())
}

/// Attach the pooled HTTP transport and shared concurrency limiter for object
/// store operations without `RetryLayer`.
///
/// OpenDAL 0.59's `RetryLayer` unconditionally retries every error marked
/// `is_temporary()`, which includes S3 `409 Conflict` responses used for
/// optimistic concurrency control; omitting it preserves exact conflict errors.
pub(crate) fn apply_object_store_pool(
    operator: Operator,
    transport: &EndpointTransport,
) -> Operator {
    operator
        .with_context(OperationContext::new().with_http_transport(transport.http_transport()))
        .layer(transport.concurrent_limit())
}

#[cfg(test)]
mod tests {
    use super::{endpoint_origin_key, normalize_endpoint_origin, shared_endpoint_transport};
    use crate::OpenDalConfig;
    use std::sync::Arc;

    #[test]
    fn normalizes_endpoint_origins_consistently() {
        assert_eq!(
            normalize_endpoint_origin("HTTPS://NAS.Example.COM:443/webdav/music/"),
            "https://nas.example.com"
        );
        assert_eq!(
            normalize_endpoint_origin("http://192.168.1.10:80/dav"),
            "http://192.168.1.10"
        );
        assert_eq!(
            normalize_endpoint_origin("https://nas.example.com:8443/files?a=1"),
            "https://nas.example.com:8443"
        );
        assert_eq!(
            normalize_endpoint_origin("https://[::1]:5006/dav/"),
            "https://[::1]:5006"
        );
    }

    #[test]
    fn derives_fallback_key_for_default_s3_endpoint() {
        let s3 = OpenDalConfig::S3 {
            endpoint: String::new(),
            bucket: "my-bucket".into(),
            region: "US-East-1".into(),
            root: "music".into(),
            access_key_id: "key".into(),
            secret_access_key: "secret".into(),
        };
        assert_eq!(endpoint_origin_key(&s3), "s3://us-east-1");
    }

    #[test]
    fn shares_pooled_transport_across_same_origin_configs() {
        let fs_cfg = OpenDalConfig::WebDav {
            endpoint: "https://POOL-TEST.example.com:443/dav/library/".into(),
            root: "/music".into(),
            username: "alice".into(),
            password: "pw".into(),
        };
        let store_cfg = OpenDalConfig::WebDav {
            endpoint: "https://pool-test.example.com/dav".into(),
            root: "/music/.rune/sync".into(),
            username: "alice".into(),
            password: "pw".into(),
        };
        let other_cfg = OpenDalConfig::WebDav {
            endpoint: "https://pool-test.example.com:8443/dav".into(),
            root: "/music".into(),
            username: "alice".into(),
            password: "pw".into(),
        };

        let t1 = shared_endpoint_transport(&fs_cfg, None).unwrap();
        let t2 = shared_endpoint_transport(&store_cfg, None).unwrap();
        let t3 = shared_endpoint_transport(&other_cfg, None).unwrap();

        assert!(Arc::ptr_eq(&t1, &t2));
        assert!(!Arc::ptr_eq(&t1, &t3));
    }

    #[test]
    fn read_timeout_leaves_room_for_retry_inside_startup_budget() {
        use super::{CONNECT_TIMEOUT, READ_TIMEOUT, RETRY_MIN_DELAY};
        use std::time::Duration;

        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(10));
        assert_eq!(READ_TIMEOUT, Duration::from_secs(12));
        assert!(READ_TIMEOUT * 2 + RETRY_MIN_DELAY < Duration::from_secs(30));
    }
}
