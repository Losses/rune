//! Background maintenance must compress legacy candidate bodies on its own
//! and still reach a read-only idle state afterwards.
use anyhow::Result;
use database::sync::Maintenance;
use database::sync::model::*;
use database::test_fixtures::causal_library as support;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use support::{SqlLibrary, key};
use uuid::Uuid;

const LEGACY_SQL: &str = "SELECT 1 FROM sync_candidates \
     WHERE substr(body, 1, 4) != X'52534301' AND length(body) > 128 \
     AND length(body) <= 65536 LIMIT 1";

async fn legacy_row(db: &DatabaseConnection) -> Result<bool> {
    Ok(db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            LEGACY_SQL,
        ))
        .await?
        .is_some())
}

#[tokio::test]
async fn background_maintenance_compresses_legacy_bodies_then_idles() -> Result<()> {
    let local = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    for index in 0..3u128 {
        let id = Uuid::from_u128(50000 + index);
        let Payload::Track(mut track) = support::track() else {
            unreachable!()
        };
        track.metadata[0].value = format!("Legacy track {index}");
        local
            .peer
            .write_local(key(Collection::Tracks, id), Some(Payload::Track(track)))
            .await?;
    }
    let rows = local
        .db
        .query_all_raw(Statement::from_string(
            local.db.get_database_backend(),
            "SELECT collection, writer, counter, body FROM sync_candidates",
        ))
        .await?;
    assert!(!rows.is_empty());
    for row in rows {
        let collection: Vec<u8> = row.try_get_by_index(0)?;
        let writer: Vec<u8> = row.try_get_by_index(1)?;
        let counter: i64 = row.try_get_by_index(2)?;
        let stored: Vec<u8> = row.try_get_by_index(3)?;
        let raw = sync_orm::body_codec::decode(&stored)?;
        assert!(raw.len() > 128, "fixture body too small to compress");
        local
            .db
            .execute_raw(Statement::from_sql_and_values(
                local.db.get_database_backend(),
                "UPDATE sync_candidates SET body = ? \
                 WHERE collection = ? AND writer = ? AND counter = ?",
                [raw.into(), collection.into(), writer.into(), counter.into()],
            ))
            .await?;
    }
    assert!(legacy_row(&local.db).await?);
    let mut state = Maintenance::default();
    let mut idled = false;
    for _ in 0..128 {
        if !local.sync_store.maintain(&mut state).await? {
            idled = true;
            break;
        }
    }
    assert!(
        !legacy_row(&local.db).await?,
        "background maintenance left legacy bodies uncompressed"
    );
    assert!(idled, "maintenance never reached the read-only idle state");
    Ok(())
}

#[tokio::test]
async fn incompressible_legacy_bodies_still_reach_idle() -> Result<()> {
    let local = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let Payload::Track(track) = support::track() else {
        unreachable!()
    };
    local
        .peer
        .write_local(
            key(Collection::Tracks, Uuid::from_u128(60000)),
            Some(Payload::Track(track)),
        )
        .await?;
    let mut raw = Vec::new();
    for index in 0..10_u32 {
        raw.extend_from_slice(blake3::hash(&index.to_le_bytes()).as_bytes());
    }
    local
        .db
        .execute_raw(Statement::from_sql_and_values(
            local.db.get_database_backend(),
            "UPDATE sync_candidates SET body = ?",
            [raw.into()],
        ))
        .await?;
    assert!(legacy_row(&local.db).await?);
    let mut state = Maintenance::default();
    let mut idled = false;
    for _ in 0..128 {
        if !local.sync_store.maintain(&mut state).await? {
            idled = true;
            break;
        }
    }
    assert!(
        idled,
        "non-shrinking legacy rows must not keep maintenance writing forever"
    );
    Ok(())
}
