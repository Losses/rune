use std::collections::HashMap;

use anyhow::Result;
use database::actions::mixes::query_mix_media_files_with_roaming;
use database::actions::recommendation::sync_recommendation;
use database::actions::roaming::{RoamingEngine, RoamingOptions, roam_from_anchor};
use database::actions::semantic_tone::{
    ExtractionMode, SemanticToneFilePrediction, upsert_semantic_tone_prediction_with,
};
use database::connection::RecommendationDbConnection;
use database::entities::{audio_artists, media_analysis, media_files};
use database::test_fixtures::{causal_library::local_file, fixtures};
use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;
use sea_orm::{ActiveModelTrait, ActiveValue, Database, DatabaseConnection, IntoActiveModel};
use seq_macro::seq;
use uuid::Uuid;

const TEST_MODEL_SHA: &str = "test-model-sha256-anchored-roaming";

async fn setup_db() -> Result<(DatabaseConnection, RecommendationDbConnection)> {
    let db = Database::connect("sqlite::memory:").await?;
    fixtures::migrate(&db, Uuid::new_v4()).await?;
    Ok((db, RecommendationDbConnection::new()))
}

async fn insert_track(
    db: &DatabaseConnection,
    id: i32,
    name: &str,
    artist_uuid: Option<&str>,
) -> Result<media_files::Model> {
    let model = local_file(db, id, Uuid::new_v4(), name).await?;
    let mut active = model.into_active_model();
    active.content_hash = ActiveValue::Set(Some(format!("blake3-roaming-{id}")));
    active.content_size = ActiveValue::Set(Some(10_000 + i64::from(id)));
    let file = active.update(db).await?;

    if let Some(artist) = artist_uuid {
        audio_artists::ActiveModel {
            track_uuid: ActiveValue::Set(file.source_uuid.clone()),
            artist_uuid: ActiveValue::Set(artist.to_owned()),
            source_uuid: ActiveValue::Set(Uuid::new_v4().to_string()),
            ..Default::default()
        }
        .insert(db)
        .await?;
    }

    Ok(file)
}

async fn insert_acoustic(
    db: &DatabaseConnection,
    file: &media_files::Model,
    energy: f32,
) -> Result<()> {
    let mut row = media_analysis::ActiveModel {
        file_id: ActiveValue::Set(file.id),
        analysis_version: ActiveValue::Set(analysis::CURRENT_ANALYSIS_VERSION),
        source_hash: ActiveValue::Set(file.content_hash.clone()),
        source_size: ActiveValue::Set(file.content_size),
        rms: ActiveValue::Set(Decimal::from_f32(0.2)),
        zcr: ActiveValue::Set(Decimal::from_f32(0.1)),
        energy: ActiveValue::Set(Decimal::from_f32(energy)),
        spectral_centroid: ActiveValue::Set(Decimal::from_f32(0.4)),
        spectral_flatness: ActiveValue::Set(Decimal::from_f32(0.15)),
        spectral_slope: ActiveValue::Set(Decimal::from_f32(-0.1)),
        spectral_rolloff: ActiveValue::Set(Decimal::from_f32(0.5)),
        spectral_spread: ActiveValue::Set(Decimal::from_f32(0.3)),
        spectral_skewness: ActiveValue::Set(Decimal::from_f32(0.1)),
        spectral_kurtosis: ActiveValue::Set(Decimal::from_f32(0.2)),
        perceptual_spread: ActiveValue::Set(Decimal::from_f32(0.4)),
        perceptual_sharpness: ActiveValue::Set(Decimal::from_f32(0.3)),
        source_uuid: ActiveValue::Set(Uuid::new_v4().to_string()),
        ..Default::default()
    };
    seq!(i in 0..12 {
        row.chroma~i = ActiveValue::Set(Decimal::from_f32(0.1));
    });
    seq!(i in 0..24 {
        row.perceptual_loudness~i = ActiveValue::Set(Decimal::from_f32(0.1));
    });
    seq!(i in 0..13 {
        row.mfcc~i = ActiveValue::Set(Decimal::from_f32(0.1));
    });
    row.insert(db).await?;
    Ok(())
}

async fn insert_semantic(
    db: &DatabaseConnection,
    file: &media_files::Model,
    x: f32,
    y: f32,
) -> Result<()> {
    let mut embedding = vec![0.0_f32; 64];
    embedding[0] = x;
    embedding[1] = y;
    let pred = SemanticToneFilePrediction {
        bpm: 120.0,
        bpm_confidence: 0.9,
        feel_hz: 2.0,
        key_id: 0,
        tones: HashMap::new(),
        channels: HashMap::new(),
        tags: HashMap::new(),
        embedding,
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
    Ok(())
}

#[tokio::test]
async fn anchored_semantic_roaming_never_drifts_across_steps() -> Result<()> {
    let (db, recommend_db) = setup_db().await?;

    // Seed is at angle 0 deg: (1.0, 0.0).
    // N1 is at ~15 deg, N2 at ~25 deg, Bridge at ~45 deg, FarDrift at ~85 deg.
    // A naive chain-drift engine would move Seed -> N1 -> Bridge -> FarDrift.
    // An anchored engine always scores against Seed (1.0, 0.0).
    let seed = insert_track(&db, 1, "seed.flac", Some("artist-s")).await?;
    let n1 = insert_track(&db, 2, "n1.flac", Some("artist-1")).await?;
    let n2 = insert_track(&db, 3, "n2.flac", Some("artist-2")).await?;
    let bridge = insert_track(&db, 4, "bridge.flac", Some("artist-3")).await?;
    let far_drift = insert_track(&db, 5, "far.flac", Some("artist-4")).await?;

    insert_semantic(&db, &seed, 1.0, 0.0).await?;
    insert_semantic(&db, &n1, 0.96, 0.26).await?;
    insert_semantic(&db, &n2, 0.90, -0.43).await?;
    insert_semantic(&db, &bridge, 0.70, 0.71).await?;
    insert_semantic(&db, &far_drift, 0.08, 0.99).await?;

    let opts = RoamingOptions {
        engine: RoamingEngine::Semantic,
        artist_spacing: 3,
    };

    // First step anchored at seed, excluding seed itself as recently played.
    let step1 = roam_from_anchor(&db, &recommend_db, &[seed.id], &[seed.id], 1, opts).await?;
    assert_eq!(step1.effective_engine, RoamingEngine::Semantic);
    assert_eq!(step1.file_ids, vec![n1.id]);

    // Second step still anchored at seed (NOT re-seeded to n1), with [seed, n1] in history.
    // Note that n2 is closer to seed (cos=0.90) than bridge (cos=0.70), even though
    // bridge is closer to n1 (cos=0.856) than n2 is to n1 (cos=0.752)!
    let step2 =
        roam_from_anchor(&db, &recommend_db, &[seed.id], &[seed.id, n1.id], 1, opts).await?;
    assert_eq!(step2.file_ids, vec![n2.id]);

    // Full anchored batch stays ordered strictly by distance to seed.
    let full = roam_from_anchor(&db, &recommend_db, &[seed.id], &[], 5, opts).await?;
    assert_eq!(
        full.file_ids,
        vec![seed.id, n1.id, n2.id, bridge.id, far_drift.id]
    );
    Ok(())
}

#[tokio::test]
async fn auto_falls_back_to_acoustic_when_seed_lacks_semantic_analysis() -> Result<()> {
    let (db, recommend_db) = setup_db().await?;

    let seed = insert_track(&db, 1, "seed.flac", Some("artist-s")).await?;
    let near_acoustic = insert_track(&db, 2, "near_ac.flac", Some("artist-1")).await?;
    let far_acoustic = insert_track(&db, 3, "far_ac.flac", Some("artist-2")).await?;

    insert_acoustic(&db, &seed, 0.50).await?;
    insert_acoustic(&db, &near_acoustic, 0.52).await?;
    insert_acoustic(&db, &far_acoustic, 0.95).await?;
    sync_recommendation(&db, &recommend_db).await?;

    // Semantic analysis exists only on another track, NOT on seed.
    insert_semantic(&db, &far_acoustic, 1.0, 0.0).await?;

    let auto_res = roam_from_anchor(
        &db,
        &recommend_db,
        &[seed.id],
        &[],
        3,
        RoamingOptions::default(),
    )
    .await?;
    assert_eq!(auto_res.effective_engine, RoamingEngine::Acoustic);
    assert_eq!(
        auto_res.file_ids,
        vec![seed.id, near_acoustic.id, far_acoustic.id]
    );

    // Explicit Semantic mode on an unanalyzed seed returns empty instead of falling back.
    let sem_only = roam_from_anchor(
        &db,
        &recommend_db,
        &[seed.id],
        &[],
        3,
        RoamingOptions {
            engine: RoamingEngine::Semantic,
            artist_spacing: 3,
        },
    )
    .await?;
    assert_eq!(sem_only.effective_engine, RoamingEngine::Semantic);
    assert!(sem_only.file_ids.is_empty());
    Ok(())
}

#[tokio::test]
async fn semantic_and_acoustic_modes_select_distinct_neighbors_via_mix_query() -> Result<()> {
    let (db, recommend_db) = setup_db().await?;

    let seed = insert_track(&db, 1, "seed.flac", Some("artist-s")).await?;
    let sem_best = insert_track(&db, 2, "sem_best.flac", Some("artist-1")).await?;
    let ac_best = insert_track(&db, 3, "ac_best.flac", Some("artist-2")).await?;

    // Acoustically: ac_best (0.51) is much closer to seed (0.50) than sem_best (0.95).
    insert_acoustic(&db, &seed, 0.50).await?;
    insert_acoustic(&db, &sem_best, 0.95).await?;
    insert_acoustic(&db, &ac_best, 0.51).await?;
    sync_recommendation(&db, &recommend_db).await?;

    // Semantically: sem_best (0.99, 0.14) is much closer to seed (1.0, 0.0) than ac_best (0.0, 1.0).
    insert_semantic(&db, &seed, 1.0, 0.0).await?;
    insert_semantic(&db, &sem_best, 0.99, 0.14).await?;
    insert_semantic(&db, &ac_best, 0.0, 1.0).await?;

    let queries = vec![
        ("lib::track".to_owned(), seed.id.to_string()),
        ("pipe::limit".to_owned(), "3".to_owned()),
        ("pipe::recommend".to_owned(), "-1".to_owned()),
    ];

    // Auto picks Semantic because seed and candidates have current semantic analysis.
    let auto_files = query_mix_media_files_with_roaming(
        &db,
        &recommend_db,
        queries.clone(),
        0,
        10,
        &[],
        None,
        RoamingOptions {
            engine: RoamingEngine::Auto,
            artist_spacing: 3,
        },
    )
    .await?;
    assert_eq!(
        auto_files.iter().map(|f| f.id).collect::<Vec<_>>(),
        vec![seed.id, sem_best.id, ac_best.id]
    );

    // Explicit Acoustic mode picks ac_best first.
    let acoustic_files = query_mix_media_files_with_roaming(
        &db,
        &recommend_db,
        queries,
        0,
        10,
        &[],
        None,
        RoamingOptions {
            engine: RoamingEngine::Acoustic,
            artist_spacing: 3,
        },
    )
    .await?;
    assert_eq!(
        acoustic_files.iter().map(|f| f.id).collect::<Vec<_>>(),
        vec![seed.id, ac_best.id, sem_best.id]
    );
    Ok(())
}

#[tokio::test]
async fn dedup_window_spaces_artists_and_relaxes_on_small_library() -> Result<()> {
    let (db, recommend_db) = setup_db().await?;

    // Seed + 3 tracks by Artist A (closest), plus 1 each by B, C, D.
    let s = insert_track(&db, 1, "a0.flac", Some("artist-a")).await?;
    let a1 = insert_track(&db, 2, "a1.flac", Some("artist-a")).await?;
    let a2 = insert_track(&db, 3, "a2.flac", Some("artist-a")).await?;
    let b1 = insert_track(&db, 4, "b1.flac", Some("artist-b")).await?;
    let c1 = insert_track(&db, 5, "c1.flac", Some("artist-c")).await?;
    let d1 = insert_track(&db, 6, "d1.flac", Some("artist-d")).await?;

    insert_semantic(&db, &s, 1.00, 0.00).await?;
    insert_semantic(&db, &a1, 0.99, 0.10).await?;
    insert_semantic(&db, &a2, 0.98, 0.20).await?;
    insert_semantic(&db, &b1, 0.95, 0.30).await?;
    insert_semantic(&db, &c1, 0.90, 0.43).await?;
    insert_semantic(&db, &d1, 0.85, 0.52).await?;

    // With artist_spacing = 3, Artist A cannot repeat until 3 other tracks play.
    let spaced = roam_from_anchor(
        &db,
        &recommend_db,
        &[s.id],
        &[],
        6,
        RoamingOptions {
            engine: RoamingEngine::Semantic,
            artist_spacing: 3,
        },
    )
    .await?;
    assert_eq!(
        spaced.file_ids,
        vec![s.id, b1.id, c1.id, d1.id, a1.id, a2.id]
    );

    // With artist_spacing = 0, exact anchor-similarity order is preserved.
    let unspaced = roam_from_anchor(
        &db,
        &recommend_db,
        &[s.id],
        &[],
        6,
        RoamingOptions {
            engine: RoamingEngine::Semantic,
            artist_spacing: 0,
        },
    )
    .await?;
    assert_eq!(
        unspaced.file_ids,
        vec![s.id, a1.id, a2.id, b1.id, c1.id, d1.id]
    );

    // Small single-artist library: verify spacing gracefully relaxes so playback never stalls.
    let (small_db, small_rec) = setup_db().await?;
    let t1 = insert_track(&small_db, 1, "only1.flac", Some("solo")).await?;
    let t2 = insert_track(&small_db, 2, "only2.flac", Some("solo")).await?;
    let t3 = insert_track(&small_db, 3, "only3.flac", Some("solo")).await?;
    insert_semantic(&small_db, &t1, 1.0, 0.0).await?;
    insert_semantic(&small_db, &t2, 0.95, 0.31).await?;
    insert_semantic(&small_db, &t3, 0.80, 0.60).await?;

    let relaxed = roam_from_anchor(
        &small_db,
        &small_rec,
        &[t1.id],
        &[t1.id],
        3,
        RoamingOptions {
            engine: RoamingEngine::Semantic,
            artist_spacing: 8,
        },
    )
    .await?;
    // Fresh tracks t2, t3 first, then graceful history fallback to t1 — never empty.
    assert_eq!(relaxed.file_ids, vec![t2.id, t3.id, t1.id]);
    Ok(())
}

#[tokio::test]
async fn auto_roaming_from_unanalyzed_seed_in_mixed_library_returns_empty() -> Result<()> {
    let (db, recommend_db) = setup_db().await?;

    let unanalyzed_seed = insert_track(&db, 1, "unanalyzed.flac", Some("artist-s")).await?;
    let sem_track = insert_track(&db, 2, "sem.flac", Some("artist-1")).await?;
    let ac_track = insert_track(&db, 3, "ac.flac", Some("artist-2")).await?;
    let both_track = insert_track(&db, 4, "both.flac", Some("artist-3")).await?;

    insert_semantic(&db, &sem_track, 1.0, 0.0).await?;
    insert_acoustic(&db, &ac_track, 0.45).await?;
    insert_semantic(&db, &both_track, 0.8, 0.6).await?;
    insert_acoustic(&db, &both_track, 0.75).await?;
    sync_recommendation(&db, &recommend_db).await?;

    let auto_res = roam_from_anchor(
        &db,
        &recommend_db,
        &[unanalyzed_seed.id],
        &[],
        5,
        RoamingOptions::default(),
    )
    .await?;
    assert!(
        auto_res.file_ids.is_empty(),
        "Auto roaming from an unanalyzed seed must return empty, got {:?}",
        auto_res.file_ids
    );

    let acoustic_res = roam_from_anchor(
        &db,
        &recommend_db,
        &[unanalyzed_seed.id],
        &[],
        5,
        RoamingOptions {
            engine: RoamingEngine::Acoustic,
            artist_spacing: 3,
        },
    )
    .await?;
    assert!(
        acoustic_res.file_ids.is_empty(),
        "Acoustic roaming from an unanalyzed seed must return empty, got {:?}",
        acoustic_res.file_ids
    );

    Ok(())
}
