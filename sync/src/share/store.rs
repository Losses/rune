//! Async object-store contract and typed storage results.
use crate::protocol::BoxFuture;
use std::result::Result as StdResult;
#[path = "memory.rs"]
mod memory;
pub use memory::{MemoryObjectStore, MemoryStoreConfig, StoreObjectKind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    NotFound,
    PreconditionFailed,
    PermissionDenied,
    Unauthorized,
    ClockSkew,
    Transient(String),
    Permanent(String),
}
pub type StoreResult<T> = StdResult<T, StoreError>;

#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ObjectTag(String);

impl ObjectTag {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectValue {
    pub bytes: Vec<u8>,
    pub tag: ObjectTag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectEntry {
    pub key: String,
    pub tag: Option<ObjectTag>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConditionalGet {
    NotModified,
    Modified(ObjectValue),
}

pub trait ObjectStore: Send + Sync {
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, ObjectValue, StoreError>;
    fn get_if_none_match<'a>(
        &'a self,
        key: &'a str,
        tag: &'a ObjectTag,
    ) -> BoxFuture<'a, ConditionalGet, StoreError>;
    fn put<'a>(&'a self, key: &'a str, bytes: &'a [u8]) -> BoxFuture<'a, ObjectTag, StoreError>;
    fn create<'a>(&'a self, key: &'a str, bytes: &'a [u8]) -> BoxFuture<'a, ObjectTag, StoreError>;
    fn put_if_match<'a>(
        &'a self,
        key: &'a str,
        tag: &'a ObjectTag,
        bytes: &'a [u8],
    ) -> BoxFuture<'a, ObjectTag, StoreError>;
    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, (), StoreError>;
    fn list_prefix<'a>(&'a self, prefix: &'a str) -> BoxFuture<'a, Vec<String>, StoreError>;

    /// Lists objects under `prefix` together with optional ETags reported by the listing.
    fn list_prefix_entries<'a>(
        &'a self,
        prefix: &'a str,
    ) -> BoxFuture<'a, Vec<ObjectEntry>, StoreError> {
        Box::pin(async move {
            let keys = self.list_prefix(prefix).await?;
            Ok(keys
                .into_iter()
                .map(|key| ObjectEntry { key, tag: None })
                .collect())
        })
    }

    /// Non-recursive depth-1 listing returning store-root-relative immediate child paths.
    /// Directories end with `/`, and the directory self-entry is excluded.
    fn list_children<'a>(&'a self, prefix: &'a str) -> BoxFuture<'a, Vec<String>, StoreError> {
        Box::pin(async move {
            let normalized = if prefix.is_empty() {
                String::new()
            } else {
                format!("{}/", prefix.trim_matches('/'))
            };
            let keys = self.list_prefix(&normalized).await?;
            let mut children = std::collections::BTreeSet::new();
            for key in keys {
                let Some(remainder) = key.strip_prefix(&normalized) else {
                    continue;
                };
                if remainder.is_empty() {
                    continue;
                }
                if let Some((dir, _)) = remainder.split_once('/') {
                    if !dir.is_empty() {
                        children.insert(format!("{normalized}{dir}/"));
                    }
                } else {
                    children.insert(key);
                }
            }
            Ok(children.into_iter().collect())
        })
    }

    /// Metadata-only tag lookup (`PROPFIND Depth: 0` on WebDAV, `HEAD` on S3).
    /// Returns `Err(StoreError::NotFound)` if missing, `Ok(Some(tag))` if available,
    /// or `Ok(None)` if unsupported by the store.
    fn stat_tag<'a>(&'a self, _key: &'a str) -> BoxFuture<'a, Option<ObjectTag>, StoreError> {
        Box::pin(async { Ok(None) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StoreOperation {
    Get,
    ConditionalGet,
    Put,
    Create,
    ConditionalPut,
    Delete,
    List,
    ListChildren,
    Stat,
}
