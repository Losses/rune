//! Bounded single-manifest DAG reclamation primitives.
//! Floor construction and publication must be implemented before invoking GC.
use crate::causal_leases::lock_on;
use sea_orm::sea_query::Order;
use sea_orm::{
    ConnectionTrait, DatabaseTransaction, DbErr, ExprTrait,
    sea_query::{Alias, Expr, Func, Query},
};
use uuid::Uuid;
fn err(s: &str) -> DbErr {
    DbErr::Custom(s.to_owned())
}

async fn references(
    tx: &DatabaseTransaction,
    namespace: &[u8],
    table: &str,
    column: &str,
    digest: &[u8],
) -> Result<bool, DbErr> {
    let mut q = Query::select();
    q.expr(Expr::val(1))
        .from(Alias::new(table))
        .and_where(Expr::col(Alias::new("namespace")).eq(namespace.to_vec()))
        .and_where(Expr::col(Alias::new(column)).eq(digest.to_vec()));
    // Unrevoked leases keep their root even after wall-clock expiry until
    // expiry is durably recorded under the namespace lock.
    if table == "sync_leases" {
        q.and_where(Expr::col(Alias::new("status")).ne(2));
    }
    Ok(tx.query_one(&q.limit(1).to_owned()).await?.is_some())
}

/// Remove one unrooted manifest and its owned rows in the caller transaction.
/// Returns false for a live or missing manifest. Exceeding the supplied work
/// budget is an error and removes nothing; graph traversal is left to the caller.
pub async fn collect_one_on(
    tx: &DatabaseTransaction,
    namespace: Uuid,
    digest: [u8; 32],
    max_rows: u64,
    max_bytes: u64,
) -> Result<bool, DbErr> {
    if namespace.is_nil() || max_rows == 0 {
        return Err(err("invalid reclamation budget"));
    }
    lock_on(tx, namespace).await?;
    let ns = namespace.as_bytes().to_vec();
    let value = digest.to_vec();
    for (table, column) in [
        ("sync_journal", "event_manifest"),
        ("sync_leases", "retained_root"),
        ("sync_manifest_edges", "child_manifest"),
    ] {
        if references(tx, &ns, table, column, &value).await? {
            return Ok(false);
        }
    }
    let find = Query::select()
        .column(Alias::new("encoded_bytes"))
        .from(Alias::new("sync_manifests"))
        .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
        .and_where(Expr::col(Alias::new("digest")).eq(value.clone()))
        .to_owned();
    let Some(manifest) = tx.query_one(&find).await? else {
        return Ok(false);
    };
    let encoded = manifest.try_get_by_index::<i64>(0)?;
    if encoded < 0 || u64::try_from(encoded).map_err(|_| err("invalid manifest size"))? > max_bytes
    {
        return Err(err("reclamation byte budget exceeded"));
    }
    let mut total = 1_u64;
    for (table, column) in [
        ("sync_chunks", "manifest"),
        ("sync_manifest_edges", "parent_manifest"),
    ] {
        let count = Query::select()
            .expr(Func::count(Expr::val(1)))
            .from(Alias::new(table))
            .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
            .and_where(Expr::col(Alias::new(column)).eq(value.clone()))
            .to_owned();
        let count = tx
            .query_one(&count)
            .await?
            .ok_or_else(|| err("missing count"))?
            .try_get_by_index::<i64>(0)?;
        total = total
            .checked_add(u64::try_from(count).map_err(|_| err("invalid row count"))?)
            .ok_or_else(|| err("reclamation row count overflow"))?;
    }
    if total > max_rows {
        return Err(err("reclamation row budget exceeded"));
    }
    for (table, column) in [
        ("sync_chunks", "manifest"),
        ("sync_manifest_edges", "parent_manifest"),
        ("sync_manifests", "digest"),
    ] {
        let delete = Query::delete()
            .from_table(Alias::new(table))
            .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
            .and_where(Expr::col(Alias::new(column)).eq(value.clone()))
            .to_owned();
        tx.execute(&delete).await?;
    }
    Ok(true)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GcStep {
    /// Exclusive continuation in the current pass; restart from None after a
    /// completed pass that reclaimed anything, as children may sort earlier.
    pub next: Option<[u8; 32]>,
    /// True when a manifest was marked, partially cleaned, or deleted.
    pub reclaimed: bool,
    pub done: bool,
}
/// Examine at most `scan_limit` manifests and advance reclamation of at most
/// one. A partially reclaimed digest is revisited on the next call.
pub async fn step_on(
    tx: &DatabaseTransaction,
    namespace: Uuid,
    after: Option<[u8; 32]>,
    scan_limit: u64,
    max_rows: u64,
    max_bytes: u64,
) -> Result<GcStep, DbErr> {
    if namespace.is_nil() || scan_limit == 0 || scan_limit > 1024 {
        return Err(err("invalid GC scan limit"));
    }
    lock_on(tx, namespace).await?;
    let mut q = Query::select();
    q.column(Alias::new("digest"))
        .from(Alias::new("sync_manifests"))
        .and_where(Expr::col(Alias::new("namespace")).eq(namespace.as_bytes().to_vec()));
    if let Some(after) = after {
        q.and_where(Expr::col(Alias::new("digest")).gt(after.to_vec()));
    }
    q.order_by(Alias::new("digest"), Order::Asc)
        .limit(scan_limit + 1);
    let rows = tx.query_all(&q.to_owned()).await?;
    let mut last = after;
    for (index, row) in rows.iter().enumerate() {
        if index >= scan_limit as usize {
            return Ok(GcStep {
                next: last,
                reclaimed: false,
                done: false,
            });
        }
        let bytes: Vec<u8> = row.try_get_by_index(0)?;
        let digest: [u8; 32] = bytes
            .try_into()
            .map_err(|_| err("invalid retained manifest digest"))?;
        let previous = last;
        last = Some(digest);
        match collect_incremental_locked_on(tx, namespace, digest, max_rows, max_bytes).await? {
            IncrementalReclaim::LiveOrMissing => {}
            IncrementalReclaim::More => {
                return Ok(GcStep {
                    next: previous,
                    reclaimed: true,
                    done: false,
                });
            }
            IncrementalReclaim::Deleted => {
                return Ok(GcStep {
                    next: last,
                    reclaimed: true,
                    done: false,
                });
            }
        }
    }
    Ok(GcStep {
        next: last,
        reclaimed: false,
        done: true,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncrementalReclaim {
    LiveOrMissing,
    More,
    Deleted,
}
/// Claim an unreferenced manifest and remove at most `max_rows` owned rows.
/// Kind 8 is an internal reclaiming marker: readers and all link/publication
/// paths must reject it. The namespace lock makes claim-versus-link atomic.
/// A crash leaves the marker durable and a later call resumes cleanup.
pub async fn collect_incremental_on(
    tx: &DatabaseTransaction,
    namespace: Uuid,
    digest: [u8; 32],
    max_rows: u64,
    max_bytes: u64,
) -> Result<IncrementalReclaim, DbErr> {
    if namespace.is_nil() || max_rows == 0 || max_rows > 1024 || max_bytes == 0 {
        return Err(err("invalid incremental reclamation budget"));
    }
    lock_on(tx, namespace).await?;
    collect_incremental_locked_on(tx, namespace, digest, max_rows, max_bytes).await
}

async fn collect_incremental_locked_on(
    tx: &DatabaseTransaction,
    namespace: Uuid,
    digest: [u8; 32],
    max_rows: u64,
    max_bytes: u64,
) -> Result<IncrementalReclaim, DbErr> {
    if namespace.is_nil() || max_rows == 0 || max_rows > 1024 || max_bytes == 0 {
        return Err(err("invalid incremental reclamation budget"));
    }
    let ns = namespace.as_bytes().to_vec();
    let value = digest.to_vec();
    let q = Query::select()
        .column(Alias::new("kind"))
        .from(Alias::new("sync_manifests"))
        .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
        .and_where(Expr::col(Alias::new("digest")).eq(value.clone()))
        .to_owned();
    let Some(header) = tx.query_one(&q).await? else {
        return Ok(IncrementalReclaim::LiveOrMissing);
    };
    let kind: i64 = header.try_get_by_index(0)?;
    if !(0..=8).contains(&kind) {
        return Err(err("invalid manifest kind"));
    }
    for (table, column) in [
        ("sync_journal", "event_manifest"),
        ("sync_leases", "retained_root"),
        ("sync_manifest_edges", "child_manifest"),
    ] {
        if references(tx, &ns, table, column, &value).await? {
            if kind == 8 {
                return Err(err("reclaiming manifest acquired a reference"));
            }
            return Ok(IncrementalReclaim::LiveOrMissing);
        }
    }
    let mut remaining = max_rows;
    let mut used_bytes = 0_u64;
    if kind != 8 {
        if max_bytes < 8 {
            return Err(err("reclamation byte budget too small"));
        }
        let q = Query::update()
            .table(Alias::new("sync_manifests"))
            .value(Alias::new("kind"), 8_i64)
            .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
            .and_where(Expr::col(Alias::new("digest")).eq(value.clone()))
            .and_where(Expr::col(Alias::new("kind")).eq(kind))
            .to_owned();
        if tx.execute(&q).await?.rows_affected() != 1 {
            return Err(err("manifest claim changed"));
        }
        remaining -= 1;
        used_bytes += 8;
        if remaining == 0 {
            return Ok(IncrementalReclaim::More);
        }
    }
    let chunk_query = Query::select()
        .column(Alias::new("ordinal"))
        .expr_as(
            Func::cust(Alias::new("length")).arg(Expr::col(Alias::new("bytes"))),
            Alias::new("size"),
        )
        .from(Alias::new("sync_chunks"))
        .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
        .and_where(Expr::col(Alias::new("manifest")).eq(value.clone()))
        .order_by(Alias::new("ordinal"), Order::Asc)
        .limit(remaining)
        .to_owned();
    let chunk_rows = tx.query_all(&chunk_query).await?;
    let mut ordinals_to_delete = Vec::with_capacity(chunk_rows.len());
    let mut hit_byte_limit = false;
    for row in &chunk_rows {
        let ordinal: i64 = row.try_get_by_index(0)?;
        let size = u64::try_from(row.try_get_by_index::<i64>(1)?)
            .map_err(|_| err("invalid chunk size"))?
            .checked_add(96)
            .ok_or_else(|| err("reclamation byte overflow"))?;
        if used_bytes.checked_add(size).is_none_or(|n| n > max_bytes) {
            if remaining == max_rows {
                return Err(err("reclamation byte budget too small"));
            }
            hit_byte_limit = true;
            break;
        }
        used_bytes += size;
        remaining -= 1;
        ordinals_to_delete.push(ordinal);
    }
    for chunk in ordinals_to_delete.chunks(64) {
        let q = Query::delete()
            .from_table(Alias::new("sync_chunks"))
            .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
            .and_where(Expr::col(Alias::new("manifest")).eq(value.clone()))
            .and_where(Expr::col(Alias::new("ordinal")).is_in(chunk.iter().copied()))
            .to_owned();
        if tx.execute(&q).await?.rows_affected() != chunk.len() as u64 {
            return Err(err("reclaim chunk changed"));
        }
    }
    if hit_byte_limit || remaining == 0 {
        return Ok(IncrementalReclaim::More);
    }

    let edge_query = Query::select()
        .column(Alias::new("child_manifest"))
        .from(Alias::new("sync_manifest_edges"))
        .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
        .and_where(Expr::col(Alias::new("parent_manifest")).eq(value.clone()))
        .order_by(Alias::new("child_manifest"), Order::Asc)
        .limit(remaining)
        .to_owned();
    let edge_rows = tx.query_all(&edge_query).await?;
    let mut children_to_delete = Vec::with_capacity(edge_rows.len());
    let mut hit_edge_byte_limit = false;
    for row in &edge_rows {
        if used_bytes.checked_add(80).is_none_or(|n| n > max_bytes) {
            if remaining == max_rows {
                return Err(err("reclamation byte budget too small"));
            }
            hit_edge_byte_limit = true;
            break;
        }
        let child: Vec<u8> = row.try_get_by_index(0)?;
        used_bytes += 80;
        remaining -= 1;
        children_to_delete.push(child);
    }
    for chunk in children_to_delete.chunks(64) {
        let q = Query::delete()
            .from_table(Alias::new("sync_manifest_edges"))
            .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
            .and_where(Expr::col(Alias::new("parent_manifest")).eq(value.clone()))
            .and_where(Expr::col(Alias::new("child_manifest")).is_in(chunk.iter().cloned()))
            .to_owned();
        if tx.execute(&q).await?.rows_affected() != chunk.len() as u64 {
            return Err(err("reclaim edge changed"));
        }
    }
    if hit_edge_byte_limit || remaining == 0 {
        return Ok(IncrementalReclaim::More);
    }
    let q = Query::select()
        .expr_as(
            Func::cust(Alias::new("length")).arg(Expr::col(Alias::new("metadata"))),
            Alias::new("size"),
        )
        .from(Alias::new("sync_manifests"))
        .and_where(Expr::col(Alias::new("namespace")).eq(ns.clone()))
        .and_where(Expr::col(Alias::new("digest")).eq(value.clone()))
        .to_owned();
    let size = u64::try_from(
        tx.query_one(&q)
            .await?
            .ok_or_else(|| err("missing reclaiming header"))?
            .try_get_by_index::<i64>(0)?,
    )
    .map_err(|_| err("invalid manifest metadata size"))?
    .checked_add(112)
    .ok_or_else(|| err("reclamation byte overflow"))?;
    if used_bytes.checked_add(size).is_none_or(|n| n > max_bytes) {
        if remaining == max_rows {
            return Err(err("reclamation byte budget too small"));
        }
        return Ok(IncrementalReclaim::More);
    }
    let q = Query::delete()
        .from_table(Alias::new("sync_manifests"))
        .and_where(Expr::col(Alias::new("namespace")).eq(ns))
        .and_where(Expr::col(Alias::new("digest")).eq(value))
        .and_where(Expr::col(Alias::new("kind")).eq(8_i64))
        .to_owned();
    if tx.execute(&q).await?.rows_affected() != 1 {
        return Err(err("reclaim header changed"));
    }
    Ok(IncrementalReclaim::Deleted)
}
