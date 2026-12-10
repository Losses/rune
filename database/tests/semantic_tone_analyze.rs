use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use analysis::analysis::{AnalysisParameter, AnalysisResult, AudioStat, normalize_analysis_result};
use anyhow::Result;
use database::actions::semantic_tone::{
    backfill_semantic_tone_from_media_analysis, load_current_semantic_tone_records,
    persist_semantic_tone_from_normalized,
};
use database::entities::{media_analysis, media_files};
use database::test_fixtures::{causal_library::local_file, fixtures};
use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;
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
