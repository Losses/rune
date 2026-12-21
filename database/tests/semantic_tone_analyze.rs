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

/// The vocabulary version the rows of these tests carry.
const TEST_VOCAB: &str = "test-vocab";

#[allow(clippy::eq_op)] // `seq!` writes `N == 0` with N a literal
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
        row.chroma~N = ActiveValue::Set(Decimal::from_f32(if matches!(N, 0 | 4 | 7) { 0.8 } else { 0.1 }));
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
        extraction_mode: ActiveValue::Set("full_285d".to_owned()),
        vocab_version: ActiveValue::Set(TEST_VOCAB.to_owned()),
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

    let pending: Vec<i32> = list_files_pending_semantic_tone(&db, MODEL_SHA, TEST_VOCAB)
        .await?
        .into_iter()
        .map(|file| file.id)
        .collect();
    assert_eq!(pending, vec![2, 3, 4, 5, 7]);

    Ok(())
}

fn write_wav_pcm16_mono(path: &std::path::Path, sample_rate: u32, samples: &[f32]) -> Result<()> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut out = Vec::with_capacity((44 + data_bytes) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    std::fs::write(path, out)?;
    Ok(())
}

fn synthetic_beat_signal(sr: u32, seconds: f64, bpm: f64) -> Vec<f32> {
    use std::f64::consts::TAU;
    let n = (seconds * sr as f64) as usize;
    let beat_samples = (sr as f64 * 60.0 / bpm).round() as usize;
    (0..n)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let phase = i % beat_samples;
            let kick = if phase < (sr as usize / 36) {
                let env = (-(phase as f64) / (sr as f64 * 0.006)).exp();
                (env * (TAU * 75.0 * (phase as f64 / sr as f64)).sin()) as f32
            } else {
                0.0
            };
            let pad = (0.12 * (TAU * 220.0 * t).sin()) as f32;
            (kick * 0.8 + pad).clamp(-0.98, 0.98)
        })
        .collect()
}

#[tokio::test]
async fn v4_upsert_cleans_up_stale_v3_rows_atomically() -> Result<()> {
    use database::actions::semantic_tone::{
        SemanticToneFilePrediction, upsert_semantic_tone_prediction,
    };
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    use std::collections::HashMap;

    assert_eq!(semantic_tone::CURRENT_ANALYSIS_VERSION, 4);

    let db = Database::connect("sqlite::memory:").await?;
    fixtures::migrate(&db, Uuid::new_v4()).await?;

    let t1 = verified_local_file(&db, 1, "stale-v3-upgrade").await?;

    // Seed an older V3 row for t1.
    media_analysis_semantic_tone::ActiveModel {
        file_id: ActiveValue::Set(t1.id),
        analysis_version: ActiveValue::Set(3),
        source_hash: ActiveValue::Set(t1.content_hash.clone().unwrap()),
        source_size: ActiveValue::Set(t1.content_size.unwrap()),
        source_uuid: ActiveValue::Set(t1.source_uuid.clone()),
        model_sha256: ActiveValue::Set("old-v3-model".to_owned()),
        bpm: ActiveValue::Set(0.0),
        bpm_confidence: ActiveValue::Set(0.0),
        feel_hz: ActiveValue::Set(0.0),
        key_id: ActiveValue::Set(0),
        tones_json: ActiveValue::Set("{}".to_owned()),
        channels_json: ActiveValue::Set("{}".to_owned()),
        tags_json: ActiveValue::Set("{}".to_owned()),
        embedding_dim: ActiveValue::Set(4),
        embedding_blob: ActiveValue::Set(vec![0u8; 16]),
        updated_at: ActiveValue::Set("2026-12-10T00:00:00Z".to_owned()),
        ..Default::default()
    }
    .insert(&db)
    .await?;

    let pred = SemanticToneFilePrediction {
        bpm: 120.0,
        bpm_confidence: 0.88,
        feel_hz: 2.0,
        key_id: 0,
        tones: HashMap::from([("energy".to_owned(), 0.75)]),
        channels: HashMap::from([("energetic".to_owned(), 0.80)]),
        tags: HashMap::from([("mood:film".to_owned(), 0.70)]),
        embedding: vec![0.5, 0.5, 0.5, 0.5],
    };

    let wrote = upsert_semantic_tone_prediction(
        &db,
        t1.id,
        t1.content_hash.as_deref().unwrap(),
        t1.content_size.unwrap(),
        &t1.source_uuid,
        "v4-model-sha",
        &pred,
    )
    .await?;
    assert!(wrote);

    let all_rows = media_analysis_semantic_tone::Entity::find()
        .filter(media_analysis_semantic_tone::Column::FileId.eq(t1.id))
        .all(&db)
        .await?;
    assert_eq!(
        all_rows.len(),
        1,
        "stale V3 row must be deleted atomically on V4 upsert"
    );
    assert_eq!(all_rows[0].analysis_version, 4);
    assert_eq!(all_rows[0].model_sha256, "v4-model-sha");
    assert_eq!(all_rows[0].bpm, 120.0);

    Ok(())
}

#[tokio::test]
async fn full_285d_zero_bpm_is_not_requeued_and_preview_never_blocks_or_overwrites_full()
-> Result<()> {
    use database::actions::semantic_tone::{
        SemanticToneFilePrediction, default_vocab_fingerprint, is_preview_source_uuid,
        upsert_semantic_tone_prediction,
    };
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    use std::collections::HashMap;

    let Ok(model) = default_model() else {
        return Ok(());
    };

    let db = Database::connect("sqlite::memory:").await?;
    fixtures::migrate(&db, Uuid::new_v4()).await?;

    let full_zero_bpm = verified_local_file(&db, 1, "beatless-drone-full").await?;
    let preview_only = verified_local_file(&db, 2, "preview-only-track").await?;

    // Persist a legitimate full 285-D row with bpm = 0.0 (short/beatless track).
    let full_pred = SemanticToneFilePrediction {
        bpm: 0.0,
        bpm_confidence: 0.0,
        feel_hz: 0.4,
        key_id: 0,
        tones: HashMap::from([("energy".to_owned(), 0.2)]),
        channels: HashMap::from([("relax".to_owned(), 0.85)]),
        tags: HashMap::from([("genre:ambient".to_owned(), 0.90)]),
        embedding: vec![0.5; model.embedding_dim],
    };
    assert!(
        upsert_semantic_tone_prediction(
            &db,
            full_zero_bpm.id,
            full_zero_bpm.content_hash.as_deref().unwrap(),
            full_zero_bpm.content_size.unwrap(),
            &full_zero_bpm.source_uuid,
            &model.sha256,
            &full_pred,
        )
        .await?
    );

    // Persist a 61-D preview row for track 2 AND attempt a 61-D preview write onto track 1.
    let raw = AnalysisResult {
        stat: AudioStat {
            sample_rate: 44_100,
            duration: 120.0,
            total_samples: 44_100 * 120,
        },
        parameters: AnalysisParameter {
            window_size: 1024,
            overlap_size: 512,
        },
        rms: 0.15,
        zcr: 32,
        energy: 0.4,
        spectral_centroid: 1200.0,
        spectral_flatness: 0.1,
        spectral_flux: 0.1,
        spectral_slope: -0.1,
        spectral_rolloff: 3000.0,
        spectral_spread: 700.0,
        spectral_skewness: 0.2,
        spectral_kurtosis: 1.2,
        chromagram: [0.5; 12],
        perceptual_spread: 0.4,
        perceptual_sharpness: 0.25,
        perceptual_loudness: [0.2; 24],
        mfcc: [0.1; 13],
    };
    let normalized = normalize_analysis_result(&raw);

    // Preview write must NOT overwrite the existing full 285-D row (even though bpm == 0.0)!
    let overwrote_full =
        persist_semantic_tone_from_normalized(&db, &full_zero_bpm, &normalized).await?;
    assert!(
        !overwrote_full,
        "61-D preview must never overwrite an existing full 285-D row"
    );

    // Preview write succeeds for track 2 which has no full row yet.
    assert!(persist_semantic_tone_from_normalized(&db, &preview_only, &normalized).await?);

    // Verify full_zero_bpm is NOT marked as preview, while preview_only IS marked as preview.
    let row1 = media_analysis_semantic_tone::Entity::find()
        .filter(media_analysis_semantic_tone::Column::FileId.eq(full_zero_bpm.id))
        .one(&db)
        .await?
        .expect("row1 must exist");
    assert!(!is_preview_source_uuid(&row1.source_uuid));
    assert_eq!(row1.feel_hz, 0.4, "full row data must remain untouched");

    let row2 = media_analysis_semantic_tone::Entity::find()
        .filter(media_analysis_semantic_tone::Column::FileId.eq(preview_only.id))
        .one(&db)
        .await?
        .expect("row2 must exist");
    assert!(is_preview_source_uuid(&row2.source_uuid));

    // A preview row is a `fallback_61d` row and only a preview row is; a full row records the
    // default vocabulary its tags are named by.
    for row in [&row1, &row2] {
        assert_eq!(
            is_preview_source_uuid(&row.source_uuid),
            row.extraction_mode == "fallback_61d",
            "{}",
            row.source_uuid
        );
        assert_eq!(row.vocab_version, default_vocab_fingerprint());
    }
    assert_eq!(row1.extraction_mode, "full_285d");

    // list_files_pending_semantic_tone must NOT re-queue full_zero_bpm (bpm == 0.0),
    // and MUST include preview_only so preview never blocks full 285-D analysis.
    let pending: Vec<i32> =
        list_files_pending_semantic_tone(&db, &model.sha256, default_vocab_fingerprint())
            .await?
            .into_iter()
            .map(|f| f.id)
            .collect();
    assert_eq!(pending, vec![preview_only.id]);

    Ok(())
}

#[tokio::test]
async fn gui_single_pass_285d_writes_real_bpm_and_matches_mix_studio_bpm_filter() -> Result<()> {
    use database::actions::analysis::analysis_audio_library;
    use database::actions::history::{LOCAL_COSMOS_PIPELINE, query_cosmos_node_detail};
    use database::actions::mixes::query_mix_media_files;
    use database::actions::semantic_tone::analyze_pending_library_semantic_tone;
    use database::connection::RecommendationDbConnection;
    use fsio::FsIo;

    let Ok(model) = default_model() else {
        // CI checkouts with `lfs: false` contain an unmaterialized Git LFS pointer; skip cleanly.
        return Ok(());
    };

    let tmp = tempfile::tempdir()?;
    let wav_name = "beat_120.wav";
    let wav_path = tmp.path().join(wav_name);
    let samples = synthetic_beat_signal(22_050, 12.0, 120.0);
    write_wav_pcm16_mono(&wav_path, 22_050, &samples)?;

    let bytes = std::fs::read(&wav_path)?;
    let hash = blake3::hash(&bytes).to_hex().to_string();
    let size = bytes.len() as i64;

    let db = Database::connect("sqlite::memory:").await?;
    let recommend_db = RecommendationDbConnection::new();
    fixtures::migrate(&db, Uuid::new_v4()).await?;

    let t1 = local_file(&db, 1, Uuid::new_v4(), "beat-track").await?;
    let mut active = t1.into_active_model();
    active.directory = ActiveValue::Set(String::new());
    active.file_name = ActiveValue::Set(wav_name.to_owned());
    active.content_hash = ActiveValue::Set(Some(hash));
    active.content_size = ActiveValue::Set(Some(size));
    let t1 = active.update(&db).await?;

    let fsio = Arc::new(FsIo::new());

    // 1. Run GUI analysis_audio_library (single-pass 285-D on new track).
    let analyzed =
        analysis_audio_library(Arc::clone(&fsio), &db, tmp.path(), 4, |_, _| {}, None).await?;
    assert_eq!(analyzed, 1);

    let records = load_current_semantic_tone_records(&db).await?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].file_id, t1.id);
    assert_eq!(records[0].model_sha256, model.sha256);
    assert!(
        records[0].bpm > 100.0 && records[0].bpm < 140.0,
        "expected real detected BPM near 120, got {}",
        records[0].bpm
    );

    // A new analysis should already be in Cosmos before any initialization
    // or lazy migration. Check the mood axes against the actual model heads.
    let node = query_cosmos_node_detail(&db, t1.id, &LOCAL_COSMOS_PIPELINE)
        .await?
        .expect("the analyzer must project a new recording");
    assert_eq!(node.track_uuid, t1.source_uuid);
    assert_eq!(node.coords.len(), 4);
    for (index, (lens, xyz)) in node.coords.iter().enumerate() {
        assert_eq!(usize::from(*lens), index);
        assert!(xyz.iter().all(|v| v.is_finite()));
    }
    for (i, head) in ["valence", "arousal", "energy"].iter().enumerate() {
        let expected = 2. * records[0].tones[*head] as f32 - 1.;
        assert!((node.coords[2].1[i] - expected).abs() < 0.001);
    }

    // 2. Mix Studio BPM filter query (min=100, max=140) must match this track!
    let matched: Vec<i32> = query_mix_media_files(
        &db,
        &recommend_db,
        vec![
            ("filter::tone.bpm.min".into(), "100".into()),
            ("filter::tone.bpm.max".into(), "140".into()),
        ],
        0,
        10,
        &[],
    )
    .await?
    .into_iter()
    .map(|f| f.id)
    .collect();
    assert_eq!(matched, vec![t1.id]);

    // 3. Pending upgrade pass should see 0 pending tracks now that full 285-D is stored.
    let pending_after = analyze_pending_library_semantic_tone(
        Arc::clone(&fsio),
        &db,
        tmp.path(),
        4,
        |_, _| {},
        None,
    )
    .await?;
    assert_eq!(pending_after, 0);

    Ok(())
}

#[test]
fn v4_batch_feature_extractor_matches_gui_single_pass_bit_for_bit() -> Result<()> {
    use database::actions::semantic_tone::{
        analyze_file_semantic_tone_with_vocab, extract_semantic_tone_v4_features_single_pass,
    };
    use fsio::FsIo;
    use semantic_tone::{SEMANTIC_TONE_CHANNELS, default_vocab, is_finite_285};

    let tmp = tempfile::tempdir()?;
    let wav_path = tmp.path().join("parity_120bpm.wav");
    let samples = synthetic_beat_signal(22_050, 12.0, 120.0);
    write_wav_pcm16_mono(&wav_path, 22_050, &samples)?;

    let fsio = FsIo::new();
    let extracted = extract_semantic_tone_v4_features_single_pass(
        &fsio, &wav_path, 1024, 512, None, None, None,
    )?
    .expect("full-track V4 feature extraction must succeed");

    assert!(is_finite_285(&extracted.features_285));
    assert!(
        extracted.features_285.iter().any(|&v| v.abs() > 1e-6),
        "extracted 285-D vector must be non-trivial"
    );
    assert!(
        (extracted.duration_sec - 12.0).abs() < 0.1,
        "expected ~12.0s duration, got {}",
        extracted.duration_sec
    );
    assert!(
        extracted.bpm > 100.0 && extracted.bpm < 140.0,
        "expected detected BPM near 120, got {}",
        extracted.bpm
    );

    // Verify optional clip slicing produces the requested clip duration and finite 285-D features.
    let clipped = extract_semantic_tone_v4_features_single_pass(
        &fsio,
        &wav_path,
        1024,
        512,
        Some(2.0),
        Some(5.0),
        None,
    )?
    .expect("clipped V4 feature extraction must succeed");
    assert!(is_finite_285(&clipped.features_285));
    assert!(
        (clipped.duration_sec - 5.0).abs() < 0.25,
        "expected ~5.0s clipped duration, got {}",
        clipped.duration_sec
    );

    // When the embedded 285-D student model is materialized, verify bit-for-bit parity with
    // GUI `analyze_file_semantic_tone_with_vocab`.
    if let Ok(model) = default_model() {
        let vocab = default_vocab();
        let gui_pred = analyze_file_semantic_tone_with_vocab(&fsio, &wav_path, model, vocab)?;
        let direct_pred = model
            .predict(&extracted.features_285)
            .map_err(|e| anyhow::anyhow!("direct predict failed: {e}"))?;

        assert_eq!(extracted.bpm, gui_pred.bpm);
        assert_eq!(extracted.bpm_confidence, gui_pred.bpm_confidence);
        assert_eq!(extracted.feel_hz, gui_pred.feel_hz);
        assert_eq!(extracted.key_id, gui_pred.key_id);

        assert_eq!(direct_pred.embedding.len(), gui_pred.embedding.len());
        let max_emb_diff = direct_pred
            .embedding
            .iter()
            .zip(&gui_pred.embedding)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_emb_diff < 1e-6,
            "embedding parity diff {max_emb_diff} >= 1e-6"
        );

        let tone_names = [
            "valence",
            "arousal",
            "energy",
            "danceability",
            "acousticness",
            "instrumentalness",
        ];
        for (name, &val) in tone_names.iter().zip(&direct_pred.tones) {
            let gui_val = gui_pred.tones[*name] as f32;
            assert!(
                (val - gui_val).abs() < 1e-6,
                "tone {name} parity diff {} >= 1e-6",
                (val - gui_val).abs()
            );
        }
        for (spec, &prob) in SEMANTIC_TONE_CHANNELS
            .iter()
            .zip(&direct_pred.channel_probs)
        {
            let gui_prob = gui_pred.channels[spec.slug] as f32;
            assert!(
                (prob - gui_prob).abs() < 1e-6,
                "channel {} parity diff {} >= 1e-6",
                spec.slug,
                (prob - gui_prob).abs()
            );
        }
    }

    Ok(())
}
