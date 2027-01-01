//! Exercise the built-in map without a pre-seeded map or model binaries.
use std::{collections::HashMap, time::Instant};

use anyhow::Result;
use chrono::{Duration, TimeZone, Utc};
use database::{
    actions::{
        history::{
            CosmosJourneyMode, CosmosMemoryIndex, CosmosNearbyIndex, CosmosPreviewCache,
            LOCAL_COSMOS_PIPELINE, MediaSourceKind, PeriodScope, RecordPlayInput, RecordingPolicy,
            decode_cosmos_soa_20b, query_cosmos_init, query_cosmos_journeys,
            query_cosmos_node_detail, query_cosmos_preview, query_cosmos_preview_cached,
            query_deep_clock, query_deep_taste, query_local_cosmos_map, query_overview_core,
            query_overview_lazy, record_playback_event,
        },
        semantic_tone::{SemanticToneFilePrediction, upsert_semantic_tone_prediction},
    },
    entities::{
        history_monthly_track_rollups as monthly, history_rollup_meta as meta,
        media_analysis_semantic_tone as tone, media_files, media_semantic_map_coords,
    },
    test_fixtures::causal_library::{SqlLibrary, local_file},
};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection,
    EntityTrait, IntoActiveModel, PaginatorTrait, QueryFilter, QueryOrder, Statement,
    TransactionTrait,
};
use uuid::Uuid;

fn piano() -> SemanticToneFilePrediction {
    SemanticToneFilePrediction {
        bpm: 92.,
        bpm_confidence: 0.8,
        feel_hz: 0.,
        key_id: 0,
        tones: HashMap::from([
            ("valence".to_owned(), 0.8),
            ("acousticness".to_owned(), 0.9),
            ("energy".to_owned(), 0.4),
        ]),
        channels: HashMap::from([("morning".to_owned(), 0.8)]),
        tags: HashMap::from([("instrument:piano".to_owned(), 0.95)]),
        embedding: vec![0.2; 64],
    }
}

async fn analyzed_file(db: &DatabaseConnection, id: i32) -> Result<media_files::Model> {
    let name = format!("legacy-{id}.flac");
    let mut file = local_file(db, id, Uuid::new_v4(), &name)
        .await?
        .into_active_model();
    file.content_hash = Set(Some(name.clone()));
    file.content_size = Set(Some(42_000));
    let track = file.update(db).await?;
    assert!(
        upsert_semantic_tone_prediction(db, id, &name, 42_000, &track.source_uuid, "v4", &piano())
            .await?
    );
    Ok(track)
}

async fn play(
    library: &SqlLibrary,
    device_id: Uuid,
    track: &media_files::Model,
    month: u32,
    day: u32,
) -> Result<()> {
    let started_at = Utc.with_ymd_and_hms(2026, month, day, 15, 0, 0).unwrap();
    record_playback_event(
        &library.db,
        &library.sync_store.record_store(),
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: track.source_uuid.clone(),
            content_hash: None,
            device_id,
            started_at,
            ended_at: started_at + Duration::seconds(120),
            local_tz_offset_min: 0,
            listened_ms: 120_000,
            track_duration_ms: 120_000,
            ended_naturally: true,
            origin: Default::default(),
            snap_title: track.file_name.clone(),
            snap_artist: String::new(),
            snap_album: String::new(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn local_nearby_preserves_the_eight_trait_controls_and_excludes_replaced_audio() -> Result<()>
{
    let library = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &library.db;
    // Seed 1 has a valid analysis without a matching tag. Each other track
    // activates just one trait in the order used by the map's controls.
    let tags = [
        "genre:ambient",
        "instrument:piano",
        "instrument:synthesizer",
        "instrument:violin",
        "mood:sad",
        "genre:lo_fi",
        "mood:acoustic",
        "mood:epic",
    ];
    for (i, tag) in std::iter::once(None).chain(tags.map(Some)).enumerate() {
        let id = i as i32 + 1;
        let track = analyzed_file(db, id).await?;
        let mut prediction = piano();
        prediction.tones.remove("acousticness");
        prediction.tags = tag.into_iter().map(|key| (key.to_owned(), 0.75)).collect();
        assert!(
            upsert_semantic_tone_prediction(
                db,
                id,
                track.content_hash.as_deref().unwrap(),
                42_000,
                &track.source_uuid,
                "v4",
                &prediction,
            )
            .await?
        );
    }
    let scope = PeriodScope::All;
    let today = Utc::now().date_naive();
    let (initial, index) = query_local_cosmos_map(db, &scope, today, 0).await?;
    let cache = CosmosPreviewCache::default();
    assert_eq!(
        query_cosmos_preview_cached(db, &scope, today, &cache, None).await?,
        initial
    );
    let standalone = CosmosNearbyIndex::load(db, &LOCAL_COSMOS_PIPELINE).await?;
    for (i, tag) in tags.into_iter().enumerate() {
        let rows = index.nearby(1, &[(i, 1)]);
        assert_eq!(rows, standalone.nearby(1, &[(i, 1)]));
        assert_eq!(rows[0].file_id, i as i32 + 2, "{tag}");
        assert!(rows[0].score > 0.99, "{tag}");
    }
    let mut replaced = media_files::Entity::find_by_id(1)
        .one(db)
        .await?
        .unwrap()
        .into_active_model();
    replaced.content_hash = Set(Some("changed".into()));
    replaced.update(db).await?;
    assert!(!index.is_current(db).await?);
    assert!(!standalone.is_current(db).await?);
    // A fresh map drops the invalid prediction while the original snapshot
    // remains stable for a ranking that may already be in flight.
    let (updated_map, updated) = query_local_cosmos_map(db, &scope, today, 0).await?;
    assert_eq!(
        query_cosmos_preview_cached(db, &scope, today, &cache, Some(&index)).await?,
        updated_map
    );
    assert_eq!(index.nearby(1, &[]).len(), 7);
    assert!(updated.is_current(db).await?);
    assert!(updated.nearby(1, &[(0, 1)]).is_empty());
    assert!(updated.nearby(2, &[]).iter().all(|r| r.file_id != 1));
    Ok(())
}

#[tokio::test]
async fn local_projection_follows_catalog_identity_even_after_a_complete_backfill() -> Result<()> {
    use media_semantic_map_coords::Entity as Map;
    let library = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &library.db;
    let track = analyzed_file(db, 1).await?;
    analyzed_file(db, 2).await?;
    let today = Utc::now().date_naive();
    let scope = PeriodScope::All;
    let (initial, index) = query_local_cosmos_map(db, &scope, today, 0).await?;
    assert!(index.is_current(db).await?);
    let mut file = track.clone().into_active_model();
    file.source_uuid = Set(Uuid::new_v4().to_string());
    let current = file.update(db).await?;
    assert!(!index.is_current(db).await?);
    // Preview sees the pending point without mutating it. Even a standalone
    // neighbor request must repair the identity before its first ranking.
    assert_eq!(query_cosmos_preview(db, &scope, today).await?, initial);
    assert_eq!(
        Map::find_by_id(1).one(db).await?.unwrap().track_uuid,
        track.source_uuid
    );
    let refreshed = CosmosNearbyIndex::load(db, &LOCAL_COSMOS_PIPELINE).await?;
    assert_eq!(refreshed.nearby(1, &[])[0].file_id, 2);
    assert_eq!(
        Map::find_by_id(1).one(db).await?.unwrap().track_uuid,
        current.source_uuid
    );
    assert!(refreshed.is_current(db).await?);

    // The analyzer may have started before a rescan. Content is unchanged,
    // so the analysis is usable, but the caller's UUID is no longer current.
    assert!(
        upsert_semantic_tone_prediction(
            db,
            1,
            &track.file_name,
            42_000,
            &track.source_uuid,
            "v4",
            &piano()
        )
        .await?
    );
    let detail = query_cosmos_node_detail(db, 1, &LOCAL_COSMOS_PIPELINE)
        .await?
        .unwrap();
    assert_eq!(detail.track_uuid, current.source_uuid);

    // The recording can also be restored after a pass that had nothing
    // projectable for this file. There is then no map row left to invalidate.
    let mut unavailable = current.into_active_model();
    unavailable.content_hash = Set(None);
    let unavailable = unavailable.update(db).await?;
    Map::delete_by_id(1).exec(db).await?;
    let incomplete = CosmosNearbyIndex::load(db, &LOCAL_COSMOS_PIPELINE).await?;
    assert!(incomplete.is_current(db).await?);
    assert!(incomplete.nearby(1, &[]).is_empty());
    let mut restored = unavailable.into_active_model();
    restored.content_hash = Set(track.content_hash);
    restored.update(db).await?;
    assert!(!incomplete.is_current(db).await?);
    let fresh = CosmosNearbyIndex::load(db, &LOCAL_COSMOS_PIPELINE).await?;
    assert_eq!(fresh.nearby(1, &[])[0].file_id, 2);
    Ok(())
}

#[tokio::test]
async fn cosmos_revision_migration_repairs_prior_mismatches_and_preserves_imports() -> Result<()> {
    use media_semantic_map_coords::Entity as Map;
    use sea_orm_migration::{MigratorTrait, SchemaManager};
    let library = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &library.db;
    let manager = SchemaManager::new(db);
    let migration = migration::Migrator::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261217_000049_track_cosmos_changes")
        .unwrap();
    let first = analyzed_file(db, 1).await?;
    let second = analyzed_file(db, 2).await?;
    let mut foreign = Map::find_by_id(2)
        .one(db)
        .await?
        .unwrap()
        .into_active_model();
    foreign.pipeline_sha256 = Set("external".repeat(8));
    let imported = foreign.update(db).await?;
    CosmosNearbyIndex::load(db, &LOCAL_COSMOS_PIPELINE).await?;
    let hooks = Statement::from_string(
        db.get_database_backend(),
        "SELECT name FROM sqlite_master WHERE type = 'trigger' AND name GLOB 'cosmos_*'",
    );
    let hook_count = db.query_all_raw(hooks.clone()).await?.len();
    assert!(hook_count > 0);
    migration.down(&manager).await?;
    assert!(db.query_all_raw(hooks.clone()).await?.is_empty());
    assert!(
        meta::Entity::find_by_id("cosmos_revision")
            .one(db)
            .await?
            .is_none()
    );
    for file in [first, second] {
        let mut renamed = file.into_active_model();
        renamed.source_uuid = Set(Uuid::new_v4().to_string());
        renamed.update(db).await?;
    }
    let marker = meta::Entity::find_by_id("cosmos_projection")
        .one(db)
        .await?
        .unwrap();
    assert_eq!(marker.value, LOCAL_COSMOS_PIPELINE.pipeline_sha256);
    // Fail late in installation, after the revision row, coverage repair
    // and map triggers were written. Retrying must start from the old state.
    db.execute_unprepared("ALTER TABLE media_analysis_semantic_tone RENAME TO hidden_tone")
        .await?;
    assert!(migration.up(&manager).await.is_err());
    assert!(db.query_all_raw(hooks.clone()).await?.is_empty());
    assert_eq!(
        meta::Entity::find_by_id("cosmos_projection")
            .one(db)
            .await?,
        Some(marker)
    );
    assert!(
        meta::Entity::find_by_id("cosmos_revision")
            .one(db)
            .await?
            .is_none()
    );
    db.execute_unprepared("ALTER TABLE hidden_tone RENAME TO media_analysis_semantic_tone")
        .await?;
    migration.up(&manager).await?;
    assert_eq!(db.query_all_raw(hooks).await?.len(), hook_count);
    let index = CosmosNearbyIndex::load(db, &LOCAL_COSMOS_PIPELINE).await?;
    assert!(index.is_current(db).await?);
    assert_eq!(
        Map::find_by_id(1).one(db).await?.unwrap().track_uuid,
        media_files::Entity::find_by_id(1)
            .one(db)
            .await?
            .unwrap()
            .source_uuid
    );
    assert_eq!(Map::find_by_id(2).one(db).await?, Some(imported));
    Ok(())
}

#[tokio::test]
async fn nearby_refreshes_for_committed_changes_and_rejects_non_finite_traits() -> Result<()> {
    use media_semantic_map_coords::Entity as Map;
    let library = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &library.db;
    for id in 1..=3 {
        analyzed_file(db, id).await?;
    }
    Map::delete_many().exec(db).await?;
    let index = CosmosNearbyIndex::load(db, &LOCAL_COSMOS_PIPELINE).await?;
    assert_eq!(index.nearby(1, &[]).len(), 2);
    let tx = db.begin().await?;
    Map::delete_by_id(2).exec(&tx).await?;
    tx.rollback().await?;
    let mut metadata = media_files::Entity::find_by_id(2)
        .one(db)
        .await?
        .unwrap()
        .into_active_model();
    metadata.file_name = Set("renamed.flac".into());
    metadata.update(db).await?;
    assert!(index.is_current(db).await?);

    // A valid 8-D header followed by a half-precision NaN. The timestamp,
    // total rows and maximum file id all stay the same across this update.
    let mut row = Map::find_by_id(2).one(db).await?.unwrap();
    row.sae_concepts_blob[4..6].copy_from_slice(&0x7e00_u16.to_le_bytes());
    let mut changed = row.into_active_model();
    changed.reset(media_semantic_map_coords::Column::SaeConceptsBlob);
    changed.update(db).await?;
    assert!(!index.is_current(db).await?);
    let clean = CosmosNearbyIndex::load(db, &LOCAL_COSMOS_PIPELINE).await?;
    assert!(clean.nearby(2, &[]).is_empty());
    // The bad trait must not erase the star from previews or their totals.
    let preview = query_cosmos_preview_cached(
        db,
        &PeriodScope::All,
        Utc::now().date_naive(),
        &CosmosPreviewCache::default(),
        Some(&clean),
    )
    .await?;
    assert_eq!(preview.total_tracks, 3);
    let matches = clean.nearby(1, &[]);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].file_id, 3);
    assert!(matches[0].score.is_finite());
    media_files::Entity::delete_by_id(3).exec(db).await?;
    assert!(!clean.is_current(db).await?);
    assert!(
        CosmosNearbyIndex::load(db, &LOCAL_COSMOS_PIPELINE)
            .await?
            .nearby(1, &[])
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn unprojectable_heads_do_not_take_a_writer_or_inflate_the_preview() -> Result<()> {
    let device = Uuid::new_v4();
    let library = SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &library.db;
    let today = Utc::now().date_naive();
    let scope = PeriodScope::All;
    for (id, json) in [(1, "{}"), (2, "not json"), (3, r#"{"energy":null}"#)] {
        let track = analyzed_file(db, id).await?;
        if id == 1 {
            play(&library, device, &track, 1, 1).await?;
        }
        let mut head = tone::Entity::find()
            .filter(tone::Column::FileId.eq(id))
            .one(db)
            .await?
            .unwrap()
            .into_active_model();
        head.tones_json = Set(json.into());
        head.update(db).await?;
    }
    query_overview_core(db, &scope, today).await?;
    media_semantic_map_coords::Entity::delete_many()
        .exec(db)
        .await?;
    meta::Entity::delete_by_id("cosmos_projection")
        .exec(db)
        .await?;
    db.execute_unprepared("PRAGMA query_only = ON").await?;
    let preview = query_cosmos_preview(db, &scope, today).await?;
    assert!(
        query_overview_lazy(db, &scope, today)
            .await?
            .sound_world_shares
            .is_empty()
    );
    assert!(
        query_deep_taste(db, &scope, today)
            .await?
            .sound_worlds
            .is_empty()
    );
    db.execute_unprepared("PRAGMA query_only = OFF").await?;
    assert_eq!((preview.total_tracks, preview.lit_tracks), (1, 1));
    assert_eq!(decode_cosmos_soa_20b(&preview.packed_soa_20b)?[0].flags, 3);
    let (map, _) = query_local_cosmos_map(db, &scope, today, 0).await?;
    assert_eq!(preview, map);
    assert_eq!(query_cosmos_preview(db, &scope, today).await?, map);
    Ok(())
}

#[tokio::test]
async fn reopened_preview_shares_only_map_membership_between_periods() -> Result<()> {
    let device = Uuid::new_v4();
    let library = SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &library.db;
    let first = analyzed_file(db, 1).await?;
    let second = analyzed_file(db, 2).await?;
    let today = Utc
        .with_ymd_and_hms(2026, 3, 1, 0, 0, 0)
        .unwrap()
        .date_naive();
    let january = PeriodScope::Month {
        year: 2026,
        month: 1,
    };
    let february = PeriodScope::Month {
        year: 2026,
        month: 2,
    };
    // Complete projection in a prior session, then start with no nearby index.
    query_local_cosmos_map(db, &PeriodScope::All, today, 0).await?;
    let cache = CosmosPreviewCache::default();
    play(&library, device, &first, 1, 15).await?;
    let jan = query_cosmos_preview_cached(db, &january, today, &cache, None).await?;
    assert_eq!(
        (jan.total_tracks, jan.lit_tracks, jan.brightest_file_id),
        (2, 1, Some(1))
    );
    play(&library, device, &second, 2, 15).await?;
    let feb = query_cosmos_preview_cached(db, &february, today, &cache, None).await?;
    assert_eq!(
        (feb.total_tracks, feb.lit_tracks, feb.brightest_file_id),
        (2, 1, Some(2))
    );
    analyzed_file(db, 3).await?;
    let added = query_cosmos_preview_cached(db, &january, today, &cache, None).await?;
    assert_eq!(added.total_tracks, 3);
    media_files::Entity::delete_by_id(3).exec(db).await?;
    assert_eq!(
        query_cosmos_preview_cached(db, &january, today, &cache, None).await?,
        jan
    );
    Ok(())
}

#[tokio::test]
async fn zero_play_rollups_neither_light_stars_nor_create_empty_stops() -> Result<()> {
    let device = Uuid::new_v4();
    let library = SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &library.db;
    let today = Utc::now().date_naive();
    let scope = PeriodScope::All;
    let first = analyzed_file(db, 1).await?;
    let second = analyzed_file(db, 2).await?;
    for track in [&first, &second] {
        play(&library, device, track, 1, 15).await?;
    }
    play(&library, device, &second, 2, 15).await?;
    query_overview_core(db, &scope, today).await?;
    // Real rollups start at one. A corrupt zero count must not be counted
    // just because a matching file exists or leave a sentinel ID in a stop.
    let changed = monthly::Entity::update_many()
        .col_expr(monthly::Column::Plays, Expr::val(0))
        .filter(monthly::Column::YearMonth.eq("2026-01"))
        .exec(db)
        .await?;
    assert_eq!(changed.rows_affected, 2);
    let (map, _) = query_local_cosmos_map(db, &scope, today, 0).await?;
    assert_eq!(query_cosmos_preview(db, &scope, today).await?, map);
    assert_eq!((map.total_tracks, map.lit_tracks), (2, 1));
    let path = query_cosmos_journeys(
        db,
        &scope,
        today,
        CosmosJourneyMode::ByMonth,
        &LOCAL_COSMOS_PIPELINE,
        0,
    )
    .await?;
    assert_eq!(path.points.len(), 1);
    assert_eq!(path.points[0].representative_file_id, 2);
    Ok(())
}

#[tokio::test]
async fn local_maps_and_months_use_measured_audio_and_listening_data() -> Result<()> {
    let device = Uuid::new_v4();
    let library = SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &library.db;
    let mut file = local_file(db, 1, Uuid::new_v4(), "piano.flac")
        .await?
        .into_active_model();
    file.content_hash = Set(Some("piano-hash".into()));
    file.content_size = Set(Some(42_000));
    let analyzed = file.update(db).await?;
    let other = local_file(db, 2, Uuid::new_v4(), "unanalysed.flac").await?;
    let prediction = piano();
    for (hash, expected) in [("stale", false), ("piano-hash", true)] {
        assert_eq!(
            upsert_semantic_tone_prediction(
                db,
                1,
                hash,
                42_000,
                &analyzed.source_uuid,
                "v4",
                &prediction
            )
            .await?,
            expected,
        );
        let detail = query_cosmos_node_detail(db, 1, &LOCAL_COSMOS_PIPELINE).await?;
        assert_eq!(detail.is_some(), expected);
        if let Some(row) = detail {
            assert_eq!(row.coords.len(), 4);
            assert_eq!(row.sector_id, "acoustic");
            assert_ne!(row.coords[0].1, row.coords[1].1);
        }
    }

    for (month, day, track) in [
        (1, 1, &other),
        (1, 23, &analyzed),
        (1, 24, &analyzed),
        (2, 12, &other),
    ] {
        play(&library, device, track, month, day).await?;
    }
    let today = Utc
        .with_ymd_and_hms(2026, 3, 1, 0, 0, 0)
        .unwrap()
        .date_naive();
    let scope = PeriodScope::Custom {
        start_date: "2026-01-15".into(),
        end_date: "2026-02-28".into(),
    };
    // Simulate a library analysed before upgrading, with all playback already
    // rolled up. Two simultaneous readers should rebuild the missing map once.
    query_overview_core(db, &scope, today).await?;
    media_semantic_map_coords::Entity::delete_by_id(1)
        .exec(db)
        .await?;
    let (sky, lazy) = tokio::try_join!(
        query_cosmos_init(db, &scope, today, &LOCAL_COSMOS_PIPELINE, 0),
        query_overview_lazy(db, &scope, today),
    )?;
    assert_eq!(lazy.sound_world_shares[0].plays, 2);
    assert_eq!(
        query_deep_clock(db, &scope, today, None)
            .await?
            .selected_hour
            .unwrap()
            .tone_profile
            .analyzed_plays,
        2
    );
    let fingerprint = CosmosMemoryIndex::pipeline_fingerprint(db, &LOCAL_COSMOS_PIPELINE).await?;
    assert_eq!(fingerprint.0, 1);
    assert_eq!((sky.total_tracks, sky.lit_tracks), (2, 2));
    assert_eq!(query_cosmos_preview(db, &scope, today).await?, sky);
    assert_eq!(sky.brightest_file_id, Some(1));
    let records = decode_cosmos_soa_20b(&sky.packed_soa_20b)?;
    assert_eq!(records[0].flags, 1);
    assert_eq!(records[1].flags, 3);
    assert_eq!(records[1].play_weight, 1);
    let taste = query_deep_taste(db, &scope, today).await?;
    assert_eq!(taste.sound_worlds[0].sector_id, "acoustic");
    assert_eq!(taste.sound_worlds[0].plays, 2);
    let idx = CosmosMemoryIndex::load(db, &LOCAL_COSMOS_PIPELINE).await?;
    assert_eq!(idx.steer(&[(1, 1)], 8)[0].file_id, 1);

    let path = query_cosmos_journeys(
        db,
        &scope,
        today,
        CosmosJourneyMode::ByMonth,
        &LOCAL_COSMOS_PIPELINE,
        0,
    )
    .await?;
    assert_eq!(path.points.len(), 2);
    // January has only analyzed track 1; February has only unanalyzed track 2.
    assert_eq!(
        path.points[0].representative_file_id,
        records[0].file_id as i32
    );
    assert_eq!(path.points[0].plays, i64::from(records[0].play_weight));
    assert_eq!(path.points[0].centroid, records[0].coords);
    assert_eq!(
        path.points[1].representative_file_id,
        records[1].file_id as i32
    );
    assert_eq!(path.points[1].plays, i64::from(records[1].play_weight));
    assert!(path.points[1].centroid.iter().all(|v| v.is_nan()));
    let mut replacement = analyzed.into_active_model();
    replacement.content_hash = Set(Some("new-recording".into()));
    replacement.update(db).await?;
    let updated = CosmosMemoryIndex::pipeline_fingerprint(db, &LOCAL_COSMOS_PIPELINE).await?;
    assert_eq!(updated.0, 0);
    // Verify both the boundary-day join and the monthly rollup join.
    for range in [&scope, &PeriodScope::All] {
        assert!(
            query_deep_taste(db, range, today)
                .await?
                .sound_worlds
                .is_empty()
        );
        assert!(
            query_overview_lazy(db, range, today)
                .await?
                .sound_world_timeline
                .is_empty()
        );
        let clock = query_deep_clock(db, range, today, None).await?;
        assert_eq!(clock.selected_hour.unwrap().tone_profile.analyzed_plays, 0);
        assert_eq!(clock.period_tone.unwrap().analyzed_plays, 0);
    }
    let sky = query_cosmos_init(db, &scope, today, &LOCAL_COSMOS_PIPELINE, 0).await?;
    let records = decode_cosmos_soa_20b(&sky.packed_soa_20b)?;
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|record| record.flags == 3));
    assert!(
        query_cosmos_node_detail(db, 1, &LOCAL_COSMOS_PIPELINE)
            .await?
            .is_none()
    );
    Ok(())
}

/// Large pre-History catalogs used to rescan the tone table on every batch.
/// Keep timings informational so CI load and storage speed cannot break this test.
#[tokio::test]
#[ignore = "100k-track backfill benchmark; run in release with --ignored --nocapture"]
async fn bench_cosmos_legacy_library_100k() -> Result<()> {
    let device = Uuid::new_v4();
    let library = SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &library.db;
    let track = analyzed_file(db, 1).await?;
    play(&library, device, &track, 1, 1).await?;
    // Duplicate a real prediction, including the current analysis version,
    // without running the per-track projection hook that new analyses use.
    db.execute_unprepared(
        "DELETE FROM media_semantic_map_coords;
         WITH RECURSIVE files(n) AS (
           SELECT 2 UNION ALL SELECT n + 1 FROM files WHERE n < 100000
         )
         INSERT INTO media_files (id, file_name, directory, extension, file_hash,
           last_modified, sample_rate, duration, source_uuid, content_hash, content_size)
         SELECT n, 'track-' || n || '.flac', '', 'flac', printf('%064x', n),
           'old', 44100, 120, printf('db137baa-ab7d-4b9f-a166-%012x', n),
           printf('%064x', n), 42000 FROM files;
         INSERT INTO media_analysis_semantic_tone (file_id, analysis_version, source_hash,
           source_size, source_uuid, model_sha256, bpm, bpm_confidence, feel_hz, key_id,
           tones_json, channels_json, tags_json, embedding_dim, embedding_blob, updated_at)
         SELECT f.id, t.analysis_version, f.content_hash, f.content_size, f.source_uuid,
           t.model_sha256, t.bpm, t.bpm_confidence, t.feel_hz, t.key_id, t.tones_json,
           t.channels_json, t.tags_json, t.embedding_dim, t.embedding_blob, t.updated_at
         FROM media_files f JOIN media_analysis_semantic_tone t ON t.file_id = 1 WHERE f.id > 1;",
    )
    .await?;
    let today = Utc::now().date_naive();
    let scope = PeriodScope::All;
    let start = Instant::now();
    let preview = query_cosmos_preview(db, &scope, today).await?;
    eprintln!("[BENCH] 100k preview {:?}", start.elapsed());
    assert_eq!((preview.total_tracks, preview.lit_tracks), (100_000, 1));
    assert_eq!(preview.brightest_file_id, Some(1));
    assert_eq!(preview.packed_soa_20b.len(), 1000 * 20);
    assert_eq!(
        media_semantic_map_coords::Entity::find().count(db).await?,
        0
    );
    for lens in [0, 1] {
        let start = Instant::now();
        let (sky, index) = query_local_cosmos_map(db, &scope, today, lens).await?;
        eprintln!("[BENCH] 100k map lens {lens} {:?}", start.elapsed());
        let start = Instant::now();
        let warm = query_cosmos_preview_cached(
            db,
            &scope,
            today,
            &CosmosPreviewCache::default(),
            Some(&index),
        )
        .await?;
        eprintln!("[BENCH] 100k warm preview {:?}", start.elapsed());
        assert_eq!(warm, preview);
        assert_eq!(sky.packed_soa_20b.len(), 100_000 * 20);
        assert_eq!(sky.brightest_file_id, preview.brightest_file_id);
        assert_eq!(
            media_semantic_map_coords::Entity::find().count(db).await?,
            100_000
        );
        let start = Instant::now();
        for seed in 1..=50 {
            let neighbors = index.nearby(seed, &[(1, 1), (7, -1)]);
            assert_eq!(neighbors.len(), 7);
            assert!(neighbors.iter().all(|other| other.file_id != seed));
        }
        eprintln!("[BENCH] 100k nearby x50 {:?}", start.elapsed());
    }
    let cache = CosmosPreviewCache::default();
    for pass in 1..=3 {
        let start = Instant::now();
        let after = query_cosmos_preview_cached(db, &scope, today, &cache, None).await?;
        eprintln!(
            "[BENCH] 100k preview after reopen #{pass} {:?}",
            start.elapsed()
        );
        assert_eq!(after, preview);
    }
    Ok(())
}

#[tokio::test]
async fn legacy_map_recovers_multiple_batches_without_plays_or_replacing_an_import() -> Result<()> {
    let library = SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &library.db;
    for id in 1..=66 {
        let track = analyzed_file(db, id).await?;
        if id == 32 {
            let mut imported = media_semantic_map_coords::Entity::find_by_id(id)
                .one(db)
                .await?
                .unwrap()
                .into_active_model();
            imported.pipeline_sha256 = Set("external".repeat(8));
            imported.update(db).await?;
            // A fresh local analysis should also leave this row untouched.
            assert!(
                upsert_semantic_tone_prediction(
                    db,
                    id,
                    &track.file_name,
                    42_000,
                    &track.source_uuid,
                    "v4",
                    &piano()
                )
                .await?
            );
        } else {
            media_semantic_map_coords::Entity::delete_by_id(id)
                .exec(db)
                .await?;
        }
    }
    // Abort the second transaction after the first 64 rows were committed.
    // Retrying must finish the missing row without touching the committed set.
    db.execute_unprepared(
        "CREATE TRIGGER interrupt_map BEFORE INSERT ON media_semantic_map_coords
         WHEN NEW.file_id = 66 BEGIN SELECT RAISE(ABORT, 'test interruption'); END",
    )
    .await?;
    let interrupted = query_cosmos_init(
        db,
        &PeriodScope::All,
        Utc::now().date_naive(),
        &LOCAL_COSMOS_PIPELINE,
        0,
    )
    .await;
    assert!(
        interrupted
            .unwrap_err()
            .to_string()
            .contains("test interruption")
    );
    db.execute_unprepared("DROP TRIGGER interrupt_map").await?;
    let committed = media_semantic_map_coords::Entity::find_by_id(1)
        .one(db)
        .await?
        .unwrap();
    assert!(
        media_semantic_map_coords::Entity::find_by_id(66)
            .one(db)
            .await?
            .is_none()
    );
    let sky = query_cosmos_init(
        db,
        &PeriodScope::All,
        Utc::now().date_naive(),
        &LOCAL_COSMOS_PIPELINE,
        0,
    )
    .await?;
    assert_eq!((sky.total_tracks, sky.lit_tracks), (65, 0));
    assert_eq!(
        media_semantic_map_coords::Entity::find_by_id(1)
            .one(db)
            .await?,
        Some(committed)
    );
    let imported = media_semantic_map_coords::Entity::find_by_id(32)
        .one(db)
        .await?
        .unwrap();
    assert_eq!(imported.pipeline_sha256, "external".repeat(8));
    Ok(())
}

#[tokio::test]
async fn overview_and_taste_limit_projection_to_their_played_tracks() -> Result<()> {
    use media_semantic_map_coords::{Column as C, Entity as Map};
    let device = Uuid::new_v4();
    let library = SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &library.db;
    let today = Utc
        .with_ymd_and_hms(2026, 4, 1, 0, 0, 0)
        .unwrap()
        .date_naive();
    let scope = PeriodScope::Custom {
        start_date: "2026-01-15".into(),
        end_date: "2026-03-15".into(),
    };
    // Two partial months, one whole month, a comparison play and one play
    // outside both ranges in a boundary month. The sixth track was never played.
    for (id, month, day) in [(1, 1, 15), (2, 2, 2), (3, 3, 15), (4, 1, 14), (5, 3, 16)] {
        let track = analyzed_file(db, id).await?;
        play(&library, device, &track, month, day).await?;
    }
    analyzed_file(db, 6).await?;
    Map::delete_many().exec(db).await?;
    meta::Entity::delete_by_id("cosmos_projection")
        .exec(db)
        .await?;

    let empty = PeriodScope::Year { year: 2018 };
    assert!(
        query_overview_lazy(db, &empty, today)
            .await?
            .sound_world_shares
            .is_empty()
    );
    assert!(
        meta::Entity::find_by_id("cosmos_projection")
            .one(db)
            .await?
            .is_none()
    );
    assert!(Map::find().one(db).await?.is_none());

    // Merely seeing the homepage preview does not build a persistent index.
    let preview = query_cosmos_preview(db, &scope, today).await?;
    assert_eq!((preview.lit_tracks, preview.total_tracks), (3, 6));
    assert_eq!(preview.packed_soa_20b.len(), 6 * 20);
    assert!(Map::find().one(db).await?.is_none());

    let (lazy, taste) = tokio::try_join!(
        query_overview_lazy(db, &scope, today),
        query_deep_taste(db, &scope, today),
    )?;
    assert_eq!(lazy.sound_world_shares, taste.sound_worlds);
    assert_eq!(lazy.sound_world_shares[0].plays, 3);
    assert_eq!(lazy.previous_sound_world_shares[0].plays, 1);
    let projected = Map::find().order_by_asc(C::FileId).all(db).await?;
    assert_eq!(
        projected.iter().map(|r| r.file_id).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );

    // A repeated read must not update timestamps or acquire a write lock.
    db.execute_unprepared("PRAGMA query_only = ON").await?;
    query_deep_taste(db, &scope, today).await?;
    db.execute_unprepared("PRAGMA query_only = OFF").await?;
    assert_eq!(
        Map::find().order_by_asc(C::FileId).all(db).await?,
        projected
    );

    let all = query_overview_lazy(db, &PeriodScope::All, today).await?;
    assert_eq!(all.sound_world_shares[0].plays, 5);
    assert!(Map::find_by_id(6).one(db).await?.is_none());
    let sky = query_cosmos_init(db, &scope, today, &LOCAL_COSMOS_PIPELINE, 0).await?;
    assert_eq!((sky.total_tracks, sky.lit_tracks), (6, 3));
    Ok(())
}

#[tokio::test]
async fn monthly_journey_centroids_exclude_unanalyzed_tracks_and_emit_nan_for_empty_buckets()
-> Result<()> {
    let device = Uuid::new_v4();
    let library = SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &library.db;
    let analyzed = analyzed_file(db, 1).await?;
    let unanalyzed = local_file(db, 2, Uuid::new_v4(), "raw.flac").await?;
    // January: 1 analyzed play + 2 unanalyzed plays.
    // February: 1 unanalyzed play only.
    play(&library, device, &analyzed, 1, 10).await?;
    play(&library, device, &unanalyzed, 1, 11).await?;
    play(&library, device, &unanalyzed, 1, 12).await?;
    play(&library, device, &unanalyzed, 2, 10).await?;

    let today = Utc
        .with_ymd_and_hms(2026, 3, 1, 0, 0, 0)
        .unwrap()
        .date_naive();
    let scope = PeriodScope::Year { year: 2026 };
    query_overview_core(db, &scope, today).await?;
    let sky = query_cosmos_init(db, &scope, today, &LOCAL_COSMOS_PIPELINE, 0).await?;
    let records = decode_cosmos_soa_20b(&sky.packed_soa_20b)?;
    let analyzed_record = records.iter().find(|r| r.file_id == 1).unwrap();

    let path = query_cosmos_journeys(
        db,
        &scope,
        today,
        CosmosJourneyMode::ByMonth,
        &LOCAL_COSMOS_PIPELINE,
        0,
    )
    .await?;
    assert_eq!(path.points.len(), 2);
    assert_eq!(path.points[0].label, "2026-01");
    assert_eq!(path.points[0].plays, 3);
    assert_eq!(path.points[0].representative_file_id, 1);
    assert_eq!(path.points[0].centroid, analyzed_record.coords);

    assert_eq!(path.points[1].label, "2026-02");
    assert_eq!(path.points[1].plays, 1);
    assert_eq!(path.points[1].representative_file_id, 2);
    assert!(path.points[1].centroid.iter().all(|v| v.is_nan()));
    Ok(())
}

#[tokio::test]
async fn upgrading_complete_or_partial_maps_retires_only_the_old_local_digest() -> Result<()> {
    use media_semantic_map_coords::Entity as Map;
    for prefix in ["", "partial:"] {
        let device = Uuid::new_v4();
        let library = SqlLibrary::new(Uuid::new_v4(), device).await?;
        let db = &library.db;
        let old = "a".repeat(64);
        let imported = "b".repeat(64);
        for id in 1..=4 {
            let track = analyzed_file(db, id).await?;
            if id != 3 {
                play(&library, device, &track, 1, 15).await?;
            }
            let mut row = Map::find_by_id(id)
                .one(db)
                .await?
                .unwrap()
                .into_active_model();
            row.pipeline_sha256 = Set(if id == 4 {
                imported.clone()
            } else {
                old.clone()
            });
            row.update(db).await?;
        }
        // The new analyzer cannot project track 2 until it is re-analyzed.
        let mut stale = tone::Entity::find()
            .filter(tone::Column::FileId.eq(2))
            .one(db)
            .await?
            .unwrap()
            .into_active_model();
        stale.analysis_version = Set(0);
        stale.update(db).await?;
        meta::ActiveModel {
            key: Set("cosmos_projection".to_owned()),
            value: Set(format!("{prefix}{old}")),
        }
        .update(db)
        .await?;
        let today = Utc
            .with_ymd_and_hms(2026, 1, 15, 0, 0, 0)
            .unwrap()
            .date_naive();
        let scope = PeriodScope::RollingDays { days: 1 };
        // Read-only preview must include obsolete-digest projectable tracks (1 and 3)
        // without mutating the database, while excluding unrelated imported coordinates (4).
        let preview = query_cosmos_preview(db, &scope, today).await?;
        // Once dirty dates are drained, a repeated preview must stay strictly read-only.
        db.execute_unprepared("PRAGMA query_only = ON").await?;
        let preview_ro = query_cosmos_preview(db, &scope, today).await?;
        db.execute_unprepared("PRAGMA query_only = OFF").await?;
        assert_eq!(preview.total_tracks, preview_ro.total_tracks);
        assert_eq!(preview.lit_tracks, preview_ro.lit_tracks);
        assert_eq!((preview.total_tracks, preview.lit_tracks), (4, 3));
        let nodes = decode_cosmos_soa_20b(&preview.packed_soa_20b)?;
        assert_eq!(nodes.len(), 4);
        assert!(
            nodes
                .iter()
                .any(|n| n.file_id == 1 && n.sector_id != u8::MAX)
        );
        assert!(
            nodes
                .iter()
                .any(|n| n.file_id == 3 && n.sector_id != u8::MAX)
        );
        assert!(
            nodes
                .iter()
                .any(|n| n.file_id == 4 && n.sector_id == u8::MAX)
        );
        assert_eq!(
            Map::find_by_id(1).one(db).await?.unwrap().pipeline_sha256,
            old
        );

        let chart = query_overview_lazy(db, &scope, today).await?;
        assert_eq!(chart.sound_world_shares[0].plays, 2);
        assert_eq!(
            Map::find_by_id(1).one(db).await?.unwrap().pipeline_sha256,
            LOCAL_COSMOS_PIPELINE.pipeline_sha256
        );
        assert!(Map::find_by_id(2).one(db).await?.is_none());
        assert!(Map::find_by_id(3).one(db).await?.is_none());
        assert_eq!(
            Map::find_by_id(4).one(db).await?.unwrap().pipeline_sha256,
            imported
        );

        let track = media_files::Entity::find_by_id(2).one(db).await?.unwrap();
        assert!(
            upsert_semantic_tone_prediction(
                db,
                2,
                &track.file_name,
                42_000,
                &track.source_uuid,
                "v4",
                &piano()
            )
            .await?
        );
        assert!(
            query_cosmos_node_detail(db, 2, &LOCAL_COSMOS_PIPELINE)
                .await?
                .is_some()
        );
        let (sky, taste) = tokio::try_join!(
            query_cosmos_init(db, &scope, today, &LOCAL_COSMOS_PIPELINE, 0),
            query_deep_taste(db, &scope, today),
        )?;
        assert_eq!(taste.sound_worlds[0].plays, 3);
        assert_eq!((sky.total_tracks, sky.lit_tracks), (4, 3));
        assert_eq!(
            Map::find_by_id(4).one(db).await?.unwrap().pipeline_sha256,
            imported
        );
    }
    Ok(())
}

#[tokio::test]
async fn empty_tone_update_deletes_only_local_projection_and_preserves_imports() -> Result<()> {
    use media_semantic_map_coords::Entity as Map;

    let device = Uuid::new_v4();
    let library = SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &library.db;
    let imported = "b".repeat(64);

    let local_track = analyzed_file(db, 1).await?;
    let imported_track = analyzed_file(db, 2).await?;
    let mut row = Map::find_by_id(2)
        .one(db)
        .await?
        .unwrap()
        .into_active_model();
    row.pipeline_sha256 = Set(imported.clone());
    row.update(db).await?;

    let mut empty = piano();
    empty.tones.clear();
    assert!(
        upsert_semantic_tone_prediction(
            db,
            1,
            &local_track.file_name,
            42_000,
            &local_track.source_uuid,
            "v4",
            &empty,
        )
        .await?
    );
    assert!(
        upsert_semantic_tone_prediction(
            db,
            2,
            &imported_track.file_name,
            42_000,
            &imported_track.source_uuid,
            "v4",
            &empty,
        )
        .await?
    );

    assert!(Map::find_by_id(1).one(db).await?.is_none());
    assert_eq!(
        Map::find_by_id(2).one(db).await?.unwrap().pipeline_sha256,
        imported
    );
    Ok(())
}
