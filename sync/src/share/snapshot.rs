use super::{
    BaseManifest, BucketSummary, CollectionSummary, FormatError, SharePeer, StoreError, base_key,
    chunk_key, decode_chunk_candidates, decode_manifest,
};
use crate::protocol::{
    BoxFuture, Candidate, CandidateCursor, CollectionContext, ContextRef, Fragment, KeyRange,
    LeafPage, MAX_DEPTH, MAX_LOGICAL_BYTES, MAX_MUTATIONS, MAX_PAGE_BYTES, MAX_PAGE_ITEMS,
    MAX_ROUND_BYTES, MAX_ROUND_REQUESTS, MAX_ROWS, ManifestKind, ManifestRef, PageLimits,
    RangeHasher, RangeSummary, ReceiveProgress, Result as ProtocolResult, Scope,
    SnapshotDescriptor, SnapshotSource, StoreIdentity, SyncError, SyncModel, WorkCursor,
    WorkLimits, WorkOutcome, canonical_candidate, content_digest, context_digest, decode_context,
    fragment_bounds, fragment_digest, fragment_response_bytes, manifest_digest, scope_id,
};
use flate2::read::GzDecoder;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime},
};
use tokio::task;
use uuid::Uuid;

const CACHE_LIMIT_BYTES: u64 = 128 * 1024 * 1024;
const CACHE_TOUCH_INTERVAL: Duration = Duration::from_secs(60 * 60);
const CACHE_EVICT_SCAN_INTERVAL: u32 = 64;

#[derive(Default)]
pub(super) struct CacheBudgetTracker {
    estimated_bytes: Option<u64>,
    writes_since_scan: u32,
}

pub(super) struct SnapshotBinding<M: SyncModel> {
    pub(super) request_id: Uuid,
    pub(super) owner_prefix: String,
    pub(super) manifest: BaseManifest<M>,
    pub(super) scope: Scope<M>,
    pub(super) id: Uuid,
    pub(super) head: ReceiveProgress,
    pub(super) roots: Vec<RangeSummary<M>>,
    pub(super) contexts: Vec<CollectionContext<M>>,
}

/// Summaries and splits in progress at once, as many as the memory source allows.
const MAX_RANGE_WORK: usize = 256;

/// A summary or split of a range the manifest does not list. It reads the candidates of the
/// range in two passes, one step at a time within the caller's row and byte budget, and a step
/// loads only the chunks of the buckets it reads from.
#[derive(Clone)]
pub(super) struct RangeWork<M: SyncModel> {
    snapshot: Uuid,
    range: KeyRange<M>,
    /// Candidates read in all steps so far, the position of the work cursor.
    position: u64,
    /// Where the current pass continues: the index among the buckets that intersect the range,
    /// and the offset of the next candidate of the range in that bucket's chunk.
    bucket: usize,
    offset: usize,
    pass: RangePass<M>,
}

#[derive(Clone)]
enum RangePass<M: SyncModel> {
    /// A summary counts the candidates and their bytes, then hashes them.
    Count { count: u64, bytes: u64 },
    Hash {
        count: u64,
        bytes: u64,
        hasher: RangeHasher<M>,
    },
    /// A split adds up the candidate bytes, then looks for the first key after half of them,
    /// keeping the last key it saw for when one key holds more than half.
    Total { bytes: u64 },
    Pivot {
        half: u64,
        before: u64,
        previous: Option<Uuid>,
        last: Option<Uuid>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RangeTask {
    Summary,
    Split,
}

enum RangeResult<M: SyncModel> {
    Summary(RangeSummary<M>),
    Split(Vec<KeyRange<M>>),
}

impl<M: SyncModel> SharePeer<M> {
    fn range_works(&self) -> ProtocolResult<MutexGuard<'_, BTreeMap<Uuid, RangeWork<M>>>> {
        self.works
            .lock()
            .map_err(|_| SyncError::Storage("share work lock poisoned".into()))
    }

    /// Runs one step of the range work that `resume` names, or of a new one, from where the
    /// work stopped and within `limits`.
    async fn step_range_work(
        &self,
        binding: &SnapshotBinding<M>,
        collection: &CollectionSummary<M>,
        range: KeyRange<M>,
        task: RangeTask,
        limits: WorkLimits,
        resume: Option<WorkCursor>,
    ) -> ProtocolResult<WorkOutcome<RangeResult<M>>> {
        let (id, mut work) = match &resume {
            None => (Uuid::new_v4(), RangeWork::new(binding.id, range, task)),
            Some(cursor) => {
                let work = self
                    .range_works()?
                    .get(&cursor.operation_id)
                    .filter(|work| {
                        cursor.generation == self.generation
                            && cursor.position == work.position
                            && work.snapshot == binding.id
                            && work.range == range
                            && work.task() == task
                    })
                    .cloned()
                    .ok_or(SyncError::StaleWork)?;
                (cursor.operation_id, work)
            }
        };
        let start = work.position;
        let buckets: Vec<_> = collection
            .buckets
            .iter()
            .filter(|bucket| ranges_intersect(&bucket.range, &work.range))
            .collect();
        let result = self
            .advance_range_work(&mut work, &binding.owner_prefix, &buckets, limits)
            .await?;
        let mut works = self.range_works()?;
        if resume.is_some() && works.get(&id).is_none_or(|stored| stored.position != start) {
            return Err(SyncError::StaleWork);
        }
        Ok(match result {
            Some(result) => {
                works.remove(&id);
                WorkOutcome::Ready(result)
            }
            None => {
                if resume.is_none() && works.len() >= MAX_RANGE_WORK {
                    return Err(SyncError::StageQuota);
                }
                let cursor = WorkCursor {
                    operation_id: id,
                    generation: self.generation,
                    position: work.position,
                };
                works.insert(id, work);
                WorkOutcome::Incomplete { cursor }
            }
        })
    }

    /// Reads the candidates of the work's range from where it stopped, one bucket's verified
    /// chunk at a time, until the work finishes or the next candidate does not fit `limits`. As
    /// in the memory source, each candidate is a scanned row and its canonical bytes count
    /// against the byte budget. A step loads a chunk only while it has rows and bytes left, and
    /// it moves past a bucket as soon as it has read the bucket's last candidate of the range.
    async fn advance_range_work(
        &self,
        work: &mut RangeWork<M>,
        prefix: &str,
        buckets: &[&BucketSummary<M>],
        limits: WorkLimits,
    ) -> ProtocolResult<Option<RangeResult<M>>> {
        let (mut rows, mut bytes) = (0u64, 0u64);
        let mut loaded = None;
        let mut candidates = Vec::new();
        loop {
            let Some(bucket) = buckets.get(work.bucket) else {
                match work.end_pass()? {
                    Some(result) => return Ok(Some(result)),
                    None => continue,
                }
            };
            // Every candidate has canonical bytes, so a used-up byte budget fits no further one.
            // Both budgets are positive, so a step that stops here has read a candidate.
            if rows == limits.max_rows_scanned || bytes == limits.max_bytes {
                return Ok(None);
            }
            if loaded != Some(work.bucket) {
                candidates = self.bucket_candidates(prefix, bucket, &work.range).await?;
                loaded = Some(work.bucket);
            }
            let Some(candidate) = candidates.get(work.offset) else {
                work.bucket += 1;
                work.offset = 0;
                continue;
            };
            let size = canonical_candidate(candidate)?.len() as u64;
            if bytes
                .checked_add(size)
                .is_none_or(|total| total > limits.max_bytes)
            {
                if rows == 0 {
                    return Err(SyncError::LimitTooSmall { required: size });
                }
                return Ok(None);
            }
            rows += 1;
            bytes += size;
            work.position = work
                .position
                .checked_add(1)
                .ok_or(SyncError::ClockExhausted)?;
            work.offset += 1;
            let result = work.read(candidate, size)?;
            if work.offset == candidates.len() {
                work.bucket += 1;
                work.offset = 0;
            }
            if result.is_some() {
                return Ok(result);
            }
        }
    }
}

impl<M: SyncModel> SharePeer<M> {
    fn snapshot_binding(&self, snapshot: Uuid) -> ProtocolResult<SnapshotBinding<M>> {
        self.snapshots
            .lock()
            .map_err(|_| SyncError::Storage("share snapshot lock poisoned".into()))?
            .get(&snapshot)
            .map(|binding| SnapshotBinding {
                request_id: binding.request_id,
                owner_prefix: binding.owner_prefix.clone(),
                manifest: binding.manifest.clone(),
                scope: binding.scope.clone(),
                id: binding.id,
                head: binding.head.clone(),
                roots: binding.roots.clone(),
                contexts: binding.contexts.clone(),
            })
            .ok_or(SyncError::SnapshotExpired)
    }

    async fn read_base(&self) -> ProtocolResult<(String, BaseManifest<M>, ReceiveProgress)> {
        let head = self.read_head_fresh().await?;
        if let Some(selected) = &self.selected_base {
            // The stream can cut a newer base while a reader reconciles against this one. Once the
            // stream's floor has passed this base, reconciling against it again cannot bring the
            // reader to the floor, so the base is unavailable and the caller chooses again.
            let covers = selected
                .manifest
                .covers
                .get(&self.prefix)
                .filter(|covers| covers.reaches(&head.floor))
                .ok_or(SyncError::SnapshotSourceUnavailable)?;
            return Ok((
                selected.owner_prefix.to_string(),
                selected.manifest.clone(),
                ReceiveProgress {
                    sequence: covers.seq,
                    anchor: covers.anchor,
                },
            ));
        }
        let reference = &head.floor_base;
        let key = base_key(&reference.owner_prefix, &reference.base_id).map_err(format_error)?;
        let object = match self.store.get(&key).await {
            Ok(object) => object,
            Err(StoreError::NotFound) => return Err(SyncError::SnapshotSourceUnavailable),
            Err(error) => return Err(object_store_error(error)),
        };
        let manifest = decode_manifest::<M>(&object.bytes, &reference.base_id)
            .map_err(|_| SyncError::SnapshotSourceUnavailable)?;
        let key = format!("{}.{}", self.stream, self.generation);
        let covers = manifest
            .covers
            .get(&key)
            .ok_or(SyncError::SnapshotSourceUnavailable)?;
        if covers.seq != reference.covers_seq || covers.anchor != reference.covers_anchor {
            return Err(SyncError::SnapshotSourceUnavailable);
        }
        let progress = ReceiveProgress {
            sequence: covers.seq,
            anchor: covers.anchor,
        };
        Ok((reference.owner_prefix.clone(), manifest, progress))
    }

    async fn load_object(&self, prefix: &str, digest: &str) -> ProtocolResult<Vec<u8>> {
        // The cached object can be megabytes: reading, decoding and touching it happen off
        // the async workers.
        let cached = {
            let (directory, digest) = (self.cache_dir.clone(), digest.to_owned());
            task::spawn_blocking(move || cache_read(&directory, &digest))
                .await
                .map_err(|error| SyncError::Storage(error.to_string()))?
        };
        if let Some(decoded) = cached {
            return Ok(decoded);
        }
        let key = chunk_key(prefix, digest).map_err(format_error)?;
        let object = match self.store.get(&key).await {
            Ok(object) => object,
            Err(StoreError::NotFound) => return Err(SyncError::SnapshotSourceUnavailable),
            Err(error) => return Err(object_store_error(error)),
        };
        let decoded = decode_content(digest, &object.bytes)
            .map_err(|_| SyncError::SnapshotSourceUnavailable)?;
        let (directory, digest, bytes, tracker) = (
            self.cache_dir.clone(),
            digest.to_owned(),
            object.bytes,
            Arc::clone(&self.cache_tracker),
        );
        task::spawn_blocking(move || cache_write(&directory, &digest, &bytes, &tracker))
            .await
            .map_err(|error| SyncError::Storage(error.to_string()))??;
        Ok(decoded)
    }
}

impl<M: SyncModel> SnapshotSource<M> for SharePeer<M> {
    fn release_request(&self, request_id: Uuid) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let mut snapshots = self
                .snapshots
                .lock()
                .map_err(|_| SyncError::Storage("share snapshot lock poisoned".into()))?;
            snapshots.retain(|_, binding| binding.request_id != request_id);
            self.range_works()?
                .retain(|_, work| snapshots.contains_key(&work.snapshot));
            self.fragment_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
            Ok(())
        })
    }

    fn close_snapshot(&self, snapshot: Uuid) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.snapshots
                .lock()
                .map_err(|_| SyncError::Storage("share snapshot lock poisoned".into()))?
                .remove(&snapshot);
            self.range_works()?
                .retain(|_, work| work.snapshot != snapshot);
            self.fragment_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
            Ok(())
        })
    }

    fn cancel_snapshot_build(&self, _cursor: WorkCursor) -> BoxFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn open_snapshot(
        &self,
        request_id: Uuid,
        scope: Scope<M>,
        limits: WorkLimits,
        resume: Option<WorkCursor>,
    ) -> BoxFuture<'_, WorkOutcome<SnapshotDescriptor<M>>> {
        Box::pin(async move {
            validate_work_limits(limits)?;
            scope_id(&scope)?;
            if request_id.is_nil() {
                return Err(SyncError::Invalid(
                    "invalid immutable base snapshot request".into(),
                ));
            }
            if scope != full_model_scope::<M>() {
                return Err(SyncError::Invalid(
                    "share snapshots require the full model scope".into(),
                ));
            }
            if let Some(existing) = self
                .snapshots
                .lock()
                .map_err(|_| SyncError::Storage("share snapshot lock poisoned".into()))?
                .values()
                .find(|binding| binding.request_id == request_id)
            {
                if existing.scope != scope {
                    return Err(SyncError::Invalid(
                        "snapshot request parameters changed".into(),
                    ));
                }
                return Ok(WorkOutcome::Ready(descriptor_from_binding(
                    self.identity_for(),
                    existing,
                )));
            }
            if resume.is_some() {
                return Err(SyncError::StaleWork);
            }
            let (owner_prefix, manifest, head) = self.read_base().await?;
            let mut roots = Vec::new();
            let mut contexts = Vec::new();
            let mut collections = scope.collections.iter().collect::<Vec<_>>();
            collections.sort_by_key(|collection| M::collection_tag(collection));
            for collection in collections {
                let tag = M::collection_tag(collection);
                let summary = manifest
                    .collections
                    .get(tag)
                    .ok_or(SyncError::IncompatibleModel)?;
                roots.push(summary.root.clone());
                contexts.push(
                    self.context_entry(&owner_prefix, collection, summary)
                        .await?
                        .0,
                );
            }
            if roots.len() != scope.collections.len() {
                return Err(SyncError::IncompatibleModel);
            }
            let snapshot_id = Uuid::new_v4();
            for root in &mut roots {
                root.snapshot_id = snapshot_id;
            }
            let binding = SnapshotBinding {
                request_id,
                owner_prefix,
                manifest,
                scope: scope.clone(),
                id: snapshot_id,
                head,
                roots,
                contexts,
            };
            let descriptor = descriptor_from_binding(self.identity_for(), &binding);
            self.snapshots
                .lock()
                .map_err(|_| SyncError::Storage("share snapshot lock poisoned".into()))?
                .insert(snapshot_id, binding);
            Ok(WorkOutcome::Ready(descriptor))
        })
    }

    fn summarize(
        &self,
        snapshot: Uuid,
        range: KeyRange<M>,
        limits: WorkLimits,
        resume: Option<WorkCursor>,
    ) -> BoxFuture<'_, WorkOutcome<RangeSummary<M>>> {
        Box::pin(async move {
            validate_work_limits(limits)?;
            let binding = self.snapshot_binding(snapshot)?;
            if binding.scope != full_model_scope::<M>() {
                return Err(SyncError::Invalid(
                    "share summaries require the full model scope".into(),
                ));
            }
            validate_range(&binding.scope, &range)?;
            let collection = binding
                .manifest
                .collections
                .get(M::collection_tag(&range.collection))
                .ok_or(SyncError::IncompatibleModel)?;
            if resume.is_none()
                && let Some(summary) = known_summary(collection, &range, binding.id)
            {
                return Ok(WorkOutcome::Ready(summary));
            }
            // Ranges the manifest does not list, such as the halves of a split bucket, are
            // summarized from the chunks they intersect.
            let step = self
                .step_range_work(
                    &binding,
                    collection,
                    range,
                    RangeTask::Summary,
                    limits,
                    resume,
                )
                .await?;
            match step {
                WorkOutcome::Ready(RangeResult::Summary(summary)) => {
                    Ok(WorkOutcome::Ready(summary))
                }
                WorkOutcome::Ready(RangeResult::Split(_)) => Err(SyncError::StaleWork),
                WorkOutcome::Incomplete { cursor } => Ok(WorkOutcome::Incomplete { cursor }),
            }
        })
    }

    fn split(
        &self,
        snapshot: Uuid,
        range: KeyRange<M>,
        limits: WorkLimits,
        resume: Option<WorkCursor>,
    ) -> BoxFuture<'_, WorkOutcome<Vec<KeyRange<M>>>> {
        Box::pin(async move {
            validate_work_limits(limits)?;
            let binding = self.snapshot_binding(snapshot)?;
            validate_range(&binding.scope, &range)?;
            let collection = binding
                .manifest
                .collections
                .get(M::collection_tag(&range.collection))
                .ok_or(SyncError::IncompatibleModel)?;
            let mut buckets: Vec<_> = collection
                .buckets
                .iter()
                .filter(|bucket| ranges_intersect(&bucket.range, &range))
                .map(|bucket| bucket.range.clone())
                .collect();
            if resume.is_none() && buckets.len() > 1 {
                // The outer children end where the requested range does. The manifest's
                // boundaries stay between them, so the receiver still checks that they meet.
                let last = buckets.len() - 1;
                buckets[0].lower = range.lower;
                buckets[last].upper = range.upper;
                return Ok(WorkOutcome::Ready(buckets));
            }
            // A range inside one bucket splits at a key of its chunk, so that a bucket holding
            // more than a receiver applies at once can still be received.
            let step = self
                .step_range_work(
                    &binding,
                    collection,
                    range,
                    RangeTask::Split,
                    limits,
                    resume,
                )
                .await?;
            match step {
                WorkOutcome::Ready(RangeResult::Split(children)) => {
                    Ok(WorkOutcome::Ready(children))
                }
                WorkOutcome::Ready(RangeResult::Summary(_)) => Err(SyncError::StaleWork),
                WorkOutcome::Incomplete { cursor } => Ok(WorkOutcome::Incomplete { cursor }),
            }
        })
    }

    fn leaf(
        &self,
        snapshot: Uuid,
        range: KeyRange<M>,
        after: Option<CandidateCursor<M>>,
        limits: PageLimits,
    ) -> BoxFuture<'_, LeafPage<M>> {
        Box::pin(async move {
            if limits.max_scanned == 0
                || limits.max_scanned > MAX_PAGE_ITEMS
                || limits.max_bytes == 0
                || limits.max_bytes > MAX_PAGE_BYTES
            {
                return Err(SyncError::Invalid("invalid snapshot leaf limits".into()));
            }
            let binding = self.snapshot_binding(snapshot)?;
            validate_range(&binding.scope, &range)?;
            if after.as_ref().is_some_and(|cursor| {
                cursor.key.collection != range.collection
                    || range.lower.is_some_and(|lower| cursor.key.id < lower)
                    || range.upper.is_some_and(|upper| cursor.key.id >= upper)
            }) {
                return Err(SyncError::Invalid("snapshot cursor outside range".into()));
            }
            let collection = binding
                .manifest
                .collections
                .get(M::collection_tag(&range.collection))
                .ok_or(SyncError::IncompatibleModel)?;
            let mut candidates = self
                .candidates_in_range(&binding.owner_prefix, collection, &range)
                .await?;
            candidates.sort_by_key(|candidate| CandidateCursor {
                key: candidate.key.clone(),
                dot: candidate.dot,
            });
            if let Some(cursor) = &after {
                candidates.retain(|candidate| {
                    CandidateCursor {
                        key: candidate.key.clone(),
                        dot: candidate.dot,
                    } > *cursor
                });
            }
            let empty_page = LeafPage::<M> {
                snapshot_id: snapshot,
                range: range.clone(),
                after: after.clone(),
                next: None,
                done: false,
                candidates: Vec::new(),
            };
            let base_bytes = super::peer::serialized_json_len(&empty_page)
                .map_err(|error| SyncError::Storage(error.to_string()))?;
            let mut selected = Vec::new();
            let mut items_bytes = 0u64;
            let remaining = candidates.len();
            for candidate in candidates.into_iter().take(limits.max_scanned as usize) {
                canonical_candidate(&candidate)?;
                let item_bytes = super::peer::serialized_json_len(&candidate)
                    .map_err(|error| SyncError::Storage(error.to_string()))?;
                let cursor = CandidateCursor {
                    key: candidate.key.clone(),
                    dot: candidate.dot,
                };
                let next_bytes = super::peer::serialized_json_len(&cursor)
                    .map_err(|error| SyncError::Storage(error.to_string()))?;
                let added = if selected.is_empty() {
                    item_bytes
                } else {
                    1 + item_bytes
                };
                // Replace `"next":null` (4 bytes) with the serialized cursor and append the item.
                let response_bytes = base_bytes - 4 + next_bytes + items_bytes + added;
                if response_bytes > limits.max_bytes {
                    if selected.is_empty() {
                        return Err(SyncError::LimitTooSmall {
                            required: response_bytes,
                        });
                    }
                    break;
                }
                items_bytes += added;
                selected.push(candidate);
            }
            let next = selected.last().map(|candidate| CandidateCursor {
                key: candidate.key.clone(),
                dot: candidate.dot,
            });
            let done = selected.len() == remaining;
            let page = LeafPage {
                snapshot_id: snapshot,
                range,
                after,
                next,
                done,
                candidates: selected,
            };
            debug_assert!(
                page.candidates.is_empty()
                    || super::peer::serialized_json_len(&page)
                        .is_ok_and(|len| len <= limits.max_bytes)
            );
            Ok(page)
        })
    }

    fn read_fragment(
        &self,
        snapshot: Uuid,
        manifest_ref: ManifestRef,
        ordinal: u32,
        max_bytes: u64,
    ) -> BoxFuture<'_, Fragment> {
        Box::pin(async move {
            if max_bytes == 0 || max_bytes > MAX_PAGE_BYTES {
                return Err(SyncError::Invalid("invalid fragment limit".into()));
            }
            let binding = self.snapshot_binding(snapshot)?;
            for collection in &binding.scope.collections {
                let summary = binding
                    .manifest
                    .collections
                    .get(M::collection_tag(collection))
                    .ok_or(SyncError::IncompatibleModel)?;
                let (entry, bytes) = self
                    .context_entry(&binding.owner_prefix, collection, summary)
                    .await?;
                if entry.context.manifest != manifest_ref {
                    continue;
                }
                fragment_response_bytes(&manifest_ref, ordinal, max_bytes)?;
                let (start, end) = fragment_bounds(&manifest_ref, ordinal)?;
                let start = usize::try_from(start).map_err(|_| SyncError::LogicalLimit)?;
                let end = usize::try_from(end).map_err(|_| SyncError::LogicalLimit)?;
                let mut fragment = Fragment {
                    manifest: manifest_ref,
                    ordinal,
                    offset: start as u64,
                    bytes: bytes[start..end].to_vec(),
                    digest: [0; 32],
                };
                fragment.digest = fragment_digest(&fragment)?;
                return Ok(fragment);
            }
            Err(SyncError::SnapshotExpired)
        })
    }
}

impl<M: SyncModel> SharePeer<M> {
    async fn context_entry(
        &self,
        prefix: &str,
        collection: &M::Collection,
        summary: &CollectionSummary<M>,
    ) -> ProtocolResult<(CollectionContext<M>, Vec<u8>)> {
        let bytes = self.context_bytes(prefix, summary).await?;
        let context = decode_context(&bytes)?;
        let mut manifest = ManifestRef {
            kind: ManifestKind::Context,
            manifest_digest: [0; 32],
            content_digest: content_digest(&bytes)?,
            encoded_bytes: bytes.len() as u64,
            item_count: context.writers.len() as u64,
            fragment_count: summary.context_fragments.len() as u32,
        };
        manifest.manifest_digest = manifest_digest(&manifest)?;
        let context_digest = context_digest(&context)?;
        Ok((
            CollectionContext {
                collection: collection.clone(),
                context: ContextRef {
                    digest: context_digest,
                    manifest,
                },
            },
            bytes,
        ))
    }

    async fn context_bytes(
        &self,
        prefix: &str,
        summary: &CollectionSummary<M>,
    ) -> ProtocolResult<Vec<u8>> {
        let mut bytes = Vec::new();
        for name in &summary.context_fragments {
            bytes.extend(self.load_object(prefix, name).await?);
        }
        if bytes.is_empty() || bytes.len() > MAX_LOGICAL_BYTES as usize {
            return Err(SyncError::SnapshotSourceUnavailable);
        }
        Ok(bytes)
    }

    async fn candidates_in_range(
        &self,
        prefix: &str,
        summary: &CollectionSummary<M>,
        range: &KeyRange<M>,
    ) -> ProtocolResult<Vec<Candidate<M>>> {
        let mut candidates = Vec::new();
        for bucket in &summary.buckets {
            if ranges_intersect(&bucket.range, range) {
                candidates.extend(self.bucket_candidates(prefix, bucket, range).await?);
            }
        }
        Ok(candidates)
    }

    /// The candidates of `range` in the chunk of `bucket`, after the whole chunk has been
    /// checked against the bucket's summary.
    async fn bucket_candidates(
        &self,
        prefix: &str,
        bucket: &BucketSummary<M>,
        range: &KeyRange<M>,
    ) -> ProtocolResult<Vec<Candidate<M>>> {
        // Base exporters hash all buckets against the full model scope, even when
        // a reader asks this immutable source for only one collection.
        let scope = full_model_scope::<M>();
        let bytes = self.load_object(prefix, &bucket.chunk).await?;
        let rows = decode_chunk_candidates::<M>(&bucket.chunk, &bytes)
            .map_err(|_| SyncError::SnapshotSourceUnavailable)?;
        let mut candidate_bytes = 0u64;
        let mut hasher = RangeHasher::new(
            &scope,
            bucket.range.clone(),
            bucket.candidate_count,
            bucket.candidate_bytes,
        )?;
        for (index, candidate) in rows.iter().enumerate() {
            let canonical_len = canonical_candidate(candidate)?.len() as u64;
            let cursor = CandidateCursor {
                key: candidate.key.clone(),
                dot: candidate.dot,
            };
            if candidate.key.collection != bucket.range.collection
                || bucket
                    .range
                    .lower
                    .is_some_and(|lower| candidate.key.id < lower)
                || bucket
                    .range
                    .upper
                    .is_some_and(|upper| candidate.key.id >= upper)
                || (index > 0
                    && cursor
                        <= (CandidateCursor {
                            key: rows[index - 1].key.clone(),
                            dot: rows[index - 1].dot,
                        }))
            {
                return Err(SyncError::SnapshotSourceUnavailable);
            }
            candidate_bytes = candidate_bytes
                .checked_add(canonical_len)
                .ok_or(SyncError::LogicalLimit)?;
            hasher.push_candidate(candidate)?;
        }
        if rows.len() as u64 != bucket.candidate_count
            || candidate_bytes != bucket.candidate_bytes
            || hasher.finish()? != bucket.aggregate
        {
            return Err(SyncError::SnapshotSourceUnavailable);
        }
        Ok(rows
            .into_iter()
            .filter(|candidate| {
                candidate.key.collection == range.collection
                    && range.lower.is_none_or(|lower| candidate.key.id >= lower)
                    && range.upper.is_none_or(|upper| candidate.key.id < upper)
            })
            .collect())
    }
}

fn full_model_scope<M: SyncModel>() -> Scope<M> {
    Scope {
        collections: M::collections().into_iter().collect(),
    }
}

fn known_summary<M: SyncModel>(
    collection: &CollectionSummary<M>,
    range: &KeyRange<M>,
    snapshot_id: Uuid,
) -> Option<RangeSummary<M>> {
    if &collection.root.range == range {
        let mut root = collection.root.clone();
        root.snapshot_id = snapshot_id;
        Some(root)
    } else {
        collection
            .buckets
            .iter()
            .find(|bucket| &bucket.range == range)
            .map(|bucket| RangeSummary {
                snapshot_id,
                range: bucket.range.clone(),
                candidate_count: bucket.candidate_count,
                candidate_bytes: bucket.candidate_bytes,
                aggregate: bucket.aggregate,
            })
    }
}

impl<M: SyncModel> RangeWork<M> {
    fn new(snapshot: Uuid, range: KeyRange<M>, task: RangeTask) -> Self {
        let pass = match task {
            RangeTask::Summary => RangePass::Count { count: 0, bytes: 0 },
            RangeTask::Split => RangePass::Total { bytes: 0 },
        };
        Self {
            snapshot,
            range,
            position: 0,
            bucket: 0,
            offset: 0,
            pass,
        }
    }

    fn task(&self) -> RangeTask {
        match self.pass {
            RangePass::Count { .. } | RangePass::Hash { .. } => RangeTask::Summary,
            RangePass::Total { .. } | RangePass::Pivot { .. } => RangeTask::Split,
        }
    }

    /// Starts the second pass at the first bucket, or finishes the work after it.
    fn end_pass(&mut self) -> ProtocolResult<Option<RangeResult<M>>> {
        self.bucket = 0;
        self.offset = 0;
        match self.pass {
            RangePass::Count { count, bytes } => {
                let hasher =
                    RangeHasher::new(&full_model_scope::<M>(), self.range.clone(), count, bytes)?;
                self.pass = RangePass::Hash {
                    count,
                    bytes,
                    hasher,
                };
                Ok(None)
            }
            RangePass::Hash {
                count,
                bytes,
                ref hasher,
            } => Ok(Some(RangeResult::Summary(RangeSummary {
                snapshot_id: self.snapshot,
                range: self.range.clone(),
                candidate_count: count,
                candidate_bytes: bytes,
                aggregate: hasher.clone().finish()?,
            }))),
            RangePass::Total { bytes } => {
                self.pass = RangePass::Pivot {
                    half: bytes / 2,
                    before: 0,
                    previous: None,
                    last: None,
                };
                Ok(None)
            }
            RangePass::Pivot { last, .. } => {
                Ok(Some(RangeResult::Split(halves(&self.range, last))))
            }
        }
    }

    /// Takes one candidate into the current pass.
    fn read(
        &mut self,
        candidate: &Candidate<M>,
        size: u64,
    ) -> ProtocolResult<Option<RangeResult<M>>> {
        match &mut self.pass {
            RangePass::Count { count, bytes } => {
                *count += 1;
                *bytes = bytes.checked_add(size).ok_or(SyncError::LogicalLimit)?;
            }
            RangePass::Hash { hasher, .. } => hasher.push_candidate(candidate)?,
            RangePass::Total { bytes } => {
                *bytes = bytes.checked_add(size).ok_or(SyncError::LogicalLimit)?;
            }
            RangePass::Pivot {
                half,
                before,
                previous,
                last,
            } => {
                if previous.is_some_and(|key| key != candidate.key.id) {
                    *last = Some(candidate.key.id);
                    if *before >= *half {
                        return Ok(Some(RangeResult::Split(halves(&self.range, *last))));
                    }
                }
                *before += size;
                *previous = Some(candidate.key.id);
            }
        }
        Ok(None)
    }
}

/// `range` split in two at `key`, or `range` whole without a key.
fn halves<M: SyncModel>(range: &KeyRange<M>, key: Option<Uuid>) -> Vec<KeyRange<M>> {
    match key {
        Some(key) => vec![
            KeyRange {
                upper: Some(key),
                ..range.clone()
            },
            KeyRange {
                lower: Some(key),
                ..range.clone()
            },
        ],
        None => vec![range.clone()],
    }
}

fn descriptor_from_binding<M: SyncModel>(
    source: StoreIdentity,
    binding: &SnapshotBinding<M>,
) -> SnapshotDescriptor<M> {
    SnapshotDescriptor {
        source,
        scope: binding.scope.clone(),
        snapshot_id: binding.id,
        head: binding.head.clone(),
        roots: binding.roots.clone(),
        contexts: binding.contexts.clone(),
        expires_unix_ms: u64::MAX,
    }
}

fn validate_range<M: SyncModel>(scope: &Scope<M>, range: &KeyRange<M>) -> ProtocolResult<()> {
    if !scope.collections.contains(&range.collection)
        || range
            .lower
            .zip(range.upper)
            .is_some_and(|(lower, upper)| lower >= upper)
    {
        Err(SyncError::Invalid("invalid base range".into()))
    } else {
        Ok(())
    }
}

fn ranges_intersect<M: SyncModel>(left: &KeyRange<M>, right: &KeyRange<M>) -> bool {
    left.collection == right.collection
        && !left
            .upper
            .zip(right.lower)
            .is_some_and(|(upper, lower)| upper <= lower)
        && !right
            .upper
            .zip(left.lower)
            .is_some_and(|(upper, lower)| upper <= lower)
}

fn decode_content(digest: &str, gzip: &[u8]) -> ProtocolResult<Vec<u8>> {
    let decoder = GzDecoder::new(gzip);
    let mut bytes = Vec::new();
    decoder
        .take(MAX_LOGICAL_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| SyncError::SnapshotSourceUnavailable)?;
    if bytes.len() as u64 > MAX_LOGICAL_BYTES || blake3::hash(&bytes).to_hex().as_str() != digest {
        return Err(SyncError::SnapshotSourceUnavailable);
    }
    Ok(bytes)
}

fn cache_path(directory: &Path, digest: &str) -> PathBuf {
    directory.join(format!("{digest}.gz"))
}

/// The decoded cached object, touched at most once per hour so that it counts as recently used
/// without issuing per-read metadata writes. A cached file that cannot be read or does not decode
/// is removed.
fn cache_read(directory: &Path, digest: &str) -> Option<Vec<u8>> {
    let path = cache_path(directory, digest);
    if let Ok(bytes) = fs::read(&path)
        && let Ok(decoded) = decode_content(digest, &bytes)
    {
        let now = SystemTime::now();
        let should_touch = fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .map(|modified| {
                now.duration_since(modified).unwrap_or(Duration::ZERO) >= CACHE_TOUCH_INTERVAL
            })
            .unwrap_or(true);
        if should_touch {
            let _ = fs::File::open(&path).and_then(|file| file.set_modified(now));
        }
        return Some(decoded);
    }
    let _ = fs::remove_file(&path);
    None
}

fn evict_cache_directory(directory: &Path, limit_bytes: u64) -> ProtocolResult<u64> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory).map_err(storage_error)? {
        let entry = entry.map_err(storage_error)?;
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("gz") {
            continue;
        }
        let metadata = entry.metadata().map_err(storage_error)?;
        files.push((
            metadata.len(),
            metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            path,
        ));
    }
    let mut total = files.iter().map(|(size, _, _)| *size).sum::<u64>();
    files.sort_by_key(|(_, modified, _)| *modified);
    for (size, _, path) in files {
        if total <= limit_bytes {
            break;
        }
        fs::remove_file(path).map_err(storage_error)?;
        total = total.saturating_sub(size);
    }
    Ok(total)
}

fn cache_write(
    directory: &Path,
    digest: &str,
    bytes: &[u8],
    tracker: &Mutex<CacheBudgetTracker>,
) -> ProtocolResult<()> {
    cache_write_with_limit(directory, digest, bytes, tracker, CACHE_LIMIT_BYTES)
}

fn cache_write_with_limit(
    directory: &Path,
    digest: &str,
    bytes: &[u8],
    tracker: &Mutex<CacheBudgetTracker>,
    limit_bytes: u64,
) -> ProtocolResult<()> {
    let written_len = bytes.len() as u64;
    if written_len > limit_bytes {
        return Ok(());
    }
    fs::create_dir_all(directory).map_err(storage_error)?;
    let destination = cache_path(directory, digest);
    let temporary = directory.join(format!(".{digest}.{}.tmp", Uuid::new_v4()));
    fs::write(&temporary, bytes).map_err(storage_error)?;
    if fs::rename(&temporary, &destination).is_err() {
        if destination.exists() {
            fs::remove_file(&destination).map_err(storage_error)?;
            fs::rename(&temporary, &destination).map_err(storage_error)?;
        } else {
            return Err(SyncError::Storage(
                "could not install share cache object".into(),
            ));
        }
    }

    let needs_scan = {
        let mut guard = tracker
            .lock()
            .map_err(|_| SyncError::Storage("share cache tracker lock poisoned".into()))?;
        match guard.estimated_bytes {
            Some(current)
                if current.saturating_add(written_len) <= limit_bytes
                    && guard.writes_since_scan < CACHE_EVICT_SCAN_INTERVAL =>
            {
                guard.estimated_bytes = Some(current.saturating_add(written_len));
                guard.writes_since_scan += 1;
                false
            }
            _ => true,
        }
    };

    if needs_scan {
        let total = evict_cache_directory(directory, limit_bytes)?;
        let mut guard = tracker
            .lock()
            .map_err(|_| SyncError::Storage("share cache tracker lock poisoned".into()))?;
        guard.estimated_bytes = Some(total);
        guard.writes_since_scan = 0;
    }

    Ok(())
}

fn validate_work_limits(limits: WorkLimits) -> ProtocolResult<()> {
    if limits.max_requests == 0
        || limits.max_requests > MAX_ROUND_REQUESTS
        || limits.max_bytes == 0
        || limits.max_bytes > MAX_ROUND_BYTES
        || limits.max_depth == 0
        || limits.max_depth > MAX_DEPTH
        || limits.max_rows_scanned == 0
        || limits.max_rows_scanned > MAX_ROWS
        || limits.max_mutations == 0
        || limits.max_mutations > MAX_MUTATIONS
    {
        Err(SyncError::Invalid("invalid snapshot work limits".into()))
    } else {
        Ok(())
    }
}

fn format_error(error: FormatError) -> SyncError {
    SyncError::Storage(error.to_string())
}

fn object_store_error(error: StoreError) -> SyncError {
    match error {
        StoreError::NotFound => SyncError::SnapshotSourceUnavailable,
        StoreError::Transient(message) => SyncError::Transport(message),
        StoreError::Permanent(message) => SyncError::Storage(message),
        StoreError::ClockSkew => SyncError::Transport(
            "S3 rejected the request because this device clock is skewed".into(),
        ),
        StoreError::PreconditionFailed => {
            SyncError::Storage("unexpected object precondition".into())
        }
        StoreError::PermissionDenied => SyncError::Storage("share is read-only".into()),
        StoreError::Unauthorized => SyncError::Storage("share credentials rejected".into()),
    }
}

fn storage_error(error: io::Error) -> SyncError {
    SyncError::Storage(error.to_string())
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn gzip_bytes(raw: &[u8]) -> (String, Vec<u8>) {
        let digest = blake3::hash(raw).to_hex().to_string();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(raw).unwrap();
        (digest, encoder.finish().unwrap())
    }

    #[test]
    fn cache_read_skips_touch_for_fresh_files_and_touches_stale_files() {
        let dir = std::env::temp_dir().join(format!("rune-cache-touch-{}", Uuid::new_v4()));
        let tracker = Mutex::new(CacheBudgetTracker::default());
        let raw = b"hello cached share snapshot";
        let (digest, gz) = gzip_bytes(raw);
        cache_write(&dir, &digest, &gz, &tracker).unwrap();

        let path = cache_path(&dir, &digest);
        let recent = SystemTime::now() - Duration::from_secs(60);
        fs::File::open(&path).unwrap().set_modified(recent).unwrap();
        let before_fresh = fs::metadata(&path).unwrap().modified().unwrap();

        assert_eq!(cache_read(&dir, &digest).as_deref(), Some(&raw[..]));
        let after_fresh = fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(before_fresh, after_fresh);

        let stale = SystemTime::now() - (CACHE_TOUCH_INTERVAL + Duration::from_secs(60));
        fs::File::open(&path).unwrap().set_modified(stale).unwrap();
        let before_stale = fs::metadata(&path).unwrap().modified().unwrap();

        assert_eq!(cache_read(&dir, &digest).as_deref(), Some(&raw[..]));
        let after_stale = fs::metadata(&path).unwrap().modified().unwrap();
        assert!(after_stale > before_stale);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_write_tracks_budget_and_evicts_oldest_when_limit_exceeded() {
        let dir = std::env::temp_dir().join(format!("rune-cache-evict-{}", Uuid::new_v4()));
        let tracker = Mutex::new(CacheBudgetTracker::default());

        let (d1, gz1) = gzip_bytes(b"first-object-payload-0001");
        let (d2, gz2) = gzip_bytes(b"second-object-payload-0002");
        let (d3, gz3) = gzip_bytes(b"third-object-payload-0003");
        let limit = (gz1.len() + gz2.len()) as u64;

        cache_write_with_limit(&dir, &d1, &gz1, &tracker, limit).unwrap();
        {
            let guard = tracker.lock().unwrap();
            assert_eq!(guard.estimated_bytes, Some(gz1.len() as u64));
            assert_eq!(guard.writes_since_scan, 0);
        }

        // Second write stays within limit, so no directory scan is triggered.
        cache_write_with_limit(&dir, &d2, &gz2, &tracker, limit).unwrap();
        {
            let guard = tracker.lock().unwrap();
            assert_eq!(guard.estimated_bytes, Some((gz1.len() + gz2.len()) as u64));
            assert_eq!(guard.writes_since_scan, 1);
        }

        // Make d1 clearly older than d2 so eviction removes d1.
        let older = SystemTime::now() - Duration::from_secs(120);
        fs::File::open(cache_path(&dir, &d1))
            .unwrap()
            .set_modified(older)
            .unwrap();

        // Third write crosses limit, triggering eviction and resetting tracker.
        cache_write_with_limit(&dir, &d3, &gz3, &tracker, limit).unwrap();
        assert!(!cache_path(&dir, &d1).exists());
        assert!(cache_path(&dir, &d2).exists());
        assert!(cache_path(&dir, &d3).exists());
        {
            let guard = tracker.lock().unwrap();
            assert_eq!(guard.writes_since_scan, 0);
            assert!(guard.estimated_bytes.unwrap() <= limit);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
