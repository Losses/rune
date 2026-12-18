//! Comprehensive integration tests for the Rune History backend (Phase B).

use anyhow::Result;
use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use database::actions::history::{
    ActiveCosmosPipeline, ArtistGrouping, COSMOS_SOA_RECORD_BYTES, ComparableRange,
    CosmosJourneyMode, CosmosMemoryIndex, CosmosNearbyIndex, CosmosSoaNode, HistoryEntityKind,
    HistoryEntityRef, MediaSourceKind, PeriodScope, PlayOutcome, PlaySourceContext, PlaybackOrigin,
    RecordPlayInput, RecordingPolicy, UpsertCosmosCoordsInput, canonical_track_key,
    classify_outcome, compute_pipeline_sha256, decode_coords_blob, decode_cosmos_soa_20b,
    decode_hourly_plays, decode_neighbors_blob, decode_sae_concepts_blob,
    decode_sae_top_atoms_blob, decode_source_counts, delete_playback_event,
    delete_playback_events_in_range, drain_all_dirty_dates_chunked, encode_coords_blob,
    encode_cosmos_soa_20b, encode_hourly_plays, encode_neighbors_blob, encode_sae_concepts_blob,
    encode_sae_top_atoms_blob, encode_source_counts, query_artist_leaders, query_cosmos_init,
    query_cosmos_journeys, query_cosmos_node_detail, query_cosmos_preview, query_cosmos_routes,
    query_deep_activity, query_deep_calendar, query_deep_clock, query_deep_habits,
    query_deep_taste, query_deep_top_charts, query_entity_flyout, query_history_diagnostics,
    query_jump_list, query_overview_core, query_overview_lazy, query_timeline_page,
    record_playback_event, upsert_cosmos_coords,
};
use database::entities::{
    audio_artists, history_daily_rollups, history_dirty_dates, history_monthly_track_rollups,
    history_sessions, media_analysis_semantic_tone, media_cover_art, media_file_stats, media_files,
    media_semantic_map_coords, playback_history_events, portable_albums, portable_artists,
    track_album_sources,
};
use database::sync::model::{Collection, ObjectKey, RuneModel};
use database::test_fixtures::causal_library as support;
use rust_decimal::Decimal;
use sea_orm::sea_query::{Alias, Expr, ExprTrait, OnConflict, Query};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    Statement, TransactionTrait,
};
use uuid::Uuid;

async fn explain_plan(db: &DatabaseConnection, sql: &str) -> Result<String> {
    // RAW SQL JUSTIFICATION: SQLite `EXPLAIN QUERY PLAN` has no SeaORM/SeaQuery builder and is test-only.
    let rows = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            format!("EXPLAIN QUERY PLAN {sql}"),
        ))
        .await?;
    let mut lines = Vec::new();
    for row in rows {
        let detail: String = row.try_get_by_index(3)?;
        lines.push(detail);
    }
    Ok(lines.join("\n"))
}

async fn seed_local_track(
    db: &DatabaseConnection,
    track_uuid: Uuid,
    title: &str,
    artists: &[(Uuid, &str)],
    album: Option<(Uuid, &str)>,
    cover_uuid: Option<Uuid>,
    release_year: Option<&str>,
) -> Result<i32> {
    if let Some(cov) = cover_uuid {
        let exists = media_cover_art::Entity::find()
            .filter(media_cover_art::Column::SourceUuid.eq(cov.to_string()))
            .one(db)
            .await?;
        if exists.is_none() {
            media_cover_art::Entity::insert(media_cover_art::ActiveModel {
                file_hash: Set(format!("hash-{cov}")),
                binary: Set(vec![1, 2, 3]),
                local_available: Set(true),
                source_uuid: Set(cov.to_string()),
                ..Default::default()
            })
            .exec_without_returning(db)
            .await?;
        }
    }

    media_files::Entity::insert(media_files::ActiveModel {
        file_name: Set(format!("{title}.flac")),
        directory: Set("/music".to_owned()),
        extension: Set("flac".to_owned()),
        file_hash: Set(format!("fhash-{track_uuid}")),
        last_modified: Set("2026-01-01".to_owned()),
        cover_art_uuid: Set(cover_uuid.map(|u| u.to_string())),
        sample_rate: Set(44100),
        duration: Set(Decimal::from(200)),
        local_available: Set(true),
        source_uuid: Set(track_uuid.to_string()),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;

    let file = media_files::Entity::find()
        .filter(media_files::Column::SourceUuid.eq(track_uuid.to_string()))
        .one(db)
        .await?
        .expect("inserted media file");

    let alb_id_for_meta = album
        .map(|(u, _)| u.to_string())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let disc_id = format!("disc-{alb_id_for_meta}-1");
    let rec_id = Uuid::new_v4().to_string();
    let backend = db.get_database_backend();

    let ins_edition = Query::insert()
        .into_table(Alias::new("music_metadata_editions"))
        .columns([
            Alias::new("id"),
            Alias::new("directory_path"),
            Alias::new("needs_review"),
        ])
        .values_panic([
            alb_id_for_meta.clone().into(),
            "/music".into(),
            0_i32.into(),
        ])
        .on_conflict(OnConflict::column(Alias::new("id")).do_nothing().to_owned())
        .to_owned();
    db.execute_raw(backend.build(&ins_edition)).await?;

    let ins_disc = Query::insert()
        .into_table(Alias::new("music_metadata_discs"))
        .columns([
            Alias::new("id"),
            Alias::new("album_id"),
            Alias::new("disc_number"),
        ])
        .values_panic([disc_id.clone().into(), alb_id_for_meta.into(), 1_i32.into()])
        .on_conflict(OnConflict::column(Alias::new("id")).do_nothing().to_owned())
        .to_owned();
    db.execute_raw(backend.build(&ins_disc)).await?;

    let ins_rec = Query::insert()
        .into_table(Alias::new("music_metadata_recordings"))
        .columns([Alias::new("id")])
        .values_panic([rec_id.clone().into()])
        .to_owned();
    db.execute_raw(backend.build(&ins_rec)).await?;

    let ins_audio = Query::insert()
        .into_table(Alias::new("music_metadata_audio"))
        .columns([
            Alias::new("file_id"),
            Alias::new("id"),
            Alias::new("disc_id"),
            Alias::new("recording_id"),
            Alias::new("title"),
            Alias::new("track_title_key"),
            Alias::new("import_date"),
            Alias::new("release_date"),
            Alias::new("original_release_date"),
        ])
        .values_panic([
            file.id.into(),
            track_uuid.to_string().into(),
            disc_id.into(),
            rec_id.into(),
            title.into(),
            title.to_lowercase().into(),
            "2026-01-01".into(),
            release_year.map(str::to_owned).into(),
            release_year.map(str::to_owned).into(),
        ])
        .to_owned();
    db.execute_raw(backend.build(&ins_audio)).await?;

    for &(artist_uuid, artist_name) in artists {
        if portable_artists::Entity::find()
            .filter(portable_artists::Column::SourceUuid.eq(artist_uuid.to_string()))
            .one(db)
            .await?
            .is_none()
        {
            portable_artists::Entity::insert(portable_artists::ActiveModel {
                name: Set(artist_name.to_owned()),
                group: Set("A".to_owned()),
                source_uuid: Set(artist_uuid.to_string()),
                ..Default::default()
            })
            .exec_without_returning(db)
            .await?;
        }
        audio_artists::Entity::insert(audio_artists::ActiveModel {
            track_uuid: Set(track_uuid.to_string()),
            artist_uuid: Set(artist_uuid.to_string()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
    }

    if let Some((album_uuid, album_name)) = album {
        if portable_albums::Entity::find()
            .filter(portable_albums::Column::SourceUuid.eq(album_uuid.to_string()))
            .one(db)
            .await?
            .is_none()
        {
            portable_albums::Entity::insert(portable_albums::ActiveModel {
                name: Set(album_name.to_owned()),
                group: Set("A".to_owned()),
                source_uuid: Set(album_uuid.to_string()),
                ..Default::default()
            })
            .exec_without_returning(db)
            .await?;
        }
        track_album_sources::Entity::insert(track_album_sources::ActiveModel {
            track_uuid: Set(track_uuid.to_string()),
            track_number: Set(Some(1)),
            album_uuid: Set(album_uuid.to_string()),
            source_uuid: Set(track_uuid.to_string()),
            ..Default::default()
        })
        .exec_without_returning(db)
        .await?;
    }

    Ok(file.id)
}

#[test]
fn comparable_range_ytd_mtd_leap_year_and_week_alignment() -> Result<()> {
    // Leap-year YTD: 2024-02-29 -> previous 2023-01-01..=2023-02-28
    let leap_ytd = ComparableRange::resolve(
        &PeriodScope::Year { year: 2024 },
        NaiveDate::from_ymd_opt(2024, 2, 29).unwrap(),
    )?;
    assert_eq!(leap_ytd.current.as_ref().unwrap().start_date, "2024-01-01");
    assert_eq!(leap_ytd.current.as_ref().unwrap().end_date, "2024-02-29");
    assert_eq!(leap_ytd.previous.as_ref().unwrap().start_date, "2023-01-01");
    assert_eq!(leap_ytd.previous.as_ref().unwrap().end_date, "2023-02-28");

    // Month-end clamping: 2026-03-31 -> previous 2026-02-01..=2026-02-28
    let march_mtd = ComparableRange::resolve(
        &PeriodScope::Month {
            year: 2026,
            month: 3,
        },
        NaiveDate::from_ymd_opt(2026, 3, 31).unwrap(),
    )?;
    assert_eq!(march_mtd.current.as_ref().unwrap().end_date, "2026-03-31");
    assert_eq!(
        march_mtd.previous.as_ref().unwrap().start_date,
        "2026-02-01"
    );
    assert_eq!(march_mtd.previous.as_ref().unwrap().end_date, "2026-02-28");

    // Leap-year March 31 -> previous Feb 29
    let leap_march_mtd = ComparableRange::resolve(
        &PeriodScope::Month {
            year: 2024,
            month: 3,
        },
        NaiveDate::from_ymd_opt(2024, 3, 31).unwrap(),
    )?;
    assert_eq!(
        leap_march_mtd.previous.as_ref().unwrap().end_date,
        "2024-02-29"
    );

    // ISO Mon-Sun week alignment (given Wednesday 2026-12-16)
    let full_week = ComparableRange::resolve(
        &PeriodScope::Week {
            iso_week_start: "2026-12-16".to_owned(),
        },
        NaiveDate::from_ymd_opt(2026, 12, 25).unwrap(),
    )?;
    assert_eq!(full_week.current.as_ref().unwrap().start_date, "2026-12-14");
    assert_eq!(full_week.current.as_ref().unwrap().end_date, "2026-12-20");
    assert_eq!(
        full_week.previous.as_ref().unwrap().start_date,
        "2026-12-07"
    );
    assert_eq!(full_week.previous.as_ref().unwrap().end_date, "2026-12-13");

    // Canonical track keys & lossy parsers
    assert!(
        canonical_track_key(MediaSourceKind::Independent, "/tmp/a.flac", None).starts_with("ind:")
    );
    assert!(
        canonical_track_key(MediaSourceKind::Online, "https://example.com/a.mp3", None)
            .starts_with("url:")
    );
    assert_eq!(
        canonical_track_key(MediaSourceKind::Service, "sub1", Some("tr9")),
        "svc:sub1:tr9"
    );
    assert_eq!(
        PlayOutcome::from_str_lossy("future_outcome"),
        PlayOutcome::Partial
    );
    assert_eq!(
        PlaySourceContext::from_str_lossy("future_ctx"),
        PlaySourceContext::Unknown
    );
    Ok(())
}

#[test]
fn cosmos_4byte_aligned_blobs_roundtrip_over_255_entries() -> Result<()> {
    let count = 300_usize;

    // 1. coords_blob (300 entries > 255)
    let coords: Vec<(u8, [f32; 3])> = (0..count)
        .map(|i| ((i % 251) as u8, [i as f32 * 0.1, -0.5, i as f32 * 0.25]))
        .collect();
    let coords_raw = encode_coords_blob(&coords)?;
    assert_eq!(coords_raw.len() % 4, 0);
    assert_eq!(decode_coords_blob(&coords_raw)?, coords);

    // 2. sae_top_atoms_blob (300 entries > 255)
    let atoms: Vec<(u16, f32)> = (0..count)
        .map(|i| (i as u16, (i as f32 + 1.0) / 300.0))
        .collect();
    let atoms_raw = encode_sae_top_atoms_blob(&atoms)?;
    assert_eq!(atoms_raw.len() % 4, 0);
    assert_eq!(decode_sae_top_atoms_blob(&atoms_raw)?, atoms);

    // 3. sae_concepts_blob (odd count = 301 > 255 to verify 4-byte padding & f16 accuracy)
    let concepts: Vec<f32> = (0..301).map(|i| ((i as f32) - 150.0) / 100.0).collect();
    let concepts_raw = encode_sae_concepts_blob(&concepts)?;
    assert_eq!(concepts_raw.len() % 4, 0);
    let decoded_concepts = decode_sae_concepts_blob(&concepts_raw)?;
    assert_eq!(decoded_concepts.len(), 301);
    for (orig, dec) in concepts.iter().zip(&decoded_concepts) {
        assert!((orig - dec).abs() < 0.01, "f16 mismatch: {orig} vs {dec}");
    }

    // 4. neighbors_blob (300 entries > 255)
    let neighbors: Vec<(u32, u16)> = (0..count)
        .map(|i| (i as u32 + 1000, ((i * 200) % 65535) as u16))
        .collect();
    let neighbors_raw = encode_neighbors_blob(&neighbors)?;
    assert_eq!(neighbors_raw.len() % 4, 0);
    assert_eq!(decode_neighbors_blob(&neighbors_raw)?, neighbors);

    // 5. Daily blobs & 20B SoA
    let mut hours = [0_u32; 24];
    hours[9] = 12;
    hours[23] = 4;
    assert_eq!(decode_hourly_plays(&encode_hourly_plays(&hours)), hours);

    let mut srcs = [(0_u32, 0_u32); 7];
    srcs[0] = (10, 8);
    srcs[3] = (5, 4);
    assert_eq!(decode_source_counts(&encode_source_counts(&srcs)), srcs);

    let soa_nodes = vec![
        CosmosSoaNode {
            file_id: 7,
            sector_id: 2,
            coords: [1.0, -2.0, 3.5],
            flags: 1,
            play_weight: 42,
        },
        CosmosSoaNode {
            file_id: 8,
            sector_id: 5,
            coords: [0.0, 0.25, -0.75],
            flags: 0,
            play_weight: 0,
        },
    ];
    let packed = encode_cosmos_soa_20b(&soa_nodes);
    assert_eq!(packed.len(), 2 * COSMOS_SOA_RECORD_BYTES);
    assert_eq!(decode_cosmos_soa_20b(&packed)?, soa_nodes);

    let sha_a = compute_pipeline_sha256("m1", "p1", "s1", "c1", "v1");
    let sha_b = compute_pipeline_sha256("m1", "p1", "s1", "c1", "v2");
    assert_eq!(sha_a.len(), 64);
    assert_ne!(sha_a, sha_b);
    Ok(())
}

#[tokio::test]
async fn explain_query_plan_hits_all_covering_indexes() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;

    let plan_date = explain_plan(
        db,
        "SELECT local_date, started_at FROM playback_history_events WHERE local_date >= '2026-01-01' AND local_date <= '2026-12-31'",
    )
    .await?;
    assert!(
        plan_date.contains("idx_phe_date_started"),
        "expected idx_phe_date_started, got: {plan_date}"
    );

    let plan_hour = explain_plan(
        db,
        "SELECT track_key, COUNT(*) FROM playback_history_events WHERE local_hour = 21 AND local_date >= '2026-01-01' AND local_date <= '2026-12-31' GROUP BY track_key",
    )
    .await?;
    assert!(
        plan_hour.contains("idx_phe_hour_date_track") && plan_hour.contains("COVERING"),
        "expected covering idx_phe_hour_date_track, got: {plan_hour}"
    );

    let plan_skipped = explain_plan(
        db,
        "SELECT listened_ms, track_duration_ms FROM playback_history_events WHERE outcome = 'skipped' AND local_date >= '2026-01-01' AND local_date <= '2026-12-31'",
    )
    .await?;
    assert!(
        plan_skipped.contains("idx_phe_skipped_date") && plan_skipped.contains("COVERING"),
        "expected covering idx_phe_skipped_date, got: {plan_skipped}"
    );

    let plan_hmtr = explain_plan(
        db,
        "SELECT track_key, MIN(first_local_date) FROM history_monthly_track_rollups WHERE track_key IN ('a','b') GROUP BY track_key",
    )
    .await?;
    assert!(
        plan_hmtr.contains("idx_hmtr_track_cov") && plan_hmtr.contains("COVERING"),
        "expected covering idx_hmtr_track_cov, got: {plan_hmtr}"
    );

    let plan_sessions = explain_plan(
        db,
        "SELECT session_id, listened_ms FROM history_sessions WHERE local_date >= '2026-01-01' AND local_date <= '2026-12-31' ORDER BY listened_ms DESC",
    )
    .await?;
    assert!(
        plan_sessions.contains("idx_hs_date_duration"),
        "expected idx_hs_date_duration, got: {plan_sessions}"
    );

    let plan_hdr = explain_plan(
        db,
        "SELECT local_date FROM history_daily_rollups WHERE local_year = 2026 ORDER BY local_date DESC",
    )
    .await?;
    assert!(
        plan_hdr.contains("idx_hdr_year_month"),
        "expected idx_hdr_year_month, got: {plan_hdr}"
    );

    let plan_msmc_pipe = explain_plan(
        db,
        "SELECT file_id FROM media_semantic_map_coords WHERE pipeline_sha256 = 'abc' AND projection_version = 1 AND taxonomy_version = 1",
    )
    .await?;
    assert!(
        plan_msmc_pipe.contains("idx_msmc_pipeline"),
        "expected idx_msmc_pipeline, got: {plan_msmc_pipe}"
    );

    let plan_msmc_sec = explain_plan(
        db,
        "SELECT track_uuid, sector_id FROM media_semantic_map_coords WHERE track_uuid >= 'a'",
    )
    .await?;
    assert!(
        plan_msmc_sec.contains("idx_msmc_track_sector") && plan_msmc_sec.contains("COVERING"),
        "expected covering idx_msmc_track_sector, got: {plan_msmc_sec}"
    );

    let plan_mast = explain_plan(
        db,
        "SELECT file_id, analysis_version, bpm, tones_json FROM media_analysis_semantic_tone WHERE file_id IN (1, 2)",
    )
    .await?;
    assert!(
        plan_mast.contains("idx_mast_file_ver_tone") && plan_mast.contains("COVERING"),
        "expected covering idx_mast_file_ver_tone, got: {plan_mast}"
    );

    // Regression assertions on actual SeaORM-generated SQL statements for Round 2 fixes
    use sea_orm::{JoinType, QuerySelect, QueryTrait};
    let backend = db.get_database_backend();
    async fn explain_statement(db: &DatabaseConnection, stmt: Statement) -> Result<String> {
        // RAW SQL JUSTIFICATION: SQLite `EXPLAIN QUERY PLAN` has no SeaORM/SeaQuery builder and is test-only.
        let sql = format!("EXPLAIN QUERY PLAN {}", stmt.sql);
        let rows = db
            .query_all_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                sql,
                stmt.values.map(|v| v.0).unwrap_or_default(),
            ))
            .await?;
        let mut lines = Vec::new();
        for row in rows {
            let detail: String = row.try_get_by_index(3)?;
            lines.push(detail);
        }
        Ok(lines.join("\n"))
    }

    // 1. aggregate_track_plays_hybrid (All Time): covering idx_hmtr_track_cov, zero temp B-tree
    let plan_hmtr_all = explain_statement(
        db,
        history_monthly_track_rollups::Entity::find()
            .select_only()
            .column(history_monthly_track_rollups::Column::TrackKey)
            .expr_as(
                sea_orm::sea_query::Func::sum(Expr::col(
                    history_monthly_track_rollups::Column::Plays,
                )),
                "plays",
            )
            .expr_as(
                sea_orm::sea_query::Func::sum(Expr::col(
                    history_monthly_track_rollups::Column::ListenedMs,
                )),
                "listened_ms",
            )
            .group_by(history_monthly_track_rollups::Column::TrackKey)
            .build(backend),
    )
    .await?;
    assert!(
        plan_hmtr_all.contains("idx_hmtr_track_cov")
            && plan_hmtr_all.contains("COVERING")
            && !plan_hmtr_all.contains("TEMP B-TREE"),
        "expected covering idx_hmtr_track_cov with no temp B-tree, got: {plan_hmtr_all}"
    );

    // 2. query_deep_activity session durations (All Time): covering idx_hs_date_duration, zero temp B-tree
    let plan_hs_dur = explain_statement(
        db,
        history_sessions::Entity::find()
            .select_only()
            .column(history_sessions::Column::ListenedMs)
            .build(backend),
    )
    .await?;
    assert!(
        plan_hs_dur.contains("idx_hs_date_duration")
            && plan_hs_dur.contains("COVERING")
            && !plan_hs_dur.contains("TEMP B-TREE"),
        "expected covering idx_hs_date_duration with no temp B-tree, got: {plan_hs_dur}"
    );

    // 3. query_deep_taste monthly Sound World SQL JOIN: covering idx_msmc_track_sector
    let plan_taste_join = explain_statement(
        db,
        history_monthly_track_rollups::Entity::find()
            .select_only()
            .column(history_monthly_track_rollups::Column::YearMonth)
            .column_as(
                Expr::col((
                    media_semantic_map_coords::Entity,
                    media_semantic_map_coords::Column::SectorId,
                )),
                "sector_id",
            )
            .expr_as(
                sea_orm::sea_query::Func::sum(Expr::col((
                    history_monthly_track_rollups::Entity,
                    history_monthly_track_rollups::Column::Plays,
                ))),
                "plays",
            )
            .join(
                JoinType::InnerJoin,
                history_monthly_track_rollups::Entity::belongs_to(
                    media_semantic_map_coords::Entity,
                )
                .from(history_monthly_track_rollups::Column::TrackKey)
                .to(media_semantic_map_coords::Column::TrackUuid)
                .into(),
            )
            .group_by(history_monthly_track_rollups::Column::YearMonth)
            .group_by(Expr::col((
                media_semantic_map_coords::Entity,
                media_semantic_map_coords::Column::SectorId,
            )))
            .build(backend),
    )
    .await?;
    assert!(
        plan_taste_join.contains("SEARCH media_semantic_map_coords USING")
            && !plan_taste_join.contains("SCAN media_semantic_map_coords"),
        "expected indexed SEARCH on media_semantic_map_coords in taste JOIN, got: {plan_taste_join}"
    );

    // 4. Snapshot metadata comes directly from the winning events.
    use playback_history_events::Column as EventColumn;
    let plan_snap = explain_statement(
        db,
        playback_history_events::Entity::find()
            .select_only()
            .columns([
                EventColumn::TrackKey,
                EventColumn::SnapTitle,
                EventColumn::SnapArtist,
                EventColumn::SnapAlbum,
            ])
            .filter(EventColumn::Id.is_in([1, 2]))
            .build(backend),
    )
    .await?;
    assert!(
        plan_snap.contains("USING INTEGER PRIMARY KEY") && !plan_snap.contains("TEMP B-TREE"),
        "expected event primary key lookup without sorting, got: {plan_snap}"
    );

    // 5. query_skip_distribution via SeaORM bound parameter: covering idx_phe_skipped_date
    let plan_skip_seaorm = explain_statement(
        db,
        playback_history_events::Entity::find()
            .select_only()
            .column(playback_history_events::Column::ListenedMs)
            .column(playback_history_events::Column::TrackDurationMs)
            .filter(playback_history_events::Column::Outcome.eq("skipped"))
            .build(backend),
    )
    .await?;
    assert!(
        plan_skip_seaorm.contains("idx_phe_skipped_date") && plan_skip_seaorm.contains("COVERING"),
        "expected covering idx_phe_skipped_date on SeaORM query, got: {plan_skip_seaorm}"
    );

    // 6. query_entity_flyout Artist/Album candidate-key pre-resolution hits catalog indexes
    let plan_artist_cand = explain_statement(
        db,
        audio_artists::Entity::find()
            .select_only()
            .column(audio_artists::Column::TrackUuid)
            .filter(audio_artists::Column::ArtistUuid.eq("artist-1"))
            .build(backend),
    )
    .await?;
    assert!(
        plan_artist_cand.contains("SEARCH") && !plan_artist_cand.contains("SCAN"),
        "expected indexed SEARCH on audio_artists, got: {plan_artist_cand}"
    );

    let plan_album_cand = explain_statement(
        db,
        track_album_sources::Entity::find()
            .select_only()
            .column(track_album_sources::Column::TrackUuid)
            .filter(track_album_sources::Column::AlbumUuid.eq("album-1"))
            .build(backend),
    )
    .await?;
    assert!(
        plan_album_cand.contains("SEARCH") && !plan_album_cand.contains("SCAN"),
        "expected indexed SEARCH on track_album_sources, got: {plan_album_cand}"
    );

    // 7. CosmosMemoryIndex::pipeline_fingerprint hits covering idx_msmc_pipeline
    let plan_cosmos_fp = explain_statement(
        db,
        media_semantic_map_coords::Entity::find()
            .select_only()
            .expr_as(
                sea_orm::sea_query::Func::count(Expr::col(
                    media_semantic_map_coords::Column::FileId,
                )),
                "cnt",
            )
            .expr_as(
                sea_orm::sea_query::Func::max(Expr::col(media_semantic_map_coords::Column::FileId)),
                "max_fid",
            )
            .filter(media_semantic_map_coords::Column::PipelineSha256.eq("abc"))
            .filter(media_semantic_map_coords::Column::ProjectionVersion.eq(1))
            .filter(media_semantic_map_coords::Column::TaxonomyVersion.eq(1))
            .build(backend),
    )
    .await?;
    assert!(
        plan_cosmos_fp.contains("idx_msmc_pipeline") && plan_cosmos_fp.contains("COVERING"),
        "expected covering idx_msmc_pipeline for fingerprint, got: {plan_cosmos_fp}"
    );

    Ok(())
}

#[tokio::test]
async fn mn_artist_spread_sums_to_100_without_double_counting() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();

    let artist_a = Uuid::new_v4();
    let artist_b = Uuid::new_v4();
    let artist_c = Uuid::new_v4();
    let collab_track = Uuid::new_v4();
    let new_track = Uuid::new_v4();

    seed_local_track(
        db,
        collab_track,
        "Collab Song",
        &[(artist_a, "Artist A"), (artist_b, "Artist B")],
        None,
        None,
        Some("2020"),
    )
    .await?;
    seed_local_track(
        db,
        new_track,
        "Fresh Song",
        &[(artist_b, "Artist B"), (artist_c, "Artist C")],
        None,
        None,
        Some("2026"),
    )
    .await?;

    // Returning play in 2025 for collab_track (Artist A & Artist B)
    record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: collab_track.to_string(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2025, 11, 10, 12, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2025, 11, 10, 12, 3, 20).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 200_000,
            track_duration_ms: 200_000,
            ended_naturally: true,
            origin: PlaybackOrigin {
                context: PlaySourceContext::Album,
                entity_uuid: None,
            },
            snap_title: "Collab Song".into(),
            snap_artist: "Artist A, Artist B".into(),
            snap_album: "Collab Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;

    // Two plays in 2026: 1 returning (collab_track) + 1 new (new_track)
    record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: collab_track.to_string(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2026, 5, 10, 14, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 5, 10, 14, 3, 20).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 200_000,
            track_duration_ms: 200_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Collab Song".into(),
            snap_artist: "Artist A, Artist B".into(),
            snap_album: "Collab Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;
    record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: new_track.to_string(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2026, 5, 10, 14, 5, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 5, 10, 14, 8, 20).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 200_000,
            track_duration_ms: 200_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Fresh Song".into(),
            snap_artist: "Artist B, Artist C".into(),
            snap_album: "Fresh Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;

    let overview = query_overview_core(
        db,
        &PeriodScope::Year { year: 2026 },
        NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
    )
    .await?;

    assert_eq!(overview.plays, 2);
    assert_eq!(overview.unique_artists, 3);
    assert_eq!(overview.spread.artist_credits, 4);
    let leaders = query_artist_leaders(
        db,
        &PeriodScope::Year { year: 2026 },
        NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
        ArtistGrouping::Dayparts,
    )
    .await?;
    assert_eq!(leaders[&2].key, artist_b.to_string());
    assert_eq!(leaders[&2].plays, 2);
    assert_eq!(leaders[&2].listened_ms, 400_000);
    for artist in &overview.top_artists {
        let stats = query_entity_flyout(
            db,
            &HistoryEntityRef {
                kind: HistoryEntityKind::Artist,
                key: artist.artist_key.clone(),
            },
            &PeriodScope::Year { year: 2026 },
            NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
        )
        .await?;
        assert_eq!(stats.rank, Some(artist.rank as i32));
        assert_eq!(stats.plays, artist.plays);
        assert_eq!(stats.track_count, stats.top_tracks.len() as i32);
    }
    assert_eq!(overview.spread.new_artist_plays_pct, Some(50.0));
    assert_eq!(overview.spread.prev_new_artist_plays_pct, Some(100.0));
    assert_eq!(overview.spread.prev_top_five_artists_pct, Some(100.0));
    assert_eq!(
        overview.spread.new_plays + overview.spread.returning_plays,
        2,
        "M:N artists must not double-count plays in spread"
    );
    assert!(
        (overview.spread.new_plays_pct + overview.spread.returning_plays_pct - 100.0).abs() < 1e-6
    );
    assert_eq!(
        overview.spread.new_artists + overview.spread.returning_artists,
        3
    );
    assert_eq!(overview.spread.new_artists, 1); // Only Artist C is new
    assert_eq!(overview.spread.returning_artists, 2); // Artist A & B were played in 2025
    assert!(
        (overview.spread.new_artists_pct + overview.spread.returning_artists_pct - 100.0).abs()
            < 1e-6
    );
    Ok(())
}

#[tokio::test]
async fn new_song_does_not_reset_artist_or_album_first_listen() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();
    let artist = Uuid::new_v4();
    let album = Uuid::new_v4();
    let old_event = Uuid::new_v4();
    let today = NaiveDate::from_ymd_opt(2026, 3, 20).unwrap();
    let scope = PeriodScope::Year { year: 2026 };
    // Include pending rows from outside the comparison and an orphaned
    // snapshot pair. No old track is played in the requested year.
    for (i, (year, live)) in [(2021, true), (2023, false), (2026, true), (2026, false)]
        .into_iter()
        .enumerate()
    {
        let track = Uuid::new_v4();
        let title = format!("Track {i}");
        if live {
            seed_local_track(
                db,
                track,
                &title,
                &[(artist, "Artist")],
                Some((album, "Album")),
                None,
                None,
            )
            .await?;
        }
        record_playback_event(
            db,
            &store,
            RecordPlayInput {
                event_uuid: (i == 0).then_some(old_event),
                media_source_kind: MediaSourceKind::Local,
                track_key: track.to_string(),
                content_hash: None,
                device_id: device,
                started_at: Utc.with_ymd_and_hms(year, 1, 15, 12, i as u32, 0).unwrap(),
                ended_at: Utc.with_ymd_and_hms(year, 1, 15, 12, i as u32, 25).unwrap(),
                local_tz_offset_min: 0,
                listened_ms: 25_000,
                track_duration_ms: 25_000,
                ended_naturally: true,
                origin: PlaybackOrigin::default(),
                snap_title: title,
                snap_artist: if live { "Artist" } else { "Orphan" }.into(),
                snap_album: if live { "Album" } else { "Orphan Album" }.into(),
                ext_json: None,
                policy: RecordingPolicy::Normal,
            },
        )
        .await?;
    }

    let core = query_overview_core(db, &scope, today).await?;
    assert_eq!(core.spread.new_tracks, 2);
    assert_eq!(core.spread.new_artists, 0);
    assert_eq!(core.spread.new_artist_plays_pct, Some(0.0));
    assert_eq!(core.spread.prev_new_artist_plays_pct, None);
    assert_eq!(core.spread.prev_top_five_artists_pct, None);
    let next_year = PeriodScope::Year { year: 2027 };
    let next_today = NaiveDate::from_ymd_opt(2027, 3, 20).unwrap();
    let empty = query_overview_core(db, &next_year, next_today).await?;
    assert_eq!(empty.spread.new_artist_plays_pct, None);
    assert_eq!(empty.spread.prev_new_artist_plays_pct, Some(0.0));
    // The empty-period fast path must still load the comparison and
    // preserve the histogram axes expected by the client.
    let lazy = query_overview_lazy(db, &next_year, next_today).await?;
    assert_eq!(lazy.active_days, 0);
    assert_eq!(lazy.previous_days.len(), 1);
    assert_eq!(lazy.previous_days[0].plays, 2);
    assert!(lazy.previous_sessions > 0);
    assert_eq!(lazy.peak_artist, None);
    assert_eq!(lazy.skip_route, vec![0; 36]);
    assert_eq!(lazy.skip_band, vec![0; 40]);
    let charts = query_deep_top_charts(db, &scope, today).await?;
    assert_eq!(charts.albums.len(), 2);
    assert!(charts.artists.iter().all(|a| !a.is_new_ever));
    assert!(charts.albums.iter().all(|a| !a.is_new_ever));
    assert!(charts.tracks.iter().all(|t| t.is_new_ever));

    // Removing the older listen restores the correct first listen.
    delete_playback_event(db, &store, old_event).await?;
    let after = query_overview_core(db, &scope, today).await?;
    assert_eq!(after.spread.new_artists, 1);
    assert_eq!(after.spread.new_artist_plays_pct, Some(50.0));
    Ok(())
}

#[tokio::test]
async fn compilation_uses_the_same_leading_track_across_history_views() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();
    let album = Uuid::new_v4();
    let cover = Uuid::new_v4();
    let start = Utc.with_ymd_and_hms(2026, 2, 3, 9, 0, 0).unwrap();
    for (name, plays, artwork) in [("Opener", 3, Uuid::new_v4()), ("Lead", 5, cover)] {
        let key = Uuid::new_v4();
        seed_local_track(
            db,
            key,
            name,
            &[(Uuid::new_v4(), name)],
            Some((album, "Compilation")),
            Some(artwork),
            None,
        )
        .await?;
        for offset in 0..plays {
            let time = start + chrono::Duration::minutes(plays * 10 + offset);
            record_playback_event(
                db,
                &store,
                RecordPlayInput {
                    event_uuid: None,
                    media_source_kind: MediaSourceKind::Local,
                    track_key: key.to_string(),
                    content_hash: None,
                    device_id: device,
                    started_at: time,
                    ended_at: time + chrono::Duration::seconds(45),
                    local_tz_offset_min: 0,
                    listened_ms: 45_000,
                    track_duration_ms: 45_000,
                    ended_naturally: true,
                    origin: PlaybackOrigin::default(),
                    snap_title: name.into(),
                    snap_artist: name.into(),
                    snap_album: "Compilation".into(),
                    ext_json: None,
                    policy: RecordingPolicy::Normal,
                },
            )
            .await?;
        }
    }
    let scope = PeriodScope::All;
    let today = start.date_naive();
    let core = query_overview_core(db, &scope, today).await?;
    let charts = query_deep_top_charts(db, &scope, today).await?;
    let habits = query_deep_habits(db, &scope, today).await?;
    assert_eq!(core.top_albums, charts.albums);
    assert_eq!(charts.albums[0].artist, "Lead");
    assert_eq!(charts.albums[0].cover_art_uuid, Some(cover.to_string()));
    assert_eq!(habits.cover_to_cover_albums[0].artist, "Lead");
    assert_eq!(habits.cover_to_cover_albums[0].completed_plays, 8);
    Ok(())
}

#[tokio::test]
async fn midnight_crossing_and_over_24h_session_rebuild_and_deletes_converge() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();

    let track = Uuid::new_v4();
    let e1 = Uuid::new_v4();
    let e2 = Uuid::new_v4();
    let e3 = Uuid::new_v4();

    // Event 1: 2026-06-10 23:50 UTC
    record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: Some(e1),
            media_source_kind: MediaSourceKind::Local,
            track_key: track.to_string(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2026, 6, 10, 23, 50, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 6, 10, 23, 55, 0).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 300_000,
            track_duration_ms: 300_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Midnight 1".into(),
            snap_artist: "Night Owl".into(),
            snap_album: "Late".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;

    // Event 2: 2026-06-11 00:10 UTC (within 30-min gap, crosses midnight!)
    let ev2 = record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: Some(e2),
            media_source_kind: MediaSourceKind::Local,
            track_key: track.to_string(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2026, 6, 11, 0, 10, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 6, 12, 0, 5, 0).unwrap(), // >24h marathon!
            local_tz_offset_min: 0,
            listened_ms: 300_000,
            track_duration_ms: 300_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Midnight 2".into(),
            snap_artist: "Night Owl".into(),
            snap_album: "Late".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?
    .unwrap();

    // Event 3: 2026-06-12 00:20 UTC (within 30-min gap of e2's ended_at -> same >24h session!)
    let ev3 = record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: Some(e3),
            media_source_kind: MediaSourceKind::Local,
            track_key: track.to_string(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2026, 6, 12, 0, 20, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 6, 12, 0, 25, 0).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 300_000,
            track_duration_ms: 300_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Midnight 3".into(),
            snap_artist: "Night Owl".into(),
            snap_album: "Late".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?
    .unwrap();

    assert_eq!(ev2.session_id, ev3.session_id);
    drain_all_dirty_dates_chunked(db, 10).await?;

    let sessions = history_sessions::Entity::find().all(db).await?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].local_date, "2026-06-10");
    assert_eq!(sessions[0].plays, 3);
    assert_eq!(sessions[0].listened_ms, 900_000);

    // Local delete of Event 1 (anchored date): session must re-anchor to 2026-06-11!
    assert!(delete_playback_event(db, &store, e1).await?);
    assert!(
        history_dirty_dates::Entity::find_by_id("2026-06-10".to_owned())
            .one(db)
            .await?
            .is_some()
    );
    drain_all_dirty_dates_chunked(db, 10).await?;

    let sessions = history_sessions::Entity::find().all(db).await?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].local_date, "2026-06-11");
    assert_eq!(sessions[0].plays, 2);
    assert!(
        history_daily_rollups::Entity::find_by_id("2026-06-10".to_owned())
            .one(db)
            .await?
            .is_none()
    );

    // Remote delete via sync projection (None) for Event 2
    let tx = db.begin().await?;
    RuneModel::project_on(
        &tx,
        &ObjectKey {
            collection: Collection::PlaybackHistoryEvents,
            id: e2,
        },
        None,
    )
    .await?;
    tx.commit().await?;
    drain_all_dirty_dates_chunked(db, 10).await?;

    let sessions = history_sessions::Entity::find().all(db).await?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].local_date, "2026-06-12");
    assert_eq!(sessions[0].plays, 1);

    // Range delete for Event 3: session, daily, and monthly rollups converge to empty
    let deleted = delete_playback_events_in_range(db, &store, "2026-06-12", "2026-06-12").await?;
    assert_eq!(deleted, 1);
    drain_all_dirty_dates_chunked(db, 10).await?;

    assert!(history_sessions::Entity::find().all(db).await?.is_empty());
    assert!(
        history_daily_rollups::Entity::find()
            .all(db)
            .await?
            .is_empty()
    );
    assert!(
        history_monthly_track_rollups::Entity::find()
            .all(db)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn deleted_track_snap_fallback_in_top_charts_and_timeline() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();

    let track_uuid = Uuid::new_v4();
    let artist_uuid = Uuid::new_v4();
    let album_uuid = Uuid::new_v4();
    let cover_uuid = Uuid::new_v4();

    let file_id = seed_local_track(
        db,
        track_uuid,
        "Vanishing Song",
        &[(artist_uuid, "Ghost Artist")],
        Some((album_uuid, "Ghost Album")),
        Some(cover_uuid),
        Some("2024"),
    )
    .await?;

    record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: track_uuid.to_string(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2026, 7, 15, 18, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 7, 15, 18, 3, 20).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 200_000,
            track_duration_ms: 200_000,
            ended_naturally: true,
            origin: PlaybackOrigin {
                context: PlaySourceContext::Album,
                entity_uuid: Some(album_uuid.to_string()),
            },
            snap_title: "Snap Vanishing Song".into(),
            snap_artist: "Snap Ghost Artist".into(),
            snap_album: "Snap Ghost Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;
    drain_all_dirty_dates_chunked(db, 10).await?;

    // Verify dual-write incremented media_file_stats
    let stats_rows = media_file_stats::Entity::find().all(db).await?;
    assert_eq!(stats_rows.len(), 1);
    assert_eq!(stats_rows[0].played_through, 1);

    // Delete live catalog rows to simulate deleted library files
    audio_artists::Entity::delete_many().exec(db).await?;
    track_album_sources::Entity::delete_many().exec(db).await?;
    portable_artists::Entity::delete_many().exec(db).await?;
    portable_albums::Entity::delete_many().exec(db).await?;
    let del_audio = Query::delete()
        .from_table(Alias::new("music_metadata_audio"))
        .and_where(Expr::col(Alias::new("file_id")).eq(file_id))
        .to_owned();
    db.execute_raw(db.get_database_backend().build(&del_audio))
        .await?;
    media_files::Entity::delete_by_id(file_id).exec(db).await?;

    let charts = query_deep_top_charts(
        db,
        &PeriodScope::Year { year: 2026 },
        NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
    )
    .await?;
    assert_eq!(charts.tracks.len(), 1);
    assert_eq!(charts.tracks[0].title, "Snap Vanishing Song");
    assert_eq!(charts.artists[0].name, "Snap Ghost Artist");
    assert_eq!(charts.albums[0].title, "Snap Ghost Album");

    let timeline = query_timeline_page(db, Some(2026)).await?;
    assert_eq!(timeline.days.len(), 1);
    assert_eq!(
        timeline.days[0].top_track_title.as_deref(),
        Some("Snap Vanishing Song")
    );
    assert_eq!(
        timeline.days[0].top_track_artist.as_deref(),
        Some("Snap Ghost Artist")
    );
    assert_eq!(
        timeline.days[0].top_album_title.as_deref(),
        Some("Snap Ghost Album")
    );
    Ok(())
}

#[tokio::test]
async fn hybrid_rolling_and_custom_range_accuracy_and_entity_flyout_play_strip() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();

    let track_key = canonical_track_key(MediaSourceKind::Service, "subsonic1", Some("tr42"));

    // Plays across Jan (partial), Feb (interior full month), Mar (partial)
    let dates = [
        ("2026-01-10", 10, "Old Artist"),    // outside Custom [01-15..03-10]
        ("2026-01-20", 10, "Jan Artist"),    // inside Jan boundary
        ("2026-02-14", 12, "Feb Artist"),    // inside Feb interior monthly rollup
        ("2026-03-05", 15, "Latest Artist"), // inside Mar boundary (latest snap!)
        ("2026-03-20", 15, "After Artist"),  // outside Custom [01-15..03-10]
    ];

    for (d, hour, snap_artist) in dates {
        let nd = NaiveDate::parse_from_str(d, "%Y-%m-%d")?;
        let start = Utc
            .with_ymd_and_hms(nd.year(), nd.month(), nd.day(), hour, 0, 0)
            .unwrap();
        let end = Utc
            .with_ymd_and_hms(nd.year(), nd.month(), nd.day(), hour, 3, 20)
            .unwrap();
        record_playback_event(
            db,
            &store,
            RecordPlayInput {
                event_uuid: None,
                media_source_kind: MediaSourceKind::Service,
                track_key: track_key.clone(),
                content_hash: None,
                device_id: device,
                started_at: start,
                ended_at: end,
                local_tz_offset_min: 0,
                listened_ms: 200_000,
                track_duration_ms: 200_000,
                ended_naturally: true,
                origin: PlaybackOrigin {
                    context: PlaySourceContext::Mix,
                    entity_uuid: None,
                },
                snap_title: "Hybrid Track".into(),
                snap_artist: snap_artist.into(),
                snap_album: "Hybrid Album".into(),
                ext_json: None,
                policy: RecordingPolicy::Normal,
            },
        )
        .await?;
    }

    let custom_scope = PeriodScope::Custom {
        start_date: "2026-01-15".to_owned(),
        end_date: "2026-03-10".to_owned(),
    };
    let today = NaiveDate::from_ymd_opt(2026, 3, 25).unwrap();

    let flyout = query_entity_flyout(
        db,
        &HistoryEntityRef {
            kind: HistoryEntityKind::Track,
            key: track_key.clone(),
        },
        &custom_scope,
        today,
    )
    .await?;

    assert_eq!(flyout.plays, 3);
    assert_eq!(flyout.listened_ms, 600_000);
    assert_eq!(flyout.period_plays, 3);
    assert_eq!(flyout.previous_plays, Some(1));
    assert_eq!(flyout.artists[0].name, "Latest Artist");
    assert_eq!(flyout.albums[0].name, "Hybrid Album");
    assert_eq!(flyout.individual_plays.len(), 3);
    assert_eq!(flyout.rank, Some(1));
    assert_eq!(flyout.overall_peak_hour, Some(10));
    assert_eq!(flyout.last_played_time.as_deref(), Some("15:00"));
    assert_eq!(flyout.individual_plays[1].local_minute, Some(0));
    assert_eq!(flyout.daily_plays.len(), 3);
    assert_eq!(flyout.daily_plays[0].start_date, "2026-01-20");
    assert_eq!(flyout.daily_plays[2].completed_plays, 1);
    assert_eq!(flyout.top_tracks[0].completed_plays, Some(3));
    assert_eq!(flyout.skip_median_ms, None);
    for (kind, key) in [
        (HistoryEntityKind::Artist, "snap_artist:Latest Artist"),
        (HistoryEntityKind::Album, "snap_album:Hybrid Album"),
    ] {
        let stats = query_entity_flyout(
            db,
            &HistoryEntityRef {
                kind,
                key: key.to_owned(),
            },
            &custom_scope,
            today,
        )
        .await?;
        assert_eq!(stats.rank, Some(1));
        assert_eq!(stats.album_count, 1);
    }
    let lazy = query_overview_lazy(db, &PeriodScope::Year { year: 2026 }, today).await?;
    assert_eq!(lazy.busiest_artist.as_deref(), Some("Jan Artist"));
    let february = query_overview_lazy(
        db,
        &PeriodScope::Month {
            year: 2026,
            month: 2,
        },
        today,
    )
    .await?;
    assert_eq!(february.peak_hour, 12);
    assert_eq!(february.peak_artist.as_deref(), Some("Feb Artist"));
    assert_eq!(flyout.individual_plays[1].local_hour, 12);
    assert_eq!(flyout.hourly_plays[12], 1);
    assert_eq!(flyout.sources.len(), 1);
    assert_eq!(flyout.sources[0].context, PlaySourceContext::Mix);
    assert_eq!(flyout.sources[0].completed_plays, 3);
    assert_eq!(flyout.first_played_date.as_deref(), Some("2026-01-20"));
    assert_eq!(flyout.last_played_date.as_deref(), Some("2026-03-05"));
    let strip_sum: u32 = flyout.play_strip.iter().map(|b| b.plays).sum();
    assert_eq!(strip_sum, 3);
    assert!(!flyout.play_strip.is_empty() && flyout.play_strip.len() <= 120);

    // A year does not divide evenly into 120 bins. Check that each display
    // date range actually contains its events, including boundary days.
    let year = query_entity_flyout(
        db,
        &flyout.entity,
        &PeriodScope::Year { year: 2026 },
        NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(),
    )
    .await?;
    for bin in &year.play_strip {
        let expected = dates
            .iter()
            .filter(|(day, _, _)| bin.start_date.as_str() <= *day && *day <= bin.end_date.as_str())
            .count();
        assert_eq!(bin.plays as usize, expected);
    }
    let jump = query_jump_list(db, today).await?;
    assert_eq!(&jump.years[0].month_plays[..4], &[2, 1, 2, 0]);
    assert_eq!(jump.this_week_plays, 0);
    let sunday = NaiveDate::from_ymd_opt(2026, 3, 22).unwrap();
    assert_eq!(query_jump_list(db, sunday).await?.this_week_plays, 1);
    assert_eq!(
        query_jump_list(db, sunday.succ_opt().unwrap())
            .await?
            .this_week_plays,
        0
    );

    // Verify latest-timestamp snap_artist tie-break in Top Charts over Custom range
    let charts = query_deep_top_charts(db, &custom_scope, today).await?;
    assert_eq!(charts.artists[0].name, "Latest Artist");

    // Verify RollingDays { days: 10 } ending 2026-03-25 includes only 2026-03-20
    let rolling = query_overview_core(db, &PeriodScope::RollingDays { days: 10 }, today).await?;
    assert_eq!(rolling.plays, 1);
    Ok(())
}

#[tokio::test]
async fn large_entity_history_keeps_totals_without_loading_each_play() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();
    let key = canonical_track_key(MediaSourceKind::Service, "service", Some("replay"));
    let first = Utc.with_ymd_and_hms(2026, 1, 1, 23, 0, 0).unwrap();
    for i in 0..100 {
        if i == 99 {
            let last_short = query_entity_flyout(
                db,
                &HistoryEntityRef {
                    kind: HistoryEntityKind::Track,
                    key: key.clone(),
                },
                &PeriodScope::All,
                NaiveDate::from_ymd_opt(2026, 2, 1).unwrap(),
            )
            .await?;
            assert_eq!(last_short.individual_plays.len(), 99);
            assert_eq!(last_short.max_skip_ms, Some(35_000));
            assert_eq!(last_short.skip_median_ms, Some(25_000));
        }
        let duration = match i {
            1 => 5_000,
            21 => 15_000,
            33 => 25_000,
            43 => 35_000,
            _ => 120_000,
        };
        let start = first + chrono::Duration::hours(i);
        record_playback_event(
            db,
            &store,
            RecordPlayInput {
                event_uuid: None,
                media_source_kind: MediaSourceKind::Service,
                track_key: key.clone(),
                content_hash: None,
                device_id: device,
                started_at: start,
                ended_at: start + chrono::Duration::milliseconds(duration),
                local_tz_offset_min: 60,
                listened_ms: duration,
                track_duration_ms: 120_000,
                ended_naturally: duration == 120_000,
                origin: PlaybackOrigin {
                    context: if i % 2 == 0 {
                        PlaySourceContext::Queue
                    } else {
                        PlaySourceContext::Search
                    },
                    entity_uuid: None,
                },
                snap_title: "Replay".into(),
                snap_artist: "Artist".into(),
                snap_album: "Album".into(),
                ext_json: None,
                policy: RecordingPolicy::Normal,
            },
        )
        .await?;
    }
    let result = query_entity_flyout(
        db,
        &HistoryEntityRef {
            kind: HistoryEntityKind::Track,
            key,
        },
        &PeriodScope::All,
        NaiveDate::from_ymd_opt(2026, 2, 1).unwrap(),
    )
    .await?;
    assert!(result.individual_plays.is_empty());
    assert_eq!(result.plays, 100);
    assert_eq!(result.max_skip_ms, Some(35_000));
    assert_eq!(result.skip_median_ms, Some(25_000));
    assert_eq!(result.last_played_time.as_deref(), Some("03:00"));
    assert_eq!(result.daily_plays.len(), 5);
    assert_eq!(result.daily_plays[0].skipped_plays, 2);
    assert_eq!(result.daily_plays[0].completed_plays, 22);
    assert_eq!(result.first_played_date.as_deref(), Some("2026-01-02"));
    assert_eq!(result.last_played_date.as_deref(), Some("2026-01-06"));
    assert_eq!(result.play_strip.len(), 5);
    assert_eq!(result.play_strip[4].plays, 4);
    assert_eq!(result.hourly_plays[0], 5);
    assert_eq!(result.hourly_plays[23], 4);
    assert_eq!(result.sources.len(), 2);
    assert_eq!(
        result
            .sources
            .iter()
            .map(|r| r.completed_plays)
            .sum::<i64>(),
        96
    );
    Ok(())
}

// The recorder writes UTC. A sync peer can also send an explicit offset.
async fn snapshot_play(
    db: &DatabaseConnection,
    stamp: &str,
    offset_minutes: i32,
    credit: &str,
) -> Result<()> {
    use chrono::Timelike;
    let started = chrono::DateTime::parse_from_rfc3339(stamp)?;
    let local = started.with_timezone(&chrono::FixedOffset::east_opt(offset_minutes * 60).unwrap());
    let date = local.date_naive().to_string();
    playback_history_events::Entity::insert(playback_history_events::ActiveModel {
        event_uuid: Set(Uuid::new_v4().to_string()),
        media_source_kind: Set("local".into()),
        track_key: Set("missing-track".into()),
        device_id: Set("peer".into()),
        started_at: Set(stamp.into()),
        ended_at: Set((started + chrono::Duration::minutes(3)).to_rfc3339()),
        local_tz_offset_min: Set(offset_minutes),
        local_date: Set(date.clone()),
        local_hour: Set(local.hour() as i32),
        listened_ms: Set(180_000),
        track_duration_ms: Set(180_000),
        outcome: Set("played_through".into()),
        source_context: Set("album".into()),
        session_id: Set("peer-session".into()),
        snap_title: Set(format!("Song {credit}")),
        snap_artist: Set(credit.into()),
        snap_album: Set(format!("Album {credit}")),
        ..Default::default()
    })
    .exec(db)
    .await?;
    history_dirty_dates::Entity::insert(history_dirty_dates::ActiveModel {
        local_date: Set(date),
    })
    .on_conflict(
        OnConflict::column(history_dirty_dates::Column::LocalDate)
            .do_nothing()
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    Ok(())
}

#[tokio::test]
async fn history_order_migration_rebuilds_existing_months_without_rewriting_events() -> Result<()> {
    use sea_orm_migration::{MigratorTrait, SchemaManager};
    let lib = support::SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &lib.db;
    let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
    snapshot_play(db, "2026-12-10T12:00:00+02:00", 120, "Earlier").await?;
    snapshot_play(db, "2026-12-10T11:00:00Z", 0, "Later").await?;
    let before = playback_history_events::Entity::find().all(db).await?;
    drain_all_dirty_dates_chunked(db, 100).await?;
    let manager = SchemaManager::new(db);
    let migration = migration::Migrator::migrations()
        .into_iter()
        .find(|step| step.name() == "m20261218_000050_history_last_play_order")
        .expect("history order migration is registered");
    migration.down(&manager).await?;
    assert!(
        !manager
            .has_column("history_monthly_track_rollups", "last_play_order")
            .await?
    );
    // Reproduce the old text-sorted monthly winner with no pending writes.
    db.execute_unprepared("UPDATE history_monthly_track_rollups SET snap_artist = 'Earlier'")
        .await?;
    migration.up(&manager).await?;
    let core = query_overview_core(db, &PeriodScope::All, today).await?;
    assert_eq!(core.top_artists[0].name, "Later");
    let rollup = history_monthly_track_rollups::Entity::find()
        .one(db)
        .await?
        .unwrap();
    assert!(!rollup.last_play_order.is_empty());
    assert_eq!(rollup.snap_artist, "Later");
    assert_eq!(rollup.first_started_at, "2026-12-10T12:00:00+02:00");
    assert_eq!(
        before,
        playback_history_events::Entity::find().all(db).await?
    );
    assert!(history_dirty_dates::Entity::find().one(db).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn latest_snapshot_compares_instants_across_boundaries_and_monthly_rollups() -> Result<()> {
    let lib = support::SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &lib.db;
    let today = NaiveDate::from_ymd_opt(2027, 3, 1).unwrap();
    // Recorded in December but later in UTC, including a tie at the exact
    // instant (last inserted wins) and a later ID one nanosecond earlier.
    snapshot_play(db, "2027-01-01T01:00:00Z", 0, "January").await?;
    snapshot_play(db, "2026-12-31T23:30:00.000000002-05:00", -300, "Tie").await?;
    snapshot_play(db, "2027-01-01T04:30:00.000000002Z", -300, "Winner").await?;
    snapshot_play(db, "2026-12-31T23:30:00.000000001-05:00", -300, "Earlier").await?;
    for (start, end) in [
        ("2026-12-31", "2027-01-01"), // two boundaries
        ("2026-12-01", "2027-01-01"), // December rollup
        ("2026-12-31", "2027-01-31"), // January rollup
        ("2026-12-01", "2027-01-31"), // two rollups
    ] {
        let scope = PeriodScope::Custom {
            start_date: start.into(),
            end_date: end.into(),
        };
        let overview = query_overview_core(db, &scope, today).await?;
        assert_eq!(overview.plays, 4);
        assert_eq!(overview.top_tracks[0].title, "Song Winner", "{scope:?}");
        assert_eq!(overview.top_artists[0].name, "Winner");
        assert_eq!(overview.top_albums[0].title, "Album Winner");
        for (kind, key) in [
            (HistoryEntityKind::Artist, "snap_artist:Winner"),
            (HistoryEntityKind::Album, "snap_album:Album Winner"),
        ] {
            let stats = query_entity_flyout(
                db,
                &HistoryEntityRef {
                    kind,
                    key: key.into(),
                },
                &scope,
                today,
            )
            .await?;
            assert_eq!(stats.plays, 4);
            assert_eq!(stats.rank, Some(1));
            assert_eq!(stats.last_played_date.as_deref(), Some("2026-12-31"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn latest_play_is_stable_across_the_individual_strip_limit() -> Result<()> {
    let lib = support::SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &lib.db;
    let today = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
    let track = HistoryEntityRef {
        kind: HistoryEntityKind::Track,
        key: "missing-track".into(),
    };
    snapshot_play(db, "2026-02-10T12:00:00+02:00", 120, "Earlier").await?;
    snapshot_play(db, "2026-02-10T11:00:00Z", 0, "Latest").await?;
    for count in 3..=100 {
        snapshot_play(db, "2026-02-09T07:00:00Z", 0, "Old").await?;
        if count >= 99 {
            let stats = query_entity_flyout(db, &track, &PeriodScope::All, today).await?;
            assert_eq!(stats.plays, count);
            assert_eq!(
                stats.individual_plays.len(),
                if count == 99 { 99 } else { 0 }
            );
            assert_eq!(
                stats.last_played_time.as_deref(),
                Some("11:00"),
                "{count} plays"
            );
            assert_eq!(stats.last_played_date.as_deref(), Some("2026-02-10"));
        }
    }
    // Simultaneous plays in different local zones use the event ID to break the tie.
    snapshot_play(db, "2026-02-10T08:00:00-03:00", -180, "Tied").await?;
    let stats = query_entity_flyout(db, &track, &PeriodScope::All, today).await?;
    assert_eq!(stats.last_played_time.as_deref(), Some("08:00"));
    assert_eq!(stats.artists[0].name, "Tied");
    Ok(())
}

#[tokio::test]
async fn snapshot_artist_highlights_open_the_plays_credited_to_that_artist() -> Result<()> {
    let lib = support::SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &lib.db;
    let today = NaiveDate::from_ymd_opt(2026, 2, 1).unwrap();
    let scope = PeriodScope::Month {
        year: 2026,
        month: 1,
    };
    snapshot_play(db, "2025-12-15T08:00:00Z", 0, "Alpha").await?;
    snapshot_play(db, "2026-01-05T08:00:00Z", 0, "Alpha").await?;
    snapshot_play(db, "2026-01-05T09:00:00Z", 0, "Alpha").await?;
    snapshot_play(db, "2026-01-10T10:00:00Z", 0, "Beta").await?;
    snapshot_play(db, "2026-01-10T20:00:00Z", 0, "Beta").await?;
    let dayparts = query_artist_leaders(db, &scope, today, ArtistGrouping::Dayparts).await?;
    assert_eq!(dayparts[&1].name, "Alpha");
    assert_eq!(dayparts[&1].plays, 2);
    assert_eq!(dayparts[&3].name, "Beta");
    assert_eq!(dayparts[&3].plays, 1);
    let week = query_artist_leaders(db, &scope, today, ArtistGrouping::Week).await?;
    assert_eq!(week[&0].name, "Alpha");
    assert_eq!(week[&1].name, "Beta");
    // The clock's top tracks also use the selected hour's credit, even
    // though the latest play for this track in January belongs to Beta.
    let morning = query_deep_clock(db, &scope, today, Some(8)).await?;
    let hit = &morning.selected_hour.unwrap().top_tracks[0];
    assert_eq!(hit.title, "Song Alpha");
    assert_eq!(hit.artist, "Alpha");
    assert_eq!(hit.album, "Album Alpha");
    assert_eq!(hit.plays, 1);
    for (part, previous, last) in [(1, 1, "09:00"), (3, 0, "20:00")] {
        let leader = &dayparts[&part];
        let artist = HistoryEntityRef {
            kind: HistoryEntityKind::Artist,
            key: leader.key.clone(),
        };
        let stats = query_entity_flyout(db, &artist, &scope, today).await?;
        assert_eq!(stats.display_name, leader.name);
        assert_eq!(stats.plays, 2);
        // The chart assigns all four plays to the latest credit. Neither
        // two-play history subset should inherit that chart position.
        assert_eq!(stats.rank, None);
        assert_eq!(stats.previous_plays, Some(previous));
        assert_eq!(stats.period_plays, 4);
        assert_eq!(stats.hourly_plays.iter().sum::<u32>(), 2);
        assert_eq!(stats.individual_plays.len(), 2);
        assert_eq!(stats.daily_plays.len(), 1);
        assert_eq!(stats.daily_plays[0].plays, 2);
        assert_eq!(stats.top_tracks[0].plays, 2);
        assert_eq!(stats.last_played_time.as_deref(), Some(last));
    }
    Ok(())
}

#[tokio::test]
async fn full_q1_to_q12_and_cosmos_pipeline_end_to_end() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();

    // Outcome classification & incognito guard
    assert_eq!(classify_outcome(false, 3_000, 180_000), None);
    assert_eq!(
        classify_outcome(true, 150_000, 180_000),
        Some(PlayOutcome::PlayedThrough)
    );
    assert_eq!(
        classify_outcome(false, 20_000, 180_000),
        Some(PlayOutcome::Skipped)
    );
    assert_eq!(
        classify_outcome(false, 100_000, 180_000),
        Some(PlayOutcome::Partial)
    );

    let artist_uuid = Uuid::new_v4();
    let album_uuid = Uuid::new_v4();
    let track_a = Uuid::new_v4();
    let track_b = Uuid::new_v4();

    let fid_a = seed_local_track(
        db,
        track_a,
        "Starlight",
        &[(artist_uuid, "Celestial")],
        Some((album_uuid, "Nebula LP")),
        None,
        Some("1968-05-01"),
    )
    .await?;
    let fid_b = seed_local_track(
        db,
        track_b,
        "Moonbeam",
        &[(artist_uuid, "Celestial")],
        Some((album_uuid, "Nebula LP")),
        None,
        Some("2022-09-10"),
    )
    .await?;

    // Incognito play must not be stored
    assert!(
        record_playback_event(
            db,
            &store,
            RecordPlayInput {
                event_uuid: None,
                media_source_kind: MediaSourceKind::Local,
                track_key: track_a.to_string(),
                content_hash: None,
                device_id: device,
                started_at: Utc.with_ymd_and_hms(2026, 4, 1, 21, 0, 0).unwrap(),
                ended_at: Utc.with_ymd_and_hms(2026, 4, 1, 21, 3, 20).unwrap(),
                local_tz_offset_min: 0,
                listened_ms: 200_000,
                track_duration_ms: 200_000,
                ended_naturally: true,
                origin: PlaybackOrigin::default(),
                snap_title: "Starlight".into(),
                snap_artist: "Celestial".into(),
                snap_album: "Nebula LP".into(),
                ext_json: None,
                policy: RecordingPolicy::Incognito,
            }
        )
        .await?
        .is_none()
    );
    assert_eq!(
        playback_history_events::Entity::find().all(db).await?.len(),
        0
    );

    // Seed a current semantic tone for Clock Q7.
    media_files::Entity::update_many()
        .col_expr(media_files::Column::ContentHash, Expr::val("h".repeat(64)))
        .col_expr(media_files::Column::ContentSize, Expr::val(1000_i64))
        .filter(media_files::Column::Id.eq(fid_a))
        .exec(db)
        .await?;
    media_analysis_semantic_tone::Entity::insert(media_analysis_semantic_tone::ActiveModel {
        file_id: Set(fid_a),
        analysis_version: Set(semantic_tone::CURRENT_ANALYSIS_VERSION),
        source_hash: Set("h".repeat(64)),
        source_size: Set(1000),
        source_uuid: Set(track_a.to_string()),
        model_sha256: Set("m".repeat(64)),
        bpm: Set(120.0),
        bpm_confidence: Set(0.9),
        feel_hz: Set(2.0),
        key_id: Set(0),
        tones_json: Set(
            r#"{"valence":0.8,"arousal":0.6,"energy":0.7,"danceability":0.5,"acousticness":0.2,"instrumentalness":0.4}"#
                .to_owned(),
        ),
        channels_json: Set("{}".to_owned()),
        tags_json: Set("{}".to_owned()),
        embedding_dim: Set(0),
        embedding_blob: Set(Vec::new()),
        updated_at: Set("2026-04-01T00:00:00Z".to_owned()),
        ..Default::default()
    })
    .exec_without_returning(db)
    .await?;

    // Seed Cosmos coords for both tracks
    let pipeline = ActiveCosmosPipeline {
        pipeline_sha256: compute_pipeline_sha256("m", "p", "s", "c", "v"),
        projection_version: 1,
        taxonomy_version: 1,
    };
    upsert_cosmos_coords(
        db,
        UpsertCosmosCoordsInput {
            file_id: fid_a,
            track_uuid: track_a.to_string(),
            pipeline: pipeline.clone(),
            sector_id: "ambient".to_owned(),
            sector_confidence: 0.92,
            coords: vec![(0, [1.0, 2.0, 3.0])],
            sae_top_atoms: vec![(10, 0.9)],
            sae_concepts: vec![1.0, 0.0, 0.0, 0.2],
            neighbors: vec![(fid_b as u32, 60_000)],
        },
    )
    .await?;
    upsert_cosmos_coords(
        db,
        UpsertCosmosCoordsInput {
            file_id: fid_b,
            track_uuid: track_b.to_string(),
            pipeline: pipeline.clone(),
            sector_id: "electronic".to_owned(),
            sector_confidence: 0.88,
            coords: vec![(0, [-1.0, 0.0, 1.0])],
            sae_top_atoms: vec![(20, 0.85)],
            sae_concepts: vec![0.0, 1.0, 0.0, 0.1],
            neighbors: vec![(fid_a as u32, 60_000)],
        },
    )
    .await?;

    // Record 8 completed plays on Nebula LP (so it qualifies for Cover-to-Cover >= 8) + 2 skips
    for day in 1..=8_u32 {
        let tk = if day % 2 == 1 { track_a } else { track_b };
        let title = if day % 2 == 1 {
            "Starlight"
        } else {
            "Moonbeam"
        };
        let start = Utc.with_ymd_and_hms(2026, 4, day, 21, 0, 0).unwrap();
        let end = Utc.with_ymd_and_hms(2026, 4, day, 21, 3, 20).unwrap();
        record_playback_event(
            db,
            &store,
            RecordPlayInput {
                event_uuid: None,
                media_source_kind: MediaSourceKind::Local,
                track_key: tk.to_string(),
                content_hash: None,
                device_id: device,
                started_at: start,
                ended_at: end,
                local_tz_offset_min: 0,
                listened_ms: 200_000,
                track_duration_ms: 200_000,
                ended_naturally: true,
                origin: PlaybackOrigin {
                    context: PlaySourceContext::Album,
                    entity_uuid: Some(album_uuid.to_string()),
                },
                snap_title: title.into(),
                snap_artist: "Celestial".into(),
                snap_album: "Nebula LP".into(),
                ext_json: None,
                policy: RecordingPolicy::Normal,
            },
        )
        .await?;
    }
    for (idx, ms) in [12_000_i64, 24_000_i64].into_iter().enumerate() {
        let day = 10 + idx as u32;
        record_playback_event(
            db,
            &store,
            RecordPlayInput {
                event_uuid: None,
                media_source_kind: MediaSourceKind::Local,
                track_key: track_b.to_string(),
                content_hash: None,
                device_id: device,
                started_at: Utc.with_ymd_and_hms(2026, 4, day, 9, 0, 0).unwrap(),
                ended_at: Utc.with_ymd_and_hms(2026, 4, day, 9, 0, 25).unwrap(),
                local_tz_offset_min: 0,
                listened_ms: ms,
                track_duration_ms: 200_000,
                ended_naturally: false,
                origin: PlaybackOrigin {
                    context: PlaySourceContext::Queue,
                    entity_uuid: None,
                },
                snap_title: "Moonbeam".into(),
                snap_artist: "Celestial".into(),
                snap_album: "Nebula LP".into(),
                ext_json: None,
                policy: RecordingPolicy::Normal,
            },
        )
        .await?;
    }

    let scope = PeriodScope::Year { year: 2026 };
    let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();

    let jump = query_jump_list(db, today).await?;
    assert_eq!(jump.total_plays, 10);
    assert_eq!(jump.years[0].year, 2026);
    assert_eq!(jump.years[0].months, vec![4]);

    let lazy = query_overview_lazy(db, &scope, today).await?;
    assert_eq!(lazy.peak_hour, 21);
    assert_eq!(lazy.longest_streak, 8);
    assert_eq!(lazy.top_source_context, PlaySourceContext::Album);

    let activity = query_deep_activity(db, &scope, today).await?;
    assert_eq!(activity.total_sessions, 10);
    let week = query_artist_leaders(db, &scope, today, ArtistGrouping::Week).await?;
    assert_eq!(week[&0].plays, activity.weekday_plays);
    assert_eq!(week[&1].plays, activity.weekend_plays);
    assert_eq!(week[&0].name, "Celestial");
    assert!(!activity.longest_sessions.is_empty());

    let calendar = query_deep_calendar(db, &scope, today, Some("2026-04-01")).await?;
    assert_eq!(calendar.active_days, 10);
    assert_eq!(calendar.longest_streak, 8);
    assert_eq!(calendar.best_gap_days, 1);
    assert_eq!(calendar.selected_day.as_ref().unwrap().events.len(), 1);
    assert_eq!(activity.days, calendar.days);
    assert!(activity.previous_days.is_empty());
    let latest = query_deep_calendar(db, &scope, today, None).await?;
    assert_eq!(latest.selected_day.unwrap().local_date, "2026-04-11");

    let clock = query_deep_clock(db, &scope, today, Some(21)).await?;
    let sel_hour = clock.selected_hour.as_ref().unwrap();
    assert_eq!(sel_hour.plays, 8);
    assert_eq!(sel_hour.completed_plays, 8);
    assert_eq!(sel_hour.top_tracks[0].listened_ms, 800_000);
    assert!(clock.period_tone.is_none());
    assert!((sel_hour.tone_profile.avg_bpm - 120.0).abs() < 1e-6);
    assert!((sel_hour.tone_profile.valence - 0.8).abs() < 1e-6);
    let peak = query_deep_clock(db, &scope, today, None).await?;
    assert_eq!(peak.selected_hour.as_ref(), Some(sel_hour));
    let parts = query_artist_leaders(db, &scope, today, ArtistGrouping::Dayparts).await?;
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[&1].plays, peak.dayparts[1].plays);
    assert_eq!(parts[&4].plays, peak.dayparts[4].plays);
    let baseline = peak.period_tone.unwrap();
    assert_eq!(baseline.analyzed_plays, 4);
    assert!((baseline.avg_bpm - 120.0).abs() < 1e-6);
    let morning = query_deep_clock(db, &scope, today, Some(9)).await?;
    let sel_hour = morning.selected_hour.unwrap();
    assert_eq!(sel_hour.completed_plays, 0);
    assert_eq!(sel_hour.tone_profile.analyzed_plays, 0);
    assert_eq!(sel_hour.top_tracks[0].listened_ms, 36_000);

    let taste = query_deep_taste(db, &scope, today).await?;
    assert_eq!(taste.sound_worlds.len(), 2);
    let seasons = query_artist_leaders(db, &scope, today, ArtistGrouping::Seasons).await?;
    assert_eq!(seasons.len(), 1);
    assert_eq!(seasons[&0].plays, taste.seasons[0].plays);
    assert_eq!(taste.release_years.len(), 2);
    // A release date before the Unix epoch is still a valid listening credit.
    assert_eq!(taste.release_years[0].release_year, 1968);
    assert_eq!(taste.release_years[0].albums[0].key, album_uuid.to_string());
    assert_eq!(taste.release_years[0].albums[0].name, "Nebula LP");
    assert_eq!(taste.release_years[0].albums[0].plays, 4);
    assert_eq!(taste.release_years[1].albums[0].plays, 6);
    assert_eq!(taste.seasons[0].season, "Spring");
    assert_eq!(taste.seasons[0].plays, 10);

    let habits = query_deep_habits(db, &scope, today).await?;
    assert_eq!(lazy.total_sessions as usize, activity.total_sessions);
    assert_eq!(lazy.days, calendar.days);
    assert!(lazy.previous_days.is_empty());
    assert_eq!(lazy.previous_peak_hour, None);
    assert_eq!(lazy.previous_longest_streak, 0);
    assert!(lazy.previous_sound_world_shares.is_empty());
    assert_eq!(lazy.previous_sessions, 0);
    assert_eq!(lazy.skip_route, habits.skip_route);
    assert_eq!(lazy.skip_band, habits.skip_band);
    assert_eq!(habits.skip_band[2], 1); // 12 / 200 = 6%
    assert_eq!(habits.skip_band[4], 1); // 24 / 200 = 12%
    assert_eq!(lazy.sound_world_shares, taste.sound_worlds);
    assert_eq!(lazy.sound_world_timeline, taste.sound_world_timeline);
    assert_eq!(habits.played_through, 8);
    assert_eq!(habits.skipped, 2);
    assert_eq!(habits.skip_route[2], 1); // 12_000 / 5_000 = 2
    assert_eq!(habits.skip_route[4], 1); // 24_000 / 5_000 = 4
    assert_eq!(habits.cover_to_cover_albums.len(), 1);
    assert_eq!(habits.cover_to_cover_albums[0].plays, 10);

    // Detail comparisons span the same number of local days, including
    // boundaries inside a month and calendar days without an event.
    let recent = PeriodScope::Custom {
        start_date: "2026-04-07".to_owned(),
        end_date: "2026-04-12".to_owned(),
    };
    let volume = query_deep_activity(db, &recent, today).await?;
    assert_eq!(volume.days.len(), 4);
    assert_eq!(volume.previous_days.len(), 6);
    assert_eq!(volume.previous_days[0].local_date, "2026-04-01");
    let previous = query_deep_calendar(db, &recent, today, None).await?;
    assert_eq!(previous.previous_active_days, Some(6));
    let mix = query_deep_taste(db, &recent, today).await?;
    assert_eq!(mix.previous_sound_worlds.len(), 2);
    assert!(mix.previous_sound_worlds.iter().all(|w| w.plays == 3));
    let summary = query_overview_lazy(db, &recent, today).await?;
    assert_eq!(summary.previous_longest_streak, 6);
    assert_eq!(summary.previous_peak_hour, Some(21));
    assert_eq!(
        summary.previous_sound_world_shares,
        mix.previous_sound_worlds
    );
    assert_eq!(summary.previous_days, volume.previous_days);
    let outcomes = query_deep_habits(db, &recent, today).await?;
    assert_eq!(outcomes.previous_played_through, 6);
    assert_eq!(outcomes.previous_skipped, 0);
    assert_eq!(outcomes.previous_partial, 0);
    assert_eq!(outcomes.played_through, 2);
    assert_eq!(outcomes.skipped, 2);

    // Cosmos Init, Node Detail, Route, Journey, and SAE Steering
    let cosmos_init = query_cosmos_init(db, &scope, today, &pipeline, 0).await?;
    assert_eq!(cosmos_init.total_tracks, 2);
    assert_eq!(cosmos_init.lit_tracks, 2);
    assert_eq!(
        cosmos_init.packed_soa_20b.len(),
        2 * COSMOS_SOA_RECORD_BYTES
    );

    let detail = query_cosmos_node_detail(db, fid_a, &pipeline)
        .await?
        .expect("node detail");
    assert_eq!(detail.title, "Starlight");
    assert_eq!(detail.neighbors, vec![(fid_b as u32, 60_000)]);

    let route = query_cosmos_routes(db, fid_a, fid_b, &pipeline, 4)
        .await?
        .expect("route");
    assert_eq!(route.hops, vec![fid_a, fid_b]);

    let journey =
        query_cosmos_journeys(db, &scope, today, CosmosJourneyMode::ByMonth, &pipeline, 0).await?;
    assert_eq!(journey.points.len(), 1);
    assert_eq!(journey.points[0].label, "2026-04");

    let mem_idx = CosmosMemoryIndex::load(db, &pipeline).await?;
    let steered = mem_idx.steer(&[(0, 1), (1, -1)], 2);
    assert_eq!(steered[0].file_id, fid_a);
    assert!(steered[0].score > steered[1].score);

    let diag = query_history_diagnostics(db).await?;
    assert_eq!(diag.total_events, 10);
    assert_eq!(diag.dirty_dates_pending, 0);
    assert_eq!(diag.cosmos_indexed_tracks, 2);
    assert_eq!(diag.earliest_date.as_deref(), Some("2026-04-01"));
    assert_eq!(diag.latest_date.as_deref(), Some("2026-04-11"));

    // Silence unused Datelike warning if any
    let _ = today.year();
    Ok(())
}

#[tokio::test]
#[ignore]
async fn red_team_bench_50k_and_explain_plans() -> Result<()> {
    use sea_orm::{QueryOrder, QuerySelect, QueryTrait};
    use std::time::Instant;

    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let backend = db.get_database_backend();

    // Seed 2,000 tracks, 200 artists, 200 albums, semantic tone, and Cosmos coords
    let t_seed = Instant::now();
    let num_tracks = 2_000_usize;
    let num_artists = 200_usize;
    let num_albums = 200_usize;

    let artist_uuids: Vec<Uuid> = (0..num_artists).map(|_| Uuid::new_v4()).collect();
    let album_uuids: Vec<Uuid> = (0..num_albums).map(|_| Uuid::new_v4()).collect();
    let track_uuids: Vec<Uuid> = (0..num_tracks).map(|_| Uuid::new_v4()).collect();

    let pipeline = ActiveCosmosPipeline {
        pipeline_sha256: compute_pipeline_sha256("m", "p", "s", "c", "v"),
        projection_version: 1,
        taxonomy_version: 1,
    };

    let tx = db.begin().await?;
    for (i, &au) in artist_uuids.iter().enumerate() {
        portable_artists::Entity::insert(portable_artists::ActiveModel {
            name: Set(format!("Artist {i}")),
            group: Set("A".to_owned()),
            source_uuid: Set(au.to_string()),
            ..Default::default()
        })
        .exec_without_returning(&tx)
        .await?;
    }
    for (i, &alu) in album_uuids.iter().enumerate() {
        portable_albums::Entity::insert(portable_albums::ActiveModel {
            name: Set(format!("Album {i}")),
            group: Set("A".to_owned()),
            source_uuid: Set(alu.to_string()),
            ..Default::default()
        })
        .exec_without_returning(&tx)
        .await?;
        let ins_ed = Query::insert()
            .into_table(Alias::new("music_metadata_editions"))
            .columns([
                Alias::new("id"),
                Alias::new("directory_path"),
                Alias::new("needs_review"),
            ])
            .values_panic([alu.to_string().into(), "/music".into(), 0_i32.into()])
            .on_conflict(OnConflict::column(Alias::new("id")).do_nothing().to_owned())
            .to_owned();
        tx.execute_raw(backend.build(&ins_ed)).await?;
        let ins_disc = Query::insert()
            .into_table(Alias::new("music_metadata_discs"))
            .columns([
                Alias::new("id"),
                Alias::new("album_id"),
                Alias::new("disc_number"),
            ])
            .values_panic([
                format!("disc-{alu}-1").into(),
                alu.to_string().into(),
                1_i32.into(),
            ])
            .on_conflict(OnConflict::column(Alias::new("id")).do_nothing().to_owned())
            .to_owned();
        tx.execute_raw(backend.build(&ins_disc)).await?;
    }

    let sectors = [
        "acoustic",
        "electronic",
        "ambient",
        "energetic",
        "melancholic",
        "eclectic",
    ];
    let mut file_ids = Vec::with_capacity(num_tracks);
    for (i, &tu) in track_uuids.iter().enumerate() {
        let alu = album_uuids[i % num_albums];
        let au = artist_uuids[i % num_artists];
        media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set(format!("track_{i}.flac")),
            directory: Set("/music".to_owned()),
            extension: Set("flac".to_owned()),
            file_hash: Set(format!("fh-{i}")),
            content_hash: Set(Some("h".repeat(64))),
            content_size: Set(Some(1000)),
            last_modified: Set("2026-01-01".to_owned()),
            cover_art_uuid: Set(None),
            sample_rate: Set(44100),
            duration: Set(Decimal::from(200)),
            local_available: Set(true),
            source_uuid: Set(tu.to_string()),
            ..Default::default()
        })
        .exec_without_returning(&tx)
        .await?;
        let fid = (i + 1) as i32;
        file_ids.push(fid);

        let rec_id = format!("rec-{i}");
        let ins_rec = Query::insert()
            .into_table(Alias::new("music_metadata_recordings"))
            .columns([Alias::new("id")])
            .values_panic([rec_id.clone().into()])
            .to_owned();
        tx.execute_raw(backend.build(&ins_rec)).await?;

        let year = format!("{}", 1980 + (i % 46));
        let ins_audio = Query::insert()
            .into_table(Alias::new("music_metadata_audio"))
            .columns([
                Alias::new("file_id"),
                Alias::new("id"),
                Alias::new("disc_id"),
                Alias::new("recording_id"),
                Alias::new("title"),
                Alias::new("track_title_key"),
                Alias::new("import_date"),
                Alias::new("release_date"),
                Alias::new("original_release_date"),
            ])
            .values_panic([
                fid.into(),
                tu.to_string().into(),
                format!("disc-{alu}-1").into(),
                rec_id.into(),
                format!("Track {i}").into(),
                format!("track {i}").into(),
                "2026-01-01".into(),
                year.clone().into(),
                year.into(),
            ])
            .to_owned();
        tx.execute_raw(backend.build(&ins_audio)).await?;

        audio_artists::Entity::insert(audio_artists::ActiveModel {
            track_uuid: Set(tu.to_string()),
            artist_uuid: Set(au.to_string()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            ..Default::default()
        })
        .exec_without_returning(&tx)
        .await?;

        track_album_sources::Entity::insert(track_album_sources::ActiveModel {
            track_uuid: Set(tu.to_string()),
            track_number: Set(Some((i % 10 + 1) as i32)),
            album_uuid: Set(alu.to_string()),
            source_uuid: Set(tu.to_string()),
            ..Default::default()
        })
        .exec_without_returning(&tx)
        .await?;

        media_analysis_semantic_tone::Entity::insert(media_analysis_semantic_tone::ActiveModel {
            file_id: Set(fid),
            analysis_version: Set(semantic_tone::CURRENT_ANALYSIS_VERSION),
            source_hash: Set("h".repeat(64)),
            source_size: Set(1000),
            source_uuid: Set(tu.to_string()),
            model_sha256: Set("m".repeat(64)),
            bpm: Set(90.0 + (i % 60) as f64),
            bpm_confidence: Set(0.9),
            feel_hz: Set(2.0),
            key_id: Set(0),
            tones_json: Set(
                r#"{"valence":0.7,"arousal":0.5,"energy":0.6,"danceability":0.5,"acousticness":0.3,"instrumentalness":0.4}"#.to_owned(),
            ),
            channels_json: Set("{}".to_owned()),
            tags_json: Set("{}".to_owned()),
            embedding_dim: Set(0),
            embedding_blob: Set(Vec::new()),
            updated_at: Set("2026-04-01T00:00:00Z".to_owned()),
            ..Default::default()
        })
        .exec_without_returning(&tx)
        .await?;

        let coords_blob = encode_coords_blob(&[(0, [(i % 100) as f32 * 0.01, -0.5, 0.25])])?;
        let atoms_blob = encode_sae_top_atoms_blob(&[(1, 0.9), (2, 0.7)])?;
        let concepts: Vec<f32> = (0..64).map(|c| ((i + c) % 17) as f32 * 0.05).collect();
        let concepts_blob = encode_sae_concepts_blob(&concepts)?;
        let neighbors_blob = encode_neighbors_blob(&[(((i + 1) % num_tracks + 1) as u32, 50_000)])?;

        media_semantic_map_coords::Entity::insert(media_semantic_map_coords::ActiveModel {
            file_id: Set(fid),
            track_uuid: Set(tu.to_string()),
            pipeline_sha256: Set(pipeline.pipeline_sha256.clone()),
            projection_version: Set(pipeline.projection_version),
            taxonomy_version: Set(pipeline.taxonomy_version),
            sector_id: Set(sectors[i % sectors.len()].to_owned()),
            sector_confidence: Set(0.9),
            coords_blob: Set(coords_blob),
            sae_top_atoms_blob: Set(atoms_blob),
            sae_concepts_blob: Set(concepts_blob),
            neighbors_blob: Set(neighbors_blob),
            updated_at: Set("2026-04-01T00:00:00Z".to_owned()),
        })
        .exec_without_returning(&tx)
        .await?;
    }

    // Seed 50,000 playback_history_events across 1,000 days (2024-03-20 .. 2026-12-15)
    let base_date = NaiveDate::from_ymd_opt(2024, 3, 20).unwrap();
    let outcomes = [
        "played_through",
        "played_through",
        "played_through",
        "played_through",
        "played_through",
        "played_through",
        "played_through",
        "partial",
        "partial",
        "skipped",
    ];
    let contexts = [
        "album", "playlist", "queue", "mix", "search", "artist", "unknown",
    ];
    let mut dirty_dates = std::collections::BTreeSet::new();
    let mut batch = Vec::with_capacity(40);
    for idx in 0..50_000_usize {
        let day_offset = (idx / 50) as i64;
        let nd = base_date + chrono::Duration::days(day_offset);
        let local_date = format!("{:04}-{:02}-{:02}", nd.year(), nd.month(), nd.day());
        dirty_dates.insert(local_date.clone());
        let hour = ((idx % 24) as u32) as i32;
        let min = ((idx * 7) % 60) as u32;
        let sec = ((idx * 13) % 60) as u32;
        let started_at = format!("{local_date}T{:02}:{:02}:{:02}Z", hour, min, sec);
        let ended_at = format!(
            "{local_date}T{:02}:{:02}:{:02}Z",
            hour,
            min,
            Ord::min(sec + 3, 59)
        );
        let outcome = outcomes[idx % outcomes.len()];
        let listened_ms = if outcome == "skipped" {
            5_000 + ((idx % 25) as i64) * 1_000
        } else {
            180_000 + ((idx % 60) as i64) * 1_000
        };
        let t_idx = (idx * 37) % num_tracks;
        let sid = format!("sess-{:05}", idx / 10);
        batch.push(playback_history_events::ActiveModel {
            event_uuid: Set(Uuid::new_v4().to_string()),
            media_source_kind: Set("local".to_owned()),
            track_key: Set(track_uuids[t_idx].to_string()),
            content_hash: Set(None),
            device_id: Set(device.to_string()),
            started_at: Set(started_at),
            ended_at: Set(ended_at),
            local_tz_offset_min: Set(0),
            local_date: Set(local_date),
            local_hour: Set(hour),
            listened_ms: Set(listened_ms),
            track_duration_ms: Set(200_000),
            outcome: Set(outcome.to_owned()),
            source_context: Set(contexts[idx % contexts.len()].to_owned()),
            source_entity_uuid: Set(None),
            session_id: Set(sid),
            snap_title: Set(format!("Track {t_idx}")),
            snap_artist: Set(format!("Artist {}", t_idx % num_artists)),
            snap_album: Set(format!("Album {}", t_idx % num_albums)),
            ext_json: Set(None),
            ..Default::default()
        });
        if batch.len() == 40 {
            playback_history_events::Entity::insert_many(std::mem::take(&mut batch))
                .exec_without_returning(&tx)
                .await?;
        }
    }
    if !batch.is_empty() {
        playback_history_events::Entity::insert_many(batch)
            .exec_without_returning(&tx)
            .await?;
    }
    let dirty_models: Vec<_> = dirty_dates
        .into_iter()
        .map(|d| history_dirty_dates::ActiveModel { local_date: Set(d) })
        .collect();
    for chunk in dirty_models.chunks(400) {
        history_dirty_dates::Entity::insert_many(chunk.to_vec())
            .exec_without_returning(&tx)
            .await?;
    }
    tx.commit().await?;
    eprintln!("Seeded 2k tracks + 50k events in {:?}", t_seed.elapsed());

    // Measure drain_all_dirty_dates_chunked
    let t_drain = Instant::now();
    let drained = drain_all_dirty_dates_chunked(db, 100).await?;
    eprintln!(
        "drain_all_dirty_dates_chunked({drained} days / 50k events): {:?}",
        t_drain.elapsed()
    );

    // RAW SQL JUSTIFICATION: SQLite `PRAGMA` and `ANALYZE` statements have no SeaORM/SeaQuery builder and are test-only.
    db.execute_raw(Statement::from_string(
        backend,
        "PRAGMA cache_size = -8192".to_owned(),
    ))
    .await?;
    db.execute_raw(Statement::from_string(
        backend,
        "PRAGMA temp_store = MEMORY".to_owned(),
    ))
    .await?;
    db.execute_raw(Statement::from_string(backend, "ANALYZE".to_owned()))
        .await?;

    // Helper to explain an actual SeaORM Statement
    async fn explain_stmt(db: &DatabaseConnection, label: &str, stmt: Statement) -> Result<()> {
        // RAW SQL JUSTIFICATION: SQLite `EXPLAIN QUERY PLAN` has no SeaORM/SeaQuery builder and is test-only.
        let sql = format!("EXPLAIN QUERY PLAN {}", stmt.sql);
        let rows = db
            .query_all_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                sql,
                stmt.values.map(|v| v.0).unwrap_or_default(),
            ))
            .await?;
        let plan: Vec<String> = rows
            .into_iter()
            .map(|r| r.try_get_by_index::<String>(3).unwrap_or_default())
            .collect();
        eprintln!(
            "\n[PLAN] {label}:\n  SQL: {}\n  EQP: {}",
            stmt.sql,
            plan.join(" | ")
        );
        Ok(())
    }

    // Check ACTUAL SeaORM-generated SQL plans!
    let s1 = playback_history_events::Entity::find()
        .select_only()
        .column(playback_history_events::Column::ListenedMs)
        .column(playback_history_events::Column::TrackDurationMs)
        .filter(playback_history_events::Column::Outcome.eq("skipped"))
        .build(backend);
    explain_stmt(db, "query_skip_distribution (All Time)", s1).await?;

    let s2 = playback_history_events::Entity::find()
        .select_only()
        .column(playback_history_events::Column::ListenedMs)
        .column(playback_history_events::Column::TrackDurationMs)
        .filter(playback_history_events::Column::Outcome.eq("skipped"))
        .filter(playback_history_events::Column::LocalDate.gte("2026-01-01"))
        .filter(playback_history_events::Column::LocalDate.lte("2026-12-15"))
        .build(backend);
    explain_stmt(db, "query_skip_distribution (Year 2026)", s2).await?;

    let s3 = playback_history_events::Entity::find()
        .select_only()
        .column(playback_history_events::Column::TrackKey)
        .expr_as(
            sea_orm::sea_query::Func::count(Expr::col(playback_history_events::Column::TrackKey)),
            "plays",
        )
        .filter(playback_history_events::Column::LocalHour.eq(21))
        .group_by(playback_history_events::Column::TrackKey)
        .build(backend);
    explain_stmt(db, "query_deep_clock selected_hour (All Time)", s3).await?;

    let s4 = media_semantic_map_coords::Entity::find()
        .select_only()
        .column(media_semantic_map_coords::Column::TrackUuid)
        .column(media_semantic_map_coords::Column::SectorId)
        .filter(
            media_semantic_map_coords::Column::TrackUuid
                .is_in(track_uuids[..20].iter().map(Uuid::to_string)),
        )
        .build(backend);
    explain_stmt(db, "fetch_track_sectors (IN 20)", s4).await?;

    let s5 = history_sessions::Entity::find()
        .filter(history_sessions::Column::LocalDate.gte("2026-01-01"))
        .filter(history_sessions::Column::LocalDate.lte("2026-12-15"))
        .order_by_desc(history_sessions::Column::ListenedMs)
        .build(backend);
    explain_stmt(db, "query_deep_activity sessions (Year 2026)", s5).await?;

    let s6 = history_sessions::Entity::find()
        .order_by_desc(history_sessions::Column::ListenedMs)
        .build(backend);
    explain_stmt(db, "query_deep_activity sessions (All Time)", s6).await?;

    let s7 = playback_history_events::Entity::find()
        .select_only()
        .column(playback_history_events::Column::TrackKey)
        .column(playback_history_events::Column::LocalDate)
        .column(playback_history_events::Column::SessionId)
        .order_by_asc(playback_history_events::Column::StartedAt)
        .build(backend);
    explain_stmt(db, "query_cosmos_journeys (All Time)", s7).await?;

    let s8 = history_daily_rollups::Entity::find()
        .select_only()
        .column(history_daily_rollups::Column::LocalDate)
        .column(history_daily_rollups::Column::Plays)
        .filter(history_daily_rollups::Column::LocalYear.eq(2026))
        .order_by_desc(history_daily_rollups::Column::LocalDate)
        .build(backend);
    explain_stmt(db, "query_timeline_page (2026)", s8).await?;

    let s9 = media_semantic_map_coords::Entity::find()
        .select_only()
        .column(media_semantic_map_coords::Column::FileId)
        .column(media_semantic_map_coords::Column::TrackUuid)
        .filter(media_semantic_map_coords::Column::PipelineSha256.eq(&pipeline.pipeline_sha256))
        .filter(
            media_semantic_map_coords::Column::ProjectionVersion.eq(pipeline.projection_version),
        )
        .filter(media_semantic_map_coords::Column::TaxonomyVersion.eq(pipeline.taxonomy_version))
        .order_by_asc(media_semantic_map_coords::Column::FileId)
        .build(backend);
    explain_stmt(db, "active_cosmos_query (ORDER BY file_id)", s9).await?;

    let s10 = history_monthly_track_rollups::Entity::find()
        .select_only()
        .column(history_monthly_track_rollups::Column::TrackKey)
        .column_as(
            Expr::col(history_monthly_track_rollups::Column::FirstLocalDate).min(),
            "min_date",
        )
        .filter(
            history_monthly_track_rollups::Column::TrackKey
                .is_in(track_uuids[..20].iter().map(Uuid::to_string)),
        )
        .group_by(history_monthly_track_rollups::Column::TrackKey)
        .build(backend);
    explain_stmt(db, "fetch_ever_first_dates (IN 20)", s10).await?;

    let s11 = media_analysis_semantic_tone::Entity::find()
        .select_only()
        .column(media_analysis_semantic_tone::Column::FileId)
        .column(media_analysis_semantic_tone::Column::AnalysisVersion)
        .column(media_analysis_semantic_tone::Column::Bpm)
        .column(media_analysis_semantic_tone::Column::TonesJson)
        .filter(media_analysis_semantic_tone::Column::FileId.is_in(file_ids[..20].iter().copied()))
        .build(backend);
    explain_stmt(db, "query_deep_clock semantic_tone (IN 20)", s11).await?;

    use playback_history_events::Column as EventColumn;
    let s12 = playback_history_events::Entity::find()
        .select_only()
        .columns([
            EventColumn::TrackKey,
            EventColumn::SnapTitle,
            EventColumn::SnapArtist,
            EventColumn::SnapAlbum,
        ])
        .filter(EventColumn::Id.is_in(1..=20))
        .build(backend);
    explain_stmt(db, "resolve_track_metadata snapshot by event ID", s12).await?;

    // Benchmark ALL hot query paths on 50k rows
    let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
    let y2026 = PeriodScope::Year { year: 2026 };
    let all_time = PeriodScope::All;

    macro_rules! bench {
        ($label:expr, $expr:expr) => {{
            let t = Instant::now();
            let _ = $expr?;
            eprintln!(
                "[BENCH] {:<44} {:>8.2} ms",
                $label,
                t.elapsed().as_secs_f64() * 1000.0
            );
        }};
    }

    eprintln!("\n=== 50k-Row Query Latencies ===");
    bench!("query_jump_list", query_jump_list(db, today).await);
    bench!(
        "query_overview_core (Year 2026)",
        query_overview_core(db, &y2026, today).await
    );
    bench!(
        "query_overview_core (All Time)",
        query_overview_core(db, &all_time, today).await
    );
    bench!(
        "query_overview_lazy (Year 2026)",
        query_overview_lazy(db, &y2026, today).await
    );
    bench!(
        "query_overview_lazy (All Time)",
        query_overview_lazy(db, &all_time, today).await
    );
    bench!(
        "query_deep_activity (Year 2026)",
        query_deep_activity(db, &y2026, today).await
    );
    bench!(
        "query_deep_activity (All Time)",
        query_deep_activity(db, &all_time, today).await
    );
    bench!(
        "query_artist_leaders (Week, All Time)",
        query_artist_leaders(db, &all_time, today, ArtistGrouping::Week).await
    );
    bench!(
        "query_artist_leaders (Dayparts, All Time)",
        query_artist_leaders(db, &all_time, today, ArtistGrouping::Dayparts).await
    );
    bench!(
        "query_deep_top_charts (Year 2026)",
        query_deep_top_charts(db, &y2026, today).await
    );
    bench!(
        "query_deep_top_charts (All Time)",
        query_deep_top_charts(db, &all_time, today).await
    );
    bench!(
        "query_deep_calendar (Year 2026)",
        query_deep_calendar(db, &y2026, today, Some("2026-06-15")).await
    );
    bench!(
        "query_deep_calendar (All Time)",
        query_deep_calendar(db, &all_time, today, Some("2026-06-15")).await
    );
    bench!(
        "query_deep_clock (Year 2026, h=21)",
        query_deep_clock(db, &y2026, today, Some(21)).await
    );
    bench!(
        "query_deep_clock (All Time, h=21)",
        query_deep_clock(db, &all_time, today, Some(21)).await
    );
    bench!(
        "query_deep_taste (Year 2026)",
        query_deep_taste(db, &y2026, today).await
    );
    bench!(
        "query_deep_taste (All Time)",
        query_deep_taste(db, &all_time, today).await
    );
    bench!(
        "query_deep_habits (Year 2026)",
        query_deep_habits(db, &y2026, today).await
    );
    bench!(
        "query_deep_habits (All Time)",
        query_deep_habits(db, &all_time, today).await
    );
    bench!(
        "query_timeline_page (2026)",
        query_timeline_page(db, Some(2026)).await
    );
    bench!(
        "query_entity_flyout (Artist All Time)",
        query_entity_flyout(
            db,
            &HistoryEntityRef {
                kind: HistoryEntityKind::Artist,
                key: artist_uuids[0].to_string()
            },
            &all_time,
            today
        )
        .await
    );
    bench!(
        "query_entity_flyout (Album All Time)",
        query_entity_flyout(
            db,
            &HistoryEntityRef {
                kind: HistoryEntityKind::Album,
                key: album_uuids[0].to_string()
            },
            &all_time,
            today
        )
        .await
    );
    bench!(
        "query_entity_flyout (Track All Time)",
        query_entity_flyout(
            db,
            &HistoryEntityRef {
                kind: HistoryEntityKind::Track,
                key: track_uuids[0].to_string()
            },
            &all_time,
            today
        )
        .await
    );
    let preview = query_cosmos_preview(db, &all_time, today).await?;
    assert!(preview.packed_soa_20b.len() <= 1000 * COSMOS_SOA_RECORD_BYTES);
    assert_eq!(preview.lit_tracks, num_tracks);
    bench!(
        "query_cosmos_preview (All Time)",
        query_cosmos_preview(db, &all_time, today).await
    );
    bench!(
        "query_cosmos_init (All Time)",
        query_cosmos_init(db, &all_time, today, &pipeline, 0).await
    );
    bench!(
        "query_cosmos_journeys (ByMonth All Time)",
        query_cosmos_journeys(
            db,
            &all_time,
            today,
            CosmosJourneyMode::ByMonth,
            &pipeline,
            0
        )
        .await
    );

    let t_load = Instant::now();
    let idx = CosmosMemoryIndex::load(db, &pipeline).await?;
    eprintln!(
        "[BENCH] {:<44} {:>8.2} ms",
        "CosmosMemoryIndex::load (2k tracks)",
        t_load.elapsed().as_secs_f64() * 1000.0
    );
    let t_steer = Instant::now();
    let _ = idx.steer(&[(0, 1), (1, -1), (5, 1)], 50);
    eprintln!(
        "[BENCH] {:<44} {:>8.2} ms",
        "CosmosMemoryIndex::steer (2k tracks)",
        t_steer.elapsed().as_secs_f64() * 1000.0
    );

    Ok(())
}

#[tokio::test]
async fn multi_device_delete_convergence_cleans_remote_rollups() -> Result<()> {
    let namespace = Uuid::new_v4();
    let actor_a = Uuid::new_v4();
    let actor_b = Uuid::new_v4();

    let device_a = support::SqlLibrary::new(namespace, actor_a).await?;
    let device_b = support::SqlLibrary::new(namespace, actor_b).await?;
    let track_uuid = Uuid::new_v4();
    let e1_uuid = Uuid::new_v4();
    let e2_uuid = Uuid::new_v4();

    // Device A records two events on two different dates.
    record_playback_event(
        &device_a.db,
        &device_a.sync_store.record_store(),
        RecordPlayInput {
            event_uuid: Some(e1_uuid),
            media_source_kind: MediaSourceKind::Local,
            track_key: track_uuid.to_string(),
            content_hash: None,
            device_id: actor_a,
            started_at: Utc.with_ymd_and_hms(2026, 8, 10, 12, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 8, 10, 12, 3, 0).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 180_000,
            track_duration_ms: 180_000,
            ended_naturally: true,
            origin: PlaybackOrigin {
                context: PlaySourceContext::Album,
                entity_uuid: None,
            },
            snap_title: "Sync Track 1".into(),
            snap_artist: "Sync Artist".into(),
            snap_album: "Sync Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;
    record_playback_event(
        &device_a.db,
        &device_a.sync_store.record_store(),
        RecordPlayInput {
            event_uuid: Some(e2_uuid),
            media_source_kind: MediaSourceKind::Local,
            track_key: track_uuid.to_string(),
            content_hash: None,
            device_id: actor_a,
            started_at: Utc.with_ymd_and_hms(2026, 8, 11, 12, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 8, 11, 12, 3, 0).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 180_000,
            track_duration_ms: 180_000,
            ended_naturally: true,
            origin: PlaybackOrigin {
                context: PlaySourceContext::Album,
                entity_uuid: None,
            },
            snap_title: "Sync Track 2".into(),
            snap_artist: "Sync Artist".into(),
            snap_album: "Sync Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;
    drain_all_dirty_dates_chunked(&device_a.db, 50).await?;
    assert_eq!(
        history_daily_rollups::Entity::find()
            .all(&device_a.db)
            .await?
            .len(),
        2
    );

    // Sync Device A -> Device B; B projects events, marks dirty dates, and drains rollups.
    support::exchange(&device_a.peer, &device_b.peer).await?;
    let b_dirty: Vec<String> = history_dirty_dates::Entity::find()
        .all(&device_b.db)
        .await?
        .into_iter()
        .map(|row| row.local_date)
        .collect();
    assert_eq!(b_dirty.len(), 2);
    drain_all_dirty_dates_chunked(&device_b.db, 50).await?;
    assert_eq!(
        history_daily_rollups::Entity::find()
            .all(&device_b.db)
            .await?
            .len(),
        2
    );
    assert_eq!(
        history_sessions::Entity::find()
            .all(&device_b.db)
            .await?
            .len(),
        2
    );

    // Device B deletes e1 via single delete and e2 via range delete.
    assert!(
        delete_playback_event(&device_b.db, &device_b.sync_store.record_store(), e1_uuid).await?
    );
    assert_eq!(
        delete_playback_events_in_range(
            &device_b.db,
            &device_b.sync_store.record_store(),
            "2026-08-11",
            "2026-08-11",
        )
        .await?,
        1
    );
    drain_all_dirty_dates_chunked(&device_b.db, 50).await?;
    assert!(
        playback_history_events::Entity::find()
            .all(&device_b.db)
            .await?
            .is_empty()
    );
    assert!(
        history_daily_rollups::Entity::find()
            .all(&device_b.db)
            .await?
            .is_empty()
    );
    assert!(
        history_monthly_track_rollups::Entity::find()
            .all(&device_b.db)
            .await?
            .is_empty()
    );
    assert!(
        history_sessions::Entity::find()
            .all(&device_b.db)
            .await?
            .is_empty()
    );

    // Sync Device B -> Device A; A projects tombstones, marks dirty dates, and converges rollups.
    support::exchange(&device_b.peer, &device_a.peer).await?;
    assert!(
        playback_history_events::Entity::find()
            .all(&device_a.db)
            .await?
            .is_empty()
    );
    let a_dirty: Vec<String> = history_dirty_dates::Entity::find()
        .all(&device_a.db)
        .await?
        .into_iter()
        .map(|row| row.local_date)
        .collect();
    assert_eq!(a_dirty.len(), 2);

    drain_all_dirty_dates_chunked(&device_a.db, 50).await?;
    assert!(
        history_daily_rollups::Entity::find()
            .all(&device_a.db)
            .await?
            .is_empty()
    );
    assert!(
        history_monthly_track_rollups::Entity::find()
            .all(&device_a.db)
            .await?
            .is_empty()
    );
    assert!(
        history_sessions::Entity::find()
            .all(&device_a.db)
            .await?
            .is_empty()
    );
    assert!(
        history_dirty_dates::Entity::find()
            .all(&device_a.db)
            .await?
            .is_empty()
    );

    Ok(())
}

#[tokio::test]
async fn mixed_history_queries_never_serve_a_still_dirty_snapshot() -> Result<()> {
    let lib = support::SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &lib.db;
    let scope = PeriodScope::Month {
        year: 2026,
        month: 9,
    };
    let today = NaiveDate::from_ymd_opt(2026, 10, 5).unwrap();
    let entity = HistoryEntityRef {
        kind: HistoryEntityKind::Track,
        key: Uuid::new_v4().to_string(),
    };
    let pipeline = ActiveCosmosPipeline {
        pipeline_sha256: "d".repeat(64),
        projection_version: 1,
        taxonomy_version: 1,
    };
    // RAW SQL JUSTIFICATION: a test-only trigger reliably simulates a new
    // invalidation after *every* drain, including the replacement transaction.
    db.execute_unprepared(
        "INSERT INTO history_dirty_dates(local_date) VALUES ('2026-09-01');
         CREATE TRIGGER dirty_again AFTER DELETE ON history_dirty_dates BEGIN
           INSERT INTO history_dirty_dates(local_date) VALUES (OLD.local_date);
         END;",
    )
    .await?;

    let journey =
        || query_cosmos_journeys(db, &scope, today, CosmosJourneyMode::ByMonth, &pipeline, 0);
    let overview = || query_overview_core(db, &scope, today);
    let flyout = || query_entity_flyout(db, &entity, &scope, today);
    for result in [
        overview().await.err(),
        flyout().await.err(),
        journey().await.err(),
        query_deep_top_charts(db, &scope, today).await.err(),
        query_deep_clock(db, &scope, today, Some(8)).await.err(),
        query_deep_habits(db, &scope, today).await.err(),
        query_artist_leaders(db, &scope, today, ArtistGrouping::Week)
            .await
            .err(),
        query_cosmos_init(db, &scope, today, &pipeline, 0)
            .await
            .err(),
        query_cosmos_preview(db, &scope, today).await.err(),
    ] {
        let error = result.expect("a constantly invalidated read must ask for a retry");
        assert!(error.to_string().contains("retry"), "{error}");
    }
    // An invalidation outside the range must not prevent a subsequent read.
    db.execute_unprepared(
        "DROP TRIGGER dirty_again;
         INSERT INTO history_dirty_dates(local_date) VALUES ('2026-11-01');",
    )
    .await?;
    assert_eq!(overview().await?.plays, 0);
    flyout().await?;
    journey().await?;
    assert_eq!(history_dirty_dates::Entity::find().all(db).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn concurrent_overview_queries_and_recording_on_dirty_dates() -> Result<()> {
    let namespace = Uuid::new_v4();
    let device_id = Uuid::new_v4();
    let lib = support::SqlLibrary::new_persistent(namespace, device_id).await?;
    let store = lib.sync_store.record_store();
    let track_uuid = Uuid::new_v4();
    let today = NaiveDate::from_ymd_opt(2026, 9, 15).unwrap();
    let scope = PeriodScope::Month {
        year: 2026,
        month: 9,
    };

    // Seed 6 dirty dates across September 2026 without draining yet.
    for day in 1..=6_u32 {
        record_playback_event(
            &lib.db,
            &store,
            RecordPlayInput {
                event_uuid: None,
                media_source_kind: MediaSourceKind::Local,
                track_key: track_uuid.to_string(),
                content_hash: None,
                device_id,
                started_at: Utc.with_ymd_and_hms(2026, 9, day, 10, 0, 0).unwrap(),
                ended_at: Utc.with_ymd_and_hms(2026, 9, day, 10, 3, 0).unwrap(),
                local_tz_offset_min: 0,
                listened_ms: 180_000,
                track_duration_ms: 180_000,
                ended_naturally: true,
                origin: PlaybackOrigin {
                    context: PlaySourceContext::Album,
                    entity_uuid: None,
                },
                snap_title: format!("Seed Track {day}"),
                snap_artist: "Concurrent Artist".into(),
                snap_album: "Concurrent Album".into(),
                ext_json: None,
                policy: RecordingPolicy::Normal,
            },
        )
        .await?;
    }

    // Race concurrent overview core + overview lazy + rapid playback event recording
    // on the same file-backed multi-connection SQLite pool.
    let db_core_1 = lib.db.clone();
    let db_core_2 = lib.db.clone();
    let db_lazy_1 = lib.db.clone();
    let db_lazy_2 = lib.db.clone();
    let db_rec_1 = lib.db.clone();
    let db_rec_2 = lib.db.clone();
    let db_rec_3 = lib.db.clone();
    let store_1 = store.clone();
    let store_2 = store.clone();
    let store_3 = store.clone();
    let scope_c1 = scope.clone();
    let scope_c2 = scope.clone();
    let scope_l1 = scope.clone();
    let scope_l2 = scope.clone();

    let make_burst_input = |minute: u32| RecordPlayInput {
        event_uuid: None,
        media_source_kind: MediaSourceKind::Local,
        track_key: track_uuid.to_string(),
        content_hash: None,
        device_id,
        started_at: Utc.with_ymd_and_hms(2026, 9, 10, 14, minute, 0).unwrap(),
        ended_at: Utc
            .with_ymd_and_hms(2026, 9, 10, 14, minute + 3, 0)
            .unwrap(),
        local_tz_offset_min: 0,
        listened_ms: 180_000,
        track_duration_ms: 180_000,
        ended_naturally: true,
        origin: PlaybackOrigin {
            context: PlaySourceContext::Album,
            entity_uuid: None,
        },
        snap_title: format!("Burst Track {minute}"),
        snap_artist: "Concurrent Artist".into(),
        snap_album: "Concurrent Album".into(),
        ext_json: None,
        policy: RecordingPolicy::Normal,
    };

    let burst_1 = make_burst_input(0);
    let burst_2 = make_burst_input(4);
    let burst_3 = make_burst_input(8);

    let (c1, c2, l1, l2, r1, r2, r3) = tokio::join!(
        tokio::spawn(async move { query_overview_core(&db_core_1, &scope_c1, today).await }),
        tokio::spawn(async move { query_overview_core(&db_core_2, &scope_c2, today).await }),
        tokio::spawn(async move { query_overview_lazy(&db_lazy_1, &scope_l1, today).await }),
        tokio::spawn(async move { query_overview_lazy(&db_lazy_2, &scope_l2, today).await }),
        tokio::spawn(async move { record_playback_event(&db_rec_1, &store_1, burst_1).await }),
        tokio::spawn(async move { record_playback_event(&db_rec_2, &store_2, burst_2).await }),
        tokio::spawn(async move { record_playback_event(&db_rec_3, &store_3, burst_3).await }),
    );

    for core in [c1??, c2??] {
        assert_eq!(core.top_tracks.len(), 1);
        assert_eq!(core.top_tracks[0].plays, core.plays);
        assert_eq!(core.top_tracks[0].listened_ms, core.listened_ms);
    }
    let _ = l1??;
    let _ = l2??;
    let ev1 = r1??.expect("burst event 1 recorded");
    let ev2 = r2??.expect("burst event 2 recorded");
    let ev3 = r3??.expect("burst event 3 recorded");

    // All three rapid burst events on 2026-09-10 (within 1800s) must share one session ID.
    assert_eq!(ev1.session_id, ev2.session_id);
    assert_eq!(ev2.session_id, ev3.session_id);

    // Final post-race query must converge cleanly with all 9 plays and zero dirty dates.
    let final_core = query_overview_core(&lib.db, &scope, today).await?;
    let final_lazy = query_overview_lazy(&lib.db, &scope, today).await?;
    assert_eq!(final_core.plays, 9);
    assert_eq!(final_core.active_days, 7);
    assert_eq!(final_lazy.active_days, 7);
    assert!(
        history_dirty_dates::Entity::find()
            .all(&lib.db)
            .await?
            .is_empty()
    );

    Ok(())
}

#[tokio::test]
async fn zero_duration_classification_and_incognito_stats_consistency() -> Result<()> {
    // Zero-duration (streams / unknown duration): never NaN/Inf, drops <5s abandoned plays,
    // skips 5s..30s abandoned plays, and classifies >=30s abandoned plays as Partial (not Skipped).
    assert_eq!(classify_outcome(false, 2_000, 0), None);
    assert_eq!(
        classify_outcome(false, 15_000, 0),
        Some(PlayOutcome::Skipped)
    );
    assert_eq!(
        classify_outcome(false, 120_000, 0),
        Some(PlayOutcome::Partial)
    );
    assert_eq!(
        classify_outcome(true, 120_000, 0),
        Some(PlayOutcome::Partial)
    );
    assert_eq!(
        classify_outcome(true, 240_000, 0),
        Some(PlayOutcome::PlayedThrough)
    );
    assert_eq!(
        PlaySourceContext::from_str_lossy("Album"),
        PlaySourceContext::Album
    );
    assert_eq!(
        PlaySourceContext::from_str_lossy("  PLAYLIST "),
        PlaySourceContext::Playlist
    );

    // Incognito must write zero rows to playback_history_events AND zero rows to media_file_stats.
    let namespace = Uuid::new_v4();
    let device_id = Uuid::new_v4();
    let lib = support::SqlLibrary::new_persistent(namespace, device_id).await?;
    let store = lib.sync_store.record_store();
    let track_uuid = Uuid::new_v4();
    seed_local_track(
        &lib.db,
        track_uuid,
        "Incognito Track",
        &[(Uuid::new_v4(), "Private Artist")],
        None,
        None,
        Some("2026"),
    )
    .await?;

    let played = record_playback_event(
        &lib.db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: track_uuid.to_string(),
            content_hash: None,
            device_id,
            started_at: Utc.with_ymd_and_hms(2026, 10, 1, 10, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 10, 1, 10, 3, 20).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 200_000,
            track_duration_ms: 200_000,
            ended_naturally: true,
            origin: PlaybackOrigin {
                context: PlaySourceContext::Album,
                entity_uuid: None,
            },
            snap_title: "Incognito Track".into(),
            snap_artist: "Private Artist".into(),
            snap_album: String::new(),
            ext_json: None,
            policy: RecordingPolicy::Incognito,
        },
    )
    .await?;
    assert!(played.is_none());

    let skipped = record_playback_event(
        &lib.db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: track_uuid.to_string(),
            content_hash: None,
            device_id,
            started_at: Utc.with_ymd_and_hms(2026, 10, 1, 10, 5, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 10, 1, 10, 5, 15).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 15_000,
            track_duration_ms: 200_000,
            ended_naturally: false,
            origin: PlaybackOrigin {
                context: PlaySourceContext::Queue,
                entity_uuid: None,
            },
            snap_title: "Incognito Track".into(),
            snap_artist: "Private Artist".into(),
            snap_album: String::new(),
            ext_json: None,
            policy: RecordingPolicy::Incognito,
        },
    )
    .await?;
    assert!(skipped.is_none());

    assert!(
        playback_history_events::Entity::find()
            .all(&lib.db)
            .await?
            .is_empty()
    );
    assert!(
        media_file_stats::Entity::find()
            .all(&lib.db)
            .await?
            .is_empty()
    );

    Ok(())
}

#[tokio::test]
async fn skip_band_uses_recorded_progress_and_preserves_time_statistics() -> Result<()> {
    use sea_orm_migration::{MigratorTrait, SchemaManager};

    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();
    let track = Uuid::new_v4();
    let file = seed_local_track(db, track, "Short track", &[], None, None, None).await?;
    let today = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
    let scope = PeriodScope::Custom {
        start_date: "2026-05-01".into(),
        end_date: "2026-05-01".into(),
    };
    let previous = Utc.with_ymd_and_hms(2026, 4, 30, 23, 58, 0).unwrap();
    let removed_event = Uuid::new_v4();
    // Simulate a library that recorded its history before the index upgrade.
    let manager = SchemaManager::new(db);
    let migration = migration::Migrator::migrations()
        .into_iter()
        .find(|step| step.name() == "m20261217_000048_cover_history_skip_progress")
        .expect("skip progress migration is registered");
    migration.down(&manager).await?;
    // A short track makes every 2.5% boundary recordable as a skip. The live
    // library entry has a different duration from all of these snapshots.
    let plays = [(5_000, 20_000, false)]
        .into_iter()
        .chain((0..40).map(|i| (i * 100, 4_000, false)))
        .chain([
            (99, 4_000, false),        // immediately below the second interval
            (4_000, 4_000, false),     // 100%
            (6_000, 4_000, false),     // past the end
            (6_000, 12_000, false),    // same listened time, different fraction
            (6_000, 0, false),         // unknown length, time statistics only
            (183_000, 500_000, false), // last time bin, progress bin 14
            (30_000, 60_000, false),   // partial
            (4_000, 4_000, true),      // completed
        ]);
    for (i, (listened_ms, track_duration_ms, ended_naturally)) in plays.enumerate() {
        let started_at = previous + chrono::Duration::minutes(i as i64 * 4);
        let event = record_playback_event(
            db,
            &store,
            RecordPlayInput {
                event_uuid: (listened_ms == 183_000).then_some(removed_event),
                media_source_kind: MediaSourceKind::Local,
                track_key: track.to_string(),
                content_hash: None,
                device_id: device,
                started_at,
                ended_at: started_at + chrono::Duration::milliseconds(listened_ms),
                local_tz_offset_min: 0,
                listened_ms,
                track_duration_ms,
                ended_naturally,
                origin: PlaybackOrigin::default(),
                snap_title: "Short track".into(),
                snap_artist: "Artist".into(),
                snap_album: "Album".into(),
                ext_json: None,
                policy: RecordingPolicy::Normal,
            },
        )
        .await?;
        assert!(event.is_some(), "missing history event {i}");
    }

    let mut expected = vec![1; 40];
    expected[0] += 1;
    expected[14] += 1;
    expected[20] += 1;
    expected[39] += 2;
    let prior = query_overview_lazy(db, &scope, today).await?;
    migration.up(&manager).await?;
    let lazy = query_overview_lazy(db, &scope, today).await?;
    assert_eq!(prior, lazy);
    assert_eq!(lazy.skip_band, expected);
    assert_eq!(lazy.skip_route.len(), 36);
    assert_eq!(lazy.skip_route[0], 42);
    assert_eq!(lazy.skip_route[1], 3);
    assert_eq!(lazy.skip_route[35], 1);
    assert_eq!(lazy.median_skip_ms, 2_200);

    media_files::Entity::delete_by_id(file).exec(db).await?;
    let habits = query_deep_habits(db, &scope, today).await?;
    assert_eq!(habits.skip_band, expected);
    assert_eq!(habits.skip_route, lazy.skip_route);
    assert_eq!(habits.median_skip_ms, lazy.median_skip_ms);
    assert_eq!(habits.skip_stretch_ms, 2_300);
    assert_eq!(habits.skipped, 46);
    assert_eq!(habits.previous_skipped, 1);
    assert_eq!((habits.partial, habits.played_through), (1, 1));

    assert!(delete_playback_event(db, &store, removed_event).await?);
    expected[14] -= 1;
    expected[10] += 1; // all time also includes the previous day's 25% skip
    let all = query_overview_lazy(db, &PeriodScope::All, today).await?;
    assert_eq!(all.skip_band, expected);
    assert_eq!(all.skip_route[35], 0);
    assert_eq!(
        query_deep_habits(db, &PeriodScope::All, today)
            .await?
            .skip_band,
        expected
    );
    Ok(())
}

#[tokio::test]
async fn round6_empty_db_and_single_zero_ms_skipped_event_all_endpoints_finite() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();
    let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
    let pipeline = ActiveCosmosPipeline {
        pipeline_sha256: compute_pipeline_sha256("m", "p", "s", "c", "v"),
        projection_version: 1,
        taxonomy_version: 1,
    };

    // (a) Empty DB across ALL query endpoints
    for scope in [
        PeriodScope::All,
        PeriodScope::Year { year: 2026 },
        PeriodScope::Month {
            year: 2026,
            month: 12,
        },
        PeriodScope::RollingDays { days: 30 },
    ] {
        let jl = query_jump_list(db, today).await?;
        assert_eq!(jl.total_plays, 0);
        assert!(jl.years.is_empty());

        let core = query_overview_core(db, &scope, today).await?;
        assert_eq!(core.plays, 0);
        assert!(core.plays_delta_pct.is_none());
        assert!(core.listened_ms_delta_pct.is_none());
        assert!(core.spread.new_plays_pct.is_finite());
        assert!(core.spread.returning_plays_pct.is_finite());
        assert!(core.spread.new_artists_pct.is_finite());
        assert!(core.spread.returning_artists_pct.is_finite());

        let lazy = query_overview_lazy(db, &scope, today).await?;
        assert_eq!(lazy.active_days, 0);
        assert_eq!(lazy.longest_streak, 0);
        assert_eq!(lazy.peak_hour, 0);
        assert!(lazy.completion_rate.is_finite() && lazy.completion_rate == 0.0);
        assert!(lazy.skip_rate.is_finite() && lazy.skip_rate == 0.0);
        assert_eq!(lazy.median_skip_ms, 0);
        for dp in &lazy.dayparts {
            assert!(dp.share_pct.is_finite() && dp.share_pct == 0.0);
        }

        let act = query_deep_activity(db, &scope, today).await?;
        assert_eq!(act.total_sessions, 0);
        assert_eq!(act.median_session_ms, 0);

        let charts = query_deep_top_charts(db, &scope, today).await?;
        assert!(charts.artists.is_empty() && charts.albums.is_empty() && charts.tracks.is_empty());

        let cal = query_deep_calendar(db, &scope, today, Some("2026-12-15")).await?;
        assert_eq!(cal.active_days, 0);
        assert_eq!(cal.selected_day.as_ref().unwrap().plays, 0);

        let clk = query_deep_clock(db, &scope, today, Some(12)).await?;
        let sel_h = clk.selected_hour.as_ref().unwrap();
        assert_eq!(sel_h.plays, 0);
        assert!(sel_h.tone_profile.valence.is_finite());
        assert!(sel_h.tone_profile.avg_bpm.is_finite());

        let taste = query_deep_taste(db, &scope, today).await?;
        assert!(taste.sound_worlds.is_empty() && taste.sound_world_timeline.is_empty());

        let habits = query_deep_habits(db, &scope, today).await?;
        assert!(habits.completion_rate.is_finite() && habits.skip_rate.is_finite());
        assert_eq!(habits.skip_route.len(), 36);
        assert_eq!(habits.skip_band, vec![0; 40]);
        assert_eq!(lazy.skip_band, habits.skip_band);

        let tl = query_timeline_page(db, None).await?;
        assert_eq!(tl.year, 0);
        assert!(tl.days.is_empty());

        let fly = query_entity_flyout(
            db,
            &HistoryEntityRef {
                kind: HistoryEntityKind::Track,
                key: "nonexistent".to_owned(),
            },
            &scope,
            today,
        )
        .await?;
        assert_eq!(fly.plays, 0);
        assert!(fly.play_strip.is_empty());

        let c_init = query_cosmos_init(db, &scope, today, &pipeline, 0).await?;
        assert_eq!(c_init.total_tracks, 0);
        let c_journey =
            query_cosmos_journeys(db, &scope, today, CosmosJourneyMode::ByMonth, &pipeline, 0)
                .await?;
        assert!(c_journey.points.is_empty());
    }

    let diag = query_history_diagnostics(db).await?;
    assert_eq!(diag.total_events, 0);

    // (b) Single skipped event with listened_ms = 0 (short track < 10s)
    //     Recorded AFTER rollup_version was initialized by the empty queries above!
    let track_key = Uuid::new_v4().to_string();
    let rec = record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: track_key.clone(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2026, 12, 15, 8, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 12, 15, 8, 0, 0).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 0,
            track_duration_ms: 5_000,
            ended_naturally: false,
            origin: PlaybackOrigin {
                context: PlaySourceContext::Queue,
                entity_uuid: None,
            },
            snap_title: "Instant Skip".into(),
            snap_artist: "Skip Artist".into(),
            snap_album: "Skip Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;
    assert!(rec.is_some());

    let core = query_overview_core(db, &PeriodScope::All, today).await?;
    assert_eq!(core.plays, 1, "post-init local insert must mark dirty date");
    assert_eq!(core.skipped_plays, 1);
    assert_eq!(core.listened_ms, 0);
    assert!(core.spread.new_plays_pct.is_finite());

    let lazy = query_overview_lazy(db, &PeriodScope::All, today).await?;
    assert_eq!(lazy.peak_hour, 8);
    assert!((lazy.skip_rate - 100.0).abs() < 1e-6);
    assert!((lazy.completion_rate - 0.0).abs() < 1e-6);
    assert_eq!(lazy.median_skip_ms, 0);

    let habits = query_deep_habits(db, &PeriodScope::All, today).await?;
    assert_eq!(habits.skipped, 1);
    assert_eq!(habits.skip_route[0], 1);
    assert_eq!(habits.skip_band[0], 1);
    assert_eq!(habits.skip_band, lazy.skip_band);
    assert_eq!(habits.median_skip_ms, 0);
    assert_eq!(habits.skip_stretch_ms, 0);

    Ok(())
}

#[tokio::test]
async fn round6_leap_day_extreme_offsets_and_invalid_inputs_zero_panics() -> Result<()> {
    // 1. Leap days 2024-02-29 & 2028-02-29 across all PeriodScope variants
    for leap_year in [2024, 2028] {
        let leap_today = NaiveDate::from_ymd_opt(leap_year, 2, 29).unwrap();
        let ytd = ComparableRange::resolve(&PeriodScope::Year { year: leap_year }, leap_today)?;
        assert_eq!(
            ytd.current.as_ref().unwrap().end_date,
            format!("{leap_year:04}-02-29")
        );
        assert_eq!(
            ytd.previous.as_ref().unwrap().end_date,
            format!("{:04}-02-28", leap_year - 1)
        );
        let mtd = ComparableRange::resolve(
            &PeriodScope::Month {
                year: leap_year,
                month: 2,
            },
            leap_today,
        )?;
        assert_eq!(
            mtd.current.as_ref().unwrap().end_date,
            format!("{leap_year:04}-02-29")
        );
        let wk = ComparableRange::resolve(
            &PeriodScope::Week {
                iso_week_start: format!("{leap_year:04}-02-29"),
            },
            leap_today,
        )?;
        assert_eq!(
            wk.current.as_ref().unwrap().end_date,
            format!("{leap_year:04}-02-29")
        );
        let roll = ComparableRange::resolve(&PeriodScope::RollingDays { days: 366 }, leap_today)?;
        assert_eq!(
            roll.current.as_ref().unwrap().end_date,
            format!("{leap_year:04}-02-29")
        );
    }

    // 2. Invalid PeriodScope bounds & extreme values must return Err, never panic
    let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
    assert!(
        ComparableRange::resolve(
            &PeriodScope::Custom {
                start_date: "2026-12-20".into(),
                end_date: "2026-12-10".into(),
            },
            today
        )
        .is_err()
    );
    assert!(
        ComparableRange::resolve(
            &PeriodScope::Custom {
                start_date: "2026-1-5".into(),
                end_date: "2026-01-10".into(),
            },
            today
        )
        .is_err()
    );
    assert!(
        ComparableRange::resolve(
            &PeriodScope::Custom {
                start_date: "2026-02-29".into(), // 2026 is not a leap year
                end_date: "2026-03-01".into(),
            },
            today
        )
        .is_err()
    );
    assert!(
        ComparableRange::resolve(
            &PeriodScope::Month {
                year: 2026,
                month: 0
            },
            today
        )
        .is_err()
    );
    assert!(
        ComparableRange::resolve(
            &PeriodScope::Month {
                year: 2026,
                month: 13
            },
            today
        )
        .is_err()
    );
    assert!(ComparableRange::resolve(&PeriodScope::Year { year: 0 }, today).is_err());
    assert!(ComparableRange::resolve(&PeriodScope::Year { year: 10000 }, today).is_err());
    assert!(ComparableRange::resolve(&PeriodScope::RollingDays { days: u32::MAX }, today).is_err());
    assert!(
        ComparableRange::resolve(
            &PeriodScope::Week {
                iso_week_start: "bad-date".into()
            },
            today
        )
        .is_err()
    );

    // 3. Extreme UTC offsets (+05:30, -05:00, +14:00, -12:00) & leap-day streak
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();
    let track = Uuid::new_v4().to_string();

    // 2024-02-28 20:00 UTC + 05:30 -> 2024-02-29 01:30 local (leap day!)
    let ev_ist = record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: track.clone(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2024, 2, 28, 20, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2024, 2, 28, 20, 3, 0).unwrap(),
            local_tz_offset_min: 330, // UTC+05:30
            listened_ms: 180_000,
            track_duration_ms: 180_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Leap IST".into(),
            snap_artist: "Offset Artist".into(),
            snap_album: "Offset Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?
    .unwrap();
    assert_eq!(ev_ist.local_date, "2024-02-29");
    assert_eq!(ev_ist.local_hour, 1);

    // 2024-02-29 02:00 UTC - 05:00 -> 2024-02-28 21:00 local
    let ev_est = record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: track.clone(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2024, 2, 29, 2, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2024, 2, 29, 2, 3, 0).unwrap(),
            local_tz_offset_min: -300, // UTC-05:00
            listened_ms: 180_000,
            track_duration_ms: 180_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Leap EST".into(),
            snap_artist: "Offset Artist".into(),
            snap_album: "Offset Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?
    .unwrap();
    assert_eq!(ev_est.local_date, "2024-02-28");
    assert_eq!(ev_est.local_hour, 21);

    // 2024-02-29 11:00 UTC + 14:00 -> 2024-03-01 01:00 local (UTC+14:00)
    let ev_kiritimati = record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: track.clone(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2024, 2, 29, 11, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2024, 2, 29, 11, 3, 0).unwrap(),
            local_tz_offset_min: 840, // UTC+14:00
            listened_ms: 180_000,
            track_duration_ms: 180_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Leap +14".into(),
            snap_artist: "Offset Artist".into(),
            snap_album: "Offset Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?
    .unwrap();
    assert_eq!(ev_kiritimati.local_date, "2024-03-01");
    assert_eq!(ev_kiritimati.local_hour, 1);

    // 2024-02-28 05:00 UTC - 12:00 -> 2024-02-27 17:00 local (UTC-12:00)
    let ev_baker = record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: track.clone(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2024, 2, 28, 5, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2024, 2, 28, 5, 3, 0).unwrap(),
            local_tz_offset_min: -720, // UTC-12:00
            listened_ms: 180_000,
            track_duration_ms: 180_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Leap -12".into(),
            snap_artist: "Offset Artist".into(),
            snap_album: "Offset Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?
    .unwrap();
    assert_eq!(ev_baker.local_date, "2024-02-27");
    assert_eq!(ev_baker.local_hour, 17);

    // 4-day consecutive leap-day streak: Feb 27 -> Feb 28 -> Feb 29 -> Mar 1
    let cal = query_deep_calendar(
        db,
        &PeriodScope::Year { year: 2024 },
        NaiveDate::from_ymd_opt(2024, 3, 10).unwrap(),
        Some("2024-02-29"),
    )
    .await?;
    assert_eq!(cal.active_days, 4);
    assert_eq!(cal.longest_streak, 4);
    assert_eq!(cal.selected_day.as_ref().unwrap().plays, 1);
    let ist = &cal.selected_day.as_ref().unwrap().events[0];
    assert_eq!(ist.started_at, "2024-02-29T01:30:00+05:30");
    let activity = query_deep_activity(db, &PeriodScope::All, today).await?;
    let session = activity
        .longest_sessions
        .iter()
        .find(|s| s.local_date == "2024-02-29")
        .unwrap();
    assert_eq!(session.started_at, ist.started_at);
    assert_eq!(session.ended_at, "2024-02-29T01:33:00+05:30");
    assert_eq!(session.segments[0].started_at, session.started_at);

    // Invalid selected_date / delete range / selected_hour / steer limits
    assert!(
        query_deep_calendar(db, &PeriodScope::All, today, Some("not-a-date"))
            .await
            .is_err()
    );
    assert!(
        delete_playback_events_in_range(db, &store, "2024-03-01", "2024-02-01")
            .await
            .is_err()
    );
    assert!(
        delete_playback_events_in_range(db, &store, "2024-2-1", "2024-03-01")
            .await
            .is_err()
    );
    let clk_oob = query_deep_clock(db, &PeriodScope::All, today, Some(25)).await?;
    assert!(clk_oob.selected_hour.is_none());

    let empty_idx = CosmosMemoryIndex::default();
    assert!(empty_idx.steer(&[(0, 1)], 0).is_empty());
    assert!(empty_idx.steer(&[(0, 1)], usize::MAX).is_empty());

    Ok(())
}

#[tokio::test]
async fn round6_orphaned_track_clock_and_unknown_artist_flyout_snap_fallback() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();
    let today = NaiveDate::from_ymd_opt(2026, 8, 20).unwrap();

    let orphan_track = Uuid::new_v4();
    let blank_artist_track = Uuid::new_v4();

    // Seed and record, then delete media_files/audio_artists/track_album_sources
    let fid = seed_local_track(
        db,
        orphan_track,
        "Live Title",
        &[(Uuid::new_v4(), "Live Artist")],
        Some((Uuid::new_v4(), "Live Album")),
        None,
        Some("2022"),
    )
    .await?;

    record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Local,
            track_key: orphan_track.to_string(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2026, 8, 10, 21, 15, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 8, 10, 21, 18, 20).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 200_000,
            track_duration_ms: 200_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Snap Title".into(),
            snap_artist: "Snap Artist".into(),
            snap_album: "Snap Album".into(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;

    record_playback_event(
        db,
        &store,
        RecordPlayInput {
            event_uuid: None,
            media_source_kind: MediaSourceKind::Online,
            track_key: blank_artist_track.to_string(),
            content_hash: None,
            device_id: device,
            started_at: Utc.with_ymd_and_hms(2026, 8, 11, 10, 0, 0).unwrap(),
            ended_at: Utc.with_ymd_and_hms(2026, 8, 11, 10, 3, 20).unwrap(),
            local_tz_offset_min: 0,
            listened_ms: 200_000,
            track_duration_ms: 200_000,
            ended_naturally: true,
            origin: PlaybackOrigin::default(),
            snap_title: "Mystery Stream".into(),
            snap_artist: String::new(),
            snap_album: String::new(),
            ext_json: None,
            policy: RecordingPolicy::Normal,
        },
    )
    .await?;

    // Delete live catalog rows for orphan_track
    audio_artists::Entity::delete_many()
        .filter(audio_artists::Column::TrackUuid.eq(orphan_track.to_string()))
        .exec(db)
        .await?;
    track_album_sources::Entity::delete_many()
        .filter(track_album_sources::Column::TrackUuid.eq(orphan_track.to_string()))
        .exec(db)
        .await?;
    media_files::Entity::delete_by_id(fid).exec(db).await?;

    // Clock hour 21 must preserve snap_title, snap_artist, AND snap_album for orphaned track
    let clk = query_deep_clock(db, &PeriodScope::All, today, Some(21)).await?;
    let top = &clk.selected_hour.as_ref().unwrap().top_tracks;
    assert_eq!(top.len(), 1);
    assert_eq!(top[0].title, "Snap Title");
    assert_eq!(top[0].artist, "Snap Artist");
    assert_eq!(top[0].album, "Snap Album");

    // Entity flyout for "snap_artist:Unknown Artist" must find tracks with empty snap_artist
    let fly = query_entity_flyout(
        db,
        &HistoryEntityRef {
            kind: HistoryEntityKind::Artist,
            key: "snap_artist:Unknown Artist".to_owned(),
        },
        &PeriodScope::All,
        today,
    )
    .await?;
    assert_eq!(fly.plays, 1);
    assert_eq!(fly.top_tracks[0].name, "Mystery Stream");

    Ok(())
}

#[tokio::test]
async fn round6_rollup_vs_raw_parity_after_mixed_inserts_tail_deletes_and_taste_bounds()
-> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let store = local.sync_store.record_store();
    let today = NaiveDate::from_ymd_opt(2026, 7, 31).unwrap();

    let t1 = Uuid::new_v4();
    let t2 = Uuid::new_v4();
    let fid1 = seed_local_track(
        db,
        t1,
        "Track 1",
        &[(Uuid::new_v4(), "A1")],
        None,
        None,
        Some("2024"),
    )
    .await?;
    let fid2 = seed_local_track(
        db,
        t2,
        "Track 2",
        &[(Uuid::new_v4(), "A2")],
        None,
        None,
        Some("2025"),
    )
    .await?;

    let pipeline = ActiveCosmosPipeline {
        pipeline_sha256: compute_pipeline_sha256("m", "p", "s", "c", "v"),
        projection_version: 1,
        taxonomy_version: 1,
    };
    upsert_cosmos_coords(
        db,
        UpsertCosmosCoordsInput {
            file_id: fid1,
            track_uuid: t1.to_string(),
            pipeline: pipeline.clone(),
            sector_id: "acoustic".into(),
            sector_confidence: 0.9,
            coords: vec![(0, [1.0, 0.0, 0.0])],
            sae_top_atoms: vec![(1, 0.8)],
            sae_concepts: vec![1.0, 0.0],
            neighbors: vec![],
        },
    )
    .await?;
    upsert_cosmos_coords(
        db,
        UpsertCosmosCoordsInput {
            file_id: fid2,
            track_uuid: t2.to_string(),
            pipeline,
            sector_id: "electronic".into(),
            sector_confidence: 0.9,
            coords: vec![(0, [0.0, 1.0, 0.0])],
            sae_top_atoms: vec![(2, 0.8)],
            sae_concepts: vec![0.0, 1.0],
            neighbors: vec![],
        },
    )
    .await?;

    // Initialize rollup_version first on an empty DB so subsequent inserts test dirty-date marking!
    let _ = query_jump_list(db, today).await?;

    // Midnight-crossing session: e1 on 2026-07-10 23:55, e2 on 2026-07-11 00:05
    let e1 = Uuid::new_v4();
    let e2 = Uuid::new_v4();
    let e3 = Uuid::new_v4();
    let e4 = Uuid::new_v4();

    for (eid, tk, ts, dur, ms, nat) in [
        (
            e1,
            t1,
            Utc.with_ymd_and_hms(2026, 7, 10, 23, 55, 0).unwrap(),
            200_000,
            200_000,
            true,
        ),
        (
            e2,
            t2,
            Utc.with_ymd_and_hms(2026, 7, 11, 0, 5, 0).unwrap(),
            200_000,
            200_000,
            true,
        ),
        (
            e3,
            t1,
            Utc.with_ymd_and_hms(2026, 7, 15, 14, 0, 0).unwrap(),
            200_000,
            15_000,
            false,
        ),
        (
            e4,
            t2,
            Utc.with_ymd_and_hms(2026, 7, 25, 18, 0, 0).unwrap(),
            200_000,
            200_000,
            true,
        ),
    ] {
        record_playback_event(
            db,
            &store,
            RecordPlayInput {
                event_uuid: Some(eid),
                media_source_kind: MediaSourceKind::Local,
                track_key: tk.to_string(),
                content_hash: None,
                device_id: device,
                started_at: ts,
                ended_at: ts + chrono::Duration::milliseconds(ms),
                local_tz_offset_min: 0,
                listened_ms: ms,
                track_duration_ms: dur,
                ended_naturally: nat,
                origin: PlaybackOrigin {
                    context: PlaySourceContext::Album,
                    entity_uuid: None,
                },
                snap_title: "T".into(),
                snap_artist: "A".into(),
                snap_album: "Alb".into(),
                ext_json: None,
                policy: RecordingPolicy::Normal,
            },
        )
        .await?;
    }

    drain_all_dirty_dates_chunked(db, 10).await?;

    // Partial-month Taste query (2026-07-10..=2026-07-15) must NOT include e4 on 2026-07-25!
    let taste_partial = query_deep_taste(
        db,
        &PeriodScope::Custom {
            start_date: "2026-07-10".into(),
            end_date: "2026-07-15".into(),
        },
        today,
    )
    .await?;
    let sw_total: i64 = taste_partial.sound_worlds.iter().map(|s| s.plays).sum();
    let tl_total: i64 = taste_partial
        .sound_world_timeline
        .iter()
        .flat_map(|b| &b.sectors)
        .map(|s| s.plays)
        .sum();
    assert_eq!(sw_total, 3);
    assert_eq!(
        taste_partial
            .sound_world_timeline
            .iter()
            .map(|b| b.bucket_label.as_str())
            .collect::<Vec<_>>(),
        ["2026-07-10", "2026-07-11", "2026-07-15"]
    );
    assert_eq!(
        tl_total, sw_total,
        "sound_world_timeline must match sound_worlds on partial-month PeriodScope"
    );

    // Delete TAIL event e2 (2026-07-11) of midnight-crossing session anchored to 2026-07-10!
    assert!(delete_playback_event(db, &store, e2).await?);
    // Range-delete e4 (2026-07-25)
    assert_eq!(
        delete_playback_events_in_range(db, &store, "2026-07-25", "2026-07-25").await?,
        1
    );
    drain_all_dirty_dates_chunked(db, 10).await?;

    // Verify 100% rollup-vs-raw mathematical parity across daily, monthly, and sessions tables
    let raw_events = playback_history_events::Entity::find().all(db).await?;
    let raw_plays = raw_events.len() as i64;
    let raw_ms: i64 = raw_events.iter().map(|e| e.listened_ms).sum();
    assert_eq!(raw_plays, 2);

    let daily_rows = history_daily_rollups::Entity::find().all(db).await?;
    let daily_plays: i64 = daily_rows.iter().map(|r| i64::from(r.plays)).sum();
    let daily_ms: i64 = daily_rows.iter().map(|r| r.listened_ms).sum();
    let daily_hourly_sum: i64 = daily_rows
        .iter()
        .flat_map(|r| decode_hourly_plays(&r.hourly_plays_blob))
        .map(i64::from)
        .sum();
    let daily_source_sum: i64 = daily_rows
        .iter()
        .flat_map(|r| decode_source_counts(&r.source_counts_blob))
        .map(|(p, _)| i64::from(p))
        .sum();
    assert_eq!(daily_plays, raw_plays);
    assert_eq!(daily_ms, raw_ms);
    assert_eq!(daily_hourly_sum, raw_plays);
    assert_eq!(daily_source_sum, raw_plays);

    let monthly_rows = history_monthly_track_rollups::Entity::find()
        .all(db)
        .await?;
    let monthly_plays: i64 = monthly_rows.iter().map(|r| i64::from(r.plays)).sum();
    let monthly_ms: i64 = monthly_rows.iter().map(|r| r.listened_ms).sum();
    assert_eq!(monthly_plays, raw_plays);
    assert_eq!(monthly_ms, raw_ms);

    let session_rows = history_sessions::Entity::find().all(db).await?;
    let session_plays: i64 = session_rows.iter().map(|r| i64::from(r.plays)).sum();
    let session_ms: i64 = session_rows.iter().map(|r| r.listened_ms).sum();
    assert_eq!(
        session_plays, raw_plays,
        "tail-event delete must update midnight-crossing session anchored on earlier date"
    );
    assert_eq!(session_ms, raw_ms);

    Ok(())
}

#[tokio::test]
async fn cosmos_nearby_uses_raw_seed_traits_and_stable_cosine_ranking() -> Result<()> {
    let local = support::SqlLibrary::new(Uuid::new_v4(), Uuid::new_v4()).await?;
    let db = &local.db;
    let pipeline = ActiveCosmosPipeline {
        pipeline_sha256: "nearby".into(),
        projection_version: 1,
        taxonomy_version: 1,
    };
    let mut ids = Vec::new();
    // Binary fractions round-trip exactly through the f16 projection.
    for (i, (ambient, piano, epic)) in [
        (0.25, 0.25, 0.0),
        (1.0, 0.0, 0.0),
        (0.0, 1.0, 0.0),
        (0.5, 0.5, 0.0),
        (0.0, 0.0, 0.0),
        (0.5, 0.5, 0.0),
        (0.75, 0.25, 0.0),
        (0.25, 0.75, 0.0),
        (0.25, 0.25, 0.5),
        (0.5, 0.5, 0.0),
    ]
    .into_iter()
    .enumerate()
    {
        let track = Uuid::new_v4();
        let file_id =
            seed_local_track(db, track, &format!("Track {i}"), &[], None, None, None).await?;
        ids.push(file_id);
        upsert_cosmos_coords(
            db,
            UpsertCosmosCoordsInput {
                file_id,
                track_uuid: track.to_string(),
                pipeline: pipeline.clone(),
                sector_id: "ambient".into(),
                sector_confidence: 0.9,
                coords: vec![(0, [0.0; 3])],
                sae_top_atoms: vec![],
                sae_concepts: vec![ambient, piano, 0.0, 0.0, 0.0, 0.0, 0.0, epic],
                neighbors: vec![],
            },
        )
        .await?;
    }
    let index = CosmosNearbyIndex::load(db, &pipeline).await?;
    let ranked = |seed, weights: &[(usize, i8)]| {
        index
            .nearby(ids[seed], weights)
            .into_iter()
            .map(|r| r.file_id)
            .collect::<Vec<_>>()
    };
    let unmodified = ranked(0, &[]);
    assert_eq!(unmodified.len(), 7);
    assert!(!unmodified.contains(&ids[0]));
    assert_eq!(&unmodified[..3], &[ids[3], ids[5], ids[9]]);
    assert_eq!(ranked(0, &[(0, 0), (99, 1)]), unmodified);
    assert_eq!(ranked(1, &[])[0], ids[6]);
    assert_eq!(ranked(2, &[])[0], ids[7]);
    assert_eq!(ranked(0, &[(0, 1)])[0], ids[6]);
    assert_eq!(ranked(0, &[(1, 1)])[0], ids[7]);
    assert_eq!(ranked(0, &[(7, 1)])[0], ids[8]);
    assert_eq!(ranked(0, &[(0, 1), (1, -1)])[0], ids[1]);
    assert_eq!(ranked(0, &[(0, -1), (1, 1)])[0], ids[2]);

    // Only the seed changes. Boosting 0.75 yields 1.23 even though it is
    // above one. Each vector's norm gets its own epsilon.
    let boosted = index.nearby(ids[6], &[(0, 1)]);
    let candidate = boosted.iter().find(|r| r.file_id == ids[1]).unwrap();
    let expected = 1.23 / ((1.23_f64.hypot(0.25) + 1e-6) * (1.0 + 1e-6));
    assert_eq!(candidate.score, expected as f32);

    // An analyzed zero vector ties every other track in map order. Removing
    // both active traits also zeros the seed instead of inverting its vector.
    let zero = index.nearby(ids[4], &[]);
    assert!(zero.iter().all(|r| r.score == 0.0));
    assert_eq!(
        ranked(4, &[]),
        [ids[0], ids[1], ids[2], ids[3], ids[5], ids[6], ids[7]]
    );
    assert_eq!(ranked(4, &[(0, 1)])[0], ids[1]);
    assert_eq!(ranked(0, &[(0, -1), (1, -1)]), ids[1..8]);
    assert!(index.nearby(i32::MAX, &[(0, 1)]).is_empty());
    assert!(CosmosNearbyIndex::default().nearby(ids[0], &[]).is_empty());
    Ok(())
}

#[tokio::test]
async fn cosmos_fingerprint_invalidates_on_inplace_upsert_and_load_skips_corrupt_blob() -> Result<()>
{
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;

    let t1 = Uuid::new_v4();
    let t2 = Uuid::new_v4();
    let f1 = seed_local_track(db, t1, "Alpha", &[], None, None, Some("2024")).await?;
    let f2 = seed_local_track(db, t2, "Beta", &[], None, None, Some("2024")).await?;

    let pipeline = ActiveCosmosPipeline {
        pipeline_sha256: "round7-pipe".into(),
        projection_version: 1,
        taxonomy_version: 1,
    };

    // Non-finite sector_confidence must be rejected.
    assert!(
        upsert_cosmos_coords(
            db,
            UpsertCosmosCoordsInput {
                file_id: f1,
                track_uuid: t1.to_string(),
                pipeline: pipeline.clone(),
                sector_id: "acoustic".into(),
                sector_confidence: f64::NAN,
                coords: vec![(0, [1.0, 0.0, 0.0])],
                sae_top_atoms: vec![(0, 1.0)],
                sae_concepts: vec![1.0, 0.0],
                neighbors: vec![],
            },
        )
        .await
        .is_err()
    );

    upsert_cosmos_coords(
        db,
        UpsertCosmosCoordsInput {
            file_id: f1,
            track_uuid: t1.to_string(),
            pipeline: pipeline.clone(),
            sector_id: "acoustic".into(),
            sector_confidence: 0.9,
            coords: vec![(0, [1.0, 0.0, 0.0])],
            sae_top_atoms: vec![(0, 1.0)],
            sae_concepts: vec![1.0, 0.0],
            neighbors: vec![],
        },
    )
    .await?;
    upsert_cosmos_coords(
        db,
        UpsertCosmosCoordsInput {
            file_id: f2,
            track_uuid: t2.to_string(),
            pipeline: pipeline.clone(),
            sector_id: "electronic".into(),
            sector_confidence: 0.8,
            coords: vec![(0, [0.0, 1.0, 0.0])],
            sae_top_atoms: vec![(1, 1.0)],
            sae_concepts: vec![0.0, 1.0],
            neighbors: vec![],
        },
    )
    .await?;

    let fp_before = CosmosMemoryIndex::pipeline_fingerprint(db, &pipeline).await?;

    // In-place update on existing file_id f1 (COUNT and MAX(file_id) unchanged).
    upsert_cosmos_coords(
        db,
        UpsertCosmosCoordsInput {
            file_id: f1,
            track_uuid: t1.to_string(),
            pipeline: pipeline.clone(),
            sector_id: "ambient".into(),
            sector_confidence: 0.95,
            coords: vec![(0, [0.5, 0.5, 0.0])],
            sae_top_atoms: vec![(1, 0.9)],
            sae_concepts: vec![0.0, 1.0],
            neighbors: vec![],
        },
    )
    .await?;

    let fp_after = CosmosMemoryIndex::pipeline_fingerprint(db, &pipeline).await?;
    assert_ne!(
        fp_before, fp_after,
        "in-place upsert_cosmos_coords must invalidate pipeline_fingerprint"
    );

    // Both legacy vectors have two dimensions. They can still serve the old
    // steering request but cannot identify neighbors in the eight-trait space.
    let legacy = CosmosMemoryIndex::load(db, &pipeline).await?;
    assert_eq!(legacy.steer(&[(1, 1)], 10).len(), 2);
    assert!(
        CosmosNearbyIndex::load(db, &pipeline)
            .await?
            .nearby(f1, &[(1, 1)])
            .is_empty()
    );

    // Corrupt f2's sae_concepts_blob directly with an f16 NaN (0x7E00) payload.
    let corrupt_blob = vec![1_u8, 0, 1, 0, 0x00, 0x7E, 0x00, 0x00];
    media_semantic_map_coords::Entity::update_many()
        .col_expr(
            media_semantic_map_coords::Column::SaeConceptsBlob,
            Expr::value(corrupt_blob),
        )
        .filter(media_semantic_map_coords::Column::FileId.eq(f2))
        .exec(db)
        .await?;

    // CosmosMemoryIndex::load must skip the corrupt row rather than failing the whole index.
    let idx = CosmosMemoryIndex::load(db, &pipeline).await?;
    assert_eq!(idx.len(), 1);
    assert!(
        CosmosNearbyIndex::load(db, &pipeline)
            .await?
            .nearby(f2, &[(1, 1)])
            .is_empty()
    );
    let steered = idx.steer(&[(1, 1)], 10);
    assert_eq!(steered.len(), 1);
    assert_eq!(steered[0].file_id, f1);
    assert!(steered[0].score.is_finite());

    Ok(())
}

#[tokio::test]
async fn cosmos_nearby_index_skips_eight_trait_nan_corrupt_row() -> Result<()> {
    let device = Uuid::new_v4();
    let local = support::SqlLibrary::new(Uuid::new_v4(), device).await?;
    let db = &local.db;
    let t1 = Uuid::new_v4();
    let t2 = Uuid::new_v4();
    let f1 = seed_local_track(db, t1, "Eight Trait A", &[], None, None, Some("2024")).await?;
    let f2 = seed_local_track(db, t2, "Eight Trait B", &[], None, None, Some("2024")).await?;
    let t3 = Uuid::new_v4();
    let f3 = seed_local_track(db, t3, "Eight Trait C", &[], None, None, Some("2024")).await?;

    let pipeline = ActiveCosmosPipeline {
        pipeline_sha256: "e".repeat(64),
        projection_version: 1,
        taxonomy_version: 1,
    };

    for (file_id, track_uuid, concepts) in [
        (f1, t1, vec![0.1, 0.9, 0.2, 0.3, 0.1, 0.2, 0.4, 0.1]),
        (f2, t2, vec![0.1, 0.85, 0.25, 0.3, 0.1, 0.2, 0.4, 0.1]),
        (f3, t3, vec![0.1, 0.8, 0.3, 0.3, 0.1, 0.2, 0.4, 0.1]),
    ] {
        upsert_cosmos_coords(
            db,
            UpsertCosmosCoordsInput {
                file_id,
                track_uuid: track_uuid.to_string(),
                pipeline: pipeline.clone(),
                sector_id: "ambient".into(),
                sector_confidence: 0.9,
                coords: vec![(0, [0.5, 0.5, 0.0])],
                sae_top_atoms: vec![(1, 0.9)],
                sae_concepts: concepts,
                neighbors: vec![],
            },
        )
        .await?;
    }

    let neighbors = |index: &CosmosNearbyIndex, seed| {
        let mut ids: Vec<_> = index
            .nearby(seed, &[(1, 1)])
            .into_iter()
            .map(|neighbor| {
                assert!(neighbor.score.is_finite());
                neighbor.file_id
            })
            .collect();
        ids.sort_unstable();
        ids
    };
    let healthy = CosmosNearbyIndex::load(db, &pipeline).await?;
    assert_eq!(neighbors(&healthy, f1), [f2, f3]);
    assert_eq!(neighbors(&healthy, f2), [f1, f3]);

    // Corrupt one coefficient of f2's 8-trait blob with f16 NaN (0x7E00) while preserving length.
    let mut corrupt_blob = media_semantic_map_coords::Entity::find_by_id(f2)
        .one(db)
        .await?
        .unwrap()
        .sae_concepts_blob;
    assert_eq!(corrupt_blob.len(), 4 + 8 * 2);
    corrupt_blob[6] = 0x00;
    corrupt_blob[7] = 0x7E;
    media_semantic_map_coords::Entity::update_many()
        .col_expr(
            media_semantic_map_coords::Column::SaeConceptsBlob,
            Expr::value(corrupt_blob),
        )
        .filter(media_semantic_map_coords::Column::FileId.eq(f2))
        .exec(db)
        .await?;

    let after = CosmosNearbyIndex::load(db, &pipeline).await?;
    assert_eq!(neighbors(&after, f1), [f3]);
    assert_eq!(neighbors(&after, f3), [f1]);
    assert!(neighbors(&after, f2).is_empty());

    let mem = CosmosMemoryIndex::load(db, &pipeline).await?;
    assert_eq!(mem.len(), 2);
    let steered = mem.steer(&[(1, 1)], 10);
    assert!(steered.iter().all(|row| row.score.is_finite()));
    let mut ids: Vec<_> = steered.iter().map(|row| row.file_id).collect();
    ids.sort_unstable();
    assert_eq!(ids, [f1, f3]);

    Ok(())
}
