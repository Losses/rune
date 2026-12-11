use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use analysis::analysis::{AnalysisParameter, AnalysisResult, AudioStat, normalize_analysis_result};
use anyhow::Result;
use database::actions::semantic_tone::{
    backfill_semantic_tone_from_media_analysis, list_files_pending_semantic_tone,
    list_semantic_tag_frequencies, load_current_semantic_tone_records,
    persist_semantic_tone_from_normalized,
};
use database::entities::{media_analysis, media_analysis_semantic_tone, media_files};
use database::test_fixtures::{causal_library::local_file, fixtures};
use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;
use sea_orm::sqlx::Executor;
use sea_orm::{ActiveModelTrait, ActiveValue, Database, DatabaseConnection, IntoActiveModel};
use semantic_tone::default_model;
use seq_macro::seq;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

async fn verified_local_file(
    db: &DatabaseConnection,
    id: i32,
    name: &str,
) -> Result<media_files::Model> {
    let model = local_file(db, id, Uuid::new_v4(), name).await?;
    let mut active = model.into_active_model();
    active.content_hash = ActiveValue::Set(Some(format!("blake3-hash-{id}")));
    active.content_size = ActiveValue::Set(Some(42_000 + i64::from(id)));
    Ok(active.update(db).await?)
}

async fn insert_media_analysis_row(
    db: &DatabaseConnection,
    file: &media_files::Model,
    source_hash: Option<String>,
    source_size: Option<i64>,
    energy: f32,
) -> Result<()> {
    let mut row = media_analysis::ActiveModel {
        file_id: ActiveValue::Set(file.id),
        analysis_version: ActiveValue::Set(analysis::CURRENT_ANALYSIS_VERSION),
        source_hash: ActiveValue::Set(source_hash),
        source_size: ActiveValue::Set(source_size),
        rms: ActiveValue::Set(Decimal::from_f32(0.18)),
        zcr: ActiveValue::Set(Decimal::from_f32(0.08)),
        energy: ActiveValue::Set(Decimal::from_f32(energy)),
        spectral_centroid: ActiveValue::Set(Decimal::from_f32(0.42)),
        spectral_flatness: ActiveValue::Set(Decimal::from_f32(0.15)),
        spectral_slope: ActiveValue::Set(Decimal::from_f32(-0.2)),
        spectral_rolloff: ActiveValue::Set(Decimal::from_f32(0.6)),
        spectral_spread: ActiveValue::Set(Decimal::from_f32(0.35)),
        spectral_skewness: ActiveValue::Set(Decimal::from_f32(0.12)),
        spectral_kurtosis: ActiveValue::Set(Decimal::from_f32(0.25)),
        perceptual_spread: ActiveValue::Set(Decimal::from_f32(0.5)),
        perceptual_sharpness: ActiveValue::Set(Decimal::from_f32(0.3)),
        source_uuid: ActiveValue::Set(Uuid::new_v4().to_string()),
        ..Default::default()
    };
    seq!(N in 0..12 {
        row.chroma~N = ActiveValue::Set(Decimal::from_f32(if N == 0 || N == 4 || N == 7 { 0.8 } else { 0.1 }));
    });
    seq!(N in 0..24 {
        row.perceptual_loudness~N = ActiveValue::Set(Decimal::from_f32(0.25));
    });
    seq!(N in 0..13 {
        row.mfcc~N = ActiveValue::Set(Decimal::from_f32(0.1 * (N as f32 + 1.0)));
    });
    row.insert(db).await?;
    Ok(())
}

#[tokio::test]
async fn branch_b_backfills_semantic_tone_from_media_analysis_without_audio_decoding() -> Result<()>
{
    let Ok(model) = default_model() else {
        // CI checkouts with `lfs: false` contain an unmaterialized Git LFS pointer; skip cleanly.
        return Ok(());
    };

    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    fixtures::migrate(&db, actor).await?;

    // None of these tracks exist on disk; Branch B must never touch the filesystem or decode audio.
    let t1 = verified_local_file(&db, 1, "nonexistent-track-1").await?;
    let t2 = verified_local_file(&db, 2, "nonexistent-track-2").await?;
    let t3 = verified_local_file(&db, 3, "nonexistent-stale-analysis").await?;
    let _t4 = verified_local_file(&db, 4, "nonexistent-unanalyzed").await?;

    insert_media_analysis_row(&db, &t1, t1.content_hash.clone(), t1.content_size, 0.25).await?;
    insert_media_analysis_row(&db, &t2, t2.content_hash.clone(), t2.content_size, 0.85).await?;
    // Stale source_hash violates Migration 38 identity gate and must be skipped.
    insert_media_analysis_row(
        &db,
        &t3,
        Some("stale-hash-mismatch".to_owned()),
        t3.content_size,
        0.50,
    )
    .await?;

    let progress_calls = Arc::new(AtomicUsize::new(0));
    let progress_counter = Arc::clone(&progress_calls);
    let processed = backfill_semantic_tone_from_media_analysis(
        &db,
        1,
        move |done, total| {
            assert!(done <= total);
            assert_eq!(total, 2);
            progress_counter.fetch_add(1, Ordering::SeqCst);
        },
        None,
    )
    .await?;
    assert_eq!(processed, 2);
    assert_eq!(progress_calls.load(Ordering::SeqCst), 2);

    let records = load_current_semantic_tone_records(&db).await?;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].file_id, 1);
    assert_eq!(records[1].file_id, 2);
    for rec in &records {
        assert_eq!(rec.model_sha256, model.sha256);
        assert_eq!(rec.tones.len(), 6);
        assert_eq!(rec.channels.len(), 13);
        assert_eq!(rec.embedding.len(), model.embedding_dim);
        assert!(
            rec.tones
                .values()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        );
        assert!(
            rec.channels
                .values()
                .all(|v| v.is_finite() && *v > 0.0 && *v < 1.0)
        );
    }

    // Re-running Branch B is idempotent: 0 tracks remaining.
    let second_run = backfill_semantic_tone_from_media_analysis(&db, 4, |_, _| {}, None).await?;
    assert_eq!(second_run, 0);

    // Pre-cancelled token exits cleanly with 0 work.
    let t5 = verified_local_file(&db, 5, "nonexistent-cancelled").await?;
    insert_media_analysis_row(&db, &t5, t5.content_hash.clone(), t5.content_size, 0.60).await?;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let cancelled_run =
        backfill_semantic_tone_from_media_analysis(&db, 2, |_, _| {}, Some(cancel)).await?;
    assert_eq!(cancelled_run, 0);
    assert_eq!(load_current_semantic_tone_records(&db).await?.len(), 2);

    Ok(())
}

#[tokio::test]
async fn branch_a_persists_semantic_tone_from_in_memory_normalized_analysis() -> Result<()> {
    let Ok(model) = default_model() else {
        // CI checkouts with `lfs: false` contain an unmaterialized Git LFS pointer; skip cleanly.
        return Ok(());
    };

    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    fixtures::migrate(&db, actor).await?;

    let t1 = verified_local_file(&db, 1, "fresh-acoustic-track").await?;
    let raw = AnalysisResult {
        stat: AudioStat {
            sample_rate: 44_100,
            duration: 180.0,
            total_samples: 44_100 * 180,
        },
        parameters: AnalysisParameter {
            window_size: 1024,
            overlap_size: 512,
        },
        rms: 0.22,
        zcr: 64,
        energy: 0.72,
        spectral_centroid: 1800.0,
        spectral_flatness: 0.14,
        spectral_flux: 0.25,
        spectral_slope: -0.1,
        spectral_rolloff: 4200.0,
        spectral_spread: 950.0,
        spectral_skewness: 0.3,
        spectral_kurtosis: 1.5,
        chromagram: [0.8, 0.1, 0.2, 0.1, 0.7, 0.2, 0.1, 0.75, 0.1, 0.2, 0.1, 0.15],
        perceptual_spread: 0.45,
        perceptual_sharpness: 0.32,
        perceptual_loudness: [0.2; 24],
        mfcc: [0.1; 13],
    };
    let normalized = normalize_analysis_result(&raw);

    let wrote = persist_semantic_tone_from_normalized(&db, &t1, &normalized).await?;
    assert!(wrote);

    let records = load_current_semantic_tone_records(&db).await?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].file_id, 1);
    assert_eq!(records[0].model_sha256, model.sha256);
    assert_eq!(records[0].channels.len(), 13);
    assert_eq!(records[0].tones.len(), 6);
    Ok(())
}

#[tokio::test]
async fn list_semantic_tag_frequencies_aggregates_and_excludes_stale_or_orphan_rows() -> Result<()>
{
    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    fixtures::migrate(&db, actor).await?;

    let t1 = verified_local_file(&db, 1, "tag-track-1").await?;
    let t2 = verified_local_file(&db, 2, "tag-track-2").await?;
    let t3 = verified_local_file(&db, 3, "tag-track-3").await?;
    let t4_stale_hash = verified_local_file(&db, 4, "tag-track-stale-hash").await?;
    let t5_old_ver = verified_local_file(&db, 5, "tag-track-old-version").await?;

    let insert_row = |file_id: i32,
                      analysis_version: i32,
                      source_hash: String,
                      source_size: i64,
                      tags_json: &str| {
        media_analysis_semantic_tone::ActiveModel {
            file_id: ActiveValue::Set(file_id),
            analysis_version: ActiveValue::Set(analysis_version),
            source_hash: ActiveValue::Set(source_hash),
            source_size: ActiveValue::Set(source_size),
            source_uuid: ActiveValue::Set(Uuid::new_v4().to_string()),
            model_sha256: ActiveValue::Set("test-model-sha".to_owned()),
            bpm: ActiveValue::Set(120.0),
            bpm_confidence: ActiveValue::Set(0.9),
            feel_hz: ActiveValue::Set(2.0),
            key_id: ActiveValue::Set(0),
            tones_json: ActiveValue::Set("{}".to_owned()),
            channels_json: ActiveValue::Set("{}".to_owned()),
            tags_json: ActiveValue::Set(tags_json.to_owned()),
            embedding_dim: ActiveValue::Set(0),
            embedding_blob: ActiveValue::Set(Vec::new()),
            updated_at: ActiveValue::Set("2026-12-10T00:00:00Z".to_owned()),
            ..Default::default()
        }
    };

    let current_ver = semantic_tone::CURRENT_ANALYSIS_VERSION;

    insert_row(
        t1.id,
        current_ver,
        t1.content_hash.clone().unwrap(),
        t1.content_size.unwrap(),
        r#"{"mood:dream":0.8,"genre:synthwave":0.7,"instrument:piano":0.6,"ambient":0.5,"mood:":0.4}"#,
    )
    .insert(&db)
    .await?;

    insert_row(
        t2.id,
        current_ver,
        t2.content_hash.clone().unwrap(),
        t2.content_size.unwrap(),
        r#"{"mood:dream":0.9,"genre:synthwave":0.8,"instrument:guitar":0.5}"#,
    )
    .insert(&db)
    .await?;

    insert_row(
        t3.id,
        current_ver,
        t3.content_hash.clone().unwrap(),
        t3.content_size.unwrap(),
        r#"{"mood:dream":0.7,"genre:ambient":0.6}"#,
    )
    .insert(&db)
    .await?;

    // Stale content_hash row must be excluded.
    insert_row(
        t4_stale_hash.id,
        current_ver,
        "stale-hash-mismatch".to_owned(),
        t4_stale_hash.content_size.unwrap(),
        r#"{"mood:stale":0.9}"#,
    )
    .insert(&db)
    .await?;

    // Outdated analysis_version row must be excluded.
    insert_row(
        t5_old_ver.id,
        current_ver - 1,
        t5_old_ver.content_hash.clone().unwrap(),
        t5_old_ver.content_size.unwrap(),
        r#"{"instrument:old_version":0.9}"#,
    )
    .insert(&db)
    .await?;

    // Orphan row with no matching media_files entry must be excluded.
    let mut conn = db.get_sqlite_connection_pool().acquire().await?;
    conn.execute("PRAGMA foreign_keys = OFF").await?;
    conn.execute(
        sea_orm::sqlx::query(
            "INSERT INTO media_analysis_semantic_tone (
                file_id, analysis_version, source_hash, source_size, source_uuid,
                model_sha256, bpm, bpm_confidence, feel_hz, key_id,
                tones_json, channels_json, tags_json, embedding_dim, embedding_blob, updated_at
            ) VALUES (?1, ?2, 'orphan-hash', 123, 'orphan-uuid', 'test-model-sha', 120.0, 0.9, 2.0, 0, '{}', '{}', ?3, 0, X'', '2026-12-10T00:00:00Z')",
        )
        .bind(99_999_i32)
        .bind(current_ver)
        .bind(r#"{"genre:orphan":0.9}"#),
    )
    .await?;
    conn.execute("PRAGMA foreign_keys = ON").await?;
    drop(conn);

    let frequencies = list_semantic_tag_frequencies(&db).await?;
    assert_eq!(
        frequencies,
        vec![
            ("mood".to_owned(), "dream".to_owned(), 3),
            ("genre".to_owned(), "synthwave".to_owned(), 2),
            ("genre".to_owned(), "ambient".to_owned(), 1),
            ("instrument".to_owned(), "guitar".to_owned(), 1),
            ("instrument".to_owned(), "piano".to_owned(), 1),
        ]
    );

    Ok(())
}

async fn insert_semantic_tone_row(
    db: &DatabaseConnection,
    file_id: i32,
    analysis_version: i32,
    source_hash: &str,
    source_size: i64,
    model_sha256: &str,
) -> Result<()> {
    media_analysis_semantic_tone::ActiveModel {
        file_id: ActiveValue::Set(file_id),
        analysis_version: ActiveValue::Set(analysis_version),
        source_hash: ActiveValue::Set(source_hash.to_owned()),
        source_size: ActiveValue::Set(source_size),
        source_uuid: ActiveValue::Set(Uuid::new_v4().to_string()),
        model_sha256: ActiveValue::Set(model_sha256.to_owned()),
        bpm: ActiveValue::Set(120.0),
        bpm_confidence: ActiveValue::Set(0.9),
        feel_hz: ActiveValue::Set(2.0),
        key_id: ActiveValue::Set(0),
        tones_json: ActiveValue::Set("{}".to_owned()),
        channels_json: ActiveValue::Set("{}".to_owned()),
        tags_json: ActiveValue::Set("{}".to_owned()),
        embedding_dim: ActiveValue::Set(0),
        embedding_blob: ActiveValue::Set(Vec::new()),
        updated_at: ActiveValue::Set("2026-12-10T00:00:00Z".to_owned()),
        ..Default::default()
    }
    .insert(db)
    .await?;
    Ok(())
}

#[tokio::test]
async fn analyze_selects_only_files_missing_a_current_semantic_tone_row() -> Result<()> {
    let db = Database::connect("sqlite::memory:").await?;
    let actor = Uuid::new_v4();
    fixtures::migrate(&db, actor).await?;

    const MODEL_SHA: &str = "selected-model-sha";
    let current_ver = semantic_tone::CURRENT_ANALYSIS_VERSION;

    let done = verified_local_file(&db, 1, "already-analyzed").await?;
    let _missing = verified_local_file(&db, 2, "never-analyzed").await?;
    let changed_hash = verified_local_file(&db, 3, "content-changed").await?;
    let changed_size = verified_local_file(&db, 4, "size-changed").await?;
    let old_version = verified_local_file(&db, 5, "old-analysis-version").await?;
    let offline = verified_local_file(&db, 6, "not-local").await?;
    let other_model = verified_local_file(&db, 7, "other-model").await?;

    insert_semantic_tone_row(
        &db,
        done.id,
        current_ver,
        done.content_hash.as_deref().unwrap(),
        done.content_size.unwrap(),
        MODEL_SHA,
    )
    .await?;
    insert_semantic_tone_row(
        &db,
        changed_hash.id,
        current_ver,
        "hash-before-edit",
        changed_hash.content_size.unwrap(),
        MODEL_SHA,
    )
    .await?;
    insert_semantic_tone_row(
        &db,
        changed_size.id,
        current_ver,
        changed_size.content_hash.as_deref().unwrap(),
        changed_size.content_size.unwrap() - 1,
        MODEL_SHA,
    )
    .await?;
    insert_semantic_tone_row(
        &db,
        old_version.id,
        current_ver - 1,
        old_version.content_hash.as_deref().unwrap(),
        old_version.content_size.unwrap(),
        MODEL_SHA,
    )
    .await?;
    insert_semantic_tone_row(
        &db,
        other_model.id,
        current_ver,
        other_model.content_hash.as_deref().unwrap(),
        other_model.content_size.unwrap(),
        "other-model-sha",
    )
    .await?;
    let mut offline = offline.into_active_model();
    offline.local_available = ActiveValue::Set(false);
    offline.update(&db).await?;

    let pending: Vec<i32> = list_files_pending_semantic_tone(&db, MODEL_SHA)
        .await?
        .into_iter()
        .map(|file| file.id)
        .collect();
    assert_eq!(pending, vec![2, 3, 4, 5, 7]);

    Ok(())
}
