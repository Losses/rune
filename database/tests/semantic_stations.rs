use std::collections::HashMap;

use anyhow::Result;
use database::actions::mixes::{
    BUILTIN_MIX_GROUP, BUILTIN_STATION_MIN_TRACKS, MixVisibilityOptions, builtin_station_mix_name,
    builtin_station_queries, builtin_station_source_uuid, count_station_matching_tracks,
    ensure_builtin_semantic_stations, filter_and_order_mixes,
    initialize_mix_queries_before_replication, time_of_day_station_slug,
    visible_mix_group_summaries,
};
use database::actions::semantic_tone::{
    ExtractionMode, SemanticToneFilePrediction, upsert_semantic_tone_prediction_with,
};
use database::entities::{media_files, mix_queries, mixes};
use database::test_fixtures::{causal_library::local_file, fixtures};
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, Database, DatabaseConnection, EntityTrait,
    IntoActiveModel, QueryFilter,
};
use semantic_tone::dsl::SEMANTIC_TONE_CHANNELS;
use uuid::Uuid;

const TEST_MODEL_SHA: &str = "test-model-sha256-semantic-stations";

async fn setup_db() -> Result<DatabaseConnection> {
    let db = Database::connect("sqlite::memory:").await?;
    fixtures::migrate(&db, Uuid::new_v4()).await?;
    Ok(db)
}

async fn insert_analyzed_track(
    db: &DatabaseConnection,
    id: i32,
    station_scores: &[(&str, f64)],
) -> Result<media_files::Model> {
    let model = local_file(db, id, Uuid::new_v4(), &format!("track_{id}.flac")).await?;
    let mut active = model.into_active_model();
    active.content_hash = ActiveValue::Set(Some(format!("blake3-station-{id}")));
    active.content_size = ActiveValue::Set(Some(20_000 + i64::from(id)));
    let file = active.update(db).await?;

    let channels: HashMap<String, f64> = station_scores
        .iter()
        .map(|(slug, score)| ((*slug).to_owned(), *score))
        .collect();

    let pred = SemanticToneFilePrediction {
        bpm: 110.0,
        bpm_confidence: 0.9,
        feel_hz: 2.0,
        key_id: 0,
        tones: HashMap::new(),
        channels,
        tags: HashMap::new(),
        embedding: vec![0.1; 64],
    };

    let written = upsert_semantic_tone_prediction_with(
        db,
        file.id,
        file.content_hash.as_deref().unwrap(),
        file.content_size.unwrap(),
        &file.source_uuid,
        TEST_MODEL_SHA,
        "default-v1",
        ExtractionMode::Full285d,
        &pred,
    )
    .await?;
    assert!(written);

    Ok(file)
}

#[tokio::test]
async fn seeding_13_stations_is_idempotent_and_preserves_liked_and_mix_1_to_9() -> Result<()> {
    let db = setup_db().await?;
    initialize_mix_queries_before_replication(&db).await?;

    let all = mixes::Entity::find().all(&db).await?;

    // Verify Liked and Mix 1..9 are 100% intact.
    assert!(
        all.iter()
            .any(|m| m.name == "\u{200B}Liked" && m.group == BUILTIN_MIX_GROUP && m.locked),
        "Built-in Liked mix must remain intact"
    );
    for idx in 1..=9 {
        let expected_name = format!("\u{200B}Mix {idx}");
        assert!(
            all.iter()
                .any(|m| m.name == expected_name && m.group == BUILTIN_MIX_GROUP && m.locked),
            "Legacy acoustic mix {expected_name} must remain intact"
        );
    }

    // Verify all 13 canonical semantic stations exist with canonical queries and deterministic UUIDs.
    assert_eq!(SEMANTIC_TONE_CHANNELS.len(), 13);
    for spec in &SEMANTIC_TONE_CHANNELS {
        let expected_name = builtin_station_mix_name(spec.slug).unwrap();
        let expected_uuid = builtin_station_source_uuid(spec.slug);
        let station = all
            .iter()
            .find(|m| m.source_uuid == expected_uuid)
            .unwrap_or_else(|| panic!("Missing built-in semantic station {}", spec.slug));
        assert_eq!(station.name, expected_name);
        assert_eq!(station.group, BUILTIN_MIX_GROUP);
        assert!(station.locked);
        assert!(!station.scriptlet_mode);
        assert_eq!(station.mode, Some(99));

        let clauses: Vec<(String, String)> = mix_queries::Entity::find()
            .filter(mix_queries::Column::MixUuid.eq(&station.source_uuid))
            .all(&db)
            .await?
            .into_iter()
            .map(|q| (q.operator, q.parameter))
            .collect();
        assert_eq!(clauses, builtin_station_queries(spec.slug));
    }

    // Simulate an existing replicated library that lacked the 13 semantic stations:
    // remove the 13 station rows, initialize replication store, and ensure twice.
    let station_uuids: Vec<String> = SEMANTIC_TONE_CHANNELS
        .iter()
        .map(|spec| builtin_station_source_uuid(spec.slug))
        .collect();
    mix_queries::Entity::delete_many()
        .filter(mix_queries::Column::MixUuid.is_in(station_uuids.clone()))
        .exec(&db)
        .await?;
    mixes::Entity::delete_many()
        .filter(mixes::Column::SourceUuid.is_in(station_uuids))
        .exec(&db)
        .await?;

    let actor = Uuid::new_v4();
    let library = fixtures::open_library(db.clone(), actor, Some(Uuid::new_v4())).await?;
    let store = library.record_store();
    let first_created = ensure_builtin_semantic_stations(&db, &store).await?;
    assert_eq!(first_created, 13, "First ensure must seed all 13 stations");

    let second_created = ensure_builtin_semantic_stations(&db, &store).await?;
    assert_eq!(
        second_created, 0,
        "Second ensure must be strictly idempotent"
    );

    let after = mixes::Entity::find().all(&db).await?;
    assert_eq!(after.len(), 1 + 9 + 13);

    Ok(())
}

#[tokio::test]
async fn sparse_station_filtering_hides_unanalyzed_and_shows_above_threshold() -> Result<()> {
    let db = setup_db().await?;
    initialize_mix_queries_before_replication(&db).await?;
    let all = mixes::Entity::find().all(&db).await?;

    // Unanalyzed library: 0 analyzed tracks -> 0 semantic stations shown when hide_sparse_stations=true.
    let counts_empty = count_station_matching_tracks(&db).await?;
    assert!(counts_empty.values().all(|&c| c == 0));

    let default_opts = MixVisibilityOptions::default();
    let visible_empty = filter_and_order_mixes(all.clone(), default_opts, &counts_empty, 9);
    // Liked (1) + Mix 1..9 (9) = 10, zero semantic stations.
    assert_eq!(visible_empty.len(), 10);
    assert!(visible_empty.iter().any(|m| m.name == "\u{200B}Liked"));
    assert!(!visible_empty.iter().any(|m| m.name == "\u{200B}Morning"));

    // Group summary count matches visible list.
    let summaries = visible_mix_group_summaries(&db, default_opts).await?;
    assert_eq!(summaries, vec![(BUILTIN_MIX_GROUP.to_owned(), 10)]);

    // Insert 9 matching tracks for "morning" (below threshold of 10): still hidden.
    for id in 1..=(BUILTIN_STATION_MIN_TRACKS - 1) {
        insert_analyzed_track(&db, id as i32, &[("morning", 0.80)]).await?;
    }
    let counts_nine = count_station_matching_tracks(&db).await?;
    assert_eq!(counts_nine.get("morning").copied(), Some(9));
    let visible_nine = filter_and_order_mixes(all.clone(), default_opts, &counts_nine, 9);
    assert!(!visible_nine.iter().any(|m| m.name == "\u{200B}Morning"));

    // Insert 10th matching track for "morning": now shown!
    insert_analyzed_track(&db, 10, &[("morning", 0.80)]).await?;
    let counts_ten = count_station_matching_tracks(&db).await?;
    assert_eq!(counts_ten.get("morning").copied(), Some(10));
    let visible_ten = filter_and_order_mixes(all.clone(), default_opts, &counts_ten, 9);
    assert_eq!(visible_ten.len(), 11);
    assert_eq!(visible_ten[0].name, "\u{200B}Liked");
    assert_eq!(visible_ten[1].name, "\u{200B}Morning");

    // Visibility toggles:
    let hide_legacy = MixVisibilityOptions {
        show_semantic_stations: true,
        show_legacy_acoustic_mixes: false,
        hide_sparse_stations: true,
    };
    let visible_no_legacy = filter_and_order_mixes(all.clone(), hide_legacy, &counts_ten, 9);
    assert_eq!(visible_no_legacy.len(), 2); // Liked + Morning

    let hide_stations = MixVisibilityOptions {
        show_semantic_stations: false,
        show_legacy_acoustic_mixes: true,
        hide_sparse_stations: false,
    };
    let visible_no_stations = filter_and_order_mixes(all.clone(), hide_stations, &counts_ten, 9);
    assert_eq!(visible_no_stations.len(), 10); // Liked + Mix 1..9

    let show_all_sparse = MixVisibilityOptions {
        show_semantic_stations: true,
        show_legacy_acoustic_mixes: true,
        hide_sparse_stations: false,
    };
    let visible_all = filter_and_order_mixes(all, show_all_sparse, &counts_empty, 9);
    assert_eq!(visible_all.len(), 1 + 9 + 13);

    Ok(())
}

#[tokio::test]
async fn time_of_day_promotion_moves_current_station_to_top() -> Result<()> {
    assert_eq!(time_of_day_station_slug(5), "morning");
    assert_eq!(time_of_day_station_slug(10), "morning");
    assert_eq!(time_of_day_station_slug(11), "daytime");
    assert_eq!(time_of_day_station_slug(16), "daytime");
    assert_eq!(time_of_day_station_slug(17), "evening");
    assert_eq!(time_of_day_station_slug(20), "evening");
    assert_eq!(time_of_day_station_slug(21), "night");
    assert_eq!(time_of_day_station_slug(23), "night");
    assert_eq!(time_of_day_station_slug(0), "midnight");
    assert_eq!(time_of_day_station_slug(4), "midnight");

    let db = setup_db().await?;
    initialize_mix_queries_before_replication(&db).await?;
    let all = mixes::Entity::find().all(&db).await?;

    let show_all = MixVisibilityOptions {
        show_semantic_stations: true,
        show_legacy_acoustic_mixes: false,
        hide_sparse_stations: false,
    };
    let empty_counts = HashMap::new();

    // At 19:00 (evening), Evening is promoted right after Liked at the top of stations.
    let evening_order = filter_and_order_mixes(all.clone(), show_all, &empty_counts, 19);
    assert_eq!(evening_order[0].name, "\u{200B}Liked");
    assert_eq!(evening_order[1].name, "\u{200B}Evening");

    // At 02:00 (midnight), Midnight is promoted right after Liked.
    let midnight_order = filter_and_order_mixes(all, show_all, &empty_counts, 2);
    assert_eq!(midnight_order[0].name, "\u{200B}Liked");
    assert_eq!(midnight_order[1].name, "\u{200B}Midnight");

    Ok(())
}
