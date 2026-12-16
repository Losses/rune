//! Transaction-bound causal authoring, reception, and accepted-state queries.
use crate::causal_candidates::CandidateRow;
use crate::causal_leases::{begin_write, lock_on};
use crate::causal_schema::ensure_journal_origin_on;
use crate::causal_writer::WriterIncarnation;
use anyhow::Error;
use anyhow::{Result, ensure};
use chrono::Utc;
use sea_orm::sea_query::Order;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, ExprTrait,
    FromQueryResult, Statement, TransactionTrait,
    sea_query::{Alias, Condition, Expr, Func, Query},
};
use std::cmp;
use std::collections;
use std::mem;
use std::result;
use std::str;
use std::{cmp::max, marker::PhantomData, sync::Arc};
use sync::causal::{self, Context};
use sync::protocol::{self, ModelId, StoreIdentity, SyncModel};
use uuid::Uuid;

const WRITER_RESERVATION_SIZE: i64 = 1_000_000_000;

async fn ensure_writer_columns_on<C: ConnectionTrait>(db: &C) -> Result<()> {
    let statement = Statement::from_string(DbBackend::Sqlite, "PRAGMA table_info(sync_meta)");
    let columns = db
        .query_all_raw(statement)
        .await?
        .into_iter()
        .map(|row| row.try_get_by_index::<String>(1))
        .collect::<result::Result<Vec<_>, _>>()?;
    for (name, sql_type) in [
        ("writer_incarnation", "BLOB"),
        ("writer_author", "BLOB"),
        ("writer_reserved_counter", "BIGINT"),
        ("writer_file_token", "BLOB"),
        ("writer_clean_counter", "BIGINT"),
    ] {
        if !columns.iter().any(|column| column == name) {
            db.execute_unprepared(&format!(
                "ALTER TABLE sync_meta ADD COLUMN {name} {sql_type}"
            ))
            .await?;
        }
    }
    Ok(())
}

async fn reserve_writer_on<C: ConnectionTrait>(
    db: &C,
    namespace: Uuid,
    author: Uuid,
    expected_file_token: Option<Uuid>,
) -> Result<WriterIncarnation> {
    ensure_writer_columns_on(db).await?;
    let query = Query::select()
        .columns(
            [
                "writer_incarnation",
                "writer_author",
                "writer_reserved_counter",
                "writer_file_token",
                "writer_clean_counter",
            ]
            .map(Alias::new),
        )
        .from(Alias::new("sync_meta"))
        .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
        .to_owned();
    let row = db
        .query_one(&query)
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing causal namespace"))?;
    let stored_id = row.try_get_by_index::<Option<Vec<u8>>>(0)?;
    let stored_author = row.try_get_by_index::<Option<Vec<u8>>>(1)?;
    let stored_end = row.try_get_by_index::<Option<i64>>(2)?;
    let stored_file_token = row.try_get_by_index::<Option<Vec<u8>>>(3)?;
    let clean_counter = row.try_get_by_index::<Option<i64>>(4)?;
    let parsed_id = stored_id
        .as_deref()
        .and_then(|bytes| Uuid::from_slice(bytes).ok())
        .filter(|id| !id.is_nil());
    let parsed_author = stored_author
        .as_deref()
        .and_then(|bytes| Uuid::from_slice(bytes).ok())
        .filter(|id| !id.is_nil());
    let mut incarnation = parsed_id.unwrap_or_else(Uuid::new_v4);
    let mut start = stored_end.filter(|end| *end >= 0).unwrap_or(0);
    let mismatched_owner = parsed_author.is_some_and(|owner| owner != author);
    let invalid_metadata = parsed_id.is_none() || parsed_author.is_none() || stored_end.is_none();
    let maximum_candidate_dot = match db
        .query_one(
            &Query::select()
                .expr(Expr::col(Alias::new("counter")).max())
                .from(Alias::new("sync_candidates"))
                .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
                .and_where(Expr::col(Alias::new("writer")).eq(incarnation.as_bytes().to_vec()))
                .to_owned(),
        )
        .await?
    {
        Some(row) => row.try_get_by_index::<Option<i64>>(0)?.unwrap_or(0),
        None => 0,
    };
    let maximum_observed_dot = match db
        .query_one(
            &Query::select()
                .expr(Expr::col(Alias::new("last")).max())
                .from(Alias::new("sync_observed"))
                .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
                .and_where(Expr::col(Alias::new("writer")).eq(incarnation.as_bytes().to_vec()))
                .to_owned(),
        )
        .await?
    {
        Some(row) => row.try_get_by_index::<Option<i64>>(0)?.unwrap_or(0),
        None => 0,
    };
    let maximum_dot = max(maximum_candidate_dot, maximum_observed_dot);
    let inconsistent_reservation = stored_end.is_some_and(|end| end < maximum_dot);
    let valid_clean_counter = clean_counter.filter(|counter| {
        *counter >= maximum_dot && *counter >= 0 && stored_end.is_some_and(|end| *counter <= end)
    });
    let mismatched_file = expected_file_token.is_some_and(|token| {
        stored_file_token
            .as_deref()
            .and_then(|bytes| Uuid::from_slice(bytes).ok())
            != Some(token)
    });
    if mismatched_owner || invalid_metadata || inconsistent_reservation || mismatched_file {
        incarnation = Uuid::new_v4();
        start = 0;
    } else if let Some(counter) = valid_clean_counter {
        start = counter;
    }
    let end = start
        .checked_add(WRITER_RESERVATION_SIZE)
        .ok_or_else(|| anyhow::anyhow!("writer counter exhausted"))?;
    let update = Query::update()
        .table(Alias::new("sync_meta"))
        .values([
            (
                Alias::new("writer_incarnation"),
                incarnation.as_bytes().to_vec().into(),
            ),
            (
                Alias::new("writer_author"),
                author.as_bytes().to_vec().into(),
            ),
            (Alias::new("writer_reserved_counter"), end.into()),
            (Alias::new("writer_clean_counter"), Expr::val(None::<i64>)),
            (
                Alias::new("writer_file_token"),
                Expr::val(
                    expected_file_token
                        .or_else(|| {
                            stored_file_token
                                .as_deref()
                                .and_then(|bytes| Uuid::from_slice(bytes).ok())
                        })
                        .map(|token| token.as_bytes().to_vec()),
                ),
            ),
        ])
        .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
        .to_owned();
    ensure!(
        db.execute(&update).await?.rows_affected() == 1,
        "missing causal namespace"
    );
    WriterIncarnation::with_reservation(author, incarnation, start as u64, end as u64)
        .map_err(Error::msg)
}

#[derive(Clone, Debug)]
pub struct ProjectedPage<M: SyncModel> {
    pub records: Vec<protocol::Record<M>>,
    pub next: Option<Uuid>,
    pub done: bool,
}
#[derive(Clone, Debug)]
pub struct CommandResult<M: SyncModel> {
    pub record: protocol::Record<M>,
    pub projection: protocol::ProjectionChange<M>,
}
/// Inspect at most two namespace identities before an explicit open or import.
/// Listing includes incompatible models so callers cannot mistake them for an
/// empty database. This performs no initialization or mutation.
pub async fn list_namespace_ids_on<C: ConnectionTrait>(db: &C, limit: u64) -> Result<Vec<Uuid>> {
    ensure!(limit > 0 && limit <= 2, "invalid namespace lookup limit");
    let query = Query::select()
        .column(Alias::new("namespace"))
        .from(Alias::new("sync_meta"))
        .order_by(Alias::new("namespace"), Order::Asc)
        .limit(limit)
        .to_owned();
    let mut namespaces = Vec::new();
    for row in db.query_all(&query).await? {
        let bytes: Vec<u8> = row.try_get_by_index(0)?;
        let id = Uuid::from_slice(&bytes)?;
        ensure!(!id.is_nil(), "invalid stored namespace");
        namespaces.push(id);
    }
    Ok(namespaces)
}

/// Read the model identity for one stored namespace without opening it as a model.
pub async fn namespace_model_on<C: ConnectionTrait>(
    db: &C,
    namespace: Uuid,
) -> Result<Option<ModelId>> {
    let query = Query::select()
        .columns(["model", "schema"].map(Alias::new))
        .from(Alias::new("sync_meta"))
        .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
        .to_owned();
    let statement = db.get_database_backend().build(&query);
    let Some(row) = db.query_one_raw(statement).await? else {
        return Ok(None);
    };
    Ok(Some(ModelId {
        model: row.try_get_by_index(0)?,
        schema: row.try_get_by_index(1)?,
    }))
}
/// What a writer must still be allowed once its write holds the namespace lock.
///
/// A replica made with [`CausalReplica::with_commit_permit`] confirms its permit in
/// [`CausalReplica::lock`], after the lock is taken and before the write changes anything, so
/// the permit decides after whatever the write waited for. A refusal fails the write. What the
/// permit confirmed must hold until the writer's transaction has ended.
#[async_trait::async_trait]
pub trait CommitPermit: Send + Sync {
    async fn confirm(&self) -> Result<()>;
}

#[derive(Clone)]
pub struct CausalReplica<M: SyncModel> {
    db: DatabaseConnection,
    namespace: Uuid,
    writer: Arc<WriterIncarnation>,
    permit: Option<Arc<dyn CommitPermit>>,
    model: PhantomData<M>,
}

/// The store that supplied a relayed journal event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalOrigin {
    pub replica: Uuid,
    pub generation: Uuid,
}

/// Local read metadata keyed by sequence, kept outside the peer wire format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalOriginEntry {
    pub sequence: u64,
    pub origin: Option<JournalOrigin>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalPageRead<M: SyncModel> {
    pub read: protocol::PageRead<M>,
    pub origins: Vec<JournalOriginEntry>,
}

struct BufferedCandidate<M: SyncModel> {
    tag: Vec<u8>,
    candidate: protocol::Candidate<M>,
    body: Vec<u8>,
    digest: Vec<u8>,
    state: i64,
}
struct BufferedJournalRow {
    sequence: i64,
    state: i64,
    tag: Vec<u8>,
    event_digest: Vec<u8>,
    event_manifest: Vec<u8>,
    anchor_after: Vec<u8>,
}
/// Pure-CPU encoding work for one authored key event, planned by the sequential
/// state pass and carried out without touching the database.
struct PendingEncode<M: SyncModel> {
    sequence: i64,
    state: i64,
    collection: M::Collection,
    tag: Vec<u8>,
    candidate: Option<protocol::Candidate<M>>,
    event: protocol::Event<M>,
}
struct EncodedItem<M: SyncModel> {
    sequence: i64,
    state: i64,
    collection: M::Collection,
    tag: Vec<u8>,
    candidate: Option<BufferedCandidate<M>>,
    event_digest: protocol::Digest,
    manifest: protocol::ManifestRef,
    fragments: Vec<protocol::Fragment>,
}
fn encode_one<M: SyncModel>(namespace: Uuid, item: PendingEncode<M>) -> Result<EncodedItem<M>> {
    let PendingEncode {
        sequence,
        state,
        collection,
        tag,
        candidate,
        event,
    } = item;
    let candidate = match candidate {
        Some(candidate) => {
            let body = protocol::canonical_candidate(&candidate)?;
            let digest = protocol::candidate_digest_bytes(&body)?;
            Some(BufferedCandidate {
                tag: tag.clone(),
                candidate,
                body,
                digest: digest.to_vec(),
                state,
            })
        }
        None => None,
    };
    let event_bytes = protocol::canonical_event(&event)?;
    let event_digest = protocol::event_digest_bytes(&event_bytes)?;
    ensure!(
        !namespace.is_nil() && (event_bytes.len() as u64) <= protocol::MAX_LOGICAL_BYTES,
        "key event exceeds logical size limit"
    );
    let (manifest, fragments) = crate::causal_manifests::fragment_body(
        protocol::ManifestKind::KeyEvent,
        &event_bytes,
        1,
        1024 * 1024,
    )?;
    Ok(EncodedItem {
        sequence,
        state,
        collection,
        tag,
        candidate,
        event_digest,
        manifest,
        fragments,
    })
}
/// Encode planned items in input order, spreading large batches over contiguous
/// chunks on scoped threads. The first failure in input order is the one returned.
fn encode_pending<M: SyncModel>(
    namespace: Uuid,
    pending: Vec<PendingEncode<M>>,
) -> Result<Vec<EncodedItem<M>>> {
    const PARALLEL_MIN_ITEMS: usize = 32;
    const MAX_WORKERS: usize = 8;
    if pending.len() < PARALLEL_MIN_ITEMS {
        return pending
            .into_iter()
            .map(|item| encode_one(namespace, item))
            .collect();
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, MAX_WORKERS);
    let chunk_len = pending.len().div_ceil(workers);
    let total = pending.len();
    let mut source = pending.into_iter();
    let mut chunks: Vec<Vec<PendingEncode<M>>> = Vec::with_capacity(workers);
    loop {
        let chunk: Vec<PendingEncode<M>> = source.by_ref().take(chunk_len).collect();
        if chunk.is_empty() {
            break;
        }
        chunks.push(chunk);
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .into_iter()
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .into_iter()
                        .map(|item| encode_one(namespace, item))
                        .collect::<Result<Vec<EncodedItem<M>>>>()
                })
            })
            .collect();
        let mut encoded = Vec::with_capacity(total);
        for handle in handles {
            let part = handle
                .join()
                .map_err(|_| anyhow::anyhow!("batch encoding worker panicked"))??;
            encoded.extend(part);
        }
        Ok(encoded)
    })
}
struct DeltaApply<'a, M: SyncModel> {
    delta: &'a protocol::MergeDelta<M>,
    event: &'a protocol::Event<M>,
    canonical_event: Option<Vec<u8>>,
    revision: u64,
    origin: &'a protocol::StoreIdentity,
    limits: protocol::ApplyLimits,
    budget: &'a mut u64,
}
pub(crate) fn winner<M: SyncModel>(
    values: &[protocol::Candidate<M>],
) -> Result<Option<protocol::Candidate<M>>> {
    if values.len() == 1 {
        return Ok(Some(values[0].clone()));
    }
    type CandidateRank = (protocol::Revision, protocol::Digest, protocol::Dot);
    let mut best: Option<(CandidateRank, &protocol::Candidate<M>)> = None;
    for candidate in values {
        let rank = protocol::candidate_rank(candidate)?;
        if best.as_ref().is_none_or(|(previous, _)| rank > *previous) {
            best = Some((rank, candidate));
        }
    }
    Ok(best.map(|(_, candidate)| candidate.clone()))
}
#[derive(FromQueryResult)]
struct MetaRow {
    model: String,
    schema: String,
    codec: String,
    replica: Vec<u8>,
    generation: Vec<u8>,
    head: i64,
    head_anchor: Vec<u8>,
    state_seq: i64,
    revision_counter: i64,
    history_floor: i64,
    floor_anchor: Vec<u8>,
    floor_state_seq: i64,
}
impl<M: SyncModel> CausalReplica<M> {
    /// Explicitly initialize a new namespace. This never derives causal history
    /// from business rows; importing those rows remains a separate operation.
    pub async fn create_empty(
        db: DatabaseConnection,
        namespace: Uuid,
        author: Uuid,
    ) -> Result<Self> {
        Self::create_empty_with_file_token(db, namespace, author, None).await
    }
    pub async fn create_empty_with_file_token(
        db: DatabaseConnection,
        namespace: Uuid,
        author: Uuid,
        file_token: Option<Uuid>,
    ) -> Result<Self> {
        let tx = begin_write(&db).await?;
        let replica = Self::create_empty_on(&tx, db.clone(), namespace, author, file_token).await?;
        tx.commit().await?;
        Ok(replica)
    }
    /// Initialize a new namespace inside an existing caller-owned write transaction.
    pub async fn create_empty_on(
        tx: &DatabaseTransaction,
        db: DatabaseConnection,
        namespace: Uuid,
        author: Uuid,
        file_token: Option<Uuid>,
    ) -> Result<Self> {
        ensure!(
            !namespace.is_nil() && !author.is_nil(),
            "nil namespace or author"
        );
        protocol::validate_model::<M>()?;
        let writer_id = Uuid::new_v4();
        let reserved_end = WRITER_RESERVATION_SIZE;
        let identity = StoreIdentity {
            namespace,
            model: ModelId {
                model: M::model_id().into(),
                schema: M::schema_id().into(),
            },
            replica: Uuid::new_v4(),
            generation: Uuid::new_v4(),
        };
        let anchor = protocol::initial_anchor(&identity)?;
        ensure_journal_origin_on(tx).await?;
        ensure_writer_columns_on(tx).await?;
        let q = Query::insert()
            .into_table(Alias::new("sync_meta"))
            .columns(
                [
                    "namespace",
                    "model",
                    "schema",
                    "codec",
                    "replica",
                    "generation",
                    "head",
                    "head_anchor",
                    "state_seq",
                    "revision_counter",
                    "history_floor",
                    "floor_anchor",
                    "floor_state_seq",
                    "retained_bytes",
                    "writer_incarnation",
                    "writer_author",
                    "writer_reserved_counter",
                    "writer_file_token",
                    "writer_clean_counter",
                ]
                .map(Alias::new),
            )
            .values_panic([
                namespace.as_bytes().to_vec().into(),
                identity.model.model.clone().into(),
                identity.model.schema.clone().into(),
                "canonical-json-1".into(),
                identity.replica.as_bytes().to_vec().into(),
                identity.generation.as_bytes().to_vec().into(),
                0_i64.into(),
                anchor.to_vec().into(),
                0_i64.into(),
                0_i64.into(),
                0_i64.into(),
                anchor.to_vec().into(),
                0_i64.into(),
                0_i64.into(),
                writer_id.as_bytes().to_vec().into(),
                author.as_bytes().to_vec().into(),
                reserved_end.into(),
                file_token.map(|token| token.as_bytes().to_vec()).into(),
                Option::<i64>::None.into(),
            ])
            .to_owned();
        tx.execute(&q).await?;
        let writer = Arc::new(
            WriterIncarnation::with_reservation(author, writer_id, 0, reserved_end as u64)
                .map_err(Error::msg)?,
        );
        Ok(Self {
            db,
            namespace,
            writer,
            permit: None,
            model: PhantomData,
        })
    }
    /// Reopening retains replica/history and reserves a disjoint block for its writer.
    pub async fn open(db: DatabaseConnection, namespace: Uuid, author: Uuid) -> Result<Self> {
        Self::open_with_file_token(db, namespace, author, None).await
    }
    pub async fn open_with_file_token(
        db: DatabaseConnection,
        namespace: Uuid,
        author: Uuid,
        file_token: Option<Uuid>,
    ) -> Result<Self> {
        ensure!(
            !namespace.is_nil() && !author.is_nil(),
            "nil namespace or author"
        );
        protocol::validate_model::<M>()?;
        let tx = begin_write(&db).await?;
        ensure_journal_origin_on(&tx).await?;
        ensure_writer_columns_on(&tx).await?;
        let writer = Arc::new(reserve_writer_on(&tx, namespace, author, file_token).await?);
        let replica = Self {
            db,
            namespace,
            writer,
            permit: None,
            model: PhantomData,
        };
        replica.meta_on(&tx).await?;
        tx.commit().await?;
        Ok(replica)
    }
    /// This replica for writes that need `permit`, which [`Self::lock`] confirms.
    pub fn with_commit_permit(&self, permit: Arc<dyn CommitPermit>) -> Self {
        Self {
            permit: Some(permit),
            ..self.clone()
        }
    }
    pub(crate) async fn state_seq_on(&self, tx: &DatabaseTransaction) -> Result<i64> {
        Ok(self.meta_on(tx).await?.1.state_seq)
    }
    pub fn namespace(&self) -> Uuid {
        self.namespace
    }
    /// Serialize a caller-owned mutation and verify this namespace's model. Once the mutation
    /// holds the lock, the replica's commit permit, if it has one, must allow it.
    pub async fn lock(&self, tx: &DatabaseTransaction) -> Result<()> {
        lock_on(tx, self.namespace).await?;
        self.meta_on(tx).await?;
        if let Some(permit) = &self.permit {
            permit.confirm().await?;
        }
        Ok(())
    }
    pub(crate) fn connection(&self) -> &DatabaseConnection {
        &self.db
    }
    pub fn author(&self) -> Uuid {
        self.writer.author()
    }
    pub fn writer_incarnation(&self) -> Uuid {
        self.writer.id()
    }
    /// Record the last consumed counter before the owner closes this database.
    pub async fn clean_close(&self) -> Result<()> {
        let counter = i64::try_from(self.writer.last_allocated_counter())
            .map_err(|_| anyhow::anyhow!("writer counter exceeds database range"))?;
        let tx = begin_write(&self.db).await?;
        let update = Query::update()
            .table(Alias::new("sync_meta"))
            .value(Alias::new("writer_clean_counter"), counter)
            .and_where(Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()))
            .and_where(
                Expr::col(Alias::new("writer_incarnation")).eq(self
                    .writer
                    .id()
                    .as_bytes()
                    .to_vec()),
            )
            .to_owned();
        ensure!(
            tx.execute(&update).await?.rows_affected() == 1,
            "writer incarnation changed before clean close"
        );
        tx.commit().await?;
        Ok(())
    }
    async fn meta_on<C: ConnectionTrait>(&self, tx: &C) -> Result<(StoreIdentity, MetaRow)> {
        let q = Query::select()
            .columns(
                [
                    "model",
                    "schema",
                    "codec",
                    "replica",
                    "generation",
                    "head",
                    "head_anchor",
                    "state_seq",
                    "revision_counter",
                    "history_floor",
                    "floor_anchor",
                    "floor_state_seq",
                ]
                .map(Alias::new),
            )
            .from(Alias::new("sync_meta"))
            .and_where(Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()))
            .to_owned();
        let row = MetaRow::find_by_statement(tx.get_database_backend().build(&q))
            .one(tx)
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!("missing causal namespace; explicit initialization/import required")
            })?;
        ensure!(
            row.model == M::model_id()
                && row.schema == M::schema_id()
                && row.codec == "canonical-json-1",
            "incompatible model or codec"
        );
        let identity = StoreIdentity {
            namespace: self.namespace,
            model: ModelId {
                model: row.model.clone(),
                schema: row.schema.clone(),
            },
            replica: Uuid::from_slice(&row.replica)?,
            generation: Uuid::from_slice(&row.generation)?,
        };
        ensure!(
            !identity.replica.is_nil()
                && !identity.generation.is_nil()
                && row.head >= 0
                && row.state_seq >= 0
                && row.revision_counter >= 0
                && row.history_floor >= 0
                && row.history_floor <= row.head
                && row.floor_state_seq >= 0
                && row.floor_state_seq <= row.state_seq
                && row.head_anchor.len() == 32
                && row.floor_anchor.len() == 32,
            "invalid causal replica metadata"
        );
        Ok((identity, row))
    }
    /// Author one local assignment and return the exact displayed transition.
    /// The caller must apply that transition and commit in this same transaction.
    /// Failures require rollback; the allocated writer dot is never reused.
    pub async fn write_observed_on(
        &self,
        tx: &DatabaseTransaction,
        key: protocol::ObjectKey<M>,
        value: Option<M::Payload>,
        observed: protocol::Observed,
    ) -> Result<CommandResult<M>> {
        lock_on(tx, self.namespace).await?;
        self.write_observed_locked_on(tx, key, value, observed)
            .await
    }

    pub(crate) async fn write_observed_locked_on(
        &self,
        tx: &DatabaseTransaction,
        key: protocol::ObjectKey<M>,
        value: Option<M::Payload>,
        observed: protocol::Observed,
    ) -> Result<CommandResult<M>> {
        use protocol::{Candidate, Dot, Event, KeyDelta, ManifestKind, ProjectionChange, Revision};
        ensure!(!key.id.is_nil(), "nil object UUID");
        M::validate(&key, &value)?;
        let (identity, meta) = self.meta_on(tx).await?;
        let tag = M::collection_tag(&key.collection);
        ensure!(
            M::collection_from_tag(tag) == Some(key.collection.clone()),
            "invalid collection tag"
        );
        let page = crate::causal_candidates::page_on(
            tx,
            crate::causal_candidates::CandidatePageRequest {
                namespace: self.namespace,
                collection: tag.as_bytes(),
                state_seq: meta.state_seq,
                lower: Some(key.id),
                upper: key.id.as_u128().checked_add(1).map(Uuid::from_u128),
                after: None,
                max_items: 1024,
                max_bytes: 4 * 1024 * 1024,
            },
        )
        .await?;
        let mut current = Vec::new();
        for row in page.rows {
            let candidate: Candidate<M> = protocol::decode_candidate(&row.body)?;
            if candidate.key.id != key.id {
                break;
            }
            ensure!(
                candidate.namespace == self.namespace
                    && candidate.key == key
                    && candidate.dot.writer_incarnation.as_bytes() == row.writer.as_slice()
                    && i64::try_from(candidate.dot.counter)? == row.counter
                    && candidate.revision.actor.as_bytes() == row.author.as_slice()
                    && i64::try_from(candidate.revision.counter)? == row.revision
                    && protocol::candidate_digest(&candidate)?.as_slice() == row.digest.as_slice(),
                "stored candidate identity mismatch"
            );
            current.push(candidate);
        }
        // A page filled by this key cannot be treated as a complete observation.
        if !page.done
            && page
                .next
                .as_ref()
                .is_some_and(|cursor| cursor.object == key.id)
        {
            return Err(protocol::SyncError::WorkLimit.into());
        }
        let before = winner(&current)?;
        let known: collections::BTreeSet<Dot> =
            current.iter().map(|candidate| candidate.dot).collect();
        let removed = match observed {
            protocol::Observed::AllCurrent => known.clone(),
            protocol::Observed::Exact(dots) => {
                ensure!(
                    dots.is_subset(&known),
                    "observed dots are not current for key"
                );
                dots
            }
        };
        ensure!(removed.len() <= 64, protocol::SyncError::WorkLimit);
        let remaining: Vec<_> = current
            .into_iter()
            .filter(|candidate| !removed.contains(&candidate.dot))
            .collect();
        let revision = Revision {
            counter: u64::try_from(meta.revision_counter)?
                .checked_add(1)
                .filter(|n| *n <= protocol::MAX_NUMBER)
                .ok_or_else(|| Error::new(protocol::SyncError::ClockExhausted))?,
            actor: self.writer.author(),
        };
        M::validate_revision(&key, &value, &revision)?;
        let receipt = protocol::Record {
            key: key.clone(),
            value: value.clone(),
            revision,
        };
        if value.is_none() && removed.is_empty() {
            let q = Query::update()
                .table(Alias::new("sync_meta"))
                .value(
                    Alias::new("revision_counter"),
                    i64::try_from(revision.counter)?,
                )
                .and_where(
                    Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()),
                )
                .to_owned();
            ensure!(
                tx.execute(&q).await?.rows_affected() == 1,
                "missing causal namespace"
            );
            return Ok(CommandResult {
                record: receipt,
                projection: ProjectionChange {
                    key,
                    before: before.clone(),
                    after: before,
                },
            });
        }
        let mut added = Vec::new();
        if let Some(payload) = value {
            let allocated = self
                .writer
                .allocate()
                .map_err(|_| protocol::SyncError::ClockExhausted)?;
            let candidate = Candidate {
                model: identity.model.clone(),
                namespace: self.namespace,
                key: key.clone(),
                dot: Dot {
                    writer_incarnation: allocated.writer_incarnation,
                    counter: allocated.counter,
                },
                revision,
                payload,
            };
            protocol::canonical_candidate(&candidate)?;
            added.push(candidate);
        }
        let mut after_candidates = remaining;
        after_candidates.extend(added.iter().cloned());
        let after = winner(&after_candidates)?;
        if after.is_none() {
            M::validate(&key, &None)?;
        }
        let state = meta
            .state_seq
            .checked_add(1)
            .ok_or_else(|| Error::new(protocol::SyncError::ClockExhausted))?;
        let sequence = meta
            .head
            .checked_add(1)
            .ok_or_else(|| Error::new(protocol::SyncError::ClockExhausted))?;
        let event = Event::Key(KeyDelta {
            key: key.clone(),
            author: revision,
            removed: removed.iter().copied().collect(),
            added: added.clone(),
        });
        let event_bytes = protocol::canonical_event(&event)?;
        let digest = protocol::event_digest(&event)?;
        let old_anchor: [u8; 32] = meta
            .head_anchor
            .clone()
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid anchor"))?;
        let new_anchor = protocol::next_anchor::<M>(
            old_anchor,
            u64::try_from(sequence)?,
            &key.collection,
            digest,
        )?;
        if let Some(candidate) = added.first() {
            let mut context = Context::default();
            context.insert(causal::Dot::new(
                candidate.dot.writer_incarnation,
                candidate.dot.counter,
            )?)?;
            let mut budget = u64::MAX;
            crate::causal_observed::insert_on(
                tx,
                self.namespace,
                tag.as_bytes(),
                state,
                &context,
                &mut budget,
            )
            .await?;
            let bytes = protocol::canonical_candidate(candidate)?;
            let candidate_digest = protocol::candidate_digest(candidate)?;
            let q = Query::insert()
                .into_table(Alias::new("sync_candidates"))
                .columns(
                    [
                        "namespace",
                        "collection",
                        "writer",
                        "counter",
                        "object",
                        "author",
                        "revision",
                        "body",
                        "digest",
                        "retention_seq",
                        "live_from",
                    ]
                    .map(Alias::new),
                )
                .values_panic([
                    self.namespace.as_bytes().to_vec().into(),
                    tag.as_bytes().to_vec().into(),
                    candidate.dot.writer_incarnation.as_bytes().to_vec().into(),
                    i64::try_from(candidate.dot.counter)?.into(),
                    key.id.as_bytes().to_vec().into(),
                    revision.actor.as_bytes().to_vec().into(),
                    i64::try_from(revision.counter)?.into(),
                    crate::body_codec::encode(&bytes).into(),
                    candidate_digest.to_vec().into(),
                    state.into(),
                    state.into(),
                ])
                .to_owned();
            tx.execute(&q).await?;
        }
        if !removed.is_empty() {
            let ns = self.namespace.as_bytes().to_vec();
            let col = tag.as_bytes().to_vec();
            let removed_dots: Vec<_> = removed.iter().collect();
            for chunk in removed_dots.chunks(150) {
                let mut keys = Vec::with_capacity(chunk.len());
                for dot in chunk {
                    keys.push((
                        dot.writer_incarnation.as_bytes().to_vec(),
                        i64::try_from(dot.counter)?,
                    ));
                }
                let q = Query::update()
                    .table(Alias::new("sync_candidates"))
                    .value(Alias::new("live_until"), state)
                    .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
                    .and_where(Expr::col(Alias::new("collection")).eq(col.clone()))
                    .and_where(
                        Expr::tuple([
                            Expr::col(Alias::new("writer")),
                            Expr::col(Alias::new("counter")),
                        ])
                        .in_tuples(keys),
                    )
                    .and_where(Expr::col(Alias::new("live_until")).is_null())
                    .to_owned();
                ensure!(
                    tx.execute(&q).await?.rows_affected() == chunk.len() as u64,
                    "observed candidate changed"
                );
            }
        }
        let (manifest, fragments) = crate::causal_manifests::fragment_body(
            ManifestKind::KeyEvent,
            &event_bytes,
            1,
            1024 * 1024,
        )?;
        let children = crate::causal_manifests::validate_admission(
            self.namespace,
            &manifest,
            &fragments,
            protocol::MAX_LOGICAL_BYTES,
            |bytes| {
                protocol::decode_event::<M>(bytes)?;
                Ok(vec![])
            },
        )?;
        crate::causal_manifests::publish_locked_on(
            tx,
            self.namespace,
            &manifest,
            &fragments,
            children,
        )
        .await?;
        let q = Query::insert()
            .into_table(Alias::new("sync_journal"))
            .columns(
                [
                    "namespace",
                    "generation",
                    "sequence",
                    "state_seq",
                    "collection",
                    "event_digest",
                    "event_manifest",
                    "anchor_after",
                    "origin_replica",
                    "origin_generation",
                ]
                .map(Alias::new),
            )
            .values_panic([
                self.namespace.as_bytes().to_vec().into(),
                identity.generation.as_bytes().to_vec().into(),
                sequence.into(),
                state.into(),
                tag.as_bytes().to_vec().into(),
                digest.to_vec().into(),
                manifest.manifest_digest.to_vec().into(),
                new_anchor.to_vec().into(),
                Option::<Vec<u8>>::None.into(),
                Option::<Vec<u8>>::None.into(),
            ])
            .to_owned();
        tx.execute(&q).await?;
        let q = Query::update()
            .table(Alias::new("sync_meta"))
            .value(Alias::new("head"), sequence)
            .value(Alias::new("head_anchor"), new_anchor.to_vec())
            .value(Alias::new("state_seq"), state)
            .value(
                Alias::new("revision_counter"),
                i64::try_from(revision.counter)?,
            )
            .and_where(Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()))
            .to_owned();
        ensure!(
            tx.execute(&q).await?.rows_affected() == 1,
            "missing causal namespace"
        );
        Ok(CommandResult {
            record: receipt,
            projection: ProjectionChange { key, before, after },
        })
    }
    pub async fn write_local_projected_on(
        &self,
        tx: &DatabaseTransaction,
        key: protocol::ObjectKey<M>,
        value: Option<M::Payload>,
    ) -> Result<CommandResult<M>> {
        self.write_observed_on(tx, key, value, protocol::Observed::AllCurrent)
            .await
    }
    pub async fn author_on(
        &self,
        tx: &DatabaseTransaction,
        key: protocol::ObjectKey<M>,
        value: Option<M::Payload>,
    ) -> Result<protocol::Record<M>> {
        Ok(self.write_local_projected_on(tx, key, value).await?.record)
    }
    pub async fn write_local_on(
        &self,
        tx: &DatabaseTransaction,
        key: protocol::ObjectKey<M>,
        value: Option<M::Payload>,
    ) -> Result<protocol::Record<M>> {
        self.author_on(tx, key, value).await
    }
    /// Author one local assignment without re-acquiring the namespace writer
    /// lock; the caller must already hold `lock_on` for this namespace.
    pub async fn author_locked_on(
        &self,
        tx: &DatabaseTransaction,
        key: protocol::ObjectKey<M>,
        value: Option<M::Payload>,
    ) -> Result<protocol::Record<M>> {
        Ok(self
            .write_observed_locked_on(tx, key, value, protocol::Observed::AllCurrent)
            .await?
            .record)
    }
    /// Author a batch of local assignments in one pass, acquiring the namespace
    /// writer lock once for the entire batch.
    pub async fn author_batch_on(
        &self,
        tx: &DatabaseTransaction,
        items: Vec<(protocol::ObjectKey<M>, Option<M::Payload>)>,
    ) -> Result<Vec<CommandResult<M>>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        crate::causal_leases::lock_on(tx, self.namespace).await?;
        self.author_batch_locked_on(tx, items).await
    }
    /// Author a batch of local assignments in one pass, skipping any `Some(v)`
    /// whose current winning value already equals `v`. Returns `Some(result)`
    /// for authored items and `None` for skipped unchanged items.
    pub async fn author_batch_if_changed_on(
        &self,
        tx: &DatabaseTransaction,
        items: Vec<(protocol::ObjectKey<M>, Option<M::Payload>)>,
    ) -> Result<Vec<Option<CommandResult<M>>>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        crate::causal_leases::lock_on(tx, self.namespace).await?;
        self.author_batch_locked_inner(tx, items, true).await
    }
    /// Author a batch of local assignments in one pass while the caller holds
    /// the namespace writer lock. All items share one metadata read and one
    /// batched flush, producing exactly the stored state of sequential
    /// [`Self::author_on`] calls in separate transactions.
    pub async fn author_batch_locked_on(
        &self,
        tx: &DatabaseTransaction,
        items: Vec<(protocol::ObjectKey<M>, Option<M::Payload>)>,
    ) -> Result<Vec<CommandResult<M>>> {
        let results = self.author_batch_locked_inner(tx, items, false).await?;
        Ok(results.into_iter().flatten().collect())
    }
    async fn author_batch_locked_inner(
        &self,
        tx: &DatabaseTransaction,
        items: Vec<(protocol::ObjectKey<M>, Option<M::Payload>)>,
        skip_unchanged: bool,
    ) -> Result<Vec<Option<CommandResult<M>>>> {
        use protocol::{Candidate, Dot, Event, KeyDelta, ProjectionChange, Revision};
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let (identity, meta) = self.meta_on(tx).await?;
        let mut head = meta.head;
        let mut state_seq = meta.state_seq;
        let initial_revision = u64::try_from(meta.revision_counter)?;
        let mut revision_counter = initial_revision;
        let mut old_anchor: [u8; 32] = meta
            .head_anchor
            .clone()
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid anchor"))?;
        // Pre-fetch all live candidates for keys in this batch in bulk per collection.
        let mut by_collection: collections::BTreeMap<&'static str, collections::BTreeSet<Uuid>> =
            collections::BTreeMap::new();
        for (key, value) in &items {
            ensure!(!key.id.is_nil(), "nil object UUID");
            M::validate(key, value)?;
            let tag = M::collection_tag(&key.collection);
            ensure!(
                M::collection_from_tag(tag) == Some(key.collection.clone()),
                "invalid collection tag"
            );
            by_collection.entry(tag).or_default().insert(key.id);
        }
        let mut prefetched: collections::BTreeMap<(Vec<u8>, Uuid), Vec<Candidate<M>>> =
            collections::BTreeMap::new();
        for (tag, ids) in &by_collection {
            let id_vec: Vec<Uuid> = ids.iter().copied().collect();
            let grouped = crate::causal_candidates::live_for_objects_on(
                tx,
                self.namespace,
                tag.as_bytes(),
                state_seq,
                &id_vec,
            )
            .await?;
            let tag_bytes = tag.as_bytes().to_vec();
            for (obj_id, rows) in grouped {
                let mut decoded = Vec::with_capacity(rows.len());
                let mut bytes = 0_usize;
                for row in rows {
                    bytes = bytes
                        .checked_add(
                            row.body
                                .len()
                                .checked_add(96)
                                .ok_or_else(|| Error::new(protocol::SyncError::WorkLimit))?,
                        )
                        .ok_or_else(|| Error::new(protocol::SyncError::WorkLimit))?;
                    let candidate: Candidate<M> = protocol::decode_candidate(&row.body)?;
                    ensure!(
                        candidate.namespace == self.namespace
                            && candidate.key.id == obj_id
                            && M::collection_tag(&candidate.key.collection) == *tag
                            && candidate.dot.writer_incarnation.as_bytes() == row.writer.as_slice()
                            && i64::try_from(candidate.dot.counter)? == row.counter
                            && candidate.revision.actor.as_bytes() == row.author.as_slice()
                            && i64::try_from(candidate.revision.counter)? == row.revision
                            && protocol::candidate_digest(&candidate)?.as_slice()
                                == row.digest.as_slice(),
                        "stored candidate identity mismatch"
                    );
                    decoded.push(candidate);
                }
                ensure!(
                    decoded.len() <= 1024 && bytes <= 4 * 1024 * 1024,
                    protocol::SyncError::WorkLimit
                );
                prefetched.insert((tag_bytes.clone(), obj_id), decoded);
            }
        }
        // Live candidates for keys an earlier item of this batch already wrote;
        // their buffered rows are not visible to database reads yet.
        let mut live: collections::BTreeMap<(Vec<u8>, Uuid), Vec<Candidate<M>>> = prefetched;
        let mut candidate_rows: Vec<BufferedCandidate<M>> = Vec::new();
        let mut retired: Vec<(i64, Vec<u8>, Dot)> = Vec::new();
        let mut manifest_entries: Vec<(protocol::ManifestRef, Vec<protocol::Fragment>)> =
            Vec::new();
        let mut journal_rows: Vec<BufferedJournalRow> = Vec::new();
        let mut contexts: collections::BTreeMap<&'static str, (Context, i64)> =
            collections::BTreeMap::new();
        let mut pending_encodes: Vec<PendingEncode<M>> = Vec::new();
        let mut results = Vec::with_capacity(items.len());
        for (key, value) in items {
            let tag = M::collection_tag(&key.collection);
            let tag_bytes = tag.as_bytes().to_vec();
            let current = if let Some(known) = live.get(&(tag_bytes.clone(), key.id)) {
                ensure!(known.len() <= 1024, protocol::SyncError::WorkLimit);
                known.clone()
            } else {
                Vec::new()
            };
            let before = winner(&current)?;
            if skip_unchanged
                && value.is_some()
                && before.as_ref().map(|c| &c.payload) == value.as_ref()
            {
                results.push(None);
                continue;
            }
            let known: collections::BTreeSet<Dot> =
                current.iter().map(|candidate| candidate.dot).collect();
            let removed = known.clone();
            ensure!(removed.len() <= 64, protocol::SyncError::WorkLimit);
            let remaining: Vec<_> = current
                .into_iter()
                .filter(|candidate| !removed.contains(&candidate.dot))
                .collect();
            let counter = revision_counter
                .checked_add(1)
                .filter(|n| *n <= protocol::MAX_NUMBER)
                .ok_or_else(|| Error::new(protocol::SyncError::ClockExhausted))?;
            let revision = Revision {
                counter,
                actor: self.writer.author(),
            };
            revision_counter = counter;
            M::validate_revision(&key, &value, &revision)?;
            let receipt = protocol::Record {
                key: key.clone(),
                value: value.clone(),
                revision,
            };
            if value.is_none() && removed.is_empty() {
                live.insert((tag_bytes, key.id), remaining);
                results.push(Some(CommandResult {
                    record: receipt,
                    projection: ProjectionChange {
                        key,
                        before: before.clone(),
                        after: before,
                    },
                }));
                continue;
            }
            let mut added = Vec::new();
            if let Some(payload) = value {
                let allocated = self
                    .writer
                    .allocate()
                    .map_err(|_| protocol::SyncError::ClockExhausted)?;
                let candidate = Candidate {
                    model: identity.model.clone(),
                    namespace: self.namespace,
                    key: key.clone(),
                    dot: Dot {
                        writer_incarnation: allocated.writer_incarnation,
                        counter: allocated.counter,
                    },
                    revision,
                    payload,
                };
                added.push(candidate);
            }
            let mut after_candidates = remaining;
            after_candidates.extend(added.iter().cloned());
            let after = winner(&after_candidates)?;
            if after.is_none() {
                M::validate(&key, &None)?;
            }
            state_seq = state_seq
                .checked_add(1)
                .ok_or_else(|| Error::new(protocol::SyncError::ClockExhausted))?;
            head = head
                .checked_add(1)
                .ok_or_else(|| Error::new(protocol::SyncError::ClockExhausted))?;
            let state = state_seq;
            let sequence = head;
            let event = Event::Key(KeyDelta {
                key: key.clone(),
                author: revision,
                removed: removed.iter().copied().collect(),
                added: added.clone(),
            });
            if let Some(candidate) = added.first() {
                let entry = contexts
                    .entry(tag)
                    .or_insert_with(|| (Context::default(), state));
                entry.0.insert(causal::Dot::new(
                    candidate.dot.writer_incarnation,
                    candidate.dot.counter,
                )?)?;
                entry.1 = state;
            }
            for dot in &removed {
                retired.push((state, tag_bytes.clone(), *dot));
            }
            pending_encodes.push(PendingEncode {
                sequence,
                state,
                collection: key.collection.clone(),
                tag: tag_bytes.clone(),
                candidate: added.into_iter().next(),
                event,
            });
            live.insert((tag_bytes, key.id), after_candidates);
            results.push(Some(CommandResult {
                record: receipt,
                projection: ProjectionChange { key, before, after },
            }));
        }
        if head == meta.head && state_seq == meta.state_seq && revision_counter == initial_revision
        {
            return Ok(results);
        }
        // Encode every planned event, then chain anchors in the original order.
        for item in encode_pending(self.namespace, pending_encodes)? {
            let new_anchor = protocol::next_anchor::<M>(
                old_anchor,
                u64::try_from(item.sequence)?,
                &item.collection,
                item.event_digest,
            )?;
            old_anchor = new_anchor;
            if let Some(row) = item.candidate {
                candidate_rows.push(row);
            }
            let event_manifest = item.manifest.manifest_digest.to_vec();
            manifest_entries.push((item.manifest, item.fragments));
            journal_rows.push(BufferedJournalRow {
                sequence: item.sequence,
                state: item.state,
                tag: item.tag,
                event_digest: item.event_digest.to_vec(),
                event_manifest,
                anchor_after: new_anchor.to_vec(),
            });
        }
        // Flush every buffered write in one batched pass.
        for (tag, (context, state)) in &contexts {
            let mut budget = u64::MAX;
            crate::causal_observed::insert_on(
                tx,
                self.namespace,
                tag.as_bytes(),
                *state,
                context,
                &mut budget,
            )
            .await?;
        }
        let ns = self.namespace.as_bytes().to_vec();
        for chunk in candidate_rows.chunks(64) {
            let mut q = Query::insert();
            q.into_table(Alias::new("sync_candidates")).columns(
                [
                    "namespace",
                    "collection",
                    "writer",
                    "counter",
                    "object",
                    "author",
                    "revision",
                    "body",
                    "digest",
                    "retention_seq",
                    "live_from",
                ]
                .map(Alias::new),
            );
            for row in chunk {
                q.values_panic([
                    ns.clone().into(),
                    row.tag.clone().into(),
                    row.candidate
                        .dot
                        .writer_incarnation
                        .as_bytes()
                        .to_vec()
                        .into(),
                    i64::try_from(row.candidate.dot.counter)?.into(),
                    row.candidate.key.id.as_bytes().to_vec().into(),
                    row.candidate.revision.actor.as_bytes().to_vec().into(),
                    i64::try_from(row.candidate.revision.counter)?.into(),
                    crate::body_codec::encode(&row.body).into(),
                    row.digest.clone().into(),
                    row.state.into(),
                    row.state.into(),
                ]);
            }
            tx.execute(&q).await?;
        }
        // Retire removed candidate dots, grouping dots retired at the same state.
        let mut groups: collections::BTreeMap<i64, Vec<(Vec<u8>, Dot)>> =
            collections::BTreeMap::new();
        for (state, tag, dot) in retired {
            groups.entry(state).or_default().push((tag, dot));
        }
        for (state, dots) in &groups {
            let mut keys = Vec::with_capacity(dots.len());
            for (tag, dot) in dots {
                keys.push((
                    ns.clone(),
                    tag.clone(),
                    dot.writer_incarnation.as_bytes().to_vec(),
                    i64::try_from(dot.counter)?,
                ));
            }
            // Row-value IN keeps the expression tree shallow when a merge
            // retires up to max_projection_items dots at one state.
            let q = Query::update()
                .table(Alias::new("sync_candidates"))
                .value(Alias::new("live_until"), *state)
                .and_where(
                    Expr::tuple([
                        Expr::col(Alias::new("namespace")),
                        Expr::col(Alias::new("collection")),
                        Expr::col(Alias::new("writer")),
                        Expr::col(Alias::new("counter")),
                    ])
                    .in_tuples(keys),
                )
                .and_where(Expr::col(Alias::new("live_until")).is_null())
                .to_owned();
            ensure!(
                tx.execute(&q).await?.rows_affected() == dots.len() as u64,
                "observed candidate changed"
            );
        }
        crate::causal_manifests::publish_batch_locked_on(tx, self.namespace, &manifest_entries)
            .await?;
        for chunk in journal_rows.chunks(64) {
            let mut q = Query::insert();
            q.into_table(Alias::new("sync_journal")).columns(
                [
                    "namespace",
                    "generation",
                    "sequence",
                    "state_seq",
                    "collection",
                    "event_digest",
                    "event_manifest",
                    "anchor_after",
                    "origin_replica",
                    "origin_generation",
                ]
                .map(Alias::new),
            );
            for row in chunk {
                q.values_panic([
                    ns.clone().into(),
                    identity.generation.as_bytes().to_vec().into(),
                    row.sequence.into(),
                    row.state.into(),
                    row.tag.clone().into(),
                    row.event_digest.clone().into(),
                    row.event_manifest.clone().into(),
                    row.anchor_after.clone().into(),
                    Option::<Vec<u8>>::None.into(),
                    Option::<Vec<u8>>::None.into(),
                ]);
            }
            tx.execute(&q).await?;
        }
        let q = Query::update()
            .table(Alias::new("sync_meta"))
            .value(Alias::new("head"), head)
            .value(Alias::new("head_anchor"), old_anchor.to_vec())
            .value(Alias::new("state_seq"), state_seq)
            .value(
                Alias::new("revision_counter"),
                i64::try_from(revision_counter)?,
            )
            .and_where(Expr::col(Alias::new("namespace")).eq(ns))
            .to_owned();
        ensure!(
            tx.execute(&q).await?.rows_affected() == 1,
            "missing causal namespace"
        );
        Ok(results)
    }
    /// Apply one already-received keyed event inside the caller transaction,
    /// recording the immediate source store as its relay origin.
    /// The caller must combine projection and any receive checkpoint with this
    /// operation and roll back the entire transaction on failure.
    pub async fn apply_key_on(
        &self,
        tx: &DatabaseTransaction,
        delta: &protocol::KeyDelta<M>,
        origin: &protocol::StoreIdentity,
    ) -> Result<protocol::ProjectionChange<M>> {
        lock_on(tx, self.namespace).await?;
        self.apply_key_locked_on(tx, delta, origin).await
    }

    async fn apply_key_locked_on(
        &self,
        tx: &DatabaseTransaction,
        delta: &protocol::KeyDelta<M>,
        origin: &protocol::StoreIdentity,
    ) -> Result<protocol::ProjectionChange<M>> {
        let event = protocol::Event::Key(delta.clone());
        protocol::canonical_event(&event)?;
        if delta.added.is_empty() {
            M::validate(&delta.key, &None)?;
            M::validate_revision(&delta.key, &None, &delta.author)?;
        }
        ensure!(delta.removed.len() <= 64, protocol::SyncError::WorkLimit);
        let tag = M::collection_tag(&delta.key.collection);
        if !delta.removed.is_empty() {
            let ns = self.namespace.as_bytes().to_vec();
            let col = tag.as_bytes().to_vec();
            for chunk in delta.removed.chunks(150) {
                let mut keys = Vec::with_capacity(chunk.len());
                for dot in chunk {
                    keys.push((
                        dot.writer_incarnation.as_bytes().to_vec(),
                        i64::try_from(dot.counter)?,
                    ));
                }
                let rows = tx
                    .query_all(
                        &Query::select()
                            .column(Alias::new("object"))
                            .from(Alias::new("sync_candidates"))
                            .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
                            .and_where(Expr::col(Alias::new("collection")).eq(col.clone()))
                            .and_where(
                                Expr::tuple([
                                    Expr::col(Alias::new("writer")),
                                    Expr::col(Alias::new("counter")),
                                ])
                                .in_tuples(keys),
                            )
                            .to_owned(),
                    )
                    .await?;
                for row in rows {
                    ensure!(
                        row.try_get_by_index::<Vec<u8>>(0)? == delta.key.id.as_bytes(),
                        protocol::SyncError::ConflictingDot
                    );
                }
            }
        }
        let before = winner(&self.key_candidates_on(tx, &delta.key).await?)?;
        let mut observed = Context::default();
        for dot in &delta.removed {
            observed.insert(causal::Dot::new(dot.writer_incarnation, dot.counter)?)?;
        }
        let merge = protocol::MergeDelta {
            collection: delta.key.collection.clone(),
            added: delta.added.clone(),
            observed: protocol::exact_context(&observed),
        };
        let limits = protocol::ApplyLimits {
            max_projection_items: protocol::MAX_PROJECTION_ITEMS,
            max_projection_bytes: protocol::MAX_PROJECTION_BYTES,
            max_mutations: protocol::MAX_MUTATIONS,
        };
        let mut budget = u64::MAX;
        self.apply_delta_on(
            tx,
            DeltaApply {
                delta: &merge,
                event: &event,
                canonical_event: None,
                revision: delta.author.counter,
                origin,
                limits,
                budget: &mut budget,
            },
        )
        .await?;
        let after = winner(&self.key_candidates_on(tx, &delta.key).await?)?;
        if after.is_none() {
            M::validate(&delta.key, &None)?;
        }
        Ok(protocol::ProjectionChange {
            key: delta.key.clone(),
            before,
            after,
        })
    }
    /// Apply an anchored inline keyed page within the caller transaction.
    /// Initial contact requires reconciliation, and fragmented events require
    /// staging. Each event is validated before its accepted-state join.
    pub async fn apply_page_on(
        &self,
        tx: &DatabaseTransaction,
        page: &protocol::ChangePage<M>,
        limits: protocol::ApplyLimits,
    ) -> Result<protocol::ApplyResult<M>> {
        lock_on(tx, self.namespace).await?;
        self.apply_page_inner_on(tx, page, limits, true).await
    }

    pub(crate) async fn apply_page_locked_on(
        &self,
        tx: &DatabaseTransaction,
        page: &protocol::ChangePage<M>,
        limits: protocol::ApplyLimits,
    ) -> Result<protocol::ApplyResult<M>> {
        self.apply_page_inner_on(tx, page, limits, true).await
    }

    /// Commit a complete staged journal event. The event and original source
    /// commitment are checked again; only the inline transport envelope size
    /// is inapplicable after the event has been transferred in fragments.
    pub async fn apply_staged_event_on(
        &self,
        tx: &DatabaseTransaction,
        prepared: &protocol::PreparedEvent<M>,
        limits: protocol::ApplyLimits,
    ) -> Result<protocol::ApplyResult<M>> {
        lock_on(tx, self.namespace).await?;
        self.apply_staged_event_locked_on(tx, prepared, limits)
            .await
    }

    pub(crate) async fn apply_staged_event_locked_on(
        &self,
        tx: &DatabaseTransaction,
        prepared: &protocol::PreparedEvent<M>,
        limits: protocol::ApplyLimits,
    ) -> Result<protocol::ApplyResult<M>> {
        ensure!(
            prepared.event_stage.is_some(),
            "event has not been completely staged"
        );
        let protocol::StageOrigin::Journal {
            request,
            sequence,
            collection,
            event_digest,
        } = &prepared.origin
        else {
            anyhow::bail!("staged event has no journal origin");
        };
        ensure!(
            request.after.sequence.checked_add(1) == Some(*sequence),
            "invalid staged event sequence"
        );
        let anchor =
            protocol::next_anchor::<M>(request.after.anchor, *sequence, collection, *event_digest)?;
        let page = protocol::ChangePage {
            request: request.clone(),
            next: protocol::ReceiveProgress {
                sequence: *sequence,
                anchor,
            },
            done: *sequence == request.through.sequence,
            links: vec![protocol::ScanLink {
                sequence: *sequence,
                collection: collection.clone(),
                event_digest: *event_digest,
                event: Some(protocol::EventRef::Inline(prepared.event.clone())),
            }],
        };
        self.apply_page_inner_on(tx, &page, limits, false).await
    }

    async fn apply_page_inner_on(
        &self,
        tx: &DatabaseTransaction,
        page: &protocol::ChangePage<M>,
        limits: protocol::ApplyLimits,
        enforce_envelope: bool,
    ) -> Result<protocol::ApplyResult<M>> {
        use protocol::{ApplyResult, Event, EventRef, ProjectionBatch, ReceiveProgress};
        ensure!(
            limits.max_projection_items > 0
                && limits.max_projection_items <= protocol::MAX_PROJECTION_ITEMS
                && limits.max_projection_bytes > 0
                && limits.max_projection_bytes <= protocol::MAX_PROJECTION_BYTES
                && limits.max_mutations > 0
                && limits.max_mutations <= protocol::MAX_MUTATIONS,
            "invalid apply limits"
        );
        protocol::validate_scanned_links(page)?;
        if enforce_envelope {
            ensure!(
                serde_json::to_vec(page)?.len() as u64 <= page.request.limits.max_bytes,
                "page exceeds byte limit"
            );
        }
        ensure!(
            page.request.source.namespace == self.namespace,
            "namespace mismatch"
        );
        let mut estimated_mutations = 1_u64;
        for link in &page.links {
            match &link.event {
                None => {}
                Some(EventRef::Inline(Event::Key(delta))) => {
                    ensure!(delta.removed.len() <= 64, protocol::SyncError::WorkLimit);
                    estimated_mutations = estimated_mutations
                        .checked_add(
                            20 + 2 * (delta.removed.len() as u64) + 2 * (delta.added.len() as u64),
                        )
                        .ok_or_else(|| anyhow::anyhow!("mutation limit"))?;
                }
                Some(EventRef::Inline(Event::Merge(_))) => {}
                Some(EventRef::Fragmented(_)) => {
                    anyhow::bail!("fragmented event requires complete staging")
                }
            }
        }
        ensure!(
            estimated_mutations <= limits.max_mutations,
            protocol::SyncError::WorkLimit
        );
        let mut range_budget = limits.max_mutations - estimated_mutations;
        let (local, _) = self.meta_on(tx).await?;
        ensure!(
            page.request.source.replica != local.replica
                || page.request.source.generation != local.generation,
            "self synchronization"
        );
        let scope_id = protocol::scope_id(&page.request.scope)?;
        let lookup = Query::select()
            .columns(["sequence", "anchor"].map(Alias::new))
            .from(Alias::new("sync_checkpoints"))
            .and_where(Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()))
            .and_where(
                Expr::col(Alias::new("source_replica")).eq(page
                    .request
                    .source
                    .replica
                    .as_bytes()
                    .to_vec()),
            )
            .and_where(
                Expr::col(Alias::new("source_generation")).eq(page
                    .request
                    .source
                    .generation
                    .as_bytes()
                    .to_vec()),
            )
            .and_where(Expr::col(Alias::new("scope_digest")).eq(scope_id.to_vec()))
            .to_owned();
        let row = tx.query_one(&lookup).await?.ok_or_else(|| {
            anyhow::anyhow!(protocol::SyncError::NeedsReconciliation(
                protocol::HistoryStatus::Uninitialized {
                    head: page.request.through.clone()
                }
            ))
        })?;
        let seq: u64 = u64::try_from(row.try_get_by_index::<i64>(0)?)?;
        let anchor: Vec<u8> = row.try_get_by_index(1)?;
        let anchor: [u8; 32] = anchor
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid checkpoint anchor"))?;
        let progress = ReceiveProgress {
            sequence: seq,
            anchor,
        };
        if page.next == progress {
            return Ok(ApplyResult {
                progress,
                projection: ProjectionBatch {
                    changes: vec![],
                    causal_changes: 0,
                    pending: 0,
                },
            });
        }
        if page.request.after != progress || page.next.sequence <= seq {
            return Err(protocol::SyncError::RetryAt(progress).into());
        }
        let mut changes = Vec::new();
        let mut projection_bytes = 0_u64;
        let mut causal_changes = 0_u64;
        for link in &page.links {
            if let Some(EventRef::Inline(Event::Key(delta))) = &link.event {
                let before_head = self.meta_on(tx).await?.1.head;
                let change = self
                    .apply_key_locked_on(tx, delta, &page.request.source)
                    .await?;
                let after_head = self.meta_on(tx).await?.1.head;
                if after_head > before_head {
                    causal_changes += 1;
                }
                if change.before != change.after {
                    ensure!(
                        changes.len() < limits.max_projection_items as usize,
                        protocol::SyncError::WorkLimit
                    );
                    for candidate in [&change.before, &change.after].into_iter().flatten() {
                        projection_bytes = projection_bytes
                            .checked_add(protocol::canonical_candidate(candidate)?.len() as u64)
                            .ok_or_else(|| Error::new(protocol::SyncError::WorkLimit))?;
                    }
                    ensure!(
                        projection_bytes <= limits.max_projection_bytes,
                        protocol::SyncError::WorkLimit
                    );
                    changes.push(change);
                }
            }
            if let Some(EventRef::Inline(Event::Merge(range))) = &link.event {
                ensure!(range_budget > 0, protocol::SyncError::WorkLimit);
                let (_, batch) = self
                    .apply_merge_locked_on(
                        tx,
                        range,
                        &page.request.source,
                        limits,
                        &mut range_budget,
                    )
                    .await?;
                causal_changes = causal_changes
                    .checked_add(batch.causal_changes)
                    .ok_or_else(|| anyhow::anyhow!("causal change overflow"))?;
                for change in batch.changes {
                    ensure!(
                        changes.len() < limits.max_projection_items as usize,
                        protocol::SyncError::WorkLimit
                    );
                    for candidate in [&change.before, &change.after].into_iter().flatten() {
                        projection_bytes = projection_bytes
                            .checked_add(protocol::canonical_candidate(candidate)?.len() as u64)
                            .ok_or_else(|| Error::new(protocol::SyncError::WorkLimit))?;
                    }
                    ensure!(
                        projection_bytes <= limits.max_projection_bytes,
                        protocol::SyncError::WorkLimit
                    );
                    changes.push(change);
                }
            }
        }
        let mut update = Query::update();
        update
            .table(Alias::new("sync_checkpoints"))
            .value(Alias::new("sequence"), i64::try_from(page.next.sequence)?)
            .value(Alias::new("anchor"), page.next.anchor.to_vec());
        if page.done {
            update.value(Alias::new("completed_at"), Utc::now().to_rfc3339());
        }
        update
            .and_where(Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()))
            .and_where(
                Expr::col(Alias::new("source_replica")).eq(page
                    .request
                    .source
                    .replica
                    .as_bytes()
                    .to_vec()),
            )
            .and_where(
                Expr::col(Alias::new("source_generation")).eq(page
                    .request
                    .source
                    .generation
                    .as_bytes()
                    .to_vec()),
            )
            .and_where(Expr::col(Alias::new("scope_digest")).eq(scope_id.to_vec()))
            .and_where(Expr::col(Alias::new("sequence")).eq(i64::try_from(seq)?))
            .and_where(Expr::col(Alias::new("anchor")).eq(anchor.to_vec()));
        ensure!(
            tx.execute(&update).await?.rows_affected() == 1,
            "concurrent checkpoint change"
        );
        Ok(ApplyResult {
            progress: page.next.clone(),
            projection: ProjectionBatch {
                changes,
                causal_changes,
                pending: 0,
            },
        })
    }
    /// Read the current displayed winner without inspecting business tables.
    /// The candidate set is bounded and a single SELECT supplies its snapshot.
    pub async fn get_on<C: ConnectionTrait>(
        &self,
        db: &C,
        key: &protocol::ObjectKey<M>,
    ) -> Result<Option<protocol::Record<M>>> {
        ensure!(!key.id.is_nil(), "nil object UUID");
        let tag = M::collection_tag(&key.collection);
        ensure!(
            M::collection_from_tag(tag) == Some(key.collection.clone()),
            "invalid collection tag"
        );
        let q = Query::select()
            .columns(
                [
                    "object",
                    "writer",
                    "counter",
                    "author",
                    "revision",
                    "body",
                    "digest",
                    "live_from",
                    "live_until",
                ]
                .map(Alias::new),
            )
            .from(Alias::new("sync_candidates"))
            .and_where(Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("collection")).eq(tag.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("object")).eq(key.id.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("live_from")).is_not_null())
            .and_where(Expr::col(Alias::new("live_until")).is_null())
            .order_by(Alias::new("writer"), Order::Asc)
            .order_by(Alias::new("counter"), Order::Asc)
            .limit(1025)
            .to_owned();
        let rows = CandidateRow::find_by_statement(db.get_database_backend().build(&q))
            .all(db)
            .await?;
        ensure!(rows.len() <= 1024, protocol::SyncError::WorkLimit);
        let mut candidates = Vec::with_capacity(rows.len());
        let mut bytes = 0_usize;
        for row in rows {
            let body = crate::body_codec::decode(&row.body)?;
            bytes = bytes
                .checked_add(body.len())
                .ok_or_else(|| anyhow::anyhow!("candidate size overflow"))?;
            ensure!(
                body.len() <= protocol::MAX_CANDIDATE_BYTES as usize
                    && bytes <= protocol::MAX_PROJECTION_BYTES as usize,
                protocol::SyncError::WorkLimit
            );
            let candidate = protocol::decode_candidate::<M>(&body)?;
            ensure!(
                candidate.namespace == self.namespace
                    && candidate.key == *key
                    && candidate.dot.writer_incarnation.as_bytes() == row.writer.as_slice()
                    && i64::try_from(candidate.dot.counter)? == row.counter
                    && candidate.revision.actor.as_bytes() == row.author.as_slice()
                    && i64::try_from(candidate.revision.counter)? == row.revision
                    && protocol::candidate_digest(&candidate)?.as_slice() == row.digest.as_slice(),
                "stored candidate identity mismatch"
            );
            candidates.push(candidate);
        }
        Ok(winner(&candidates)?.map(|candidate| protocol::Record {
            key: key.clone(),
            value: Some(candidate.payload),
            revision: candidate.revision,
        }))
    }
    /// Bounded keyset traversal for dependency resolution and explicit import.
    /// The caller owns the transaction, keeping all key reads at one snapshot.
    pub async fn projected_records_on(
        &self,
        tx: &DatabaseTransaction,
        collection: M::Collection,
        after: Option<Uuid>,
        limits: protocol::PageLimits,
    ) -> Result<ProjectedPage<M>> {
        ensure!(
            limits.max_scanned > 0
                && limits.max_scanned <= protocol::MAX_PAGE_ITEMS
                && limits.max_bytes > 0
                && limits.max_bytes <= protocol::MAX_PAGE_BYTES
                && after.is_none_or(|id| !id.is_nil()),
            "invalid projected page limits"
        );
        let tag = M::collection_tag(&collection);
        ensure!(
            M::collection_from_tag(tag) == Some(collection.clone()),
            "invalid collection tag"
        );
        let mut q = Query::select();
        q.distinct()
            .column(Alias::new("object"))
            .from(Alias::new("sync_candidates"))
            .and_where(Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("collection")).eq(tag.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("live_from")).is_not_null())
            .and_where(Expr::col(Alias::new("live_until")).is_null());
        if let Some(id) = after {
            q.and_where(Expr::col(Alias::new("object")).gt(id.as_bytes().to_vec()));
        }
        q.order_by(Alias::new("object"), Order::Asc)
            .limit(u64::from(limits.max_scanned) + 1);
        let rows = tx.query_all(&q.to_owned()).await?;
        let has_more_objects = rows.len() > limits.max_scanned as usize;
        let mut object_ids = Vec::with_capacity(cmp::min(rows.len(), limits.max_scanned as usize));
        for row in rows.iter().take(limits.max_scanned as usize) {
            let bytes: Vec<u8> = row.try_get_by_index(0)?;
            let id = Uuid::from_slice(&bytes)?;
            ensure!(!id.is_nil(), "invalid stored key");
            object_ids.push(id);
        }
        let ns = self.namespace.as_bytes().to_vec();
        let tag_bytes = tag.as_bytes().to_vec();
        let mut records = Vec::new();
        let mut next = after;
        let mut used = 0_u64;
        for chunk in object_ids.chunks(64) {
            let object_bytes: Vec<Vec<u8>> =
                chunk.iter().map(|id| id.as_bytes().to_vec()).collect();
            let q = Query::select()
                .columns(
                    [
                        "object",
                        "writer",
                        "counter",
                        "author",
                        "revision",
                        "body",
                        "digest",
                        "live_from",
                        "live_until",
                    ]
                    .map(Alias::new),
                )
                .from(Alias::new("sync_candidates"))
                .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
                .and_where(Expr::col(Alias::new("collection")).eq(tag_bytes.clone()))
                .and_where(Expr::col(Alias::new("object")).is_in(object_bytes))
                .and_where(Expr::col(Alias::new("live_from")).is_not_null())
                .and_where(Expr::col(Alias::new("live_until")).is_null())
                .order_by(Alias::new("object"), Order::Asc)
                .order_by(Alias::new("writer"), Order::Asc)
                .order_by(Alias::new("counter"), Order::Asc)
                .to_owned();
            let candidate_rows =
                CandidateRow::find_by_statement(tx.get_database_backend().build(&q))
                    .all(tx)
                    .await?;
            let mut grouped: collections::HashMap<Uuid, Vec<CandidateRow>> =
                collections::HashMap::with_capacity(chunk.len());
            for row in candidate_rows {
                let id = Uuid::from_slice(&row.object)?;
                grouped.entry(id).or_default().push(row);
            }
            for &id in chunk {
                let key = protocol::ObjectKey {
                    collection: collection.clone(),
                    id,
                };
                let rows_for_key = grouped.remove(&id).unwrap_or_default();
                ensure!(rows_for_key.len() <= 1024, protocol::SyncError::WorkLimit);
                let mut candidates = Vec::with_capacity(rows_for_key.len());
                let mut bytes = 0_usize;
                for row in rows_for_key {
                    let body = crate::body_codec::decode(&row.body)?;
                    bytes = bytes
                        .checked_add(body.len())
                        .ok_or_else(|| anyhow::anyhow!("candidate size overflow"))?;
                    ensure!(
                        body.len() <= protocol::MAX_CANDIDATE_BYTES as usize
                            && bytes <= protocol::MAX_PROJECTION_BYTES as usize,
                        protocol::SyncError::WorkLimit
                    );
                    let candidate = protocol::decode_candidate::<M>(&body)?;
                    ensure!(
                        candidate.namespace == self.namespace
                            && candidate.key == key
                            && candidate.dot.writer_incarnation.as_bytes() == row.writer.as_slice()
                            && i64::try_from(candidate.dot.counter)? == row.counter
                            && candidate.revision.actor.as_bytes() == row.author.as_slice()
                            && i64::try_from(candidate.revision.counter)? == row.revision
                            && protocol::candidate_digest(&candidate)?.as_slice()
                                == row.digest.as_slice(),
                        "stored candidate identity mismatch"
                    );
                    candidates.push(candidate);
                }
                let record = winner(&candidates)?
                    .map(|candidate| protocol::Record {
                        key,
                        value: Some(candidate.payload),
                        revision: candidate.revision,
                    })
                    .ok_or_else(|| anyhow::anyhow!("current key has no winner"))?;
                let size = crate::causal_capabilities::serialized_json_len(&record)?
                    .checked_add(64)
                    .ok_or_else(|| anyhow::anyhow!("page size overflow"))?;
                if used.checked_add(size).is_none_or(|n| n > limits.max_bytes) {
                    ensure!(
                        !records.is_empty(),
                        "projected record exceeds page byte limit"
                    );
                    return Ok(ProjectedPage {
                        records,
                        next,
                        done: false,
                    });
                }
                used += size;
                next = Some(id);
                records.push(record);
            }
        }
        Ok(ProjectedPage {
            records,
            next,
            done: !has_more_objects,
        })
    }
    async fn anchor_at_on(
        &self,
        tx: &DatabaseTransaction,
        meta: &MetaRow,
        sequence: u64,
    ) -> Result<[u8; 32]> {
        let sequence = i64::try_from(sequence)?;
        ensure!(
            sequence >= meta.history_floor && sequence <= meta.head,
            "history position is unavailable"
        );
        if sequence == meta.history_floor {
            if sequence == meta.head {
                ensure!(
                    meta.floor_anchor == meta.head_anchor,
                    "head anchor mismatch"
                );
            }
            return meta
                .floor_anchor
                .clone()
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid floor anchor"));
        }
        let q = Query::select()
            .column(Alias::new("anchor_after"))
            .from(Alias::new("sync_journal"))
            .and_where(Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("generation")).eq(meta.generation.clone()))
            .and_where(Expr::col(Alias::new("sequence")).eq(sequence))
            .to_owned();
        let value: Vec<u8> = tx
            .query_one(&q)
            .await?
            .ok_or_else(|| anyhow::anyhow!("history sequence is missing"))?
            .try_get_by_index(0)?;
        if sequence == meta.head {
            ensure!(value == meta.head_anchor, "head anchor mismatch");
        }
        value
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid journal anchor"))
    }
    /// Read an immutable interval of the current publication history. The
    /// transaction is local to this request and is never held over transport.
    pub async fn read_page(
        &self,
        request: protocol::PageRequest<M>,
    ) -> Result<protocol::PageRead<M>> {
        Ok(self.read_page_with_origins(request).await?.read)
    }

    /// Return the journal checkpoint at a sequence for export readers, or `None` when
    /// compaction has already moved the history floor past it.
    pub async fn progress_at(&self, sequence: u64) -> Result<Option<protocol::ReceiveProgress>> {
        let tx = self.db.begin().await?;
        let (_, meta) = self.meta_on(&tx).await?;
        let progress = if i64::try_from(sequence)? < meta.history_floor {
            None
        } else {
            let anchor = self.anchor_at_on(&tx, &meta, sequence).await?;
            Some(protocol::ReceiveProgress { sequence, anchor })
        };
        tx.commit().await?;
        Ok(progress)
    }

    /// Read a peer page with local-only journal origin metadata. Origins are
    /// keyed by sequence and are never serialized into `ChangePage`.
    pub async fn read_page_with_origins(
        &self,
        request: protocol::PageRequest<M>,
    ) -> Result<LocalPageRead<M>> {
        use protocol::{ChangePage, EventRef, PageRead, ReceiveProgress, ScanLink};
        ensure!(
            request.limits.max_scanned > 0
                && request.limits.max_scanned <= protocol::MAX_PAGE_ITEMS
                && request.limits.max_bytes > 0
                && request.limits.max_bytes <= protocol::MAX_PAGE_BYTES,
            "invalid page limits"
        );
        protocol::scope_id(&request.scope)?;
        let tx = self.db.begin().await?;
        let (identity, meta) = self.meta_on(&tx).await?;
        ensure!(request.source == identity, "source identity mismatch");
        if i64::try_from(request.after.sequence)? < meta.history_floor {
            return Err(protocol::SyncError::NeedsReconciliation(
                protocol::HistoryStatus::BelowFloor {
                    floor: protocol::ReceiveProgress {
                        sequence: u64::try_from(meta.history_floor)?,
                        anchor: meta
                            .floor_anchor
                            .clone()
                            .try_into()
                            .map_err(|_| anyhow::anyhow!("invalid floor anchor"))?,
                    },
                },
            )
            .into());
        }
        ensure!(
            request.after.sequence <= request.through.sequence,
            "invalid page range"
        );
        ensure!(
            self.anchor_at_on(&tx, &meta, request.after.sequence)
                .await?
                == request.after.anchor,
            "history anchor mismatch"
        );
        ensure!(
            self.anchor_at_on(&tx, &meta, request.through.sequence)
                .await?
                == request.through.anchor,
            "history anchor mismatch"
        );
        let q = Query::select()
            .columns(
                [
                    "sequence",
                    "collection",
                    "event_digest",
                    "event_manifest",
                    "anchor_after",
                    "origin_replica",
                    "origin_generation",
                ]
                .map(Alias::new),
            )
            .from(Alias::new("sync_journal"))
            .and_where(Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("generation")).eq(meta.generation.clone()))
            .and_where(Expr::col(Alias::new("sequence")).gt(i64::try_from(request.after.sequence)?))
            .and_where(
                Expr::col(Alias::new("sequence")).lte(i64::try_from(request.through.sequence)?),
            )
            .order_by(Alias::new("sequence"), Order::Asc)
            .limit(u64::from(request.limits.max_scanned))
            .to_owned();
        let rows = tx.query_all(&q).await?;
        let mut page = ChangePage {
            request: request.clone(),
            next: request.after.clone(),
            done: request.after.sequence == request.through.sequence,
            links: vec![],
        };
        let digit_count = |n: u64| n.to_string().len();
        let initial_size = protocol::json_byte_len(&page)? as usize;
        let base = initial_size - digit_count(page.next.sequence) - if page.done { 4 } else { 5 };
        ensure!(
            initial_size as u64 <= request.limits.max_bytes,
            protocol::SyncError::WorkLimit
        );
        let mut link_bytes = 0_usize;
        let mut previous = request.after.anchor;
        let mut origins = Vec::new();
        for row in rows {
            let sequence = u64::try_from(row.try_get_by_index::<i64>(0)?)?;
            ensure!(sequence == page.next.sequence + 1, "journal gap");
            let tag: Vec<u8> = row.try_get_by_index(1)?;
            let tag = str::from_utf8(&tag)?;
            let collection = M::collection_from_tag(tag)
                .ok_or_else(|| anyhow::anyhow!("unknown journal collection"))?;
            ensure!(
                M::collection_tag(&collection) == tag,
                "invalid journal collection"
            );
            let digest: Vec<u8> = row.try_get_by_index(2)?;
            let digest: [u8; 32] = digest
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid event digest"))?;
            let manifest_digest: Vec<u8> = row.try_get_by_index(3)?;
            let manifest_digest: [u8; 32] = manifest_digest
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid event manifest"))?;
            let stored_anchor: Vec<u8> = row.try_get_by_index(4)?;
            let anchor: [u8; 32] = stored_anchor
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid journal anchor"))?;
            let origin_replica: Option<Vec<u8>> = row.try_get_by_index(5)?;
            let origin_generation: Option<Vec<u8>> = row.try_get_by_index(6)?;
            ensure!(
                origin_replica.is_some() == origin_generation.is_some(),
                "partial journal origin"
            );
            let origin = match (origin_replica, origin_generation) {
                (Some(replica), Some(generation)) => Some(JournalOrigin {
                    replica: Uuid::from_slice(&replica)?,
                    generation: Uuid::from_slice(&generation)?,
                }),
                (None, None) => None,
                _ => anyhow::bail!("partial journal origin"),
            };
            ensure!(
                protocol::next_anchor::<M>(previous, sequence, &collection, digest)? == anchor,
                "journal continuity mismatch"
            );
            let scoped = request.scope.collections.contains(&collection);
            let mut needed = None;
            let event = if scoped {
                let manifest =
                    crate::causal_manifests::reference_on(&tx, self.namespace, manifest_digest)
                        .await?;
                ensure!(
                    matches!(
                        manifest.kind,
                        protocol::ManifestKind::KeyEvent | protocol::ManifestKind::MergeEvent
                    ),
                    "invalid event manifest kind"
                );
                if manifest.encoded_bytes > request.limits.max_bytes {
                    needed = Some(manifest);
                    None
                } else {
                    let (_, body) = crate::causal_manifests::read_on(
                        &tx,
                        self.namespace,
                        manifest_digest,
                        request.limits.max_bytes,
                        protocol::MAX_FRAGMENTS,
                    )
                    .await?;
                    let event = protocol::decode_event::<M>(&body)?;
                    ensure!(
                        protocol::event_bytes_digest(&body)? == digest,
                        "event digest mismatch"
                    );
                    Some(EventRef::Inline(event))
                }
            } else {
                None
            };
            let link = ScanLink {
                sequence,
                collection: collection.clone(),
                event_digest: digest,
                event,
            };
            let new_link_size = protocol::json_byte_len(&link)? as usize;
            let done = sequence == request.through.sequence;
            let size = base
                + digit_count(sequence)
                + if done { 4 } else { 5 }
                + link_bytes
                + new_link_size
                + page.links.len();
            if needed.is_some() || size as u64 > request.limits.max_bytes {
                if page.links.is_empty() {
                    let manifest = match needed {
                        Some(value) => value,
                        None => {
                            crate::causal_manifests::reference_on(
                                &tx,
                                self.namespace,
                                manifest_digest,
                            )
                            .await?
                        }
                    };
                    ensure!(scoped, protocol::SyncError::WorkLimit);
                    tx.commit().await?;
                    return Ok(LocalPageRead {
                        read: PageRead::FragmentNeeded {
                            request,
                            sequence,
                            collection,
                            event_digest: digest,
                            manifest,
                        },
                        origins: vec![JournalOriginEntry { sequence, origin }],
                    });
                }
                break;
            }
            link_bytes += new_link_size;
            page.links.push(link);
            origins.push(JournalOriginEntry { sequence, origin });
            page.next = ReceiveProgress { sequence, anchor };
            page.done = done;
            previous = anchor;
        }
        ensure!(
            page.done || !page.links.is_empty(),
            "journal did not advance"
        );
        protocol::validate_scanned_links(&page)?;
        ensure!(
            protocol::json_byte_len(&page)? <= request.limits.max_bytes,
            "page exceeds limit"
        );
        tx.commit().await?;
        Ok(LocalPageRead {
            read: PageRead::Page(page),
            origins,
        })
    }
    pub async fn identity_on<C: ConnectionTrait>(&self, tx: &C) -> Result<StoreIdentity> {
        Ok(self.meta_on(tx).await?.0)
    }
}

impl<M: SyncModel> CausalReplica<M> {
    pub(crate) async fn key_candidates_on(
        &self,
        tx: &DatabaseTransaction,
        key: &protocol::ObjectKey<M>,
    ) -> Result<Vec<protocol::Candidate<M>>> {
        self.key_candidates_at_on(tx, key, self.meta_on(tx).await?.1.state_seq)
            .await
    }
    async fn key_candidates_at_on(
        &self,
        tx: &DatabaseTransaction,
        key: &protocol::ObjectKey<M>,
        state: i64,
    ) -> Result<Vec<protocol::Candidate<M>>> {
        let page = crate::causal_candidates::page_on(
            tx,
            crate::causal_candidates::CandidatePageRequest {
                namespace: self.namespace,
                collection: M::collection_tag(&key.collection).as_bytes(),
                state_seq: state,
                lower: Some(key.id),
                upper: key.id.as_u128().checked_add(1).map(Uuid::from_u128),
                after: None,
                max_items: 1024,
                max_bytes: 4 * 1024 * 1024,
            },
        )
        .await?;
        ensure!(page.done, protocol::SyncError::WorkLimit);
        page.rows
            .into_iter()
            .map(|row| {
                let c = protocol::decode_candidate::<M>(&row.body)?;
                ensure!(
                    c.namespace == self.namespace
                        && c.key == *key
                        && c.dot.writer_incarnation.as_bytes() == row.writer.as_slice()
                        && i64::try_from(c.dot.counter)? == row.counter
                        && c.revision.actor.as_bytes() == row.author.as_slice()
                        && i64::try_from(c.revision.counter)? == row.revision
                        && protocol::candidate_digest(&c)?.as_slice() == row.digest,
                    "stored candidate identity mismatch"
                );
                Ok(c)
            })
            .collect()
    }

    /// Apply a complete collection-wide delta and relay its original event,
    /// recording the immediate source store as its relay origin.
    /// The caller owns projection, commit, and rollback on any failure.
    pub async fn apply_merge_on(
        &self,
        tx: &DatabaseTransaction,
        delta: &protocol::MergeDelta<M>,
        origin: &protocol::StoreIdentity,
        limits: protocol::ApplyLimits,
        budget: &mut u64,
    ) -> Result<(bool, protocol::ProjectionBatch<M>)> {
        lock_on(tx, self.namespace).await?;
        self.apply_merge_locked_on(tx, delta, origin, limits, budget)
            .await
    }

    pub(crate) async fn apply_merge_locked_on(
        &self,
        tx: &DatabaseTransaction,
        delta: &protocol::MergeDelta<M>,
        origin: &protocol::StoreIdentity,
        limits: protocol::ApplyLimits,
        budget: &mut u64,
    ) -> Result<(bool, protocol::ProjectionBatch<M>)> {
        ensure!(
            limits.max_projection_items > 0
                && limits.max_projection_items <= protocol::MAX_PROJECTION_ITEMS
                && limits.max_projection_bytes > 0
                && limits.max_projection_bytes <= protocol::MAX_PROJECTION_BYTES
                && limits.max_mutations > 0
                && limits.max_mutations <= protocol::MAX_MUTATIONS,
            protocol::SyncError::Invalid("invalid merge apply limits".into())
        );
        *budget = cmp::min(*budget, limits.max_mutations)
            .checked_sub(1)
            .ok_or(protocol::SyncError::WorkLimit)?;
        let event = protocol::Event::Merge(Box::new(delta.clone()));
        let canonical_event = protocol::canonical_event(&event)?;
        let revision = delta
            .added
            .iter()
            .map(|c| c.revision.counter)
            .max()
            .unwrap_or(0);
        self.apply_delta_on(
            tx,
            DeltaApply {
                delta,
                event: &event,
                canonical_event: Some(canonical_event),
                revision,
                origin,
                limits,
                budget,
            },
        )
        .await
    }

    async fn apply_delta_on(
        &self,
        tx: &DatabaseTransaction,
        apply: DeltaApply<'_, M>,
    ) -> Result<(bool, protocol::ProjectionBatch<M>)> {
        let DeltaApply {
            delta,
            event,
            canonical_event,
            revision,
            origin,
            limits,
            budget,
        } = apply;
        use std::collections::{BTreeMap, BTreeSet};
        let (identity, meta) = self.meta_on(tx).await?;
        let tag = M::collection_tag(&delta.collection).as_bytes();
        let observed = protocol::causal_context(&delta.observed)?;
        let mut context = observed.clone();
        let mut close = BTreeSet::new();
        let mut keys = BTreeSet::new();
        let observed_intervals: Vec<(Uuid, u64, u64)> = observed.intervals().collect();
        for chunk in observed_intervals.chunks(64) {
            let mut any_interval = Condition::any();
            for &(writer, a, b) in chunk {
                any_interval = any_interval.add(
                    Condition::all()
                        .add(Expr::col(Alias::new("writer")).eq(writer.as_bytes().to_vec()))
                        .add(
                            Expr::col(Alias::new("counter"))
                                .between(i64::try_from(a)?, i64::try_from(b)?),
                        ),
                );
            }
            let q = Query::select()
                .columns(["object", "writer", "counter"].map(Alias::new))
                .from(Alias::new("sync_candidates"))
                .and_where(
                    Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()),
                )
                .and_where(Expr::col(Alias::new("collection")).eq(tag.to_vec()))
                .cond_where(any_interval)
                .and_where(Expr::col(Alias::new("live_from")).is_not_null())
                .and_where(Expr::col(Alias::new("live_until")).is_null())
                .limit(cmp::min(*budget, protocol::MAX_MUTATIONS).saturating_add(1))
                .to_owned();
            for row in tx.query_all(&q).await? {
                keys.insert(Uuid::from_slice(&row.try_get_by_index::<Vec<u8>>(0)?)?);
                close.insert((
                    row.try_get_by_index::<Vec<u8>>(1)?,
                    row.try_get_by_index::<i64>(2)?,
                ));
                ensure!(
                    close.len() as u64 <= *budget,
                    protocol::SyncError::WorkLimit
                );
            }
        }
        // Validate and encode incoming candidates once, then batch-check storage & observed context.
        let mut prepared = Vec::with_capacity(delta.added.len());
        let mut by_writer: BTreeMap<Uuid, Vec<i64>> = BTreeMap::new();
        for candidate in &delta.added {
            ensure!(
                candidate.namespace == self.namespace,
                protocol::SyncError::Invalid("candidate namespace mismatch".into())
            );
            let encoded = protocol::canonical_candidate(candidate)?;
            let digest = protocol::candidate_bytes_digest(&encoded)?;
            keys.insert(candidate.key.id);
            let dot = causal::Dot::new(candidate.dot.writer_incarnation, candidate.dot.counter)?;
            context.insert(dot)?;
            let counter_i64 = i64::try_from(dot.counter)?;
            by_writer.entry(dot.writer).or_default().push(counter_i64);
            prepared.push((candidate, dot, counter_i64, encoded, digest));
        }
        type ExistingCandidateMap = BTreeMap<(Vec<u8>, i64), (Vec<u8>, Vec<u8>)>;
        let mut existing_candidates: ExistingCandidateMap = BTreeMap::new();
        for (writer, counters) in by_writer {
            let writer_bytes = writer.as_bytes().to_vec();
            for chunk in counters.chunks(256) {
                let q = Query::select()
                    .columns(["counter", "object", "body"].map(Alias::new))
                    .from(Alias::new("sync_candidates"))
                    .and_where(
                        Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()),
                    )
                    .and_where(Expr::col(Alias::new("collection")).eq(tag.to_vec()))
                    .and_where(Expr::col(Alias::new("writer")).eq(writer_bytes.clone()))
                    .and_where(Expr::col(Alias::new("counter")).is_in(chunk.iter().copied()))
                    .to_owned();
                for row in tx.query_all(&q).await? {
                    let counter: i64 = row.try_get_by_index(0)?;
                    let object: Vec<u8> = row.try_get_by_index(1)?;
                    let body = crate::body_codec::decode(&row.try_get_by_index::<Vec<u8>>(2)?)?;
                    existing_candidates.insert((writer_bytes.clone(), counter), (object, body));
                }
            }
        }
        let mut check_observed = Vec::new();
        let mut missing_indices = Vec::new();
        for (idx, (candidate, dot, counter_i64, encoded, _)) in prepared.iter().enumerate() {
            if let Some((object, body)) =
                existing_candidates.get(&(dot.writer.as_bytes().to_vec(), *counter_i64))
            {
                ensure!(
                    object.as_slice() == candidate.key.id.as_bytes() && body == encoded,
                    protocol::SyncError::ConflictingDot
                );
            } else {
                check_observed.push(*dot);
                missing_indices.push(idx);
            }
        }
        let already_observed =
            crate::causal_observed::contains_batch_on(tx, self.namespace, tag, &check_observed)
                .await?;
        let mut open = Vec::new();
        let mut open_len_by_dot: BTreeMap<protocol::Dot, u64> = BTreeMap::new();
        for idx in missing_indices {
            let (candidate, dot, counter_i64, encoded, digest) = &prepared[idx];
            if !already_observed.contains(dot) {
                open_len_by_dot.insert(candidate.dot, encoded.len() as u64);
                open.push((*candidate, *counter_i64, encoded.as_slice(), *digest));
            }
        }
        // Measure per-key live candidate counts and bytes before loading any bodies
        // so memory stays bounded (<= 4 MiB per body batch) and pre-existing limits hold.
        const MAX_KEY_LIVE_ITEMS: usize = 1024;
        const MAX_KEY_LIVE_BYTES: usize = 4 * 1024 * 1024;
        let key_list: Vec<Uuid> = keys.iter().copied().collect();
        let mut existing_key_bytes: BTreeMap<Uuid, usize> = BTreeMap::new();
        for chunk in key_list.chunks(256) {
            let object_bytes: Vec<Vec<u8>> =
                chunk.iter().map(|id| id.as_bytes().to_vec()).collect();
            let q = Query::select()
                .column(Alias::new("object"))
                .expr(Func::count(Expr::val(1)))
                .expr(Func::sum(
                    crate::body_codec::uncompressed_len_expr().add(96),
                ))
                .from(Alias::new("sync_candidates"))
                .and_where(
                    Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()),
                )
                .and_where(Expr::col(Alias::new("collection")).eq(tag.to_vec()))
                .and_where(Expr::col(Alias::new("live_from")).is_not_null())
                .and_where(Expr::col(Alias::new("live_from")).lte(meta.state_seq))
                .cond_where(
                    Condition::any()
                        .add(Expr::col(Alias::new("live_until")).is_null())
                        .add(Expr::col(Alias::new("live_until")).gt(meta.state_seq)),
                )
                .and_where(Expr::col(Alias::new("object")).is_in(object_bytes))
                .group_by_col(Alias::new("object"))
                .to_owned();
            for row in tx.query_all(&q).await? {
                let object_raw: Vec<u8> = row.try_get_by_index(0)?;
                let count = usize::try_from(row.try_get_by_index::<i64>(1)?)
                    .map_err(|_| protocol::SyncError::WorkLimit)?;
                let total_bytes = usize::try_from(row.try_get_by_index::<i64>(2)?)
                    .map_err(|_| protocol::SyncError::WorkLimit)?;
                ensure!(
                    count <= MAX_KEY_LIVE_ITEMS && total_bytes <= MAX_KEY_LIVE_BYTES,
                    protocol::SyncError::WorkLimit
                );
                let object = Uuid::from_slice(&object_raw)?;
                existing_key_bytes.insert(object, total_bytes);
            }
        }
        // Group newly opened candidates by key so we can compute transitions and
        // enforce post-merge per-key candidate/byte limits while releasing each batch.
        let mut opened_by_key: BTreeMap<Uuid, Vec<(protocol::Candidate<M>, usize)>> =
            BTreeMap::new();
        for &(c, _, encoded, _) in &open {
            opened_by_key
                .entry(c.key.id)
                .or_default()
                .push((c.clone(), encoded.len()));
        }
        struct KeyTransition<M: SyncModel> {
            before: Option<(protocol::Candidate<M>, u64)>,
            after: Option<(protocol::Candidate<M>, u64)>,
        }
        let mut transitions: BTreeMap<Uuid, KeyTransition<M>> = BTreeMap::new();
        // Process pre-existing keys in byte-bounded batches (<= 4 MiB of candidate bodies).
        let mut byte_batches: Vec<Vec<Uuid>> = Vec::new();
        let mut current_batch: Vec<Uuid> = Vec::new();
        let mut current_batch_bytes = 0usize;
        for (&id, &key_bytes) in &existing_key_bytes {
            if !current_batch.is_empty()
                && (current_batch.len() >= 256
                    || current_batch_bytes.saturating_add(key_bytes) > MAX_KEY_LIVE_BYTES)
            {
                byte_batches.push(mem::take(&mut current_batch));
                current_batch_bytes = 0;
            }
            current_batch.push(id);
            current_batch_bytes = current_batch_bytes.saturating_add(key_bytes);
        }
        if !current_batch.is_empty() {
            byte_batches.push(current_batch);
        }
        for batch_keys in byte_batches {
            let object_bytes: Vec<Vec<u8>> =
                batch_keys.iter().map(|id| id.as_bytes().to_vec()).collect();
            let q = Query::select()
                .columns(
                    [
                        "object", "writer", "counter", "author", "revision", "body", "digest",
                    ]
                    .map(Alias::new),
                )
                .from(Alias::new("sync_candidates"))
                .and_where(
                    Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()),
                )
                .and_where(Expr::col(Alias::new("collection")).eq(tag.to_vec()))
                .and_where(Expr::col(Alias::new("live_from")).is_not_null())
                .and_where(Expr::col(Alias::new("live_from")).lte(meta.state_seq))
                .cond_where(
                    Condition::any()
                        .add(Expr::col(Alias::new("live_until")).is_null())
                        .add(Expr::col(Alias::new("live_until")).gt(meta.state_seq)),
                )
                .and_where(Expr::col(Alias::new("object")).is_in(object_bytes))
                .order_by(Alias::new("object"), Order::Asc)
                .order_by(Alias::new("writer"), Order::Asc)
                .order_by(Alias::new("counter"), Order::Asc)
                .to_owned();
            let mut live_by_key: BTreeMap<Uuid, Vec<(protocol::Candidate<M>, usize)>> =
                BTreeMap::new();
            for row in tx.query_all(&q).await? {
                let object_raw: Vec<u8> = row.try_get_by_index(0)?;
                let writer_raw: Vec<u8> = row.try_get_by_index(1)?;
                let counter_raw: i64 = row.try_get_by_index(2)?;
                let author_raw: Vec<u8> = row.try_get_by_index(3)?;
                let revision_raw: i64 = row.try_get_by_index(4)?;
                let body = crate::body_codec::decode(&row.try_get_by_index::<Vec<u8>>(5)?)?;
                let digest_raw: Vec<u8> = row.try_get_by_index(6)?;
                let object = Uuid::from_slice(&object_raw)?;
                let body_len = body.len();
                let c = protocol::decode_candidate::<M>(&body)?;
                ensure!(
                    c.namespace == self.namespace
                        && c.key.collection == delta.collection
                        && c.key.id == object
                        && c.dot.writer_incarnation.as_bytes() == writer_raw.as_slice()
                        && i64::try_from(c.dot.counter)? == counter_raw
                        && c.revision.actor.as_bytes() == author_raw.as_slice()
                        && i64::try_from(c.revision.counter)? == revision_raw
                        && protocol::candidate_bytes_digest(&body)?.as_slice()
                            == digest_raw.as_slice(),
                    "stored candidate identity mismatch"
                );
                let bucket = live_by_key.entry(object).or_default();
                ensure!(
                    bucket.len() < MAX_KEY_LIVE_ITEMS,
                    protocol::SyncError::WorkLimit
                );
                bucket.push((c, body_len));
            }
            for id in batch_keys {
                let mut current = live_by_key.remove(&id).unwrap_or_default();
                let before_candidates: Vec<_> = current.iter().map(|(c, _)| c.clone()).collect();
                let before_winner = winner(&before_candidates)?.map(|w| {
                    let len = current
                        .iter()
                        .find(|(c, _)| c.dot == w.dot)
                        .map_or(0, |(_, l)| *l as u64);
                    (w, len)
                });
                if !close.is_empty() {
                    current.retain(|(c, _)| {
                        i64::try_from(c.dot.counter).is_ok_and(|counter| {
                            !close
                                .contains(&(c.dot.writer_incarnation.as_bytes().to_vec(), counter))
                        })
                    });
                }
                if let Some(added_for_key) = opened_by_key.remove(&id) {
                    current.extend(added_for_key);
                }
                ensure!(
                    current.len() <= MAX_KEY_LIVE_ITEMS,
                    protocol::SyncError::WorkLimit
                );
                let after_total_bytes = current
                    .iter()
                    .try_fold(0usize, |acc, (_, len)| {
                        len.checked_add(96)
                            .and_then(|row_bytes| acc.checked_add(row_bytes))
                    })
                    .ok_or(protocol::SyncError::WorkLimit)?;
                ensure!(
                    after_total_bytes <= MAX_KEY_LIVE_BYTES,
                    protocol::SyncError::WorkLimit
                );
                let after_candidates: Vec<_> = current.iter().map(|(c, _)| c.clone()).collect();
                let after_winner = winner(&after_candidates)?.map(|w| {
                    let len = current
                        .iter()
                        .find(|(c, _)| c.dot == w.dot)
                        .map_or(0, |(_, l)| *l as u64);
                    (w, len)
                });
                if before_winner != after_winner {
                    transitions.insert(
                        id,
                        KeyTransition {
                            before: before_winner,
                            after: after_winner,
                        },
                    );
                }
            }
        }
        // Handle keys with no pre-existing live candidates directly from `opened_by_key`.
        for id in &keys {
            if existing_key_bytes.contains_key(id) {
                continue;
            }
            let current = opened_by_key.remove(id).unwrap_or_default();
            ensure!(
                current.len() <= MAX_KEY_LIVE_ITEMS,
                protocol::SyncError::WorkLimit
            );
            let after_total_bytes = current
                .iter()
                .try_fold(0usize, |acc, (_, len)| {
                    len.checked_add(96)
                        .and_then(|row_bytes| acc.checked_add(row_bytes))
                })
                .ok_or(protocol::SyncError::WorkLimit)?;
            ensure!(
                after_total_bytes <= MAX_KEY_LIVE_BYTES,
                protocol::SyncError::WorkLimit
            );
            let after_candidates: Vec<_> = current.iter().map(|(c, _)| c.clone()).collect();
            let after_winner = winner(&after_candidates)?.map(|w| {
                let len = current
                    .iter()
                    .find(|(c, _)| c.dot == w.dot)
                    .map_or(0, |(_, l)| *l as u64);
                (w, len)
            });
            transitions.insert(
                *id,
                KeyTransition {
                    before: None,
                    after: after_winner,
                },
            );
        }
        let state = meta
            .state_seq
            .checked_add(1)
            .ok_or(protocol::SyncError::ClockExhausted)?;
        let context_changed =
            crate::causal_observed::insert_on(tx, self.namespace, tag, state, &context, budget)
                .await?;
        let changed = context_changed || !close.is_empty() || !open.is_empty();
        *budget = budget
            .checked_sub(close.len() as u64)
            .ok_or(protocol::SyncError::WorkLimit)?;
        if !close.is_empty() {
            let close_dots: Vec<_> = close.iter().collect();
            let ns = self.namespace.as_bytes().to_vec();
            for chunk in close_dots.chunks(64) {
                let keys = chunk
                    .iter()
                    .map(|(writer, counter)| (ns.clone(), tag.to_vec(), writer.clone(), *counter))
                    .collect::<Vec<_>>();
                let q = Query::update()
                    .table(Alias::new("sync_candidates"))
                    .value(Alias::new("live_until"), state)
                    .and_where(
                        Expr::tuple([
                            Expr::col(Alias::new("namespace")),
                            Expr::col(Alias::new("collection")),
                            Expr::col(Alias::new("writer")),
                            Expr::col(Alias::new("counter")),
                        ])
                        .in_tuples(keys),
                    )
                    .to_owned();
                tx.execute(&q).await?;
            }
        }
        *budget = budget
            .checked_sub(open.len() as u64)
            .ok_or(protocol::SyncError::WorkLimit)?;
        for chunk in open.chunks(64) {
            let mut insert = Query::insert();
            insert.into_table(Alias::new("sync_candidates")).columns(
                [
                    "namespace",
                    "collection",
                    "writer",
                    "counter",
                    "object",
                    "author",
                    "revision",
                    "body",
                    "digest",
                    "retention_seq",
                    "live_from",
                ]
                .map(Alias::new),
            );
            for &(c, counter_i64, encoded, digest) in chunk {
                insert.values_panic([
                    self.namespace.as_bytes().to_vec().into(),
                    tag.to_vec().into(),
                    c.dot.writer_incarnation.as_bytes().to_vec().into(),
                    counter_i64.into(),
                    c.key.id.as_bytes().to_vec().into(),
                    c.revision.actor.as_bytes().to_vec().into(),
                    i64::try_from(c.revision.counter)?.into(),
                    crate::body_codec::encode(encoded).into(),
                    digest.to_vec().into(),
                    state.into(),
                    state.into(),
                ]);
            }
            tx.execute(&insert).await?;
        }
        let mut batch = protocol::ProjectionBatch {
            changes: vec![],
            causal_changes: u64::from(changed),
            pending: 0,
        };
        let mut projection_bytes = 0u64;
        for id in keys {
            let key = protocol::ObjectKey {
                collection: delta.collection.clone(),
                id,
            };
            let Some(transition) = transitions.remove(&id) else {
                continue;
            };
            let (previous, previous_len) = match transition.before {
                Some((c, len)) => (Some(c), len),
                None => (None, 0),
            };
            let (after, after_len) = match transition.after {
                Some((c, len)) => (Some(c), len),
                None => (None, 0),
            };
            if after.is_none() {
                M::validate(&key, &None)?;
            }
            if previous != after {
                if previous.is_some() {
                    projection_bytes = projection_bytes
                        .checked_add(previous_len)
                        .ok_or(protocol::SyncError::WorkLimit)?;
                }
                if after.is_some() {
                    let len = match after.as_ref().and_then(|c| open_len_by_dot.get(&c.dot)) {
                        Some(&len) => len,
                        None => after_len,
                    };
                    projection_bytes = projection_bytes
                        .checked_add(len)
                        .ok_or(protocol::SyncError::WorkLimit)?;
                }
                batch.changes.push(protocol::ProjectionChange {
                    key,
                    before: previous,
                    after,
                });
            }
        }
        ensure!(
            batch.changes.len() as u64 <= u64::from(limits.max_projection_items)
                && projection_bytes <= limits.max_projection_bytes,
            protocol::SyncError::WorkLimit
        );
        let observed_revision = cmp::max(meta.revision_counter, i64::try_from(revision)?);
        if changed {
            let body = match canonical_event {
                Some(bytes) => bytes,
                None => protocol::canonical_event(event)?,
            };
            let kind = match event {
                protocol::Event::Key(_) => protocol::ManifestKind::KeyEvent,
                protocol::Event::Merge(_) => protocol::ManifestKind::MergeEvent,
            };
            let (manifest, fragments) =
                crate::causal_manifests::fragment_body(kind, &body, 1, 1024 * 1024)?;
            *budget = budget
                .checked_sub(fragments.len() as u64 + 4)
                .ok_or(protocol::SyncError::WorkLimit)?;
            crate::causal_manifests::publish_on(
                tx,
                self.namespace,
                &manifest,
                &fragments,
                protocol::MAX_LOGICAL_BYTES,
                |body| {
                    protocol::decode_event::<M>(body)?;
                    Ok(vec![])
                },
            )
            .await?;
            let sequence = meta
                .head
                .checked_add(1)
                .ok_or(protocol::SyncError::ClockExhausted)?;
            let digest = protocol::event_bytes_digest(&body)?;
            let old_anchor = meta
                .head_anchor
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid journal anchor"))?;
            let anchor =
                protocol::next_anchor::<M>(old_anchor, sequence as u64, &delta.collection, digest)?;
            tx.execute(
                &Query::insert()
                    .into_table(Alias::new("sync_journal"))
                    .columns(
                        [
                            "namespace",
                            "generation",
                            "sequence",
                            "state_seq",
                            "collection",
                            "event_digest",
                            "event_manifest",
                            "anchor_after",
                            "origin_replica",
                            "origin_generation",
                        ]
                        .map(Alias::new),
                    )
                    .values_panic([
                        self.namespace.as_bytes().to_vec().into(),
                        identity.generation.as_bytes().to_vec().into(),
                        sequence.into(),
                        state.into(),
                        tag.to_vec().into(),
                        digest.to_vec().into(),
                        manifest.manifest_digest.to_vec().into(),
                        anchor.to_vec().into(),
                        origin.replica.as_bytes().to_vec().into(),
                        origin.generation.as_bytes().to_vec().into(),
                    ])
                    .to_owned(),
            )
            .await?;
            tx.execute(
                &Query::update()
                    .table(Alias::new("sync_meta"))
                    .value(Alias::new("head"), sequence)
                    .value(Alias::new("head_anchor"), anchor.to_vec())
                    .value(Alias::new("state_seq"), state)
                    .value(Alias::new("revision_counter"), observed_revision)
                    .and_where(
                        Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()),
                    )
                    .to_owned(),
            )
            .await?;
        } else if observed_revision > meta.revision_counter {
            *budget = budget
                .checked_sub(1)
                .ok_or(protocol::SyncError::WorkLimit)?;
            tx.execute(
                &Query::update()
                    .table(Alias::new("sync_meta"))
                    .value(Alias::new("revision_counter"), observed_revision)
                    .and_where(
                        Expr::col(Alias::new("namespace")).eq(self.namespace.as_bytes().to_vec()),
                    )
                    .to_owned(),
            )
            .await?;
        }
        Ok((changed, batch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::causal_schema;
    use sea_orm::Database;
    use serde::{Deserialize, Serialize};
    use sync::protocol::ObjectKey;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Model;
    #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum Collection {
        Notes,
        Other,
        Third,
    }
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Note {
        text: String,
    }
    impl SyncModel for Model {
        type Collection = Collection;
        type Payload = Note;
        fn model_id() -> &'static str {
            "notes"
        }
        fn schema_id() -> &'static str {
            "1"
        }
        fn collections() -> Vec<Collection> {
            vec![Collection::Notes, Collection::Other, Collection::Third]
        }
        fn collection_tag(collection: &Collection) -> &'static str {
            match collection {
                Collection::Notes => "notes",
                Collection::Other => "other",
                Collection::Third => "third",
            }
        }
        fn collection_from_tag(tag: &str) -> Option<Collection> {
            match tag {
                "notes" => Some(Collection::Notes),
                "other" => Some(Collection::Other),
                "third" => Some(Collection::Third),
                _ => None,
            }
        }
        fn validate(_: &ObjectKey<Self>, _: &Option<Note>) -> protocol::Result<()> {
            Ok(())
        }
    }

    /// Create an empty store, then pin the given replica, generation, and writer
    /// incarnation so two stores built this way are directly comparable.
    async fn store_with_identity(
        db: DatabaseConnection,
        namespace: Uuid,
        author: Uuid,
        replica_id: Uuid,
        generation: Uuid,
        writer_id: Uuid,
    ) -> Result<CausalReplica<Model>> {
        let mut store = CausalReplica::<Model>::create_empty(db.clone(), namespace, author).await?;
        let identity = StoreIdentity {
            namespace,
            model: ModelId {
                model: Model::model_id().to_string(),
                schema: Model::schema_id().to_string(),
            },
            replica: replica_id,
            generation,
        };
        let anchor = protocol::initial_anchor(&identity)?;
        let tx = begin_write(&db).await?;
        let q = Query::update()
            .table(Alias::new("sync_meta"))
            .value(Alias::new("replica"), replica_id.as_bytes().to_vec())
            .value(Alias::new("generation"), generation.as_bytes().to_vec())
            .value(Alias::new("head_anchor"), anchor.to_vec())
            .value(Alias::new("floor_anchor"), anchor.to_vec())
            .value(
                Alias::new("writer_incarnation"),
                writer_id.as_bytes().to_vec(),
            )
            .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
            .to_owned();
        ensure!(
            tx.execute(&q).await?.rows_affected() == 1,
            "missing causal namespace"
        );
        tx.commit().await?;
        store.writer = Arc::new(
            WriterIncarnation::with_reservation(
                author,
                writer_id,
                0,
                WRITER_RESERVATION_SIZE as u64,
            )
            .map_err(Error::msg)?,
        );
        Ok(store)
    }

    enum Col {
        Int,
        Blob,
        NullInt,
        NullBlob,
    }

    /// Dump one namespace's table rows as comparable strings in a fixed order.
    async fn dump<C: ConnectionTrait>(
        db: &C,
        namespace: Uuid,
        table: &str,
        columns: &[(&str, Col)],
        order: &[&str],
        current_only: bool,
    ) -> Result<Vec<Vec<String>>> {
        let mut q = Query::select();
        for (name, _) in columns {
            q.column(Alias::new(*name));
        }
        q.from(Alias::new(table))
            .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()));
        if current_only {
            q.and_where(Expr::col(Alias::new("removed_seq")).is_null());
        }
        for name in order {
            q.order_by(Alias::new(*name), Order::Asc);
        }
        let rows = db.query_all(&q).await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let mut record = Vec::with_capacity(columns.len());
            for (index, (_, kind)) in columns.iter().enumerate() {
                let value = match kind {
                    Col::Int => row.try_get_by_index::<i64>(index)?.to_string(),
                    Col::Blob => format!("{:?}", row.try_get_by_index::<Vec<u8>>(index)?),
                    Col::NullInt => row
                        .try_get_by_index::<Option<i64>>(index)?
                        .map_or_else(|| "null".to_string(), |v| v.to_string()),
                    Col::NullBlob => row
                        .try_get_by_index::<Option<Vec<u8>>>(index)?
                        .map_or_else(|| "null".to_string(), |v| format!("{v:?}")),
                };
                record.push(value);
            }
            out.push(record);
        }
        Ok(out)
    }

    /// Author `items` both sequentially and as one batch, then require identical
    /// receipts, projections, and stored rows.
    async fn assert_batch_matches_sequential(
        items: Vec<(ObjectKey<Model>, Option<Note>)>,
    ) -> Result<()> {
        let namespace = Uuid::new_v4();
        let author = Uuid::new_v4();
        let replica_id = Uuid::new_v4();
        let generation = Uuid::new_v4();
        let writer_id = Uuid::new_v4();
        let db_seq = Database::connect("sqlite::memory:").await?;
        causal_schema::install_fresh(&db_seq).await?;
        let db_batch = Database::connect("sqlite::memory:").await?;
        causal_schema::install_fresh(&db_batch).await?;
        let store_seq = store_with_identity(
            db_seq.clone(),
            namespace,
            author,
            replica_id,
            generation,
            writer_id,
        )
        .await?;
        let store_batch = store_with_identity(
            db_batch.clone(),
            namespace,
            author,
            replica_id,
            generation,
            writer_id,
        )
        .await?;

        // Sequential path: one locking transaction per item.
        let mut results_seq = Vec::with_capacity(items.len());
        for (key, value) in items.clone() {
            let tx = begin_write(&db_seq).await?;
            results_seq.push(store_seq.write_local_projected_on(&tx, key, value).await?);
            tx.commit().await?;
        }
        // Batch path: one transaction, one lock, one batched flush.
        let tx = begin_write(&db_batch).await?;
        lock_on(&tx, namespace).await?;
        let results_batch = store_batch
            .author_batch_locked_on(&tx, items.clone())
            .await?;
        tx.commit().await?;

        assert_eq!(results_seq.len(), results_batch.len());
        for (expected, actual) in results_seq.iter().zip(&results_batch) {
            assert_eq!(expected.record, actual.record);
            assert_eq!(expected.projection, actual.projection);
        }

        let meta = [
            ("head", Col::Int),
            ("head_anchor", Col::Blob),
            ("state_seq", Col::Int),
            ("revision_counter", Col::Int),
        ];
        assert_eq!(
            dump(
                &db_seq,
                namespace,
                "sync_meta",
                &meta,
                &["namespace"],
                false
            )
            .await?,
            dump(
                &db_batch,
                namespace,
                "sync_meta",
                &meta,
                &["namespace"],
                false
            )
            .await?
        );
        let journal = [
            ("generation", Col::Blob),
            ("sequence", Col::Int),
            ("state_seq", Col::Int),
            ("collection", Col::Blob),
            ("event_digest", Col::Blob),
            ("event_manifest", Col::Blob),
            ("anchor_after", Col::Blob),
            ("origin_replica", Col::NullBlob),
            ("origin_generation", Col::NullBlob),
        ];
        assert_eq!(
            dump(
                &db_seq,
                namespace,
                "sync_journal",
                &journal,
                &["sequence"],
                false
            )
            .await?,
            dump(
                &db_batch,
                namespace,
                "sync_journal",
                &journal,
                &["sequence"],
                false
            )
            .await?
        );
        let candidates = [
            ("collection", Col::Blob),
            ("writer", Col::Blob),
            ("counter", Col::Int),
            ("object", Col::Blob),
            ("author", Col::Blob),
            ("revision", Col::Int),
            ("body", Col::Blob),
            ("digest", Col::Blob),
            ("retention_seq", Col::Int),
            ("live_from", Col::NullInt),
            ("live_until", Col::NullInt),
        ];
        let candidate_order = ["collection", "object", "writer", "counter"];
        assert_eq!(
            dump(
                &db_seq,
                namespace,
                "sync_candidates",
                &candidates,
                &candidate_order,
                false
            )
            .await?,
            dump(
                &db_batch,
                namespace,
                "sync_candidates",
                &candidates,
                &candidate_order,
                false
            )
            .await?
        );
        let manifests = [
            ("digest", Col::Blob),
            ("kind", Col::Int),
            ("content_digest", Col::Blob),
            ("encoded_bytes", Col::Int),
            ("item_count", Col::Int),
            ("fragment_count", Col::Int),
            ("metadata", Col::Blob),
        ];
        assert_eq!(
            dump(
                &db_seq,
                namespace,
                "sync_manifests",
                &manifests,
                &["digest"],
                false
            )
            .await?,
            dump(
                &db_batch,
                namespace,
                "sync_manifests",
                &manifests,
                &["digest"],
                false
            )
            .await?
        );
        let chunks = [
            ("manifest", Col::Blob),
            ("ordinal", Col::Int),
            ("offset", Col::Int),
            ("digest", Col::Blob),
            ("bytes", Col::Blob),
        ];
        assert_eq!(
            dump(
                &db_seq,
                namespace,
                "sync_chunks",
                &chunks,
                &["manifest", "ordinal"],
                false
            )
            .await?,
            dump(
                &db_batch,
                namespace,
                "sync_chunks",
                &chunks,
                &["manifest", "ordinal"],
                false
            )
            .await?
        );
        // The current observed intervals must agree as well; the batch stamps
        // them with one coalesced state per collection instead of one state per
        // item, so the per-row `added_seq` bookkeeping is intentionally excluded.
        let observed = [
            ("collection", Col::Blob),
            ("writer", Col::Blob),
            ("first", Col::Int),
            ("last", Col::Int),
        ];
        let observed_order = ["collection", "writer", "first"];
        assert_eq!(
            dump(
                &db_seq,
                namespace,
                "sync_observed",
                &observed,
                &observed_order,
                true
            )
            .await?,
            dump(
                &db_batch,
                namespace,
                "sync_observed",
                &observed,
                &observed_order,
                true
            )
            .await?
        );
        Ok(())
    }

    #[tokio::test]
    async fn author_batch_locked_on_matches_sequential_author_on() -> Result<()> {
        let note = |text: &str| {
            Some(Note {
                text: text.to_string(),
            })
        };
        let key = |collection: Collection, id: Uuid| ObjectKey { collection, id };
        let ids = [
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        ];
        let items: Vec<(ObjectKey<Model>, Option<Note>)> = vec![
            (key(Collection::Notes, ids[0]), note("first")),
            (key(Collection::Other, ids[1]), note("other")),
            (key(Collection::Notes, ids[2]), note("second")),
            // Overwrite a key written earlier in the same batch.
            (key(Collection::Notes, ids[0]), note("overwrite")),
            (key(Collection::Third, ids[3]), note("third")),
            (key(Collection::Other, ids[1]), note("other again")),
            (key(Collection::Notes, ids[4]), note("fourth")),
            // Delete a key written earlier in the same batch.
            (key(Collection::Notes, ids[2]), None),
            (key(Collection::Other, ids[5]), note("fifth")),
            (key(Collection::Third, ids[3]), None),
            // No-op delete of a key that never existed.
            (key(Collection::Notes, ids[5]), None),
            (key(Collection::Other, ids[2]), note("last")),
        ];
        assert!(items.len() >= 10);
        assert_batch_matches_sequential(items).await
    }

    /// Large enough to take the parallel encoding branch, including overwrites
    /// and deletes of keys authored earlier in the same batch.
    #[tokio::test]
    async fn author_batch_locked_on_parallel_encoding_matches_sequential() -> Result<()> {
        let collections = [Collection::Notes, Collection::Other, Collection::Third];
        let key = |index: usize, id: Uuid| ObjectKey {
            collection: collections[index % collections.len()].clone(),
            id,
        };
        let ids: Vec<Uuid> = (0..64).map(|_| Uuid::new_v4()).collect();
        let mut items: Vec<(ObjectKey<Model>, Option<Note>)> = Vec::new();
        for (index, id) in ids.iter().enumerate() {
            items.push((
                key(index, *id),
                Some(Note {
                    text: format!("note {index}"),
                }),
            ));
        }
        for (index, id) in ids.iter().take(16).enumerate() {
            let value = (index < 8).then(|| Note {
                text: format!("overwrite {index}"),
            });
            items.push((key(index, *id), value));
        }
        // No-op delete of a key that never existed.
        items.push((key(0, Uuid::new_v4()), None));
        assert!(items.len() >= 32);
        assert_batch_matches_sequential(items).await
    }

    /// Legacy raw bodies, freshly compressed bodies, and a mixture of both
    /// must yield identical digests, Merkle roots, byte counts, and transferred
    /// candidates, and the maintenance compression pass must converge.
    #[tokio::test]
    async fn compressed_and_legacy_bodies_share_protocol_identities() -> Result<()> {
        type RootFingerprint = (protocol::KeyRange<Model>, u64, u64, protocol::Digest);

        async fn stored_bodies(
            db: &DatabaseConnection,
            namespace: Uuid,
        ) -> Result<Vec<(Vec<u8>, i64, Vec<u8>, Vec<u8>)>> {
            let rows = db
                .query_all(
                    &Query::select()
                        .columns(["writer", "counter", "body", "digest"].map(Alias::new))
                        .from(Alias::new("sync_candidates"))
                        .and_where(
                            Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()),
                        )
                        .order_by(Alias::new("writer"), Order::Asc)
                        .order_by(Alias::new("counter"), Order::Asc)
                        .to_owned(),
                )
                .await?;
            rows.into_iter()
                .map(|row| {
                    Ok((
                        row.try_get_by_index(0)?,
                        row.try_get_by_index(1)?,
                        row.try_get_by_index(2)?,
                        row.try_get_by_index(3)?,
                    ))
                })
                .collect()
        }

        async fn set_body(
            db: &DatabaseConnection,
            namespace: Uuid,
            writer: &[u8],
            counter: i64,
            body: Vec<u8>,
        ) -> Result<()> {
            db.execute(
                &Query::update()
                    .table(Alias::new("sync_candidates"))
                    .value(Alias::new("body"), body)
                    .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
                    .and_where(Expr::col(Alias::new("writer")).eq(writer.to_vec()))
                    .and_where(Expr::col(Alias::new("counter")).eq(counter))
                    .to_owned(),
            )
            .await?;
            Ok(())
        }

        async fn roots(
            db: &DatabaseConnection,
            store: &CausalReplica<Model>,
        ) -> Result<Vec<RootFingerprint>> {
            let tx = db.begin().await?;
            store.lock(&tx).await?;
            let scope = protocol::Scope {
                collections: [Collection::Notes].into_iter().collect(),
            };
            let limits = protocol::WorkLimits {
                max_requests: 128,
                max_bytes: 1024 * 1024,
                max_depth: 32,
                max_rows_scanned: 128,
                max_mutations: 1024,
            };
            let descriptor = crate::causal_snapshot::open_bounded_on::<Model>(
                &tx,
                store.identity_on(&tx).await?,
                scope,
                1,
                10_000,
                limits,
            )
            .await?;
            tx.commit().await?;
            Ok(descriptor
                .roots
                .into_iter()
                .map(|r| (r.range, r.candidate_count, r.candidate_bytes, r.aggregate))
                .collect())
        }

        async fn leaf(
            db: &DatabaseConnection,
            store: &CausalReplica<Model>,
            namespace: Uuid,
        ) -> Result<Vec<protocol::Candidate<Model>>> {
            let tx = db.begin().await?;
            store.lock(&tx).await?;
            let scope = protocol::Scope {
                collections: [Collection::Notes].into_iter().collect(),
            };
            let limits = protocol::WorkLimits {
                max_requests: 128,
                max_bytes: 1024 * 1024,
                max_depth: 32,
                max_rows_scanned: 128,
                max_mutations: 1024,
            };
            let descriptor = crate::causal_snapshot::open_bounded_on::<Model>(
                &tx,
                store.identity_on(&tx).await?,
                scope,
                1,
                10_000,
                limits,
            )
            .await?;
            let page = crate::causal_snapshot::leaf_on::<Model>(
                &tx,
                namespace,
                descriptor.snapshot_id,
                2,
                protocol::KeyRange {
                    collection: Collection::Notes,
                    lower: None,
                    upper: None,
                },
                None,
                protocol::PageLimits {
                    max_scanned: 128,
                    max_bytes: 1024 * 1024,
                },
            )
            .await?;
            tx.commit().await?;
            ensure!(page.done, "leaf did not drain");
            Ok(page.candidates)
        }

        let namespace = Uuid::new_v4();
        let db = Database::connect("sqlite::memory:").await?;
        causal_schema::install_fresh(&db).await?;
        let store = store_with_identity(
            db.clone(),
            namespace,
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        )
        .await?;

        let text = "the quick brown fox jumps over the lazy dog. ".repeat(48);
        let keys: Vec<ObjectKey<Model>> = (0..8)
            .map(|_| ObjectKey {
                collection: Collection::Notes,
                id: Uuid::new_v4(),
            })
            .collect();
        for key in &keys {
            let tx = begin_write(&db).await?;
            store
                .write_local_projected_on(&tx, key.clone(), Some(Note { text: text.clone() }))
                .await?;
            tx.commit().await?;
        }

        // Fresh writes store the compressed framing for compressible bodies.
        let initial = stored_bodies(&db, namespace).await?;
        assert_eq!(initial.len(), 8);
        assert!(
            initial
                .iter()
                .all(|(_, _, body, _)| crate::body_codec::is_compressed(body))
        );
        let raw_total: u64 = initial
            .iter()
            .map(|(_, _, body, _)| crate::body_codec::decode(body).unwrap().len() as u64)
            .sum();
        let digests: Vec<Vec<u8>> = initial.iter().map(|(_, _, _, d)| d.clone()).collect();

        let compressed_roots = roots(&db, &store).await?;
        let compressed_leaf = leaf(&db, &store, namespace).await?;
        let mut compressed_gets = Vec::new();
        for key in &keys {
            compressed_gets.push(store.get_on(&db, key).await?);
        }
        assert_eq!(compressed_roots.len(), 1);
        assert_eq!(compressed_roots[0].1, 8);
        // Count/Hash accounting must see uncompressed canonical lengths.
        assert_eq!(compressed_roots[0].2, raw_total);
        assert_eq!(compressed_leaf.len(), 8);

        // Simulate a database written by an older uncompressed version.
        for (writer, counter, body, _) in &initial {
            set_body(
                &db,
                namespace,
                writer,
                *counter,
                crate::body_codec::decode(body)?,
            )
            .await?;
        }
        let legacy = stored_bodies(&db, namespace).await?;
        assert!(
            legacy
                .iter()
                .all(|(_, _, body, _)| !crate::body_codec::is_compressed(body))
        );
        assert_eq!(roots(&db, &store).await?, compressed_roots);
        assert_eq!(leaf(&db, &store, namespace).await?, compressed_leaf);
        for (index, key) in keys.iter().enumerate() {
            assert_eq!(store.get_on(&db, key).await?, compressed_gets[index]);
        }

        // Mix the two framings row by row.
        for (index, (writer, counter, body, _)) in legacy.iter().enumerate() {
            if index % 2 == 0 {
                set_body(
                    &db,
                    namespace,
                    writer,
                    *counter,
                    crate::body_codec::encode(body),
                )
                .await?;
            }
        }
        let mixed = stored_bodies(&db, namespace).await?;
        assert!(
            mixed
                .iter()
                .any(|(_, _, body, _)| crate::body_codec::is_compressed(body))
        );
        assert!(
            mixed
                .iter()
                .any(|(_, _, body, _)| !crate::body_codec::is_compressed(body))
        );
        assert_eq!(roots(&db, &store).await?, compressed_roots);
        assert_eq!(leaf(&db, &store, namespace).await?, compressed_leaf);
        for (index, key) in keys.iter().enumerate() {
            assert_eq!(store.get_on(&db, key).await?, compressed_gets[index]);
        }
        // Local writes still read and validate the mixed-framing history.
        let tx = begin_write(&db).await?;
        store
            .write_local_projected_on(&tx, keys[0].clone(), Some(Note { text: text.clone() }))
            .await?;
        tx.commit().await?;

        // The maintenance pass compresses the remaining legacy rows in place.
        let mut after = None;
        let mut compressed = 0u64;
        let mut steps = 0;
        loop {
            let tx = db.begin().await?;
            let step =
                crate::causal_candidates::compress_legacy_step_on(&tx, namespace, after, 3).await?;
            tx.commit().await?;
            compressed += step.compressed;
            after = step.next;
            steps += 1;
            assert!(steps < 16, "compression scan did not converge");
            if step.done {
                break;
            }
        }
        // The four odd-index rows were still legacy; the re-authored candidate
        // was written through the compressing write path already.
        assert_eq!(compressed, 4);
        let final_bodies = stored_bodies(&db, namespace).await?;
        assert_eq!(final_bodies.len(), 9);
        assert!(
            final_bodies
                .iter()
                .all(|(_, _, body, _)| crate::body_codec::is_compressed(body))
        );
        // Every original digest survives untouched, including the retired row.
        assert!(
            digests
                .iter()
                .all(|d| final_bodies.iter().any(|(_, _, _, stored)| stored == d))
        );
        // The live set keeps its shape: the re-authored candidate replaces its
        // retired predecessor with identical payload bytes, so count and byte
        // accounting match the compressed baseline (the aggregate legitimately
        // changes because the replacement carries a new dot and revision).
        let final_roots = roots(&db, &store).await?;
        assert_eq!(final_roots[0].0, compressed_roots[0].0);
        assert_eq!(final_roots[0].1, compressed_roots[0].1);
        assert_eq!(final_roots[0].2, compressed_roots[0].2);
        let candidates = leaf(&db, &store, namespace).await?;
        assert_eq!(candidates.len(), 8);
        let wire_bytes: u64 = candidates
            .iter()
            .map(|c| protocol::canonical_candidate(c).unwrap().len() as u64)
            .sum();
        assert_eq!(final_roots[0].2, wire_bytes);
        let scope = protocol::Scope {
            collections: [Collection::Notes].into_iter().collect(),
        };
        let mut hasher = protocol::RangeHasher::<Model>::new(
            &scope,
            final_roots[0].0.clone(),
            final_roots[0].1,
            wire_bytes,
        )?;
        for candidate in &candidates {
            hasher.push_candidate(candidate)?;
        }
        assert_eq!(final_roots[0].3, hasher.finish()?);

        // A second pass is a no-op.
        let tx = db.begin().await?;
        let again =
            crate::causal_candidates::compress_legacy_step_on(&tx, namespace, None, 3).await?;
        tx.commit().await?;
        assert_eq!(again.compressed, 0);
        assert!(again.done);
        assert!(again.next.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn batched_removed_dot_checks_detect_conflict_and_retire_live_dots() -> Result<()> {
        let db = Database::connect("sqlite::memory:").await?;
        causal_schema::install_fresh(&db).await?;
        let namespace = Uuid::new_v4();
        let store_a = store_with_identity(
            db.clone(),
            namespace,
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        )
        .await?;
        let key_a = ObjectKey {
            collection: Collection::Notes,
            id: Uuid::new_v4(),
        };
        let key_b = ObjectKey {
            collection: Collection::Notes,
            id: Uuid::new_v4(),
        };
        let tx = db.begin().await?;
        store_a
            .write_local_projected_on(&tx, key_a.clone(), Some(Note { text: "a1".into() }))
            .await?;
        store_a
            .write_local_projected_on(&tx, key_b.clone(), Some(Note { text: "b1".into() }))
            .await?;
        // Overwrite key_a to exercise batched live_until retirement on removed dots.
        store_a
            .write_local_projected_on(&tx, key_a.clone(), Some(Note { text: "a2".into() }))
            .await?;
        tx.commit().await?;

        let tx = db.begin().await?;
        let candidates_b = store_a.key_candidates_on(&tx, &key_b).await?;
        tx.commit().await?;
        assert_eq!(candidates_b.len(), 1);

        // A KeyDelta for key_a claiming to remove key_b's dot must be rejected with ConflictingDot.
        let conflicting_delta = protocol::KeyDelta {
            key: key_a.clone(),
            added: vec![],
            removed: vec![candidates_b[0].dot],
            author: protocol::Revision {
                actor: Uuid::new_v4(),
                counter: 99,
            },
        };
        let origin = store_a.identity_on(&db).await?;
        let tx = db.begin().await?;
        let err = store_a
            .apply_key_on(&tx, &conflicting_delta, &origin)
            .await
            .unwrap_err();
        assert_eq!(
            err.downcast_ref::<protocol::SyncError>(),
            Some(&protocol::SyncError::ConflictingDot)
        );
        tx.rollback().await?;
        Ok(())
    }
}
