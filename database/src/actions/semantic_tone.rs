//! Semantic Tone native-Rust analysis, Migration 38 provenance persistence, DSL querying,
//! and calibrated `64-D` L2-normalized k-NN recommendations.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Once;
use std::sync::atomic::AtomicBool;

use analysis::analysis::{NormalizedAnalysisResult, analyze_audio, normalize_analysis_result};
use anyhow::{Context, Result, ensure};
use chart_analyzer::{back, decode, front};
use chrono::Utc;
use fsio::FsIo;
use rayon::prelude::*;
use sea_orm::sqlx::Row;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, Statement,
    TransactionTrait,
};
use semantic_tone::{
    CURRENT_ANALYSIS_VERSION, CalibratedKnn, ChartFeatureInputs, ChartFeatureInputsV2,
    SEMANTIC_TONE_CHANNELS, SemanticToneStudentModel, SemanticToneVocab, StudentPrediction,
    TrackContext, assemble_semantic_tone_285, default_model, default_vocab,
    estimate_key_from_chroma, evaluate_dsl, is_finite_285, pack_f32_blob, parse_dsl,
    unpack_f32_blob,
};
use tokio_util::sync::CancellationToken;

use crate::actions::analysis::AggregatedAnalysisResult;
use crate::connection::MainDbConnection;
use crate::entities::{media_analysis, media_files};

const TONE_NAMES: [&str; 6] = [
    "valence",
    "arousal",
    "energy",
    "danceability",
    "acousticness",
    "instrumentalness",
];

const TAG_PERSIST_THRESHOLD: f64 = 0.05;

static DEFAULT_MODEL_UNAVAILABLE_WARNED: Once = Once::new();

fn resolve_default_model() -> Option<&'static SemanticToneStudentModel> {
    match default_model() {
        Ok(model) => Some(model),
        Err(err) => {
            DEFAULT_MODEL_UNAVAILABLE_WARNED.call_once(|| {
                log::warn!(
                    "Skipping Semantic Tone inference because the embedded default model is unavailable: {err}"
                );
            });
            None
        }
    }
}

fn sigmoid_f64(x: f32) -> f64 {
    let xc = (x as f64).clamp(-60.0, 60.0);
    1.0 / (1.0 + (-xc).exp())
}

/// Verified, Migration 38 content-identity-checked Semantic Tone record loaded from SQLite.
#[derive(Debug, Clone)]
pub struct LoadedSemanticToneRecord {
    pub file_id: i32,
    pub model_sha256: String,
    pub bpm: f64,
    pub bpm_confidence: f64,
    pub feel_hz: f64,
    pub key_id: i32,
    pub tones: HashMap<String, f64>,
    pub channels: HashMap<String, f64>,
    pub tags: HashMap<String, f64>,
    pub embedding: Vec<f32>,
}

impl LoadedSemanticToneRecord {
    /// Convert this persisted record into a `semantic_tone::TrackContext` for DSL evaluation.
    pub fn to_track_context(&self) -> TrackContext {
        let mut tones = self.tones.clone();
        tones.insert("bpm".to_owned(), self.bpm);
        tones.insert("bpm_confidence".to_owned(), self.bpm_confidence);
        tones.insert("feel_hz".to_owned(), self.feel_hz);
        TrackContext {
            tones,
            tags: self.tags.clone(),
            channel_scores: self.channels.clone(),
            embedding: Some(self.embedding.clone()),
            prototypes: HashMap::new(),
        }
    }
}

/// Summary returned by `analyze_library_semantic_tone`.
#[derive(Debug, Clone)]
pub struct SemanticToneAnalyzeSummary {
    pub analyzed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub model_sha256: String,
    pub input_dim: usize,
}

fn to_rune_61(norm: &NormalizedAnalysisResult) -> [f32; 61] {
    let mut v = [0.0f32; 61];
    v[0] = norm.raw.rms;
    v[1] = norm.zcr;
    v[2] = norm.energy;
    v[3] = norm.spectral_centroid;
    v[4] = norm.spectral_flatness;
    v[5] = norm.spectral_slope;
    v[6] = norm.spectral_rolloff;
    v[7] = norm.spectral_spread;
    v[8] = norm.spectral_skewness;
    v[9] = norm.spectral_kurtosis;
    v[10..22].copy_from_slice(&norm.chroma);
    v[22] = norm.raw.perceptual_spread;
    v[23] = norm.raw.perceptual_sharpness;
    v[24..48].copy_from_slice(&norm.raw.perceptual_loudness);
    v[48..61].copy_from_slice(&norm.raw.mfcc);
    v
}

fn coarse_subband_energy(coarse_mag: &[&[f32]]) -> (f64, f64, f64) {
    if coarse_mag.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let n_bins = coarse_mag[0].len();
    let low_end = front::hz_bin(160.0, front::CN).min(n_bins);
    let mid_end = front::hz_bin(4000.0, front::CN).min(n_bins);
    let high_start = front::hz_bin(5000.0, front::CN).min(n_bins);
    let (mut lo, mut mid, mut hi) = (0.0f64, 0.0f64, 0.0f64);
    for row in coarse_mag {
        for &v in &row[..low_end] {
            lo += (v as f64) * (v as f64);
        }
        for &v in &row[low_end..mid_end] {
            mid += (v as f64) * (v as f64);
        }
        for &v in &row[high_start..] {
            hi += (v as f64) * (v as f64);
        }
    }
    (lo, mid, hi)
}

/// Prediction output for a single analyzed audio file.
#[derive(Debug, Clone)]
pub struct SemanticToneFilePrediction {
    pub bpm: f64,
    pub bpm_confidence: f64,
    pub feel_hz: f64,
    pub key_id: i32,
    pub tones: HashMap<String, f64>,
    pub channels: HashMap<String, f64>,
    pub tags: HashMap<String, f64>,
    pub embedding: Vec<f32>,
}

/// Analyze a single audio file with native Rune `analysis` + `chart_analyzer` + `semantic-tone`
/// using the embedded default vocabulary.
pub fn analyze_file_semantic_tone(
    fsio: &FsIo,
    audio_path: &Path,
    model: &SemanticToneStudentModel,
) -> Result<SemanticToneFilePrediction> {
    analyze_file_semantic_tone_with_vocab(fsio, audio_path, model, default_vocab())
}

/// Analyze a single audio file using an explicit `SemanticToneVocab`.
pub fn analyze_file_semantic_tone_with_vocab(
    fsio: &FsIo,
    audio_path: &Path,
    model: &SemanticToneStudentModel,
    vocab: &SemanticToneVocab,
) -> Result<SemanticToneFilePrediction> {
    let path_str = audio_path
        .to_str()
        .context("Audio path is not valid UTF-8")?;

    let raw_res = analyze_audio(fsio, path_str, 1024, 512, None)?
        .context("Rune analysis::analyze_audio returned None")?;
    let norm_res = normalize_analysis_result(&raw_res);
    let rune_61 = to_rune_61(&norm_res);

    let cancel = AtomicBool::new(false);
    let mut front_builder = front::FrontBuilder::new();
    let mut coarse_stft = front::Stft::new(front::CN, front::CHOP);
    let mut coarse_mag_owned: Vec<Vec<f32>> = Vec::new();
    let mut pcm_22k: Vec<f32> = Vec::new();

    decode::decode_with(fsio, audio_path, &cancel, &mut |samples| {
        pcm_22k.extend_from_slice(samples);
        front_builder.push(samples);
        coarse_stft.push(samples, &mut |row| coarse_mag_owned.push(row.to_vec()));
    })?;
    coarse_stft.finish(&mut |row| coarse_mag_owned.push(row.to_vec()));

    let f = front_builder.finish();
    let nf = f.flux.len();
    let odf = back::onset_strength(&f, nf);
    let chart = back::back(&f, None);

    let coarse_refs: Vec<&[f32]> = coarse_mag_owned.iter().map(Vec::as_slice).collect();
    let perc_band_sums = [
        f.share_low.iter().sum::<f64>(),
        f.share_mid.iter().sum::<f64>(),
        f.share_high.iter().sum::<f64>(),
    ];
    // Preserve exact 1:1 parity with offline 285-D training feature extraction.
    let eh_total: f64 = f.energy_h.iter().sum();
    let (h_lo, h_mid, h_hi) = coarse_subband_energy(&coarse_refs);
    let h_sum = h_lo + h_mid + h_hi + 1e-12;
    let harm_band_sums = [
        eh_total * (h_lo / h_sum),
        eh_total * (h_mid / h_sum),
        eh_total * (h_hi / h_sum),
    ];

    let v1_inputs = ChartFeatureInputs {
        bpm: chart.tempo.bpm,
        bpm_confidence: chart.tempo.confidence,
        feel_hz: chart.tempo.feel,
        energy_p: &f.energy_p,
        energy_h: &f.energy_h,
        share_low: &f.share_low,
        share_mid: &f.share_mid,
        share_high: &f.share_high,
        loudness_db: &f.loud,
        centroid_hz: &f.cent,
        flux: &f.flux,
        onset_strength: &odf,
        raw_low: &f.raw_low,
        raw_mid: &f.raw_mid,
        raw_high: &f.raw_high,
        raw_harmonic: &f.raw_harmonic,
        chroma: &f.chroma,
        timbre: &f.timbre,
    };
    let v2_inputs = ChartFeatureInputsV2 {
        v1: v1_inputs,
        pcm_22k: &pcm_22k,
        coarse_mag: &coarse_refs,
        perc_band_sums,
        harm_band_sums,
    };
    let v2_out = assemble_semantic_tone_285(&rune_61, &v2_inputs);
    ensure!(is_finite_285(&v2_out.vector), "Non-finite 285-D vector");

    let input_slice: &[f32] = if model.input_dim == 187 {
        &v2_out.vector[..187]
    } else {
        &v2_out.vector[..]
    };
    let pred = model
        .predict(input_slice)
        .map_err(|e| anyhow::anyhow!("semantic-tone predict failed: {e}"))?;

    let key_id = (v2_out.estimated_key_index as i32)
        + if v2_out.estimated_mode == "minor" {
            12
        } else {
            0
        };

    Ok(prediction_from_student(
        pred,
        vocab,
        chart.tempo.bpm,
        chart.tempo.confidence,
        chart.tempo.feel,
        key_id,
    ))
}

fn prediction_from_student(
    pred: StudentPrediction,
    vocab: &SemanticToneVocab,
    bpm: f64,
    bpm_confidence: f64,
    feel_hz: f64,
    key_id: i32,
) -> SemanticToneFilePrediction {
    let mut tones = HashMap::new();
    for (name, &val) in TONE_NAMES.iter().zip(&pred.tones) {
        tones.insert((*name).to_owned(), val as f64);
    }

    let mut channels = HashMap::new();
    for (spec, &prob) in SEMANTIC_TONE_CHANNELS.iter().zip(&pred.channel_probs) {
        channels.insert(spec.slug.to_owned(), prob as f64);
    }

    let mut tags = HashMap::new();
    for (term, &logit) in vocab.moods.iter().zip(&pred.mtg_tag_logits) {
        let p = sigmoid_f64(logit);
        if p >= TAG_PERSIST_THRESHOLD {
            tags.insert(format!("mood:{term}"), p);
        }
    }
    for (term, &logit) in vocab.genres.iter().zip(&pred.genre_logits) {
        let p = sigmoid_f64(logit);
        if p >= TAG_PERSIST_THRESHOLD {
            tags.insert(format!("genre:{term}"), p);
        }
    }
    for (term, &logit) in vocab.instruments.iter().zip(&pred.instrument_logits) {
        let p = sigmoid_f64(logit);
        if p >= TAG_PERSIST_THRESHOLD {
            tags.insert(format!("instrument:{term}"), p);
        }
    }
    if let Some(&v_logit) = pred.instrument_logits.first() {
        let p = sigmoid_f64(v_logit);
        if p >= TAG_PERSIST_THRESHOLD {
            tags.insert("vocal".to_owned(), p);
        }
    }

    SemanticToneFilePrediction {
        bpm,
        bpm_confidence,
        feel_hz,
        key_id,
        tones,
        channels,
        tags,
        embedding: pred.embedding,
    }
}

/// Run in-memory CPU inference directly from a 61-D Rune `media_analysis` acoustic vector
/// without decoding audio.
pub fn predict_semantic_tone_from_rune_61(
    rune_61: &[f32; 61],
    model: &SemanticToneStudentModel,
    vocab: &SemanticToneVocab,
) -> Result<SemanticToneFilePrediction> {
    let pred = model
        .predict_from_rune_61(rune_61)
        .map_err(|e| anyhow::anyhow!("semantic-tone 61-D predict failed: {e}"))?;
    let mut chroma = [0.0f32; 12];
    chroma.copy_from_slice(&rune_61[10..22]);
    let (key_idx, mode) = estimate_key_from_chroma(&chroma);
    let key_id = (key_idx as i32) + if mode == "minor" { 12 } else { 0 };
    Ok(prediction_from_student(pred, vocab, 0.0, 0.0, 0.0, key_id))
}

/// Conditionally upsert a Semantic Tone prediction honoring Migration 38 content-identity gating.
pub async fn upsert_semantic_tone_prediction(
    db: &impl ConnectionTrait,
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    prediction: &SemanticToneFilePrediction,
) -> Result<bool> {
    let emb_blob =
        pack_f32_blob(&prediction.embedding).map_err(|e| anyhow::anyhow!("blob pack: {e}"))?;
    let tones_json = serde_json::to_string(&prediction.tones)?;
    let channels_json = serde_json::to_string(&prediction.channels)?;
    let tags_json = serde_json::to_string(&prediction.tags)?;
    let updated_at = Utc::now().to_rfc3339();

    // Conditional upsert: only write if `media_files` still holds the exact
    // (content_hash, content_size) verified for this run, preventing a stale run
    // from overwriting a newer scan's analysis row.
    let sql = "\
        INSERT INTO media_analysis_semantic_tone (
            file_id, analysis_version, source_hash, source_size, source_uuid,
            model_sha256, bpm, bpm_confidence, feel_hz, key_id,
            tones_json, channels_json, tags_json,
            embedding_dim, embedding_blob, updated_at
        )
        SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16
        WHERE EXISTS (
            SELECT 1 FROM media_files AS mf
            WHERE mf.id = ?1
              AND mf.content_hash = ?3
              AND mf.content_size = ?4
        )
        ON CONFLICT(file_id, analysis_version) DO UPDATE SET
            source_hash = excluded.source_hash,
            source_size = excluded.source_size,
            source_uuid = excluded.source_uuid,
            model_sha256 = excluded.model_sha256,
            bpm = excluded.bpm,
            bpm_confidence = excluded.bpm_confidence,
            feel_hz = excluded.feel_hz,
            key_id = excluded.key_id,
            tones_json = excluded.tones_json,
            channels_json = excluded.channels_json,
            tags_json = excluded.tags_json,
            embedding_dim = excluded.embedding_dim,
            embedding_blob = excluded.embedding_blob,
            updated_at = excluded.updated_at";

    let exec_res = db
        .execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            sql,
            [
                file_id.into(),
                CURRENT_ANALYSIS_VERSION.into(),
                content_hash.to_owned().into(),
                content_size.into(),
                source_uuid.to_owned().into(),
                model_sha256.to_owned().into(),
                prediction.bpm.into(),
                prediction.bpm_confidence.into(),
                prediction.feel_hz.into(),
                prediction.key_id.into(),
                tones_json.into(),
                channels_json.into(),
                tags_json.into(),
                (prediction.embedding.len() as i32).into(),
                emb_blob.into(),
                updated_at.into(),
            ],
        ))
        .await?;
    Ok(exec_res.rows_affected() > 0)
}

/// Immediately compute and persist Semantic Tone in memory from a freshly computed
/// `NormalizedAnalysisResult` (Analyze Branch A, zero additional audio decoding).
pub async fn persist_semantic_tone_from_normalized(
    db: &impl ConnectionTrait,
    file: &media_files::Model,
    result: &NormalizedAnalysisResult,
) -> Result<bool> {
    let (Some(content_hash), Some(content_size)) = (&file.content_hash, file.content_size) else {
        return Ok(false);
    };
    if content_hash.trim().is_empty() || content_size < 0 {
        return Ok(false);
    }
    let Some(model) = resolve_default_model() else {
        return Ok(false);
    };
    let vocab = default_vocab();
    let rune_61 = to_rune_61(result);
    let prediction = predict_semantic_tone_from_rune_61(&rune_61, model, vocab)?;
    upsert_semantic_tone_prediction(
        db,
        file.id,
        content_hash,
        content_size,
        &file.source_uuid,
        &model.sha256,
        &prediction,
    )
    .await
}

/// Backfill `media_analysis_semantic_tone` for already-analyzed tracks that have current
/// `media_analysis` rows but lack current-version `media_analysis_semantic_tone` rows
/// (Analyze Branch B). Skips audio file decoding completely and runs batched CPU inference
/// from existing SQLite `media_analysis` rows.
pub async fn backfill_semantic_tone_from_media_analysis<F>(
    main_db: &DatabaseConnection,
    batch_size: usize,
    progress_callback: F,
    cancel_token: Option<CancellationToken>,
) -> Result<usize>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    let Some(model) = resolve_default_model() else {
        return Ok(0);
    };
    let batch_limit = batch_size.max(1) as i64;
    let pool = main_db.get_sqlite_connection_pool();
    let count_sql = "\
        SELECT COUNT(*)
        FROM media_files AS mf
        INNER JOIN media_analysis AS ma ON ma.file_id = mf.id
        WHERE mf.local_available = 1
          AND mf.content_hash IS NOT NULL
          AND TRIM(mf.content_hash) != ''
          AND mf.content_size IS NOT NULL
          AND mf.content_size >= 0
          AND ma.analysis_version = ?1
          AND ma.source_hash = mf.content_hash
          AND ma.source_size = mf.content_size
          AND NOT EXISTS (
              SELECT 1
              FROM media_analysis_semantic_tone AS ms
              WHERE ms.file_id = mf.id
                AND ms.analysis_version = ?2
                AND ms.source_hash = mf.content_hash
                AND ms.source_size = mf.content_size
          )";
    let total_i64: i64 = sea_orm::sqlx::query_scalar(count_sql)
        .bind(analysis::CURRENT_ANALYSIS_VERSION)
        .bind(CURRENT_ANALYSIS_VERSION)
        .fetch_one(pool)
        .await?;
    let total = total_i64.max(0) as usize;
    if total == 0 {
        return Ok(0);
    }

    let vocab = default_vocab();
    let batch_ids_sql = "\
        SELECT mf.id
        FROM media_files AS mf
        INNER JOIN media_analysis AS ma ON ma.file_id = mf.id
        WHERE mf.local_available = 1
          AND mf.id > ?1
          AND mf.content_hash IS NOT NULL
          AND TRIM(mf.content_hash) != ''
          AND mf.content_size IS NOT NULL
          AND mf.content_size >= 0
          AND ma.analysis_version = ?2
          AND ma.source_hash = mf.content_hash
          AND ma.source_size = mf.content_size
          AND NOT EXISTS (
              SELECT 1
              FROM media_analysis_semantic_tone AS ms
              WHERE ms.file_id = mf.id
                AND ms.analysis_version = ?3
                AND ms.source_hash = mf.content_hash
                AND ms.source_size = mf.content_size
          )
        ORDER BY mf.id ASC
        LIMIT ?4";

    let mut last_file_id = 0_i32;
    let mut processed = 0_usize;

    loop {
        if cancel_token
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            break;
        }

        let batch_ids: Vec<i32> = sea_orm::sqlx::query_scalar(batch_ids_sql)
            .bind(last_file_id)
            .bind(analysis::CURRENT_ANALYSIS_VERSION)
            .bind(CURRENT_ANALYSIS_VERSION)
            .bind(batch_limit)
            .fetch_all(pool)
            .await?;

        if batch_ids.is_empty() {
            break;
        }
        last_file_id = *batch_ids.last().unwrap_or(&last_file_id);

        let pairs = media_analysis::Entity::find()
            .filter(media_analysis::Column::FileId.is_in(batch_ids))
            .filter(media_analysis::Column::AnalysisVersion.eq(analysis::CURRENT_ANALYSIS_VERSION))
            .find_also_related(media_files::Entity)
            .all(main_db)
            .await?;

        let mut work_items: Vec<(i32, String, i64, String, [f32; 61])> =
            Vec::with_capacity(pairs.len());
        for (ma, mf_opt) in pairs {
            let Some(mf) = mf_opt else {
                continue;
            };
            let (Some(content_hash), Some(content_size)) = (&mf.content_hash, mf.content_size)
            else {
                continue;
            };
            if !mf.local_available
                || content_hash.trim().is_empty()
                || content_size < 0
                || ma.source_hash.as_deref() != Some(content_hash.as_str())
                || ma.source_size != Some(content_size)
            {
                continue;
            }
            let rune_61: [f32; 61] = AggregatedAnalysisResult::from(ma).into();
            work_items.push((
                mf.id,
                content_hash.clone(),
                content_size,
                mf.source_uuid,
                rune_61,
            ));
        }

        if work_items.is_empty() {
            continue;
        }

        let predictions: Result<Vec<_>> = work_items
            .into_par_iter()
            .map(
                |(file_id, content_hash, content_size, source_uuid, rune_61)| {
                    let pred = predict_semantic_tone_from_rune_61(&rune_61, model, vocab)?;
                    Ok((file_id, content_hash, content_size, source_uuid, pred))
                },
            )
            .collect();
        let predictions = predictions?;

        if cancel_token
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            break;
        }

        let txn = main_db.begin().await?;
        for (file_id, content_hash, content_size, source_uuid, pred) in &predictions {
            if upsert_semantic_tone_prediction(
                &txn,
                *file_id,
                content_hash,
                *content_size,
                source_uuid,
                &model.sha256,
                pred,
            )
            .await?
            {
                processed += 1;
            }
        }
        txn.commit().await?;
        progress_callback(processed.min(total), total);
    }

    Ok(processed)
}

/// List local files that still need Semantic Tone analysis with the model `model_sha256`:
/// files with no current-version `media_analysis_semantic_tone` row from that model whose
/// `source_hash`/`source_size` match the file's current `content_hash`/`content_size`. Files
/// whose content changed since their row was written, or whose row came from another model,
/// are included again.
pub async fn list_files_pending_semantic_tone(
    main_db: &MainDbConnection,
    model_sha256: &str,
) -> Result<Vec<media_files::Model>> {
    let sql = "\
        SELECT mf.*
        FROM media_files AS mf
        WHERE mf.local_available = 1
          AND NOT EXISTS (
              SELECT 1
              FROM media_analysis_semantic_tone AS ms
              WHERE ms.file_id = mf.id
                AND ms.analysis_version = ?1
                AND ms.source_hash = mf.content_hash
                AND ms.source_size = mf.content_size
                AND ms.model_sha256 = ?2
          )
        ORDER BY mf.id ASC";
    let files = media_files::Entity::find()
        .from_raw_sql(Statement::from_sql_and_values(
            main_db.get_database_backend(),
            sql,
            [CURRENT_ANALYSIS_VERSION.into(), model_sha256.into()],
        ))
        .all(main_db)
        .await?;
    Ok(files)
}

/// Analyze verified local files in `main_db` that lack a current Semantic Tone row from the
/// model at `model_path` (or whose content changed since it was written) and persist into
/// `media_analysis_semantic_tone`.
pub async fn analyze_library_semantic_tone(
    fsio: &FsIo,
    main_db: &MainDbConnection,
    lib_path: &Path,
    model_path: &Path,
) -> Result<SemanticToneAnalyzeSummary> {
    let model = SemanticToneStudentModel::load_from_file(model_path, true)
        .map_err(|e| anyhow::anyhow!("Failed to load RNST0001 model: {e}"))?;
    let vocab = SemanticToneVocab::load_for_model(model_path)
        .map_err(|e| anyhow::anyhow!("Failed to load Semantic Tone vocab: {e}"))?;

    let files = list_files_pending_semantic_tone(main_db, &model.sha256).await?;
    let mut analyzed = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    for file in files {
        let (Some(content_hash), Some(content_size)) = (&file.content_hash, file.content_size)
        else {
            skipped += 1;
            continue;
        };
        if content_hash.trim().is_empty() || content_size < 0 || file.file_name.trim().is_empty() {
            skipped += 1;
            continue;
        }

        let rel_dir = file.directory.trim_start_matches(['/', '\\']);
        let full_path = if rel_dir.is_empty() {
            lib_path.join(&file.file_name)
        } else {
            lib_path.join(rel_dir).join(&file.file_name)
        };
        if !full_path.is_file() {
            skipped += 1;
            continue;
        }
        let Ok(meta_before) = fs::metadata(&full_path) else {
            skipped += 1;
            continue;
        };
        if meta_before.len() as i64 != content_size {
            skipped += 1;
            continue;
        }

        match analyze_file_semantic_tone_with_vocab(fsio, &full_path, &model, &vocab) {
            Ok(SemanticToneFilePrediction {
                bpm,
                bpm_confidence: bpm_conf,
                feel_hz,
                key_id,
                tones,
                channels,
                tags,
                embedding,
            }) => {
                // Verify the local file size & modified time did not change during analysis.
                let Ok(meta_after) = fs::metadata(&full_path) else {
                    skipped += 1;
                    continue;
                };
                if meta_after.len() as i64 != content_size
                    || meta_after.modified().ok() != meta_before.modified().ok()
                {
                    skipped += 1;
                    continue;
                }

                let emb_blob =
                    pack_f32_blob(&embedding).map_err(|e| anyhow::anyhow!("blob pack: {e}"))?;
                let tones_json = serde_json::to_string(&tones)?;
                let channels_json = serde_json::to_string(&channels)?;
                let tags_json = serde_json::to_string(&tags)?;
                let updated_at = Utc::now().to_rfc3339();

                // Conditional upsert: only write if `media_files` still holds the exact
                // (content_hash, content_size) verified for this run, preventing a stale run
                // from overwriting a newer scan's analysis row.
                let sql = "\
                    INSERT INTO media_analysis_semantic_tone (
                        file_id, analysis_version, source_hash, source_size, source_uuid,
                        model_sha256, bpm, bpm_confidence, feel_hz, key_id,
                        tones_json, channels_json, tags_json,
                        embedding_dim, embedding_blob, updated_at
                    )
                    SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16
                    WHERE EXISTS (
                        SELECT 1 FROM media_files AS mf
                        WHERE mf.id = ?1
                          AND mf.content_hash = ?3
                          AND mf.content_size = ?4
                    )
                    ON CONFLICT(file_id, analysis_version) DO UPDATE SET
                        source_hash = excluded.source_hash,
                        source_size = excluded.source_size,
                        source_uuid = excluded.source_uuid,
                        model_sha256 = excluded.model_sha256,
                        bpm = excluded.bpm,
                        bpm_confidence = excluded.bpm_confidence,
                        feel_hz = excluded.feel_hz,
                        key_id = excluded.key_id,
                        tones_json = excluded.tones_json,
                        channels_json = excluded.channels_json,
                        tags_json = excluded.tags_json,
                        embedding_dim = excluded.embedding_dim,
                        embedding_blob = excluded.embedding_blob,
                        updated_at = excluded.updated_at";

                let exec_res = main_db
                    .execute_raw(Statement::from_sql_and_values(
                        main_db.get_database_backend(),
                        sql,
                        [
                            file.id.into(),
                            CURRENT_ANALYSIS_VERSION.into(),
                            content_hash.clone().into(),
                            content_size.into(),
                            file.source_uuid.clone().into(),
                            model.sha256.clone().into(),
                            bpm.into(),
                            bpm_conf.into(),
                            feel_hz.into(),
                            key_id.into(),
                            tones_json.into(),
                            channels_json.into(),
                            tags_json.into(),
                            (embedding.len() as i32).into(),
                            emb_blob.into(),
                            updated_at.into(),
                        ],
                    ))
                    .await?;
                if exec_res.rows_affected() > 0 {
                    analyzed += 1;
                } else {
                    skipped += 1;
                }
            }
            Err(_) => {
                failed += 1;
            }
        }
    }

    Ok(SemanticToneAnalyzeSummary {
        analyzed,
        skipped,
        failed,
        model_sha256: model.sha256,
        input_dim: model.input_dim,
    })
}

/// Load all current Semantic Tone records honoring the Migration 38 `INNER JOIN media_files` gate.
pub async fn load_current_semantic_tone_records(
    main_db: &MainDbConnection,
) -> Result<Vec<LoadedSemanticToneRecord>> {
    let pool = main_db.get_sqlite_connection_pool();
    let sql = "\
        SELECT
            ms.file_id, ms.model_sha256, ms.bpm, ms.bpm_confidence, ms.feel_hz, ms.key_id,
            ms.tones_json, ms.channels_json, ms.tags_json,
            ms.embedding_dim, ms.embedding_blob
        FROM media_analysis_semantic_tone AS ms
        INNER JOIN media_files AS mf ON mf.id = ms.file_id
        WHERE ms.analysis_version = ?1
          AND ms.source_hash IS NOT NULL
          AND ms.source_size IS NOT NULL
          AND ms.source_hash = mf.content_hash
          AND ms.source_size = mf.content_size
        ORDER BY ms.file_id ASC";

    let rows = sea_orm::sqlx::query(sql)
        .bind(CURRENT_ANALYSIS_VERSION)
        .fetch_all(pool)
        .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let file_id: i32 = row.try_get(0)?;
        let model_sha256: String = row.try_get(1)?;
        let bpm: f64 = row.try_get(2)?;
        let bpm_confidence: f64 = row.try_get(3)?;
        let feel_hz: f64 = row.try_get(4)?;
        let key_id: i32 = row.try_get(5)?;
        let tones_json: String = row.try_get(6)?;
        let channels_json: String = row.try_get(7)?;
        let tags_json: String = row.try_get(8)?;
        let emb_dim: i32 = row.try_get(9)?;
        let emb_blob: Vec<u8> = row.try_get(10)?;

        let Ok(embedding) = unpack_f32_blob(&emb_blob, Some(emb_dim.max(0) as usize)) else {
            continue;
        };
        let tones: HashMap<String, f64> = serde_json::from_str(&tones_json).unwrap_or_default();
        let channels: HashMap<String, f64> =
            serde_json::from_str(&channels_json).unwrap_or_default();
        let tags: HashMap<String, f64> = serde_json::from_str(&tags_json).unwrap_or_default();

        out.push(LoadedSemanticToneRecord {
            file_id,
            model_sha256,
            bpm,
            bpm_confidence,
            feel_hz,
            key_id,
            tones,
            channels,
            tags,
            embedding,
        });
    }
    Ok(out)
}

/// Evaluate a Semantic Tone Tone+Operator DSL expression over all verified tracks, ranked descending.
pub async fn query_semantic_tone_dsl(
    main_db: &MainDbConnection,
    dsl_expr: &str,
    min_score: f64,
    limit: usize,
) -> Result<Vec<(i32, f64)>> {
    let ast = parse_dsl(dsl_expr).map_err(|e| anyhow::anyhow!("{e}"))?;
    let records = load_current_semantic_tone_records(main_db).await?;
    let mut scored: Vec<(i32, f64)> = Vec::new();
    for rec in records {
        let ctx = rec.to_track_context();
        let score = evaluate_dsl(&ast, &ctx).map_err(|e| anyhow::anyhow!("{e}"))?;
        if score >= min_score {
            scored.push((rec.file_id, score));
        }
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    scored.truncate(limit);
    Ok(scored)
}

/// Run calibrated L2-normalized embedding k-NN for `seed_file_id` (ascending `file_id` ties),
/// restricting candidates strictly to the seed's `model_sha256` and embedding dimension.
pub async fn recommend_semantic_tone_knn(
    main_db: &MainDbConnection,
    seed_file_id: i32,
    k: usize,
    exclude_self: bool,
) -> Result<Vec<(u32, f32)>> {
    let records = load_current_semantic_tone_records(main_db).await?;
    let seed_rec = records
        .iter()
        .find(|r| r.file_id == seed_file_id)
        .context("Seed file_id has no current Semantic Tone analysis")?;
    let seed_model = seed_rec.model_sha256.clone();
    let seed_dim = seed_rec.embedding.len();

    let items: Vec<(u32, Vec<f32>)> = records
        .into_iter()
        .filter(|r| r.model_sha256 == seed_model && r.embedding.len() == seed_dim)
        .filter_map(|r| u32::try_from(r.file_id).ok().map(|id| (id, r.embedding)))
        .collect();
    let knn = CalibratedKnn::new_with_dim(seed_dim, items);
    let seed = u32::try_from(seed_file_id).context("Invalid seed_file_id")?;
    knn.nearest_by_id(seed, k, exclude_self)
        .context("Seed file_id has no current Semantic Tone analysis")
}

/// Count occurrences of each qualified semantic tag (`mood:*`, `genre:*`, `instrument:*`)
/// in `media_analysis_semantic_tone` for the currently verified library tracks.
pub async fn list_semantic_tag_frequencies(
    main_db: &MainDbConnection,
) -> Result<Vec<(String, String, u32)>> {
    let pool = main_db.get_sqlite_connection_pool();
    let sql = "\
        SELECT ms.tags_json
        FROM media_analysis_semantic_tone AS ms
        INNER JOIN media_files AS mf ON mf.id = ms.file_id
        WHERE ms.analysis_version = ?1
          AND ms.source_hash IS NOT NULL
          AND ms.source_size IS NOT NULL
          AND ms.source_hash = mf.content_hash
          AND ms.source_size = mf.content_size";

    let rows = sea_orm::sqlx::query(sql)
        .bind(CURRENT_ANALYSIS_VERSION)
        .fetch_all(pool)
        .await?;

    let mut counts: HashMap<(String, String), u32> = HashMap::new();
    for row in rows {
        let tags_json: String = row.try_get(0)?;
        let Ok(tags) = serde_json::from_str::<HashMap<String, f64>>(&tags_json) else {
            continue;
        };
        for key in tags.keys() {
            if let Some((kind, term)) = key.split_once(':')
                && matches!(kind, "mood" | "genre" | "instrument")
                && !term.is_empty()
            {
                *counts
                    .entry((kind.to_owned(), term.to_owned()))
                    .or_insert(0) += 1;
            }
        }
    }

    let mut out: Vec<(String, String, u32)> = counts
        .into_iter()
        .map(|((kind, term), count)| (kind, term, count))
        .collect();
    out.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    Ok(out)
}
