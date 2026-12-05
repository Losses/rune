//! Bounded caller-scheduled history and immutable-object maintenance.
use anyhow::Result;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, ExprTrait, TransactionTrait,
    sea_query::{Alias, Condition, Expr, Query, SelectStatement, SimpleExpr},
};
use sync::protocol::{self as p, SyncModel};
use uuid::Uuid;
#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Revoke,
    Release,
    Floor,
    Prune,
    Rows,
    Objects,
    Compress,
}
#[derive(Clone, Default)]
pub struct Maintenance {
    namespace: Option<Uuid>,
    phase: Phase,
    objects: Option<p::Digest>,
    compress: Option<(Vec<u8>, Vec<u8>, i64)>,
    compress_swept: bool,
}
impl Maintenance {
    /// Commit one bounded unit before advancing its volatile continuation.
    pub async fn advance<M: SyncModel>(
        &mut self,
        db: &DatabaseConnection,
        identity: p::StoreIdentity,
        now_ms: i64,
    ) -> Result<()> {
        let ns = identity.namespace;
        let mut next = if self.namespace == Some(ns) {
            self.clone()
        } else {
            Self {
                namespace: Some(ns),
                ..Self::default()
            }
        };
        let tx = db.begin().await?;
        crate::causal_leases::lock_on(&tx, ns).await?;
        match next.phase {
            Phase::Revoke => {
                crate::causal_leases::revoke_expired_on(&tx, ns, now_ms, 16).await?;
                next.phase = Phase::Release;
            }
            Phase::Release => {
                let expired = Query::select()
                    .column(Alias::new("id"))
                    .from(Alias::new("sync_leases"))
                    .and_where(Expr::col(Alias::new("namespace")).eq(ns.as_bytes().to_vec()))
                    .and_where(Expr::col(Alias::new("status")).eq(2))
                    .limit(16)
                    .to_owned();
                tx.execute(
                    &Query::delete()
                        .from_table(Alias::new("sync_leases"))
                        .and_where(Expr::col(Alias::new("namespace")).eq(ns.as_bytes().to_vec()))
                        .and_where(Expr::col(Alias::new("status")).eq(2))
                        .and_where(Expr::col(Alias::new("id")).in_subquery(expired))
                        .to_owned(),
                )
                .await?;
                next.phase = Phase::Floor;
            }
            Phase::Floor => {
                crate::causal_compaction::maintenance_step_on::<M>(&tx, ns, 64, 64, 1024 * 1024)
                    .await?;
                next.phase = Phase::Prune;
            }
            Phase::Prune => {
                crate::causal_compaction::prune_history_step_on(&tx, ns, 64).await?;
                next.phase = Phase::Rows;
            }
            Phase::Rows => {
                crate::causal_compaction::reclaim_rows_step_on(&tx, ns, 64).await?;
                next.phase = Phase::Objects;
            }
            Phase::Objects => {
                let step =
                    crate::causal_gc::step_on(&tx, ns, next.objects, 16, 64, 1024 * 1024).await?;
                next.objects = if step.done { None } else { step.next };
                next.phase = Phase::Compress;
            }
            Phase::Compress => {
                let step = crate::causal_candidates::compress_legacy_step_on(
                    &tx,
                    ns,
                    next.compress.clone(),
                    64,
                )
                .await?;
                next.compress = if step.done { None } else { step.next };
                // A completed scan proves any remaining legacy rows do not shrink,
                // so the probe must stop reporting them or idle passes never rest.
                next.compress_swept |= step.done;
                next.phase = Phase::Revoke;
            }
        }
        tx.commit().await?;
        *self = next;
        Ok(())
    }

    /// Whether any phase can still change rows, read without the namespace lock.
    /// False lets a caller skip [Self::advance] and the write transaction it opens.
    pub async fn pending_work(
        &self,
        db: &DatabaseConnection,
        ns: Uuid,
        now_ms: i64,
    ) -> Result<bool> {
        if self.namespace != Some(ns) || self.objects.is_some() || self.compress.is_some() {
            return Ok(true);
        }
        let namespace = ns.as_bytes().to_vec();
        let Some(meta) = db
            .query_one(
                &Query::select()
                    .columns(["head", "history_floor", "state_seq"].map(Alias::new))
                    .from(Alias::new("sync_meta"))
                    .and_where(Expr::col(Alias::new("namespace")).eq(namespace.clone()))
                    .to_owned(),
            )
            .await?
        else {
            return Ok(true);
        };
        let head: i64 = meta.try_get_by_index(0)?;
        let floor: i64 = meta.try_get_by_index(1)?;
        if floor != head {
            return Ok(true);
        }
        // Both reclaim phases pin at or below state_seq, so testing state_seq alone
        // never hides a row they would remove.
        let state: i64 = meta.try_get_by_index(2)?;
        let mut pending = Condition::any()
            .add(probe(
                "sync_leases",
                &namespace,
                Condition::all()
                    .add(Expr::col(Alias::new("status")).ne(2))
                    .add(Expr::col(Alias::new("expires_at_ms")).lte(now_ms)),
            ))
            .add(probe(
                "sync_leases",
                &namespace,
                Condition::all().add(Expr::col(Alias::new("status")).eq(2)),
            ))
            .add(probe(
                "sync_journal",
                &namespace,
                Condition::all().add(Expr::col(Alias::new("sequence")).lte(floor)),
            ))
            .add(probe(
                "sync_observed",
                &namespace,
                Condition::all().add(Expr::col(Alias::new("removed_seq")).lte(state)),
            ))
            .add(probe(
                "sync_candidates",
                &namespace,
                Condition::any()
                    .add(Expr::col(Alias::new("live_until")).lte(state))
                    .add(
                        Condition::all()
                            .add(Expr::col(Alias::new("live_from")).is_null())
                            .add(Expr::col(Alias::new("retention_seq")).lte(state)),
                    ),
            ))
            .add(Expr::exists(unrooted_manifests(&namespace)));
        if !self.compress_swept {
            pending = pending.add(probe(
                "sync_candidates",
                &namespace,
                Condition::all().add(crate::body_codec::legacy_scan_expr()),
            ));
        }
        Ok(db
            .query_one(
                &Query::select()
                    .expr(Expr::val(1))
                    .from(Alias::new("sync_meta"))
                    .and_where(Expr::col(Alias::new("namespace")).eq(namespace))
                    .cond_where(pending)
                    .limit(1)
                    .to_owned(),
            )
            .await?
            .is_some())
    }
}

fn probe(table: &str, namespace: &[u8], condition: Condition) -> SimpleExpr {
    Expr::exists(
        Query::select()
            .expr(Expr::val(1))
            .from(Alias::new(table))
            .and_where(Expr::col(Alias::new("namespace")).eq(namespace.to_vec()))
            .cond_where(condition)
            .limit(1)
            .to_owned(),
    )
}

/// The manifests the object phase can still claim: a reclaiming marker left by a
/// crash, or one no journal event, unrevoked lease, or parent edge holds.
fn unrooted_manifests(namespace: &[u8]) -> SelectStatement {
    let digest = Expr::col((Alias::new("m"), Alias::new("digest")));
    let mut unrooted = Condition::all();
    for (table, column) in [
        ("sync_journal", "event_manifest"),
        ("sync_leases", "retained_root"),
        ("sync_manifest_edges", "child_manifest"),
    ] {
        let mut reference = Query::select();
        reference
            .expr(Expr::val(1))
            .from(Alias::new(table))
            .and_where(Expr::col(Alias::new("namespace")).eq(namespace.to_vec()))
            .and_where(Expr::col(Alias::new(column)).eq(digest.clone()));
        if table == "sync_leases" {
            reference.and_where(Expr::col(Alias::new("status")).ne(2));
        }
        unrooted = unrooted.add(Expr::not_exists(reference.to_owned()));
    }
    Query::select()
        .expr(Expr::val(1))
        .from_as(Alias::new("sync_manifests"), Alias::new("m"))
        .and_where(Expr::col(Alias::new("namespace")).eq(namespace.to_vec()))
        .cond_where(
            Condition::any()
                .add(Expr::col(Alias::new("kind")).eq(8))
                .add(unrooted),
        )
        .limit(1)
        .to_owned()
}
