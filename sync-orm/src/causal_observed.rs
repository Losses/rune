//! Versioned, canonical collection-wide observed intervals.
use anyhow::{Result, ensure};
use sea_orm::{
    ConnectionTrait, DatabaseTransaction, ExprTrait,
    sea_query::{Alias, Condition, Expr, Order, Query},
};
use std::cmp;
use std::collections::{BTreeMap, BTreeSet};
use sync::causal;
use sync::causal::{Context, Dot};
use sync::protocol::SyncError;
use uuid::Uuid;

fn current(ns: Uuid, tag: &[u8]) -> Condition {
    Condition::all()
        .add(Expr::col(Alias::new("namespace")).eq(ns.as_bytes().to_vec()))
        .add(Expr::col(Alias::new("collection")).eq(tag.to_vec()))
        .add(Expr::col(Alias::new("removed_seq")).is_null())
}

/// Test a dot against the current collection context.
pub async fn contains_on(tx: &DatabaseTransaction, ns: Uuid, tag: &[u8], dot: Dot) -> Result<bool> {
    let q = Query::select()
        .column(Alias::new("last"))
        .from(Alias::new("sync_observed"))
        .cond_where(current(ns, tag))
        .and_where(Expr::col(Alias::new("writer")).eq(dot.writer.as_bytes().to_vec()))
        .and_where(Expr::col(Alias::new("first")).lte(i64::try_from(dot.counter)?))
        .order_by(Alias::new("first"), Order::Desc)
        .limit(1)
        .to_owned();
    Ok(tx
        .query_one(&q)
        .await?
        .map(|r| r.try_get_by_index::<i64>(0))
        .transpose()?
        .is_some_and(|last| last >= dot.counter as i64))
}

/// Test a batch of dots against the current collection context with work bounded by
/// the number of requested dots rather than the counter span between them.
pub async fn contains_batch_on(
    tx: &DatabaseTransaction,
    ns: Uuid,
    tag: &[u8],
    dots: &[Dot],
) -> Result<BTreeSet<Dot>> {
    let mut found = BTreeSet::new();
    if dots.is_empty() {
        return Ok(found);
    }
    let mut by_writer: BTreeMap<Uuid, BTreeSet<u64>> = BTreeMap::new();
    for dot in dots {
        by_writer.entry(dot.writer).or_default().insert(dot.counter);
    }
    for (writer, counters) in by_writer {
        let min_counter = *counters.first().unwrap();
        let max_counter = *counters.last().unwrap();
        // Bound the range probe to at most the requested dot count (capped at 256)
        // so sparse requests over fragmented history never materialize intervening rows.
        let range_limit = cmp::min(counters.len() as u64, 256);
        let q = Query::select()
            .columns(["first", "last"].map(Alias::new))
            .from(Alias::new("sync_observed"))
            .cond_where(current(ns, tag))
            .and_where(Expr::col(Alias::new("writer")).eq(writer.as_bytes().to_vec()))
            .and_where(Expr::col(Alias::new("first")).lte(i64::try_from(max_counter)?))
            .and_where(Expr::col(Alias::new("last")).gte(i64::try_from(min_counter)?))
            .order_by(Alias::new("first"), Order::Asc)
            .limit(range_limit + 1)
            .to_owned();
        let rows = tx.query_all(&q).await?;
        if rows.is_empty() {
            continue;
        }
        if rows.len() <= range_limit as usize {
            let mut intervals = Vec::with_capacity(rows.len());
            for row in rows {
                let first = u64::try_from(row.try_get_by_index::<i64>(0)?)?;
                let last = u64::try_from(row.try_get_by_index::<i64>(1)?)?;
                intervals.push((first, last));
            }
            for counter in counters {
                let idx = intervals.partition_point(|&(first, _)| first <= counter);
                if idx > 0 && intervals[idx - 1].1 >= counter {
                    found.insert(Dot::new(writer, counter)?);
                }
            }
        } else {
            for counter in counters {
                let dot = Dot::new(writer, counter)?;
                if contains_on(tx, ns, tag, dot).await? {
                    found.insert(dot);
                }
            }
        }
    }
    Ok(found)
}

/// Union intervals, retiring old versions and charging every changed row.
/// The caller holds the namespace writer lock and rolls back on error.
pub async fn insert_on(
    tx: &DatabaseTransaction,
    ns: Uuid,
    tag: &[u8],
    state: i64,
    context: &Context,
    budget: &mut u64,
) -> Result<bool> {
    ensure!(state >= 0, "invalid observed state");
    let intervals: Vec<(Uuid, u64, u64)> = context.intervals().collect();
    if intervals.is_empty() {
        return Ok(false);
    }

    const QUERY_CHUNK: usize = 64;
    let ns_bytes = ns.as_bytes().to_vec();
    let tag_bytes = tag.to_vec();

    // Batch-fetch all existing rows that overlap or touch any incoming interval.
    let mut by_writer: BTreeMap<Uuid, Vec<(u64, u64, i64)>> = BTreeMap::new();
    for chunk in intervals.chunks(QUERY_CHUNK) {
        let mut any_interval = Condition::any();
        for &(writer, first, last) in chunk {
            let hi = i64::try_from(cmp::min(last.saturating_add(1), causal::MAX_DOT_COUNTER))?;
            let lo = i64::try_from(first.saturating_sub(1))?;
            any_interval = any_interval.add(
                Condition::all()
                    .add(Expr::col(Alias::new("writer")).eq(writer.as_bytes().to_vec()))
                    .add(Expr::col(Alias::new("first")).lte(hi))
                    .add(Expr::col(Alias::new("last")).gte(lo)),
            );
        }
        let q = Query::select()
            .columns(["writer", "first", "last", "added_seq"].map(Alias::new))
            .from(Alias::new("sync_observed"))
            .cond_where(current(ns, tag))
            .cond_where(any_interval)
            .to_owned();
        for row in tx.query_all(&q).await? {
            let writer = Uuid::from_slice(&row.try_get_by_index::<Vec<u8>>(0)?)?;
            let left = u64::try_from(row.try_get_by_index::<i64>(1)?)?;
            let right = u64::try_from(row.try_get_by_index::<i64>(2)?)?;
            let added: i64 = row.try_get_by_index(3)?;
            ensure!(
                left > 0 && right >= left && added <= state,
                "invalid observed interval"
            );
            by_writer
                .entry(writer)
                .or_default()
                .push((left, right, added));
        }
    }
    for rows in by_writer.values_mut() {
        rows.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
        rows.dedup();
    }

    let mut changed = false;
    let mut to_delete: Vec<(Uuid, u64, i64)> = Vec::new();
    let mut to_update: Vec<(Uuid, u64, i64)> = Vec::new();
    let mut pending_inserts: BTreeMap<(Uuid, u64), u64> = BTreeMap::new();

    for (writer, first, last) in intervals {
        let hi = cmp::min(last.saturating_add(1), causal::MAX_DOT_COUNTER);
        let lo = first.saturating_sub(1);
        let rows = by_writer.entry(writer).or_default();
        let mut overlapping = Vec::new();
        let mut remaining = Vec::with_capacity(rows.len());
        let mut a = first;
        let mut b = last;
        for &(left, right, added) in rows.iter() {
            if left <= hi && right >= lo {
                a = cmp::min(a, left);
                b = cmp::max(b, right);
                overlapping.push((left, right, added));
            } else {
                remaining.push((left, right, added));
            }
        }
        if overlapping.len() == 1 && overlapping[0].0 <= first && overlapping[0].1 >= last {
            continue;
        }
        let charge = overlapping.len() as u64 + 1;
        *budget = budget.checked_sub(charge).ok_or(SyncError::WorkLimit)?;
        for (left, _, added) in overlapping {
            if added == state {
                if pending_inserts.remove(&(writer, left)).is_none() {
                    to_delete.push((writer, left, added));
                }
            } else {
                to_update.push((writer, left, added));
            }
        }
        remaining.push((a, b, state));
        *rows = remaining;
        pending_inserts.insert((writer, a), b);
        changed = true;
    }

    for batch in to_delete.chunks(QUERY_CHUNK) {
        let mut matches = Condition::any();
        for &(writer, left, added) in batch {
            matches = matches.add(
                Condition::all()
                    .add(Expr::col(Alias::new("writer")).eq(writer.as_bytes().to_vec()))
                    .add(Expr::col(Alias::new("first")).eq(i64::try_from(left)?))
                    .add(Expr::col(Alias::new("added_seq")).eq(added)),
            );
        }
        tx.execute(
            &Query::delete()
                .from_table(Alias::new("sync_observed"))
                .cond_where(current(ns, tag))
                .cond_where(matches)
                .to_owned(),
        )
        .await?;
    }

    for batch in to_update.chunks(QUERY_CHUNK) {
        let mut matches = Condition::any();
        for &(writer, left, added) in batch {
            matches = matches.add(
                Condition::all()
                    .add(Expr::col(Alias::new("writer")).eq(writer.as_bytes().to_vec()))
                    .add(Expr::col(Alias::new("first")).eq(i64::try_from(left)?))
                    .add(Expr::col(Alias::new("added_seq")).eq(added)),
            );
        }
        tx.execute(
            &Query::update()
                .table(Alias::new("sync_observed"))
                .value(Alias::new("removed_seq"), state)
                .cond_where(current(ns, tag))
                .cond_where(matches)
                .to_owned(),
        )
        .await?;
    }

    let inserts: Vec<((Uuid, u64), u64)> = pending_inserts.into_iter().collect();
    for batch in inserts.chunks(QUERY_CHUNK) {
        let mut insert = Query::insert();
        insert.into_table(Alias::new("sync_observed")).columns(
            [
                "namespace",
                "collection",
                "writer",
                "first",
                "last",
                "added_seq",
            ]
            .map(Alias::new),
        );
        for &((writer, a), b) in batch {
            insert.values_panic([
                ns_bytes.clone().into(),
                tag_bytes.clone().into(),
                writer.as_bytes().to_vec().into(),
                i64::try_from(a)?.into(),
                i64::try_from(b)?.into(),
                state.into(),
            ]);
        }
        tx.execute(&insert.to_owned()).await?;
    }

    Ok(changed)
}

/// Read visible intervals in exclusive writer/first order at a pinned state.
pub async fn page_at_on(
    tx: &DatabaseTransaction,
    ns: Uuid,
    tag: &[u8],
    state: i64,
    after: Option<(Uuid, u64)>,
    limit: u64,
) -> Result<Vec<(Uuid, u64, u64)>> {
    ensure!(state >= 0 && limit > 0, "invalid observed page");
    let mut q = Query::select();
    q.columns(["writer", "first", "last"].map(Alias::new))
        .from(Alias::new("sync_observed"))
        .and_where(Expr::col(Alias::new("namespace")).eq(ns.as_bytes().to_vec()))
        .and_where(Expr::col(Alias::new("collection")).eq(tag.to_vec()))
        .and_where(Expr::col(Alias::new("added_seq")).lte(state))
        .cond_where(
            Condition::any()
                .add(Expr::col(Alias::new("removed_seq")).is_null())
                .add(Expr::col(Alias::new("removed_seq")).gt(state)),
        );
    if let Some((writer, first)) = after {
        q.cond_where(
            Condition::any()
                .add(Expr::col(Alias::new("writer")).gt(writer.as_bytes().to_vec()))
                .add(
                    Condition::all()
                        .add(Expr::col(Alias::new("writer")).eq(writer.as_bytes().to_vec()))
                        .add(Expr::col(Alias::new("first")).gt(i64::try_from(first)?)),
                ),
        );
    }
    q.order_by(Alias::new("writer"), Order::Asc)
        .order_by(Alias::new("first"), Order::Asc)
        .limit(limit);
    tx.query_all(&q.to_owned())
        .await?
        .into_iter()
        .map(|row| {
            Ok((
                Uuid::from_slice(&row.try_get_by_index::<Vec<u8>>(0)?)?,
                u64::try_from(row.try_get_by_index::<i64>(1)?)?,
                u64::try_from(row.try_get_by_index::<i64>(2)?)?,
            ))
        })
        .collect()
}

/// Return current context gaps within a single inclusive interval.
pub async fn unobserved_on(
    tx: &DatabaseTransaction,
    ns: Uuid,
    tag: &[u8],
    writer: Uuid,
    a: u64,
    b: u64,
) -> Result<Vec<(u64, u64)>> {
    ensure!(a > 0 && a <= b, "invalid observed bounds");
    let q = Query::select()
        .columns(["first", "last"].map(Alias::new))
        .from(Alias::new("sync_observed"))
        .cond_where(current(ns, tag))
        .and_where(Expr::col(Alias::new("writer")).eq(writer.as_bytes().to_vec()))
        .and_where(Expr::col(Alias::new("first")).lte(i64::try_from(b)?))
        .and_where(Expr::col(Alias::new("last")).gte(i64::try_from(a)?))
        .order_by(Alias::new("first"), Order::Asc)
        .to_owned();
    let mut next = a;
    let mut gaps = Vec::new();
    for row in tx.query_all(&q).await? {
        let first = u64::try_from(row.try_get_by_index::<i64>(0)?)?;
        let last = u64::try_from(row.try_get_by_index::<i64>(1)?)?;
        if first > next {
            gaps.push((next, first - 1));
        }
        next = cmp::max(next, last.saturating_add(1));
        if next > b {
            break;
        }
    }
    if next <= b {
        gaps.push((next, b));
    }
    Ok(gaps)
}

/// Return current context gaps across a batch of inclusive intervals.
pub async fn unobserved_batch_on(
    tx: &DatabaseTransaction,
    ns: Uuid,
    tag: &[u8],
    intervals: &[(Uuid, u64, u64)],
) -> Result<Vec<(Uuid, u64, u64)>> {
    if intervals.is_empty() {
        return Ok(Vec::new());
    }
    for &(_, a, b) in intervals {
        ensure!(a > 0 && a <= b, "invalid observed bounds");
    }

    const QUERY_CHUNK: usize = 64;
    let mut by_writer: BTreeMap<Uuid, BTreeSet<(u64, u64)>> = BTreeMap::new();
    for chunk in intervals.chunks(QUERY_CHUNK) {
        let mut any_interval = Condition::any();
        for &(writer, a, b) in chunk {
            any_interval = any_interval.add(
                Condition::all()
                    .add(Expr::col(Alias::new("writer")).eq(writer.as_bytes().to_vec()))
                    .add(Expr::col(Alias::new("first")).lte(i64::try_from(b)?))
                    .add(Expr::col(Alias::new("last")).gte(i64::try_from(a)?)),
            );
        }
        let q = Query::select()
            .columns(["writer", "first", "last"].map(Alias::new))
            .from(Alias::new("sync_observed"))
            .cond_where(current(ns, tag))
            .cond_where(any_interval)
            .order_by(Alias::new("writer"), Order::Asc)
            .order_by(Alias::new("first"), Order::Asc)
            .to_owned();
        for row in tx.query_all(&q).await? {
            let writer = Uuid::from_slice(&row.try_get_by_index::<Vec<u8>>(0)?)?;
            let first = u64::try_from(row.try_get_by_index::<i64>(1)?)?;
            let last = u64::try_from(row.try_get_by_index::<i64>(2)?)?;
            by_writer.entry(writer).or_default().insert((first, last));
        }
    }

    let mut gaps = Vec::new();
    for &(writer, a, b) in intervals {
        let mut next = a;
        if let Some(rows) = by_writer.get(&writer) {
            for &(first, last) in rows {
                if first > b {
                    break;
                }
                if last < a {
                    continue;
                }
                if first > next {
                    gaps.push((writer, next, first - 1));
                }
                next = cmp::max(next, last.saturating_add(1));
                if next > b {
                    break;
                }
            }
        }
        if next <= b {
            gaps.push((writer, next, b));
        }
    }
    Ok(gaps)
}

/// Reclaim historical versions below all active state pins.
pub async fn reclaim_step_on(
    tx: &DatabaseTransaction,
    ns: Uuid,
    below_state: i64,
    limit: u64,
) -> Result<u64> {
    let q = Query::select()
        .columns(["collection", "writer", "first", "added_seq"].map(Alias::new))
        .from(Alias::new("sync_observed"))
        .and_where(Expr::col(Alias::new("namespace")).eq(ns.as_bytes().to_vec()))
        .and_where(Expr::col(Alias::new("removed_seq")).lte(below_state))
        .limit(limit)
        .to_owned();
    let rows = tx.query_all(&q).await?;
    let mut removed = 0;
    for batch in rows.chunks(100) {
        let mut matches = Condition::any();
        for row in batch {
            matches = matches.add(
                Condition::all()
                    .add(
                        Expr::col(Alias::new("collection")).eq(row.try_get_by_index::<Vec<u8>>(0)?),
                    )
                    .add(Expr::col(Alias::new("writer")).eq(row.try_get_by_index::<Vec<u8>>(1)?))
                    .add(Expr::col(Alias::new("first")).eq(row.try_get_by_index::<i64>(2)?))
                    .add(Expr::col(Alias::new("added_seq")).eq(row.try_get_by_index::<i64>(3)?)),
            );
        }
        removed += tx
            .execute(
                &Query::delete()
                    .from_table(Alias::new("sync_observed"))
                    .and_where(Expr::col(Alias::new("namespace")).eq(ns.as_bytes().to_vec()))
                    .cond_where(matches)
                    .to_owned(),
            )
            .await?
            .rows_affected();
    }
    Ok(removed)
}
