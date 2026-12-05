//! Indexed temporal candidate reads for a pinned internal state position.
//! Callers must validate candidate encodings before admitting them to storage.
use sea_orm::{
    ConnectionTrait, DatabaseTransaction, DbErr, ExprTrait, FromQueryResult,
    sea_query::{Alias, Condition, Expr, Func, Order, Query},
};
use std::cmp;
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cursor {
    pub object: Uuid,
    pub writer: Uuid,
    pub counter: i64,
}
#[derive(Clone, Debug, FromQueryResult)]
pub struct CandidateRow {
    pub object: Vec<u8>,
    pub writer: Vec<u8>,
    pub counter: i64,
    pub author: Vec<u8>,
    pub revision: i64,
    pub body: Vec<u8>,
    pub digest: Vec<u8>,
    pub live_from: Option<i64>,
    pub live_until: Option<i64>,
}
#[derive(Debug)]
pub struct CandidatePage {
    pub rows: Vec<CandidateRow>,
    pub next: Option<Cursor>,
    pub done: bool,
}
fn invalid(message: &str) -> DbErr {
    DbErr::Custom(message.into())
}
fn cursor(row: &CandidateRow) -> Result<Cursor, DbErr> {
    if row.counter <= 0
        || row.revision <= 0
        || row.digest.len() != 32
        || row.author.len() != 16
        || row.body.len() > 64 * 1024
    {
        return Err(invalid("invalid stored candidate"));
    }
    let object = Uuid::from_slice(&row.object).map_err(|_| invalid("invalid object UUID"))?;
    let writer = Uuid::from_slice(&row.writer).map_err(|_| invalid("invalid writer UUID"))?;
    let author = Uuid::from_slice(&row.author).map_err(|_| invalid("invalid author UUID"))?;
    if object.is_nil()
        || writer.is_nil()
        || author.is_nil()
        || row.live_from.is_none_or(|v| v <= 0)
        || row
            .live_until
            .zip(row.live_from)
            .is_some_and(|(end, start)| end <= start)
    {
        return Err(invalid("invalid stored candidate"));
    }
    Ok(Cursor {
        object,
        writer,
        counter: row.counter,
    })
}
/// Read an ordered page without retaining a database transaction across calls.
/// `after` is exclusive; upper bound is exclusive. A caller must hold a valid pin
/// for `state_seq` and enforce the same candidate size limit on ingestion.
/// The byte limit bounds this helper's body buffer; the caller must separately
/// enforce the exact encoded transport envelope size.
pub struct CandidatePageRequest<'a> {
    pub namespace: Uuid,
    pub collection: &'a [u8],
    pub state_seq: i64,
    pub lower: Option<Uuid>,
    pub upper: Option<Uuid>,
    pub after: Option<Cursor>,
    pub max_items: usize,
    pub max_bytes: usize,
}

pub async fn page_on(
    tx: &DatabaseTransaction,
    request: CandidatePageRequest<'_>,
) -> Result<CandidatePage, DbErr> {
    let CandidatePageRequest {
        namespace: ns,
        collection,
        state_seq,
        lower,
        upper,
        after,
        max_items,
        max_bytes,
    } = request;
    const MAX_ITEMS: usize = 1024;
    const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
    if ns.is_nil()
        || collection.is_empty()
        || collection.len() > 128
        || state_seq < 0
        || max_items == 0
        || max_items > MAX_ITEMS
        || max_bytes == 0
        || max_bytes > MAX_PAGE_BYTES
        || lower.zip(upper).is_some_and(|(l, u)| l >= u)
    {
        return Err(invalid("invalid candidate page request"));
    }
    if let Some(ref c) = after
        && (c.counter <= 0
            || c.object.is_nil()
            || c.writer.is_nil()
            || lower.is_some_and(|x| c.object < x)
            || upper.is_some_and(|x| c.object >= x))
    {
        return Err(invalid("invalid candidate cursor"));
    }
    let mut rows = Vec::new();
    let mut next = after;
    let mut bytes = 0usize;
    loop {
        // One extra header probes for more while keeping parameter counts bounded.
        let fetch = cmp::min(
            max_items.saturating_sub(rows.len()).saturating_add(1),
            MAX_HEADER_BATCH,
        );
        let headers = header_batch_on(
            tx,
            CandidatePageRequest {
                namespace: ns,
                collection,
                state_seq,
                lower,
                upper,
                after: next.clone(),
                max_items: fetch,
                max_bytes,
            },
        )
        .await?;
        if headers.is_empty() {
            return Ok(CandidatePage {
                rows,
                next,
                done: true,
            });
        }
        let mut admitted = 0;
        let mut admitted_bytes = 0usize;
        for header in &headers {
            let body_len = usize::try_from(header.body_len)
                .map_err(|_| invalid("invalid stored candidate size"))?;
            if body_len > 64 * 1024 {
                return Err(invalid("invalid stored candidate size"));
            }
            let size = body_len
                .checked_add(96)
                .ok_or_else(|| invalid("candidate size overflow"))?;
            if rows.len() + admitted >= max_items
                || bytes
                    .checked_add(admitted_bytes)
                    .and_then(|n| n.checked_add(size))
                    .is_none_or(|n| n > max_bytes)
            {
                if rows.is_empty() && admitted == 0 {
                    return Err(invalid("candidate does not fit requested page"));
                }
                break;
            }
            admitted += 1;
            admitted_bytes += size;
        }
        let bodies = body_batch_on(tx, ns, collection, &headers[..admitted]).await?;
        let mut body_map = BTreeMap::new();
        for body in bodies {
            if body_map
                .insert((body.writer, body.counter), body.body)
                .is_some()
            {
                return Err(invalid("duplicate candidate body"));
            }
        }
        for header in headers.iter().take(admitted) {
            let body = body_map
                .remove(&(header.writer.clone(), header.counter))
                .ok_or_else(|| invalid("candidate disappeared or changed during page read"))?;
            if body.len()
                != usize::try_from(header.body_len)
                    .map_err(|_| invalid("invalid stored candidate size"))?
            {
                return Err(invalid("candidate changed during page read"));
            }
            let row = CandidateRow {
                object: header.object.clone(),
                writer: header.writer.clone(),
                counter: header.counter,
                author: header.author.clone(),
                revision: header.revision,
                body,
                digest: header.digest.clone(),
                live_from: header.live_from,
                live_until: header.live_until,
            };
            next = Some(cursor(&row)?);
            rows.push(row);
        }
        bytes += admitted_bytes;
        if admitted < headers.len() {
            return Ok(CandidatePage {
                rows,
                next,
                done: false,
            });
        }
        if headers.len() < fetch {
            return Ok(CandidatePage {
                rows,
                next,
                done: true,
            });
        }
    }
}

pub(crate) const MAX_HEADER_BATCH: usize = 1024;

/// Header returned without loading the retained body; callers validate fields.
#[derive(FromQueryResult)]
pub(crate) struct BatchHeader {
    pub object: Vec<u8>,
    pub writer: Vec<u8>,
    pub counter: i64,
    pub author: Vec<u8>,
    pub revision: i64,
    pub digest: Vec<u8>,
    pub body_len: i64,
    pub live_from: Option<i64>,
    pub live_until: Option<i64>,
}

pub(crate) async fn header_batch_on(
    tx: &DatabaseTransaction,
    request: CandidatePageRequest<'_>,
) -> Result<Vec<BatchHeader>, DbErr> {
    let CandidatePageRequest {
        namespace,
        collection,
        state_seq,
        lower,
        upper,
        after,
        max_items,
        ..
    } = request;
    if namespace.is_nil()
        || collection.is_empty()
        || collection.len() > 128
        || state_seq < 0
        || max_items == 0
        || max_items > MAX_HEADER_BATCH
        || lower.zip(upper).is_some_and(|(a, b)| a >= b)
    {
        return Err(invalid("invalid candidate header batch"));
    }
    if after.as_ref().is_some_and(|cursor| {
        cursor.object.is_nil()
            || cursor.writer.is_nil()
            || cursor.counter <= 0
            || lower.is_some_and(|value| cursor.object < value)
            || upper.is_some_and(|value| cursor.object >= value)
    }) {
        return Err(invalid("invalid candidate header cursor"));
    }
    let mut query = Query::select();
    query
        .columns(
            [
                "object",
                "writer",
                "counter",
                "author",
                "revision",
                "digest",
                "live_from",
                "live_until",
            ]
            .map(Alias::new),
        )
        .expr_as(
            crate::body_codec::uncompressed_len_expr(),
            Alias::new("body_len"),
        )
        .from(Alias::new("sync_candidates"))
        .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
        .and_where(Expr::col(Alias::new("collection")).eq(collection.to_vec()))
        .and_where(Expr::col(Alias::new("live_from")).is_not_null())
        .and_where(Expr::col(Alias::new("live_from")).lte(state_seq))
        .cond_where(
            Condition::any()
                .add(Expr::col(Alias::new("live_until")).is_null())
                .add(Expr::col(Alias::new("live_until")).gt(state_seq)),
        );
    if let Some(lower) = lower {
        query.and_where(Expr::col(Alias::new("object")).gte(lower.as_bytes().to_vec()));
    }
    if let Some(upper) = upper {
        query.and_where(Expr::col(Alias::new("object")).lt(upper.as_bytes().to_vec()));
    }
    if let Some(c) = after {
        // Row-value comparison lets SQLite seek the history index directly;
        // an equivalent OR chain forces a scan from the range start per batch.
        query.and_where(
            Expr::tuple([
                Expr::col(Alias::new("object")),
                Expr::col(Alias::new("writer")),
                Expr::col(Alias::new("counter")),
            ])
            .gt(Expr::tuple([
                Expr::val(c.object.as_bytes().to_vec()),
                Expr::val(c.writer.as_bytes().to_vec()),
                Expr::val(c.counter),
            ])),
        );
    }
    query
        .order_by(Alias::new("object"), Order::Asc)
        .order_by(Alias::new("writer"), Order::Asc)
        .order_by(Alias::new("counter"), Order::Asc)
        .limit(max_items as u64);
    BatchHeader::find_by_statement(tx.get_database_backend().build(&query))
        .all(tx)
        .await
}

#[derive(FromQueryResult)]
pub(crate) struct BatchBody {
    pub writer: Vec<u8>,
    pub counter: i64,
    pub body: Vec<u8>,
}

/// The uncompressed-length predicate is checked by the database before body
/// allocation; it stays stable even if maintenance compresses a row between
/// the header and body reads. Returned bodies are always decoded canonical
/// bytes, never the storage framing.
pub(crate) async fn body_batch_on(
    tx: &DatabaseTransaction,
    namespace: Uuid,
    collection: &[u8],
    headers: &[BatchHeader],
) -> Result<Vec<BatchBody>, DbErr> {
    if headers.is_empty() {
        return Ok(Vec::new());
    }
    if headers.len() > MAX_HEADER_BATCH
        || headers
            .iter()
            .any(|h| h.body_len < 0 || h.body_len > 64 * 1024)
    {
        return Err(invalid("invalid candidate body batch"));
    }
    // Row-value IN keeps the expression tree shallow; an OR chain with one
    // term per header overflows SQLite's recursive expression walker at this
    // batch size. The length term still checks each body before allocation.
    let query = Query::select()
        .columns(["writer", "counter", "body"].map(Alias::new))
        .from(Alias::new("sync_candidates"))
        .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
        .and_where(Expr::col(Alias::new("collection")).eq(collection.to_vec()))
        .and_where(
            Expr::tuple([
                Expr::col(Alias::new("writer")),
                Expr::col(Alias::new("counter")),
                Expr::expr(crate::body_codec::uncompressed_len_expr()),
            ])
            .in_tuples(
                headers
                    .iter()
                    .map(|h| (h.writer.clone(), h.counter, h.body_len)),
            ),
        )
        .to_owned();
    let mut bodies = BatchBody::find_by_statement(tx.get_database_backend().build(&query))
        .all(tx)
        .await?;
    for body in &mut bodies {
        body.body = crate::body_codec::decode(&body.body).map_err(|e| invalid(&e.to_string()))?;
    }
    Ok(bodies)
}

/// Bulk-load all live candidate rows for a set of object UUIDs within one
/// collection at `state_seq`, using chunked `IN` queries instead of one
/// page query per object.
pub(crate) async fn live_for_objects_on(
    tx: &DatabaseTransaction,
    namespace: Uuid,
    collection: &[u8],
    state_seq: i64,
    objects: &[Uuid],
) -> Result<BTreeMap<Uuid, Vec<CandidateRow>>, DbErr> {
    if namespace.is_nil() || collection.is_empty() || collection.len() > 128 || state_seq < 0 {
        return Err(invalid("invalid candidate bulk request"));
    }
    let mut grouped = BTreeMap::<Uuid, Vec<CandidateRow>>::new();
    if objects.is_empty() {
        return Ok(grouped);
    }
    const CHUNK: usize = 64;
    let ns = namespace.as_bytes().to_vec();
    let col = collection.to_vec();
    for chunk in objects.chunks(CHUNK) {
        let ids: Vec<Vec<u8>> = chunk.iter().map(|id| id.as_bytes().to_vec()).collect();
        let query = Query::select()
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
            .and_where(Expr::col(Alias::new("collection")).eq(col.clone()))
            .and_where(Expr::col(Alias::new("live_from")).is_not_null())
            .and_where(Expr::col(Alias::new("live_from")).lte(state_seq))
            .cond_where(
                Condition::any()
                    .add(Expr::col(Alias::new("live_until")).is_null())
                    .add(Expr::col(Alias::new("live_until")).gt(state_seq)),
            )
            .and_where(Expr::col(Alias::new("object")).is_in(ids))
            .order_by(Alias::new("object"), Order::Asc)
            .order_by(Alias::new("writer"), Order::Asc)
            .order_by(Alias::new("counter"), Order::Asc)
            .to_owned();
        let rows = CandidateRow::find_by_statement(tx.get_database_backend().build(&query))
            .all(tx)
            .await?;
        for mut row in rows {
            row.body = crate::body_codec::decode(&row.body).map_err(|e| invalid(&e.to_string()))?;
            let cur = cursor(&row)?;
            grouped.entry(cur.object).or_default().push(row);
        }
    }
    Ok(grouped)
}

/// Outcome of one bounded legacy-body compression scan.
#[derive(Debug)]
pub struct CompressStep {
    /// Rows whose stored body was rewritten to the compressed framing.
    pub compressed: u64,
    /// Keyset cursor after the last scanned row; feed it to the next call.
    pub next: Option<(Vec<u8>, Vec<u8>, i64)>,
    /// True when the scan exhausted the legacy rows.
    pub done: bool,
}

/// Compress legacy uncompressed candidate bodies in place, one bounded batch.
///
/// Only `body` is rewritten: digests, liveness, retention, and journal history
/// are untouched, and the uncompressed bytes (and therefore every protocol
/// hash and byte count) are preserved exactly. Rows that do not shrink stay
/// raw. The update is guarded by the observed raw length, so a row compressed
/// or replaced concurrently is skipped rather than clobbered; no write lock
/// is needed because candidate bodies are otherwise immutable.
pub async fn compress_legacy_step_on<C: ConnectionTrait>(
    db: &C,
    namespace: Uuid,
    after: Option<(Vec<u8>, Vec<u8>, i64)>,
    limit: u64,
) -> Result<CompressStep, DbErr> {
    if namespace.is_nil() || limit == 0 || limit > MAX_HEADER_BATCH as u64 {
        return Err(invalid("invalid candidate compression step"));
    }
    if let Some((collection, writer, counter)) = &after
        && (collection.is_empty() || writer.len() != 16 || *counter <= 0)
    {
        return Err(invalid("invalid candidate compression cursor"));
    }
    let mut query = Query::select();
    query
        .columns(["collection", "writer", "counter", "body"].map(Alias::new))
        .from(Alias::new("sync_candidates"))
        .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
        .and_where(crate::body_codec::legacy_scan_expr());
    if let Some((collection, writer, counter)) = after {
        query.and_where(
            Expr::tuple([
                Expr::col(Alias::new("collection")),
                Expr::col(Alias::new("writer")),
                Expr::col(Alias::new("counter")),
            ])
            .gt(Expr::tuple([
                Expr::val(collection),
                Expr::val(writer),
                Expr::val(counter),
            ])),
        );
    }
    query
        .order_by(Alias::new("collection"), Order::Asc)
        .order_by(Alias::new("writer"), Order::Asc)
        .order_by(Alias::new("counter"), Order::Asc)
        .limit(limit);
    let rows = db.query_all(&query.to_owned()).await?;
    let scanned = rows.len() as u64;
    let mut compressed = 0u64;
    let mut next = None;
    for row in rows {
        let collection: Vec<u8> = row.try_get_by_index(0)?;
        let writer: Vec<u8> = row.try_get_by_index(1)?;
        let counter: i64 = row.try_get_by_index(2)?;
        let body: Vec<u8> = row.try_get_by_index(3)?;
        next = Some((collection.clone(), writer.clone(), counter));
        let encoded = crate::body_codec::encode(&body);
        if encoded.len() >= body.len() {
            continue;
        }
        let update = Query::update()
            .table(Alias::new("sync_candidates"))
            .value(Alias::new("body"), encoded)
            .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("collection")).eq(collection))
            .and_where(Expr::col(Alias::new("writer")).eq(writer))
            .and_where(Expr::col(Alias::new("counter")).eq(counter))
            .and_where(
                Expr::expr(Func::cust(Alias::new("length")).arg(Expr::col(Alias::new("body"))))
                    .eq(body.len() as i64),
            )
            .to_owned();
        compressed += db.execute(&update).await?.rows_affected();
    }
    Ok(CompressStep {
        compressed,
        next,
        done: scanned < limit,
    })
}
