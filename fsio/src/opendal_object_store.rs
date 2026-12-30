//! OpenDAL-backed object storage for the library's `.rune/sync/` namespace.
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    future::Future,
    time::{Duration, Instant},
};

use opendal::{Buffer, ErrorKind, Operator as AsyncOperator, services};
use sync::share::{
    ConditionalGet, ObjectEntry, ObjectStore, ObjectTag, ObjectValue, ProbeObject, StoreError,
};

use crate::OpenDalConfig;
use crate::opendal_pool::{
    RETRY_MAX_DELAY, RETRY_MAX_TIMES, RETRY_MIN_DELAY, apply_object_store_pool,
    shared_endpoint_transport,
};
use sync::protocol;
use uuid::Uuid;

const RETRY_TOTAL_BUDGET: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
struct RetryPolicy {
    max_retries: usize,
    min_delay: Duration,
    max_delay: Duration,
    total_budget: Duration,
    jitter: bool,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: RETRY_MAX_TIMES,
            min_delay: RETRY_MIN_DELAY,
            max_delay: RETRY_MAX_DELAY,
            total_budget: RETRY_TOTAL_BUDGET,
            jitter: true,
        }
    }
}

fn retry_delay(policy: RetryPolicy, attempt: usize) -> Duration {
    let shift = attempt.min(16) as u32;
    let factor = 1u32 << shift;
    let base = policy
        .min_delay
        .saturating_mul(factor)
        .min(policy.max_delay);
    if !policy.jitter || base.is_zero() {
        return base;
    }
    // Jitter within [base / 2, base] to reduce synchronized retries while keeping a backoff floor.
    let sample = u64::try_from(Uuid::new_v4().as_u128() % 1000).unwrap_or(u64::MAX);
    let half = base / 2;
    let extra = u64::try_from(half.as_nanos() * u128::from(sample) / 1000).unwrap_or(u64::MAX);
    half + Duration::from_nanos(extra)
}

async fn retry_transient<T, F, Fut>(policy: RetryPolicy, mut operation: F) -> Result<T, StoreError>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = Result<T, StoreError>>,
{
    let started = Instant::now();
    let mut attempt = 0;
    loop {
        match operation(attempt).await {
            Ok(value) => return Ok(value),
            Err(error @ StoreError::Transient(_))
                if attempt < policy.max_retries && started.elapsed() < policy.total_budget =>
            {
                let delay = retry_delay(policy, attempt)
                    .min(policy.total_budget.saturating_sub(started.elapsed()));
                attempt += 1;
                log::debug!(
                    "Retrying transient object-store error (attempt {attempt}/{}): {error:?}",
                    policy.max_retries
                );
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
            }
            Err(error) => return Err(error),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObjectStoreCapabilities {
    pub write_probe: bool,
    pub conditional_create: bool,
    pub conditional_put: bool,
    pub conditional_get: bool,
    pub list_etag: bool,
    pub stat_etag: bool,
}

fn is_strong_etag(tag: &ObjectTag) -> bool {
    let value = tag.as_str();
    !value.is_empty() && !value.starts_with("W/") && !value.starts_with("w/")
}

#[derive(Clone)]
pub struct OpenDalObjectStore {
    operator: AsyncOperator,
    retry_policy: RetryPolicy,
}

impl fmt::Debug for OpenDalObjectStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenDalObjectStore").finish_non_exhaustive()
    }
}

impl OpenDalObjectStore {
    /// Construct a share store rooted below `<backend-root>/.rune/sync/`.
    pub fn new(config: OpenDalConfig) -> Result<Self, StoreError> {
        let transport = shared_endpoint_transport(&config, None).map_err(|error| {
            StoreError::Permanent(format!("configure OpenDAL transport: {error}"))
        })?;
        let operator = match config {
            OpenDalConfig::WebDav {
                endpoint,
                root,
                username,
                password,
            } => {
                let root = sync_root(&root);
                let builder = services::Webdav::default()
                    .endpoint(&endpoint)
                    .root(&root)
                    .username(&username)
                    .password(&password);
                apply_object_store_pool(AsyncOperator::new(builder).map_err(map_error)?, &transport)
            }
            OpenDalConfig::S3 {
                endpoint,
                bucket,
                region,
                root,
                access_key_id,
                secret_access_key,
            } => {
                let root = sync_root(&root);
                let builder = services::S3::default()
                    .endpoint(&endpoint)
                    .bucket(&bucket)
                    .region(&region)
                    .root(&root)
                    .access_key_id(&access_key_id)
                    .secret_access_key(&secret_access_key)
                    .disable_config_load();
                apply_object_store_pool(AsyncOperator::new(builder).map_err(map_error)?, &transport)
            }
        };
        Ok(Self {
            operator,
            retry_policy: RetryPolicy::default(),
        })
    }

    #[cfg(test)]
    fn with_retry_policy(mut self, retry_policy: RetryPolicy) -> Self {
        self.retry_policy = retry_policy;
        self
    }

    /// Run the required roundtrip and independent conditional-feature probes below this device's prefix.
    /// The scratch objects are named by [`ProbeObject`], so share listings pass over them.
    pub async fn probe(&self, own_prefix: &str) -> Result<ObjectStoreCapabilities, StoreError> {
        let prefix = validate_device_prefix(own_prefix)?;
        let scratch_key = |object: ProbeObject| format!("{prefix}{}", object.name(Uuid::new_v4()));
        let name = scratch_key(ProbeObject::Roundtrip);
        let bytes = b"rune object-store probe";
        let mut caps = ObjectStoreCapabilities::default();
        let probe_result = async {
            self.put(&name, bytes).await?;
            let value = self.get(&name).await?;
            if value.bytes != bytes {
                return Err(StoreError::Permanent(
                    "object-store probe returned different bytes".into(),
                ));
            }
            let listed = self.list_prefix(&prefix).await?;
            if !listed.iter().any(|key| key == &name) {
                return Err(StoreError::Permanent(
                    "object-store probe object is absent from LIST".into(),
                ));
            }
            self.delete(&name).await?;
            match self.get(&name).await {
                Err(StoreError::NotFound) => {}
                Err(err) => return Err(err),
                Ok(_) => {
                    return Err(StoreError::Permanent(
                        "object-store probe DELETE did not remove object".into(),
                    ));
                }
            }
            Ok(())
        }
        .await;
        if let Err(error) = probe_result {
            let _ = self.delete(&name).await;
            return Err(error);
        }
        caps.write_probe = true;

        let etag_key = scratch_key(ProbeObject::Roundtrip);
        let (list_etag, stat_etag) = self.probe_etag_capabilities(&prefix, &etag_key).await;
        caps.list_etag = list_etag;
        caps.stat_etag = stat_etag;

        let create_key = scratch_key(ProbeObject::ConditionalCreate);
        if self.create(&create_key, bytes).await.is_ok() {
            caps.conditional_create = matches!(
                self.create(&create_key, bytes).await,
                Err(StoreError::PreconditionFailed)
            );
            let _ = self.delete(&create_key).await;
        }

        let match_key = scratch_key(ProbeObject::ConditionalPut);
        if self.put(&match_key, bytes).await.is_ok() {
            if let Ok(original) = self.get(&match_key).await {
                if self
                    .put_if_match(&match_key, &original.tag, b"fresh")
                    .await
                    .is_ok()
                {
                    let stale_fails = matches!(
                        self.put_if_match(&match_key, &original.tag, b"stale").await,
                        Err(StoreError::PreconditionFailed)
                    );
                    caps.conditional_put = stale_fails;
                }
            }
            let _ = self.delete(&match_key).await;
        }

        // Share sync takes "not modified" for an object that still has its tag and fails a pass on
        // an error, so conditional GET counts only if the store answers "not modified" for the
        // object's own tag and sends the object for another tag.
        let get_key = scratch_key(ProbeObject::ConditionalGet);
        if self.put(&get_key, bytes).await.is_ok() {
            if let Ok(original) = self.get(&get_key).await {
                let unchanged = matches!(
                    self.get_if_none_match(&get_key, &original.tag).await,
                    Ok(ConditionalGet::NotModified)
                );
                let other_tag = ObjectTag::new(format!("\"{}\"", Uuid::new_v4()));
                let changed = matches!(
                    self.get_if_none_match(&get_key, &other_tag).await,
                    Ok(ConditionalGet::Modified(value)) if value.bytes == bytes
                );
                caps.conditional_get = unchanged && changed;
            }
            let _ = self.delete(&get_key).await;
        }
        Ok(caps)
    }

    /// Probes whether LIST and STAT report strong ETags that match GET and change when an object
    /// is overwritten with different bytes of the same length. Failures are non-fatal and leave
    /// both flags disabled.
    async fn probe_etag_capabilities(&self, prefix: &str, key: &str) -> (bool, bool) {
        let bytes_a = b"probe-etag-alpha";
        let bytes_b = b"probe-etag-bravo";
        debug_assert_eq!(bytes_a.len(), bytes_b.len());
        let result = async {
            self.put(key, bytes_a).await?;
            let get_a = self.get(key).await?;
            if get_a.bytes != bytes_a || !is_strong_etag(&get_a.tag) {
                return Ok((false, false));
            }
            let list_a_matches = self
                .list_prefix_entries(prefix)
                .await
                .ok()
                .and_then(|entries| entries.into_iter().find(|entry| entry.key == key))
                .and_then(|entry| entry.tag)
                .as_ref()
                == Some(&get_a.tag);
            let stat_a_matches =
                self.stat_tag(key).await.ok().flatten().as_ref() == Some(&get_a.tag);
            if !list_a_matches && !stat_a_matches {
                return Ok((false, false));
            }

            self.put(key, bytes_b).await?;
            let get_b = self.get(key).await?;
            if get_b.bytes != bytes_b || !is_strong_etag(&get_b.tag) || get_a.tag == get_b.tag {
                return Ok((false, false));
            }
            let list_etag = list_a_matches
                && self
                    .list_prefix_entries(prefix)
                    .await
                    .ok()
                    .and_then(|entries| entries.into_iter().find(|entry| entry.key == key))
                    .and_then(|entry| entry.tag)
                    .as_ref()
                    == Some(&get_b.tag);
            let stat_etag = stat_a_matches
                && self.stat_tag(key).await.ok().flatten().as_ref() == Some(&get_b.tag);
            Ok::<(bool, bool), StoreError>((list_etag, stat_etag))
        }
        .await;
        let _ = self.delete(key).await;
        result.unwrap_or((false, false))
    }
}

fn sync_root(root: &str) -> String {
    let root = root.trim_matches('/');
    if root.is_empty() {
        ".rune/sync/".into()
    } else {
        format!("{root}/.rune/sync/")
    }
}

fn validate_device_prefix(prefix: &str) -> Result<String, StoreError> {
    let prefix = prefix.trim_matches('/');
    if !prefix.starts_with("devices/")
        || prefix
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(StoreError::Permanent(
            "probe prefix must be a device-owned devices/ prefix".into(),
        ));
    }
    Ok(format!("{prefix}/"))
}

fn object_key(key: &str) -> Result<String, StoreError> {
    if key.is_empty()
        || key.starts_with('/')
        || key
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(StoreError::Permanent("invalid object key".into()));
    }
    Ok(key.to_owned())
}

fn etag(metadata: &opendal::Metadata, _bytes: &[u8]) -> Result<ObjectTag, StoreError> {
    metadata
        .etag()
        .map(|value| ObjectTag::new(value.to_owned()))
        .ok_or_else(|| StoreError::Permanent("OpenDAL response omitted ETag".into()))
}

impl OpenDalObjectStore {
    /// The object's tag after a write. Servers such as Apache httpd with mod_dav send no ETag
    /// with the PUT response, though they report one for GET and PROPFIND, so the tag is then
    /// read back with STAT. The read-back is not atomic with the write — another device writing
    /// in between would put its own tag here — but servers of this kind do not answer the
    /// conditional writes that depend on the tag's exactness either, so the probe reports them
    /// as unconditional-write shares rather than rejecting them outright.
    async fn write_tag(
        &self,
        key: &str,
        metadata: opendal::Metadata,
        bytes: &[u8],
    ) -> Result<ObjectTag, StoreError> {
        if let Some(tag) = metadata.etag() {
            return Ok(ObjectTag::new(tag.to_owned()));
        }
        let stat = retry_transient(self.retry_policy, |_| async {
            self.operator
                .stat(key)
                .await
                .map_err(|error| operation_error("STAT after write", key, error))
        })
        .await?;
        etag(&stat, bytes).map_err(|error| match error {
            StoreError::Permanent(message) => StoreError::Permanent(format!(
                "write {key}: server omits ETag from both write and stat responses: {message}"
            )),
            other => other,
        })
    }

    async fn get_once(&self, key: &str) -> Result<ObjectValue, StoreError> {
        let reader = self
            .operator
            .reader(key)
            .await
            .map_err(|error| operation_error("GET", key, error))?;
        let bytes = reader
            .read(..)
            .await
            .map_err(|error| operation_error("read GET", key, error))?
            .to_vec();
        let metadata = reader
            .metadata()
            .cloned()
            .ok_or_else(|| StoreError::Permanent("OpenDAL GET response omitted metadata".into()))?;
        let tag = etag(&metadata, &bytes)?;
        Ok(ObjectValue { bytes, tag })
    }

    async fn verify_conditional_write_after_conflict(
        &self,
        key: &str,
        bytes: &[u8],
    ) -> Result<ConditionalWriteOutcome, StoreError> {
        match self.get_once(key).await {
            Ok(existing) if existing.bytes == bytes => {
                Ok(ConditionalWriteOutcome::Existing(existing.tag))
            }
            Ok(_) => Err(StoreError::PreconditionFailed),
            Err(error @ StoreError::Transient(_)) => Err(error),
            Err(_) => Err(StoreError::PreconditionFailed),
        }
    }
}

enum ConditionalWriteOutcome {
    Metadata(opendal::Metadata),
    Existing(ObjectTag),
}

fn map_error(error: opendal::Error) -> StoreError {
    let display = error.to_string();
    let detail = format!("{error:#?}");
    if detail.contains("RequestTimeTooSkewed") || display.contains("RequestTimeTooSkewed") {
        return StoreError::ClockSkew;
    }
    if let Some(status) = response_status(&detail).or_else(|| response_status(&display)) {
        return map_http_status(status, &detail, error.is_temporary());
    }
    let lower_detail = detail.to_ascii_lowercase();
    match error.kind() {
        ErrorKind::NotFound => StoreError::NotFound,
        ErrorKind::PermissionDenied => StoreError::PermissionDenied,
        ErrorKind::ConditionNotMatch | ErrorKind::Conflict | ErrorKind::AlreadyExists => {
            StoreError::PreconditionFailed
        }
        ErrorKind::RateLimited => StoreError::Transient(error.to_string()),
        _ if error.is_temporary() => StoreError::Transient(error.to_string()),
        ErrorKind::Unexpected
            if lower_detail.contains("timeout")
                || lower_detail.contains("timed out")
                || lower_detail.contains("connection refused")
                || lower_detail.contains("connection reset")
                || lower_detail.contains("connection closed")
                || lower_detail.contains("broken pipe")
                || lower_detail.contains("unexpected eof")
                || lower_detail.contains("incomplete message")
                || lower_detail.contains("reset by peer") =>
        {
            StoreError::Transient(error.to_string())
        }
        _ => StoreError::Permanent(error.to_string()),
    }
}

fn operation_error(operation: &str, key: &str, error: opendal::Error) -> StoreError {
    match map_error(error) {
        StoreError::Transient(message) => {
            StoreError::Transient(format!("{operation} {key}: {message}"))
        }
        StoreError::Permanent(message) => {
            StoreError::Permanent(format!("{operation} {key}: {message}"))
        }
        other => other,
    }
}

fn response_status(detail: &str) -> Option<u16> {
    for marker in [
        "HTTP/1.0 ",
        "HTTP/1.1 ",
        "HTTP/2 ",
        "HTTP/3 ",
        "status: ",
        "status=",
        "status ",
    ] {
        for (idx, _) in detail.match_indices(marker) {
            let suffix = detail[idx + marker.len()..].trim_start();
            let bytes = suffix.as_bytes();
            if bytes.len() >= 3
                && bytes[..3].iter().all(u8::is_ascii_digit)
                && bytes.get(3).is_none_or(|b| !b.is_ascii_digit())
            {
                if let Ok(code) = suffix[..3].parse::<u16>() {
                    if (100..=599).contains(&code) {
                        return Some(code);
                    }
                }
            }
        }
    }
    None
}

fn map_http_status(status: u16, detail: &str, temporary: bool) -> StoreError {
    match status {
        404 => StoreError::NotFound,
        401 => StoreError::Unauthorized,
        403 => StoreError::PermissionDenied,
        409 | 412 => StoreError::PreconditionFailed,
        408 | 423 | 429 | 500..=599 => StoreError::Transient(detail.to_owned()),
        400..=499 => StoreError::Permanent(detail.to_owned()),
        _ if temporary => StoreError::Transient(detail.to_owned()),
        _ => StoreError::Permanent(detail.to_owned()),
    }
}

impl ObjectStore for OpenDalObjectStore {
    fn get<'a>(&'a self, key: &'a str) -> protocol::BoxFuture<'a, ObjectValue, StoreError> {
        Box::pin(async move {
            let key = object_key(key)?;
            retry_transient(self.retry_policy, |_| self.get_once(&key)).await
        })
    }

    fn get_if_none_match<'a>(
        &'a self,
        key: &'a str,
        tag: &'a ObjectTag,
    ) -> protocol::BoxFuture<'a, ConditionalGet, StoreError> {
        Box::pin(async move {
            let key = object_key(key)?;
            retry_transient(self.retry_policy, |_| async {
                let reader = match self
                    .operator
                    .reader_with(&key)
                    .if_none_match(tag.as_str())
                    .await
                {
                    Ok(reader) => reader,
                    Err(error) if error.kind() == ErrorKind::ConditionNotMatch => {
                        return Ok(ConditionalGet::NotModified);
                    }
                    Err(error) => return Err(operation_error("conditional GET", &key, error)),
                };
                let bytes = match reader.read(..).await {
                    Ok(bytes) => bytes.to_vec(),
                    Err(error) if error.kind() == ErrorKind::ConditionNotMatch => {
                        return Ok(ConditionalGet::NotModified);
                    }
                    Err(error) => return Err(operation_error("read conditional GET", &key, error)),
                };
                let metadata = reader.metadata().cloned().ok_or_else(|| {
                    StoreError::Permanent("OpenDAL GET response omitted metadata".into())
                })?;
                Ok(ConditionalGet::Modified(ObjectValue {
                    tag: etag(&metadata, &bytes)?,
                    bytes,
                }))
            })
            .await
        })
    }

    fn put<'a>(
        &'a self,
        key: &'a str,
        bytes: &'a [u8],
    ) -> protocol::BoxFuture<'a, ObjectTag, StoreError> {
        Box::pin(async move {
            let key = object_key(key)?;
            let payload = Buffer::from(bytes.to_vec());
            let metadata = retry_transient(self.retry_policy, |_| {
                let payload = payload.clone();
                let key = key.clone();
                async move {
                    self.operator
                        .write(&key, payload)
                        .await
                        .map_err(|error| operation_error("PUT", &key, error))
                }
            })
            .await?;
            self.write_tag(&key, metadata, bytes).await
        })
    }

    fn create<'a>(
        &'a self,
        key: &'a str,
        bytes: &'a [u8],
    ) -> protocol::BoxFuture<'a, ObjectTag, StoreError> {
        Box::pin(async move {
            let key = object_key(key)?;
            let payload = Buffer::from(bytes.to_vec());
            let outcome = retry_transient(self.retry_policy, |attempt| {
                let payload = payload.clone();
                let key = key.clone();
                async move {
                    match self
                        .operator
                        .write_with(&key, payload)
                        .if_not_exists(true)
                        .await
                    {
                        Ok(metadata) => Ok(ConditionalWriteOutcome::Metadata(metadata)),
                        Err(error) => {
                            let mapped = operation_error("CREATE", &key, error);
                            if attempt > 0 && mapped == StoreError::PreconditionFailed {
                                return self
                                    .verify_conditional_write_after_conflict(&key, bytes)
                                    .await;
                            }
                            Err(mapped)
                        }
                    }
                }
            })
            .await?;
            match outcome {
                ConditionalWriteOutcome::Metadata(metadata) => {
                    self.write_tag(&key, metadata, bytes).await
                }
                ConditionalWriteOutcome::Existing(tag) => Ok(tag),
            }
        })
    }

    fn put_if_match<'a>(
        &'a self,
        key: &'a str,
        tag: &'a ObjectTag,
        bytes: &'a [u8],
    ) -> protocol::BoxFuture<'a, ObjectTag, StoreError> {
        Box::pin(async move {
            let key = object_key(key)?;
            let payload = Buffer::from(bytes.to_vec());
            let outcome = retry_transient(self.retry_policy, |attempt| {
                let payload = payload.clone();
                let key = key.clone();
                async move {
                    match self
                        .operator
                        .write_with(&key, payload)
                        .if_match(tag.as_str())
                        .await
                    {
                        Ok(metadata) => Ok(ConditionalWriteOutcome::Metadata(metadata)),
                        Err(error) => {
                            let mapped = operation_error("PUT if-match", &key, error);
                            if attempt > 0 && mapped == StoreError::PreconditionFailed {
                                return self
                                    .verify_conditional_write_after_conflict(&key, bytes)
                                    .await;
                            }
                            Err(mapped)
                        }
                    }
                }
            })
            .await?;
            match outcome {
                ConditionalWriteOutcome::Metadata(metadata) => {
                    self.write_tag(&key, metadata, bytes).await
                }
                ConditionalWriteOutcome::Existing(tag) => Ok(tag),
            }
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> protocol::BoxFuture<'a, (), StoreError> {
        Box::pin(async move {
            let key = object_key(key)?;
            match retry_transient(self.retry_policy, |_| async {
                self.operator
                    .delete(&key)
                    .await
                    .map_err(|error| operation_error("DELETE", &key, error))
            })
            .await
            {
                Ok(()) | Err(StoreError::NotFound) => Ok(()),
                Err(error) => Err(error),
            }
        })
    }

    fn list_prefix<'a>(
        &'a self,
        prefix: &'a str,
    ) -> protocol::BoxFuture<'a, Vec<String>, StoreError> {
        Box::pin(async move {
            let entries = self.list_prefix_entries(prefix).await?;
            Ok(entries.into_iter().map(|entry| entry.key).collect())
        })
    }

    fn list_prefix_entries<'a>(
        &'a self,
        prefix: &'a str,
    ) -> protocol::BoxFuture<'a, Vec<ObjectEntry>, StoreError> {
        Box::pin(async move {
            const LIST_CONCURRENCY: usize = 4;
            let prefix = if prefix.is_empty() {
                String::new()
            } else {
                format!("{}/", object_key(prefix.trim_end_matches('/'))?)
            };
            let mut pending = std::collections::VecDeque::from([prefix.clone()]);
            let mut visited = BTreeSet::from([prefix]);
            let mut objects = BTreeMap::new();
            let mut in_flight = tokio::task::JoinSet::new();
            loop {
                while in_flight.len() < LIST_CONCURRENCY {
                    let Some(path) = pending.pop_front() else {
                        break;
                    };
                    let operator = self.operator.clone();
                    let retry_policy = self.retry_policy;
                    in_flight.spawn(async move {
                        let entries = retry_transient(retry_policy, |_| async {
                            operator
                                .list(&path)
                                .await
                                .map_err(|error| operation_error("LIST", &path, error))
                        })
                        .await?;
                        Ok::<_, StoreError>(entries)
                    });
                }
                let Some(joined) = in_flight.join_next().await else {
                    break;
                };
                let entries = joined.map_err(|error| {
                    StoreError::Transient(format!("list task failed: {error}"))
                })??;
                for entry in entries {
                    if entry.metadata().mode().is_file() {
                        let tag = entry.metadata().etag().map(ObjectTag::new);
                        objects.insert(entry.path().to_owned(), tag);
                    } else if entry.metadata().mode().is_dir()
                        && visited.insert(entry.path().to_owned())
                    {
                        pending.push_back(entry.path().to_owned());
                    }
                }
            }
            Ok(objects
                .into_iter()
                .map(|(key, tag)| ObjectEntry { key, tag })
                .collect())
        })
    }

    fn list_children<'a>(
        &'a self,
        prefix: &'a str,
    ) -> protocol::BoxFuture<'a, Vec<String>, StoreError> {
        Box::pin(async move {
            let path = if prefix.is_empty() {
                String::new()
            } else {
                format!("{}/", object_key(prefix.trim_end_matches('/'))?)
            };
            let operator = self.operator.clone();
            let retry_policy = self.retry_policy;
            let entries = retry_transient(retry_policy, |_| async {
                operator
                    .list(&path)
                    .await
                    .map_err(|error| operation_error("LIST", &path, error))
            })
            .await?;
            let mut children = BTreeSet::new();
            for entry in entries {
                let entry_path = entry.path();
                if entry_path == path || (path.is_empty() && entry_path == "/") {
                    continue;
                }
                if entry.metadata().mode().is_dir() {
                    let normalized = if entry_path.ends_with('/') {
                        entry_path.to_owned()
                    } else {
                        format!("{entry_path}/")
                    };
                    children.insert(normalized);
                } else if entry.metadata().mode().is_file() {
                    children.insert(entry_path.to_owned());
                }
            }
            Ok(children.into_iter().collect())
        })
    }

    fn stat_tag<'a>(
        &'a self,
        key: &'a str,
    ) -> protocol::BoxFuture<'a, Option<ObjectTag>, StoreError> {
        Box::pin(async move {
            let key = object_key(key)?;
            let metadata = retry_transient(self.retry_policy, |_| async {
                self.operator
                    .stat(&key)
                    .await
                    .map_err(|error| operation_error("STAT", &key, error))
            })
            .await?;
            Ok(metadata.etag().map(ObjectTag::new))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{map_error, map_http_status, response_status, sync_root, validate_device_prefix};
    use opendal::{Error, ErrorKind};
    use sync::share::StoreError;

    #[test]
    fn maps_http_statuses_to_store_errors() {
        assert_eq!(map_http_status(404, "404", false), StoreError::NotFound);
        assert_eq!(
            map_http_status(412, "412", false),
            StoreError::PreconditionFailed
        );
        assert_eq!(
            map_http_status(409, "conditional conflict", false),
            StoreError::PreconditionFailed
        );
        for status in [408, 423, 429, 500, 503, 599] {
            assert!(matches!(
                map_http_status(status, "temporary", false),
                StoreError::Transient(_)
            ));
        }
        assert_eq!(
            map_http_status(401, "unauthorized", false),
            StoreError::Unauthorized
        );
        assert_eq!(
            map_http_status(403, "permission denied", false),
            StoreError::PermissionDenied
        );
        for status in [400, 422] {
            assert!(matches!(
                map_http_status(status, "permanent", false),
                StoreError::Permanent(_)
            ));
        }
        assert!(matches!(
            map_http_status(0, "network", true),
            StoreError::Transient(_)
        ));
    }

    #[test]
    fn maps_opendal_errors_and_s3_clock_skew() {
        assert_eq!(
            map_error(Error::new(ErrorKind::NotFound, "missing")),
            StoreError::NotFound
        );
        assert_eq!(
            map_error(Error::new(ErrorKind::PermissionDenied, "read-only share")),
            StoreError::PermissionDenied
        );
        assert_eq!(
            map_error(Error::new(ErrorKind::ConditionNotMatch, "condition")),
            StoreError::PreconditionFailed
        );
        assert_eq!(
            map_error(Error::new(ErrorKind::AlreadyExists, "already exists")),
            StoreError::PreconditionFailed
        );
        assert_eq!(
            map_error(Error::new(ErrorKind::Conflict, "conflict")),
            StoreError::PreconditionFailed
        );
        assert!(matches!(
            map_error(Error::new(ErrorKind::RateLimited, "rate limited")),
            StoreError::Transient(_)
        ));
        assert_eq!(
            map_error(Error::new(ErrorKind::PermissionDenied, "permission denied")),
            StoreError::PermissionDenied
        );
        let skew = Error::new(ErrorKind::Unexpected, "RequestTimeTooSkewed");
        assert_eq!(map_error(skew), StoreError::ClockSkew);
        for message in [
            "connection refused",
            "request timed out",
            "connection closed",
            "broken pipe",
            "unexpected eof",
            "incomplete message",
            "reset by peer",
        ] {
            assert!(
                matches!(
                    map_error(Error::new(ErrorKind::Unexpected, message)),
                    StoreError::Transient(_)
                ),
                "{message} must map to Transient"
            );
        }
        assert!(matches!(
            map_error(Error::new(
                ErrorKind::PermissionDenied,
                "HTTP/1.1 423 Locked"
            )),
            StoreError::Transient(_)
        ));
        assert!(matches!(
            map_error(Error::new(
                ErrorKind::Unexpected,
                "HTTP/1.1 503 unavailable"
            )),
            StoreError::Transient(_)
        ));
        assert!(matches!(
            map_error(Error::new(
                ErrorKind::Unexpected,
                "HTTP/1.1 429 Too Many Requests"
            )),
            StoreError::Transient(_)
        ));
        assert!(matches!(
            map_error(Error::new(
                ErrorKind::Unexpected,
                "HTTP/1.1 400 Bad Request"
            )),
            StoreError::Permanent(_)
        ));
    }

    #[test]
    fn recognizes_http_status_and_scopes_share_paths() {
        assert_eq!(
            response_status("response: HTTP/1.1 412 Precondition Failed"),
            Some(412)
        );
        assert_eq!(response_status("HTTP/1.0 503 Unavailable"), Some(503));
        assert_eq!(response_status("HTTP/2 429 Too Many Requests"), Some(429));
        assert_eq!(response_status("HTTP/3 502 Bad Gateway"), Some(502));
        assert_eq!(response_status("status: 408"), Some(408));
        assert_eq!(response_status("status=504"), Some(504));
        assert_eq!(response_status("status 423 Locked"), Some(423));
        assert_eq!(response_status("status: 4040"), None);
        assert_eq!(response_status("status: 999"), None);
        assert_eq!(response_status("status: +53"), None);
        assert_eq!(sync_root("music"), "music/.rune/sync/");
        assert_eq!(sync_root("/"), ".rune/sync/");
        assert_eq!(
            validate_device_prefix("devices/abc.generation").unwrap(),
            "devices/abc.generation/"
        );
        assert!(validate_device_prefix("library.json").is_err());
    }

    use super::{OpenDalObjectStore, RetryPolicy};
    use crate::OpenDalConfig;
    use std::collections::{BTreeMap, VecDeque};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;
    use sync::share::{ObjectStore, ObjectTag};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    enum ScriptedResponse {
        Http {
            status: u16,
            reason: &'static str,
            headers: Vec<(&'static str, &'static str)>,
            body: Vec<u8>,
        },
        DropConnection,
    }

    async fn start_scripted_server(
        responses: Vec<ScriptedResponse>,
    ) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
        let server_hits = hits.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer).await;
                server_hits.fetch_add(1, Ordering::SeqCst);
                let next = queue.lock().unwrap().pop_front();
                match next {
                    Some(ScriptedResponse::Http {
                        status,
                        reason,
                        headers,
                        body,
                    }) => {
                        let mut head = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
                            body.len()
                        );
                        for (name, value) in headers {
                            head.push_str(&format!("{name}: {value}\r\n"));
                        }
                        head.push_str("\r\n");
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                        let _ = stream.flush().await;
                    }
                    Some(ScriptedResponse::DropConnection) | None => {
                        drop(stream);
                    }
                }
            }
        });
        (format!("http://{addr}"), hits, handle)
    }

    fn fast_store(endpoint: String) -> OpenDalObjectStore {
        let config = OpenDalConfig::WebDav {
            endpoint,
            root: "/dav/".into(),
            username: "user".into(),
            password: "pw".into(),
        };
        OpenDalObjectStore::new(config)
            .unwrap()
            .with_retry_policy(RetryPolicy {
                max_retries: 3,
                min_delay: Duration::from_millis(1),
                max_delay: Duration::from_millis(5),
                total_budget: Duration::from_secs(30),
                jitter: false,
            })
    }

    #[tokio::test]
    async fn retries_transient_503_and_423_on_get_and_succeeds() {
        let (endpoint, hits, server) = start_scripted_server(vec![
            ScriptedResponse::Http {
                status: 503,
                reason: "Service Unavailable",
                headers: vec![],
                body: b"busy".to_vec(),
            },
            ScriptedResponse::Http {
                status: 423,
                reason: "Locked",
                headers: vec![],
                body: b"locked".to_vec(),
            },
            ScriptedResponse::Http {
                status: 200,
                reason: "OK",
                headers: vec![("ETag", "\"tag-1\"")],
                body: b"hello".to_vec(),
            },
        ])
        .await;
        let store = fast_store(endpoint);
        let value = store.get("library.json").await.unwrap();
        assert_eq!(value.bytes, b"hello");
        assert_eq!(value.tag.as_str(), "\"tag-1\"");
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        server.abort();
    }

    #[tokio::test]
    async fn retries_transient_connection_drop_on_get_and_succeeds() {
        let (endpoint, hits, server) = start_scripted_server(vec![
            ScriptedResponse::DropConnection,
            ScriptedResponse::Http {
                status: 200,
                reason: "OK",
                headers: vec![("ETag", "\"tag-2\"")],
                body: b"recovered".to_vec(),
            },
        ])
        .await;
        let store = fast_store(endpoint);
        let value = store.get("library.json").await.unwrap();
        assert_eq!(value.bytes, b"recovered");
        assert_eq!(value.tag.as_str(), "\"tag-2\"");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    fn fast_s3_store(endpoint: String) -> OpenDalObjectStore {
        let config = OpenDalConfig::S3 {
            endpoint,
            bucket: "bucket".into(),
            region: "us-east-1".into(),
            root: "/library/".into(),
            access_key_id: "access".into(),
            secret_access_key: "secret".into(),
        };
        OpenDalObjectStore::new(config)
            .unwrap()
            .with_retry_policy(RetryPolicy {
                max_retries: 3,
                min_delay: Duration::from_millis(1),
                max_delay: Duration::from_millis(5),
                total_budget: Duration::from_secs(30),
                jitter: false,
            })
    }

    #[tokio::test]
    async fn never_retries_409_or_412_on_conditional_writes() {
        for (status, reason) in [(409, "Conflict"), (412, "Precondition Failed")] {
            let (endpoint, hits, server) = start_scripted_server(vec![ScriptedResponse::Http {
                status,
                reason,
                headers: vec![],
                body: b"conflict".to_vec(),
            }])
            .await;
            let store = fast_s3_store(endpoint);
            let result = store
                .put_if_match("devices/a.b/head.0", &ObjectTag::new("\"old\""), b"data")
                .await;
            assert_eq!(
                result,
                Err(StoreError::PreconditionFailed),
                "HTTP {status} must map to PreconditionFailed"
            );
            assert_eq!(
                hits.load(Ordering::SeqCst),
                1,
                "HTTP {status} must never be retried"
            );
            server.abort();
        }
    }

    #[tokio::test]
    async fn retries_transient_503_on_put_and_succeeds() {
        let (endpoint, hits, server) = start_scripted_server(vec![
            ScriptedResponse::Http {
                status: 503,
                reason: "Service Unavailable",
                headers: vec![],
                body: b"retry".to_vec(),
            },
            ScriptedResponse::Http {
                status: 201,
                reason: "Created",
                headers: vec![("ETag", "\"put-tag\"")],
                body: vec![],
            },
        ])
        .await;
        let store = fast_s3_store(endpoint);
        let tag = store.put("library.json", b"payload").await.unwrap();
        assert_eq!(tag.as_str(), "\"put-tag\"");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn retries_transient_429_on_get_and_succeeds() {
        let (endpoint, hits, server) = start_scripted_server(vec![
            ScriptedResponse::Http {
                status: 429,
                reason: "Too Many Requests",
                headers: vec![],
                body: b"slow down".to_vec(),
            },
            ScriptedResponse::Http {
                status: 200,
                reason: "OK",
                headers: vec![("ETag", "\"tag-429\"")],
                body: b"ok".to_vec(),
            },
        ])
        .await;
        let store = fast_store(endpoint);
        let value = store.get("library.json").await.unwrap();
        assert_eq!(value.bytes, b"ok");
        assert_eq!(value.tag.as_str(), "\"tag-429\"");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn never_retries_409_or_412_on_create() {
        for (status, reason) in [(409, "Conflict"), (412, "Precondition Failed")] {
            let (endpoint, hits, server) = start_scripted_server(vec![ScriptedResponse::Http {
                status,
                reason,
                headers: vec![],
                body: b"exists".to_vec(),
            }])
            .await;
            let store = fast_s3_store(endpoint);
            let result = store.create("devices/a.b/head.0", b"data").await;
            assert_eq!(
                result,
                Err(StoreError::PreconditionFailed),
                "HTTP {status} must map to PreconditionFailed"
            );
            assert_eq!(
                hits.load(Ordering::SeqCst),
                1,
                "HTTP {status} must never be retried or trigger read-back on attempt 0"
            );
            server.abort();
        }
    }

    #[tokio::test]
    async fn recovers_create_after_post_commit_connection_drop_via_read_back() {
        let (endpoint, hits, server) = start_scripted_server(vec![
            // Attempt 0 commits remotely then connection drops before response.
            ScriptedResponse::DropConnection,
            // Attempt 1 sees 412 because attempt 0 already committed.
            ScriptedResponse::Http {
                status: 412,
                reason: "Precondition Failed",
                headers: vec![],
                body: b"exists".to_vec(),
            },
            // Read-back GET confirms matching bytes and returns the committed ETag.
            ScriptedResponse::Http {
                status: 200,
                reason: "OK",
                headers: vec![("ETag", "\"committed-create\"")],
                body: b"idempotent-payload".to_vec(),
            },
        ])
        .await;
        let store = fast_s3_store(endpoint);
        let tag = store
            .create("devices/a.b/head.0", b"idempotent-payload")
            .await
            .unwrap();
        assert_eq!(tag.as_str(), "\"committed-create\"");
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        server.abort();
    }

    #[tokio::test]
    async fn recovers_put_if_match_after_post_commit_connection_drop_via_read_back() {
        let (endpoint, hits, server) = start_scripted_server(vec![
            ScriptedResponse::DropConnection,
            ScriptedResponse::Http {
                status: 412,
                reason: "Precondition Failed",
                headers: vec![],
                body: b"etag mismatch".to_vec(),
            },
            ScriptedResponse::Http {
                status: 200,
                reason: "OK",
                headers: vec![("ETag", "\"committed-put\"")],
                body: b"updated-payload".to_vec(),
            },
        ])
        .await;
        let store = fast_s3_store(endpoint);
        let tag = store
            .put_if_match(
                "devices/a.b/head.0",
                &ObjectTag::new("\"old\""),
                b"updated-payload",
            )
            .await
            .unwrap();
        assert_eq!(tag.as_str(), "\"committed-put\"");
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        server.abort();
    }

    #[tokio::test]
    async fn returns_precondition_failed_when_post_commit_read_back_bytes_mismatch() {
        let (endpoint, hits, server) = start_scripted_server(vec![
            ScriptedResponse::DropConnection,
            ScriptedResponse::Http {
                status: 412,
                reason: "Precondition Failed",
                headers: vec![],
                body: b"etag mismatch".to_vec(),
            },
            ScriptedResponse::Http {
                status: 200,
                reason: "OK",
                headers: vec![("ETag", "\"other-writer\"")],
                body: b"different-payload".to_vec(),
            },
        ])
        .await;
        let store = fast_s3_store(endpoint);
        let result = store
            .put_if_match(
                "devices/a.b/head.0",
                &ObjectTag::new("\"old\""),
                b"expected-payload",
            )
            .await;
        assert_eq!(result, Err(StoreError::PreconditionFailed));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        server.abort();
    }

    #[tokio::test]
    async fn retries_transient_503_on_list_prefix_and_succeeds() {
        let s3_list_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
  <Name>bucket</Name>
  <Prefix>library/.rune/sync/devices/a.b/</Prefix>
  <KeyCount>1</KeyCount>
  <MaxKeys>1000</MaxKeys>
  <IsTruncated>false</IsTruncated>
  <Contents>
    <Key>library/.rune/sync/devices/a.b/head.0</Key>
    <LastModified>2026-01-01T00:00:00.000Z</LastModified>
    <ETag>"etag-0"</ETag>
    <Size>4</Size>
  </Contents>
</ListBucketResult>"#;
        let (endpoint, hits, server) = start_scripted_server(vec![
            ScriptedResponse::Http {
                status: 503,
                reason: "Service Unavailable",
                headers: vec![],
                body: b"busy".to_vec(),
            },
            ScriptedResponse::Http {
                status: 200,
                reason: "OK",
                headers: vec![("Content-Type", "application/xml")],
                body: s3_list_xml.as_bytes().to_vec(),
            },
        ])
        .await;
        let store = fast_s3_store(endpoint);
        let keys = store.list_prefix("devices/a.b").await.unwrap();
        assert_eq!(keys, vec!["devices/a.b/head.0".to_owned()]);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    async fn read_http_request(
        stream: &mut tokio::net::TcpStream,
    ) -> Option<(String, String, Vec<u8>)> {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let mut lines = head.lines();
        let request_line = lines.next()?;
        let mut parts = request_line.split_whitespace();
        let method = parts.next()?.to_owned();
        let target = parts.next()?.to_owned();
        let content_length = lines
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_length {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let body = buf[header_end..buf.len().min(header_end + content_length)].to_vec();
        Some((method, target, body))
    }

    async fn write_http_response(
        stream: &mut tokio::net::TcpStream,
        status: u16,
        reason: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) {
        let mut head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let _ = stream.write_all(head.as_bytes()).await;
        let _ = stream.write_all(body).await;
        let _ = stream.flush().await;
    }

    #[tokio::test]
    async fn probe_propagates_transient_error_from_post_delete_get() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let objects: Arc<Mutex<BTreeMap<String, (Vec<u8>, String)>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let deleted = Arc::new(AtomicUsize::new(0));
        let server_objects = objects.clone();
        let server_deleted = deleted.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let Some((method, target, body)) = read_http_request(&mut stream).await else {
                    continue;
                };
                let path = target.split('?').next().unwrap_or(&target).to_owned();
                match method.as_str() {
                    "PUT" => {
                        let tag = "\"probe-etag\"".to_owned();
                        server_objects
                            .lock()
                            .unwrap()
                            .insert(path, (body, tag.clone()));
                        write_http_response(&mut stream, 200, "OK", &[("ETag", &tag)], &[]).await;
                    }
                    "GET" if target.contains("list-type=2") => {
                        let contents: String = server_objects
                            .lock()
                            .unwrap()
                            .iter()
                            .map(|(key, (bytes, tag))| {
                                let s3_key = key.strip_prefix("/bucket/").unwrap_or(key);
                                format!(
                                    "<Contents><Key>{s3_key}</Key><LastModified>2026-01-01T00:00:00.000Z</LastModified><ETag>{tag}</ETag><Size>{}</Size></Contents>",
                                    bytes.len()
                                )
                            })
                            .collect();
                        let xml = format!(
                            r#"<?xml version="1.0" encoding="UTF-8"?><ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Name>bucket</Name><Prefix>library/.rune/sync/devices/a.b/</Prefix><KeyCount>1</KeyCount><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>{contents}</ListBucketResult>"#
                        );
                        write_http_response(
                            &mut stream,
                            200,
                            "OK",
                            &[("Content-Type", "application/xml")],
                            xml.as_bytes(),
                        )
                        .await;
                    }
                    "GET" => {
                        if server_deleted.load(Ordering::SeqCst) > 0 {
                            write_http_response(
                                &mut stream,
                                503,
                                "Service Unavailable",
                                &[],
                                b"busy",
                            )
                            .await;
                        } else {
                            let entry = server_objects.lock().unwrap().get(&path).cloned();
                            if let Some((bytes, tag)) = entry {
                                write_http_response(
                                    &mut stream,
                                    200,
                                    "OK",
                                    &[("ETag", &tag)],
                                    &bytes,
                                )
                                .await;
                            } else {
                                write_http_response(&mut stream, 404, "Not Found", &[], b"").await;
                            }
                        }
                    }
                    "DELETE" => {
                        server_deleted.fetch_add(1, Ordering::SeqCst);
                        server_objects.lock().unwrap().remove(&path);
                        write_http_response(&mut stream, 204, "No Content", &[], &[]).await;
                    }
                    _ => {
                        write_http_response(&mut stream, 404, "Not Found", &[], b"").await;
                    }
                }
            }
        });

        let store = fast_s3_store(format!("http://{addr}"));
        let result = store.probe("devices/a.b").await;
        assert!(
            matches!(result, Err(StoreError::Transient(_))),
            "expected Transient error from post-DELETE GET 503, got {result:?}"
        );
        server.abort();
    }

    #[tokio::test]
    async fn probe_writes_roundtrip_object_once_and_uses_separate_etag_probe_object() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let objects: Arc<Mutex<BTreeMap<String, (Vec<u8>, String)>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let puts: Arc<Mutex<Vec<(String, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));
        let server_objects = objects.clone();
        let server_puts = puts.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let Some((method, target, body)) = read_http_request(&mut stream).await else {
                    continue;
                };
                let path = target.split('?').next().unwrap_or(&target).to_owned();
                match method.as_str() {
                    "PUT" => {
                        let tag = format!("\"{}\"", blake3::hash(&body).to_hex());
                        server_puts
                            .lock()
                            .unwrap()
                            .push((path.clone(), body.clone()));
                        server_objects
                            .lock()
                            .unwrap()
                            .insert(path, (body, tag.clone()));
                        write_http_response(&mut stream, 200, "OK", &[("ETag", &tag)], &[]).await;
                    }
                    "GET" if target.contains("list-type=2") => {
                        let contents: String = server_objects
                            .lock()
                            .unwrap()
                            .iter()
                            .map(|(key, (bytes, tag))| {
                                let s3_key = key.strip_prefix("/bucket/").unwrap_or(key);
                                format!(
                                    "<Contents><Key>{s3_key}</Key><LastModified>2026-01-01T00:00:00.000Z</LastModified><ETag>{tag}</ETag><Size>{}</Size></Contents>",
                                    bytes.len()
                                )
                            })
                            .collect();
                        let count = server_objects.lock().unwrap().len();
                        let xml = format!(
                            r#"<?xml version="1.0" encoding="UTF-8"?><ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Name>bucket</Name><Prefix>library/.rune/sync/devices/a.b/</Prefix><KeyCount>{count}</KeyCount><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>{contents}</ListBucketResult>"#
                        );
                        write_http_response(
                            &mut stream,
                            200,
                            "OK",
                            &[("Content-Type", "application/xml")],
                            xml.as_bytes(),
                        )
                        .await;
                    }
                    "GET" => {
                        let entry = server_objects.lock().unwrap().get(&path).cloned();
                        if let Some((bytes, tag)) = entry {
                            write_http_response(&mut stream, 200, "OK", &[("ETag", &tag)], &bytes)
                                .await;
                        } else {
                            write_http_response(&mut stream, 404, "Not Found", &[], b"").await;
                        }
                    }
                    "HEAD" => {
                        let entry = server_objects.lock().unwrap().get(&path).cloned();
                        if let Some((bytes, tag)) = entry {
                            let len = bytes.len().to_string();
                            write_http_response(
                                &mut stream,
                                200,
                                "OK",
                                &[("ETag", &tag), ("Content-Length", &len)],
                                &[],
                            )
                            .await;
                        } else {
                            write_http_response(&mut stream, 404, "Not Found", &[], b"").await;
                        }
                    }
                    "DELETE" => {
                        server_objects.lock().unwrap().remove(&path);
                        write_http_response(&mut stream, 204, "No Content", &[], &[]).await;
                    }
                    _ => {
                        write_http_response(&mut stream, 404, "Not Found", &[], b"").await;
                    }
                }
            }
        });

        let store = fast_s3_store(format!("http://{addr}"));
        let caps = store.probe("devices/a.b").await.unwrap();
        assert!(caps.write_probe);
        assert!(caps.list_etag);
        assert!(caps.stat_etag);

        let recorded_puts = puts.lock().unwrap();
        let probe_puts: Vec<&(String, Vec<u8>)> = recorded_puts
            .iter()
            .filter(|(path, _)| path.contains("/.probe-"))
            .collect();
        assert_eq!(
            probe_puts.len(),
            3,
            "expected 1 roundtrip PUT + 2 ETag probe PUTs"
        );
        let roundtrip_key = &probe_puts[0].0;
        assert_eq!(probe_puts[0].1, b"rune object-store probe");
        assert_ne!(&probe_puts[1].0, roundtrip_key);
        assert_eq!(&probe_puts[1].0, &probe_puts[2].0);
        assert_eq!(probe_puts[1].1, b"probe-etag-alpha");
        assert_eq!(probe_puts[2].1, b"probe-etag-bravo");
        server.abort();
    }
}
