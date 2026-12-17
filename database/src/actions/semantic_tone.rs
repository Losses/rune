//! Semantic Tone native-Rust analysis, Migration 38 provenance persistence, DSL querying,
//! and calibrated `64-D` L2-normalized k-NN recommendations.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};

use analysis::analysis::{
    NormalizedAnalysisResult, StreamingAnalyzer, analyze_audio, normalize_analysis_result,
};
use anyhow::{Context, Result, ensure};
use chart_analyzer::{back, decode, front};
use chrono::Utc;
use fsio::FsIo;
use rayon::prelude::*;
use sea_orm::sea_query::{Alias, Condition, Expr, Func, OnConflict, Query};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, ExprTrait, FromQueryResult,
    JoinType, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait, RelationTrait,
    TransactionSession, TransactionTrait,
};
use semantic_tone::{
    BorrowedTrackContext, CURRENT_ANALYSIS_VERSION, CalibratedKnn, ChartFeatureInputs,
    ChartFeatureInputsV2Streaming, SEMANTIC_TONE_CHANNELS, SEMANTIC_TONE_FEATURE_DIM,
    SemanticToneStudentModel, SemanticToneVocab, StreamingV2Accumulator, StudentPrediction,
    TrackContext, assemble_semantic_tone_187, assemble_semantic_tone_285_streaming, default_model,
    default_vocab, estimate_key_from_chroma, evaluate_dsl, is_finite_187, is_finite_285,
    pack_f32_blob, parse_dsl, unpack_f32_blob,
};
use tokio_util::sync::CancellationToken;

use crate::actions::analysis::{AggregatedAnalysisResult, current_analysis_condition};
use crate::actions::file::run_with_verified_content;
use crate::actions::history::cosmos::project_tone;
use crate::actions::utils::ParallelMediaFilesResult as BatchResult;
use crate::connection::MainDbConnection;
use crate::entities::{media_analysis, media_analysis_semantic_tone, media_files};
use crate::parallel_media_files_processing;
use crate::sync::model::BlobRef;

const TONE_NAMES: [&str; 6] = [
    "valence",
    "arousal",
    "energy",
    "danceability",
    "acousticness",
    "instrumentalness",
];

const TAG_PERSIST_THRESHOLD: f64 = 0.05;

/// Provenance prefix marking a `61-D` preview row so it can never be confused with
/// a full `285-D` (or `187-D`) analysis row, never blocks full analysis, and never
/// overwrites a full row (even when a full track legitimately has `bpm == 0.0`).
pub const PREVIEW_SOURCE_UUID_PREFIX: &str = "preview61:";

/// Return `true` if `source_uuid` marks a persisted `61-D` preview row rather than full analysis.
pub fn is_preview_source_uuid(source_uuid: &str) -> bool {
    source_uuid.starts_with(PREVIEW_SOURCE_UUID_PREFIX)
}

fn non_preview_source_uuid(source_uuid: &str) -> &str {
    source_uuid
        .strip_prefix(PREVIEW_SOURCE_UUID_PREFIX)
        .unwrap_or(source_uuid)
}

fn preview_source_uuid(source_uuid: &str) -> String {
    format!(
        "{PREVIEW_SOURCE_UUID_PREFIX}{}",
        non_preview_source_uuid(source_uuid)
    )
}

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
    /// Borrow this persisted record as a zero-clone `BorrowedTrackContext` for DSL evaluation.
    pub fn as_track_context(&self) -> BorrowedTrackContext<'_> {
        BorrowedTrackContext {
            tones: &self.tones,
            bpm: self.bpm,
            bpm_confidence: self.bpm_confidence,
            feel_hz: self.feel_hz,
            tags: &self.tags,
            channel_scores: &self.channels,
            embedding: Some(&self.embedding),
            prototypes: None,
        }
    }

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

/// Combined output of a single-pass audio decode: both the normalized 61-D Rune acoustic
/// analysis and (when a Semantic Tone model is available) a full Semantic Tone prediction
/// with real tempo (`bpm`, `bpm_confidence`, `feel_hz`).
#[derive(Debug, Clone)]
pub struct SinglePassAnalysisOutput {
    pub normalized: NormalizedAnalysisResult,
    pub semantic_tone: Option<(String, SemanticToneFilePrediction)>,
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

/// Full single-pass V4 `285-D` feature extraction output (exact GUI pipeline prior to student inference).
#[derive(Debug, Clone)]
pub struct ExtractedSemanticToneV4Features {
    pub normalized: NormalizedAnalysisResult,
    pub features_285: [f32; 285],
    pub bpm: f64,
    pub bpm_confidence: f64,
    pub feel_hz: f64,
    pub key_id: i32,
    pub duration_sec: f64,
}

fn slice_pcm_chunk<'a>(
    chunk: &'a [f32],
    pos: &mut u64,
    sr: f64,
    start_sec: f64,
    end_sec: Option<f64>,
) -> (&'a [f32], bool) {
    let start_idx = (start_sec * sr).round() as u64;
    let end_idx = end_sec.map(|e| (e * sr).round() as u64);
    let chunk_start = *pos;
    let chunk_end = chunk_start.saturating_add(chunk.len() as u64);
    *pos = chunk_end;

    let done = end_idx.is_some_and(|e| chunk_end >= e);
    let lo = std::cmp::max(chunk_start, start_idx);
    let hi = std::cmp::min(chunk_end, end_idx.unwrap_or(u64::MAX));
    if lo < hi {
        let rel_lo = (lo - chunk_start) as usize;
        let rel_hi = (hi - chunk_start) as usize;
        (&chunk[rel_lo..rel_hi], done)
    } else {
        (&[], done)
    }
}

/// Decode an audio file once and extract the exact GUI V4 `285-D` feature vector, normalized
/// 61-D Rune acoustic analysis, tempo (`bpm`, `bpm_confidence`, `feel_hz`), estimated `key_id`,
/// and analyzed `duration_sec`.
///
/// When both `clip_start_sec` and `clip_duration_sec` are `None`, this runs the exact full-track
/// single-pass decode and DSP pipeline used by [`analyze_audio_and_semantic_tone_single_pass`].
pub fn extract_semantic_tone_v4_features_single_pass(
    fsio: &FsIo,
    audio_path: &Path,
    window_size: usize,
    overlap_size: usize,
    clip_start_sec: Option<f64>,
    clip_duration_sec: Option<f64>,
    cancel_token: Option<CancellationToken>,
) -> Result<Option<ExtractedSemanticToneV4Features>> {
    if let Some(start) = clip_start_sec {
        ensure!(
            start.is_finite() && start >= 0.0,
            "clip_start_sec must be finite and >= 0.0, got {start}"
        );
    }
    if let Some(dur) = clip_duration_sec {
        ensure!(
            dur.is_finite() && dur > 0.0,
            "clip_duration_sec must be finite and > 0.0, got {dur}"
        );
    }
    if cancel_token
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        return Ok(None);
    }

    let slicing = clip_start_sec.is_some() || clip_duration_sec.is_some();
    let start_sec = clip_start_sec.unwrap_or(0.0);
    let end_sec = clip_duration_sec.map(|d| start_sec + d);

    let cancel_flag = AtomicBool::new(false);
    let mut streaming_analyzer =
        StreamingAnalyzer::new(window_size, overlap_size, cancel_token.clone())?;
    let mut front_builder = front::FrontBuilder::new();
    let mut streaming_v2 = StreamingV2Accumulator::new();
    let mut raw_pos: u64 = 0;
    let mut resampled_pos: u64 = 0;
    let raw_done = AtomicBool::new(false);
    let resampled_done = AtomicBool::new(false);
    let early_stop = AtomicBool::new(false);

    let decode_res = decode::decode_with_raw_and_resampled(
        fsio,
        audio_path,
        &cancel_flag,
        &mut |sr, raw_mono| {
            if cancel_token
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                cancel_flag.store(true, Ordering::Relaxed);
                return;
            }
            if !slicing {
                streaming_analyzer.push_mono_samples(sr, raw_mono);
            } else {
                let (slice, done) =
                    slice_pcm_chunk(raw_mono, &mut raw_pos, sr as f64, start_sec, end_sec);
                if !slice.is_empty() {
                    streaming_analyzer.push_mono_samples(sr, slice);
                }
                if done {
                    raw_done.store(true, Ordering::Relaxed);
                    if resampled_done.load(Ordering::Relaxed) {
                        early_stop.store(true, Ordering::Relaxed);
                        cancel_flag.store(true, Ordering::Relaxed);
                    }
                }
            }
        },
        &mut |samples_22k| {
            if cancel_flag.load(Ordering::Relaxed) {
                return;
            }
            let slice = if !slicing {
                samples_22k
            } else {
                let (s, done) = slice_pcm_chunk(
                    samples_22k,
                    &mut resampled_pos,
                    front::SR as f64,
                    start_sec,
                    end_sec,
                );
                if done {
                    resampled_done.store(true, Ordering::Relaxed);
                    if raw_done.load(Ordering::Relaxed) {
                        early_stop.store(true, Ordering::Relaxed);
                        cancel_flag.store(true, Ordering::Relaxed);
                    }
                }
                s
            };
            if !slice.is_empty() {
                streaming_v2.push_pcm_22k(slice);
                front_builder.push_with_coarse(slice, &mut |row| {
                    streaming_v2.push_coarse_frame(row);
                });
            }
        },
    );
    if let Err(err) = decode_res {
        let user_cancelled = cancel_token
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled);
        if user_cancelled {
            return Ok(None);
        }
        if err.downcast_ref::<decode::Cancelled>().is_some() {
            if !early_stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
        } else {
            return Err(err);
        }
    }

    let Some(raw_res) = streaming_analyzer.finish()? else {
        return Ok(None);
    };
    let norm_res = normalize_analysis_result(&raw_res);
    let rune_61 = to_rune_61(&norm_res);

    let f = front_builder.finish_with_coarse(&mut |row| streaming_v2.push_coarse_frame(row));
    let (tempo, odf) = back::tempo_and_onset(&f);

    let v1_inputs = ChartFeatureInputs {
        bpm: tempo.bpm,
        bpm_confidence: tempo.confidence,
        feel_hz: tempo.feel,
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

    let perc_band_sums = [
        f.share_low.iter().sum::<f64>(),
        f.share_mid.iter().sum::<f64>(),
        f.share_high.iter().sum::<f64>(),
    ];
    // True HPSS harmonic sub-band energy sums (low <160 Hz, mid 160..4000 Hz, high >=5000 Hz).
    let harm_band_sums = [
        f.harm_low.iter().sum::<f64>(),
        f.harm_mid.iter().sum::<f64>(),
        f.harm_high.iter().sum::<f64>(),
    ];
    let v2_inputs = ChartFeatureInputsV2Streaming {
        v1: v1_inputs,
        streaming: &streaming_v2,
        perc_band_sums,
        harm_band_sums,
    };
    let v2_out = assemble_semantic_tone_285_streaming(&rune_61, &v2_inputs);
    ensure!(is_finite_285(&v2_out.vector), "Non-finite 285-D vector");
    let key_id = (v2_out.estimated_key_index as i32)
        + if v2_out.estimated_mode == "minor" {
            12
        } else {
            0
        };
    let duration_sec = streaming_v2.sample_count() as f64 / front::SR as f64;

    Ok(Some(ExtractedSemanticToneV4Features {
        normalized: norm_res,
        features_285: v2_out.vector,
        bpm: tempo.bpm,
        bpm_confidence: tempo.confidence,
        feel_hz: tempo.feel,
        key_id,
        duration_sec,
    }))
}

/// Decode an audio file once and compute both `NormalizedAnalysisResult` (61-D Rune acoustic
/// analysis) and, when `model` is provided, the full Semantic Tone `285-D` (or `187-D`)
/// prediction using a single decode pass, reused 4096-pt coarse STFT, and lightweight
/// tempo-only `chart-analyzer` backend.
pub fn analyze_audio_and_semantic_tone_single_pass(
    fsio: &FsIo,
    audio_path: &Path,
    window_size: usize,
    overlap_size: usize,
    model: Option<&SemanticToneStudentModel>,
    vocab: &SemanticToneVocab,
    cancel_token: Option<CancellationToken>,
) -> Result<Option<SinglePassAnalysisOutput>> {
    let Some(model) = model else {
        let path_str = audio_path
            .to_str()
            .context("Audio path is not valid UTF-8")?;
        let Some(raw_res) = analyze_audio(fsio, path_str, window_size, overlap_size, cancel_token)?
        else {
            return Ok(None);
        };
        return Ok(Some(SinglePassAnalysisOutput {
            normalized: normalize_analysis_result(&raw_res),
            semantic_tone: None,
        }));
    };

    if model.input_dim != SEMANTIC_TONE_FEATURE_DIM {
        let Some(extracted) = extract_semantic_tone_v4_features_single_pass(
            fsio,
            audio_path,
            window_size,
            overlap_size,
            None,
            None,
            cancel_token,
        )?
        else {
            return Ok(None);
        };
        let pred = model
            .predict(&extracted.features_285)
            .map_err(|e| anyhow::anyhow!("semantic-tone predict failed: {e}"))?;
        let prediction = prediction_from_student(
            pred,
            vocab,
            extracted.bpm,
            extracted.bpm_confidence,
            extracted.feel_hz,
            extracted.key_id,
        );
        return Ok(Some(SinglePassAnalysisOutput {
            normalized: extracted.normalized,
            semantic_tone: Some((model.sha256.clone(), prediction)),
        }));
    }

    if cancel_token
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        return Ok(None);
    }

    // 187-D short-circuit: skip 285-D-only coarse STFT, modulation, contrast & Tonnetz work.
    let cancel_flag = AtomicBool::new(false);
    let mut streaming_analyzer =
        StreamingAnalyzer::new(window_size, overlap_size, cancel_token.clone())?;
    let mut front_builder = front::FrontBuilder::new();

    let decode_res = decode::decode_with_raw_and_resampled(
        fsio,
        audio_path,
        &cancel_flag,
        &mut |sr, raw_mono| {
            if cancel_token
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                cancel_flag.store(true, Ordering::Relaxed);
                return;
            }
            streaming_analyzer.push_mono_samples(sr, raw_mono);
        },
        &mut |samples_22k| {
            if cancel_flag.load(Ordering::Relaxed) {
                return;
            }
            front_builder.push(samples_22k);
        },
    );
    if let Err(err) = decode_res {
        if err.downcast_ref::<decode::Cancelled>().is_some()
            || cancel_token
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Ok(None);
        }
        return Err(err);
    }

    let Some(raw_res) = streaming_analyzer.finish()? else {
        return Ok(None);
    };
    let norm_res = normalize_analysis_result(&raw_res);
    let rune_61 = to_rune_61(&norm_res);

    let f = front_builder.finish();
    let (tempo, odf) = back::tempo_and_onset(&f);

    let v1_inputs = ChartFeatureInputs {
        bpm: tempo.bpm,
        bpm_confidence: tempo.confidence,
        feel_hz: tempo.feel,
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

    let vec_187 = assemble_semantic_tone_187(&rune_61, &v1_inputs);
    ensure!(is_finite_187(&vec_187), "Non-finite 187-D vector");
    let pred = model
        .predict(&vec_187)
        .map_err(|e| anyhow::anyhow!("semantic-tone 187-D predict failed: {e}"))?;
    let mut chroma = [0.0f32; 12];
    chroma.copy_from_slice(&rune_61[10..22]);
    let (key_idx, mode) = estimate_key_from_chroma(&chroma);
    let key_id = (key_idx as i32) + if mode == "minor" { 12 } else { 0 };

    let prediction =
        prediction_from_student(pred, vocab, tempo.bpm, tempo.confidence, tempo.feel, key_id);

    Ok(Some(SinglePassAnalysisOutput {
        normalized: norm_res,
        semantic_tone: Some((model.sha256.clone(), prediction)),
    }))
}

/// Analyze a single audio file using the embedded default model (if available) in one decode pass.
pub fn analyze_audio_and_default_semantic_tone_single_pass(
    fsio: &FsIo,
    audio_path: &Path,
    window_size: usize,
    overlap_size: usize,
    cancel_token: Option<CancellationToken>,
) -> Result<Option<SinglePassAnalysisOutput>> {
    analyze_audio_and_semantic_tone_single_pass(
        fsio,
        audio_path,
        window_size,
        overlap_size,
        resolve_default_model(),
        default_vocab(),
        cancel_token,
    )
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
    let out = analyze_audio_and_semantic_tone_single_pass(
        fsio,
        audio_path,
        1024,
        512,
        Some(model),
        vocab,
        None,
    )?
    .context("Single-pass Semantic Tone analysis returned None")?;
    let (_, prediction) = out
        .semantic_tone
        .context("Single-pass Semantic Tone analysis produced no prediction")?;
    Ok(prediction)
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
    if let Some(vocals_idx) = vocab.instrument_index("vocals")
        && let Some(&v_logit) = pred.instrument_logits.get(vocals_idx)
    {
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

/// Match Semantic Tone analysis rows that describe the file's current content.
///
/// Mirrors `current_analysis_condition` in `actions::analysis`: a row is current
/// only when its version matches `CURRENT_ANALYSIS_VERSION` and its recorded
/// provenance `(source_hash, source_size)` still equals `media_files.(content_hash, content_size)`.
pub(crate) fn current_semantic_tone_condition() -> Condition {
    Condition::all()
        .add(media_analysis_semantic_tone::Column::AnalysisVersion.eq(CURRENT_ANALYSIS_VERSION))
        .add(
            Expr::col((
                media_analysis_semantic_tone::Entity,
                media_analysis_semantic_tone::Column::SourceHash,
            ))
            .equals((media_files::Entity, media_files::Column::ContentHash)),
        )
        .add(
            Expr::col((
                media_analysis_semantic_tone::Entity,
                media_analysis_semantic_tone::Column::SourceSize,
            ))
            .equals((media_files::Entity, media_files::Column::ContentSize)),
        )
}

/// Match full (non-preview) current Semantic Tone rows.
pub(crate) fn current_full_semantic_tone_condition() -> Condition {
    current_semantic_tone_condition().add(
        media_analysis_semantic_tone::Column::SourceUuid
            .not_like(format!("{PREVIEW_SOURCE_UUID_PREFIX}%")),
    )
}

#[allow(clippy::too_many_arguments)]
async fn upsert_semantic_tone_row_inner(
    db: &impl ConnectionTrait,
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    prediction: &SemanticToneFilePrediction,
    skip_if_full_exists: bool,
) -> Result<bool> {
    use media_analysis_semantic_tone::Column as C;

    let emb_blob =
        pack_f32_blob(&prediction.embedding).map_err(|e| anyhow::anyhow!("blob pack: {e}"))?;
    let tones_json = serde_json::to_string(&prediction.tones)?;
    let channels_json = serde_json::to_string(&prediction.channels)?;
    let tags_json = serde_json::to_string(&prediction.tags)?;
    let updated_at = Utc::now().to_rfc3339();

    // Conditional upsert: only write if `media_files` still holds the exact
    // (content_hash, content_size) verified for this run, preventing a stale run
    // from overwriting a newer scan's analysis row.
    let file_matches = Query::select()
        .expr(Expr::val(1))
        .from(media_files::Entity)
        .and_where(media_files::Column::Id.eq(file_id))
        .and_where(media_files::Column::ContentHash.eq(content_hash))
        .and_where(media_files::Column::ContentSize.eq(content_size))
        .to_owned();

    let mut source_row = Query::select();
    source_row
        .exprs([
            Expr::val(file_id),
            Expr::val(CURRENT_ANALYSIS_VERSION),
            Expr::val(content_hash.to_owned()),
            Expr::val(content_size),
            Expr::val(source_uuid.to_owned()),
            Expr::val(model_sha256.to_owned()),
            Expr::val(prediction.bpm),
            Expr::val(prediction.bpm_confidence),
            Expr::val(prediction.feel_hz),
            Expr::val(prediction.key_id),
            Expr::val(tones_json),
            Expr::val(channels_json),
            Expr::val(tags_json),
            Expr::val(prediction.embedding.len() as i32),
            Expr::val(emb_blob),
            Expr::val(updated_at),
        ])
        .and_where(Expr::exists(file_matches));

    if skip_if_full_exists {
        let full_exists = Query::select()
            .expr(Expr::val(1))
            .from(media_analysis_semantic_tone::Entity)
            .and_where(C::FileId.eq(file_id))
            .and_where(C::AnalysisVersion.eq(CURRENT_ANALYSIS_VERSION))
            .and_where(C::SourceUuid.not_like(format!("{PREVIEW_SOURCE_UUID_PREFIX}%")))
            .to_owned();
        source_row.and_where(Expr::exists(full_exists).not());
    }

    let mut insert = Query::insert();
    insert
        .into_table(media_analysis_semantic_tone::Entity)
        .columns([
            C::FileId,
            C::AnalysisVersion,
            C::SourceHash,
            C::SourceSize,
            C::SourceUuid,
            C::ModelSha256,
            C::Bpm,
            C::BpmConfidence,
            C::FeelHz,
            C::KeyId,
            C::TonesJson,
            C::ChannelsJson,
            C::TagsJson,
            C::EmbeddingDim,
            C::EmbeddingBlob,
            C::UpdatedAt,
        ])
        .select_from(source_row)
        .map_err(|err| anyhow::anyhow!("Failed to build semantic tone upsert: {err}"))?
        .on_conflict(
            OnConflict::columns([C::FileId, C::AnalysisVersion])
                .update_columns([
                    C::SourceHash,
                    C::SourceSize,
                    C::SourceUuid,
                    C::ModelSha256,
                    C::Bpm,
                    C::BpmConfidence,
                    C::FeelHz,
                    C::KeyId,
                    C::TonesJson,
                    C::ChannelsJson,
                    C::TagsJson,
                    C::EmbeddingDim,
                    C::EmbeddingBlob,
                    C::UpdatedAt,
                ])
                .to_owned(),
        );

    let exec_res = db.execute(&insert).await?;
    let written = exec_res.rows_affected() > 0;
    if written {
        // A rescan can reassign the file's UUID without changing its bytes.
        // Keep the analysis provenance (including the preview prefix) above,
        // but bind the map to the catalog identity in this write transaction.
        let track_uuid: String = media_files::Entity::find_by_id(file_id)
            .select_only()
            .column(media_files::Column::SourceUuid)
            .into_tuple()
            .one(db)
            .await?
            .context("Missing media file after accepting a tone prediction")?;
        project_tone(
            db,
            file_id,
            &track_uuid,
            &prediction.tones,
            &prediction.channels,
            &prediction.tags,
        )
        .await?;
    }
    Ok(written)
}

async fn upsert_semantic_tone_prediction_on(
    db: &impl ConnectionTrait,
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    prediction: &SemanticToneFilePrediction,
) -> Result<bool> {
    let clean_uuid = non_preview_source_uuid(source_uuid);
    let wrote = upsert_semantic_tone_row_inner(
        db,
        file_id,
        content_hash,
        content_size,
        clean_uuid,
        model_sha256,
        prediction,
        false,
    )
    .await?;
    if wrote {
        media_analysis_semantic_tone::Entity::delete_many()
            .filter(media_analysis_semantic_tone::Column::FileId.eq(file_id))
            .filter(
                media_analysis_semantic_tone::Column::AnalysisVersion.lt(CURRENT_ANALYSIS_VERSION),
            )
            .exec(db)
            .await?;
    }
    Ok(wrote)
}

/// Conditionally upsert a full Semantic Tone prediction honoring Migration 38 content-identity
/// gating and atomically cleaning up stale `analysis_version < CURRENT_ANALYSIS_VERSION` rows
/// for the same `file_id` inside the same transaction.
pub async fn upsert_semantic_tone_prediction(
    db: &(impl ConnectionTrait + TransactionTrait),
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    prediction: &SemanticToneFilePrediction,
) -> Result<bool> {
    let txn = db.begin().await?;
    let wrote = upsert_semantic_tone_prediction_on(
        &txn,
        file_id,
        content_hash,
        content_size,
        source_uuid,
        model_sha256,
        prediction,
    )
    .await?;
    txn.commit().await?;
    Ok(wrote)
}

/// Conditionally upsert a `61-D` preview prediction marked with [`PREVIEW_SOURCE_UUID_PREFIX`].
/// Never overwrites an existing full `285-D` row and never blocks subsequent full analysis.
async fn upsert_semantic_tone_preview_on(
    db: &impl ConnectionTrait,
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    prediction: &SemanticToneFilePrediction,
) -> Result<bool> {
    let marked_uuid = preview_source_uuid(source_uuid);
    upsert_semantic_tone_row_inner(
        db,
        file_id,
        content_hash,
        content_size,
        &marked_uuid,
        model_sha256,
        prediction,
        true,
    )
    .await
}

/// Conditionally upsert a `61-D` preview prediction marked with [`PREVIEW_SOURCE_UUID_PREFIX`].
/// Never overwrites an existing full `285-D` row and never blocks subsequent full analysis.
async fn upsert_semantic_tone_preview(
    db: &(impl ConnectionTrait + TransactionTrait),
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    prediction: &SemanticToneFilePrediction,
) -> Result<bool> {
    let txn = db.begin().await?;
    let wrote = upsert_semantic_tone_preview_on(
        &txn,
        file_id,
        content_hash,
        content_size,
        source_uuid,
        model_sha256,
        prediction,
    )
    .await?;
    txn.commit().await?;
    Ok(wrote)
}

/// Immediately compute and persist a `61-D` Semantic Tone preview from a freshly computed
/// `NormalizedAnalysisResult` (zero additional audio decoding). Marked as preview so it never
/// blocks or overwrites full `285-D` analysis.
pub async fn persist_semantic_tone_from_normalized(
    db: &(impl ConnectionTrait + TransactionTrait),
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
    upsert_semantic_tone_preview(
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

fn backfill_pending_files_query() -> sea_orm::Select<media_files::Entity> {
    let current_semantic_file_ids = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_semantic_tone_condition())
        .select_only()
        .column(media_analysis_semantic_tone::Column::FileId)
        .into_query();

    media_files::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis::Relation::MediaFiles.def().rev(),
        )
        .filter(media_files::Column::LocalAvailable.eq(true))
        .filter(media_files::Column::ContentHash.is_not_null())
        .filter(
            Expr::expr(Func::cust(Alias::new("TRIM")).arg(Expr::col((
                media_files::Entity,
                media_files::Column::ContentHash,
            ))))
            .ne(""),
        )
        .filter(media_files::Column::ContentSize.is_not_null())
        .filter(media_files::Column::ContentSize.gte(0))
        .filter(current_analysis_condition())
        .filter(media_files::Column::Id.not_in_subquery(current_semantic_file_ids))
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
    let batch_limit = batch_size.max(1) as u64;
    let total = backfill_pending_files_query().count(main_db).await? as usize;
    if total == 0 {
        return Ok(0);
    }

    let vocab = default_vocab();
    let mut last_file_id = 0_i32;
    let mut processed = 0_usize;

    loop {
        if cancel_token
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            break;
        }

        let batch_ids: Vec<i32> = backfill_pending_files_query()
            .filter(media_files::Column::Id.gt(last_file_id))
            .order_by_asc(media_files::Column::Id)
            .limit(batch_limit)
            .select_only()
            .column(media_files::Column::Id)
            .into_tuple::<i32>()
            .all(main_db)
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

        let predictions = tokio::task::spawn_blocking(move || {
            use crate::actions::utils::background_compute_pool;
            background_compute_pool().install(|| {
                work_items
                    .into_par_iter()
                    .map(
                        |(file_id, content_hash, content_size, source_uuid, rune_61)| {
                            let pred = predict_semantic_tone_from_rune_61(&rune_61, model, vocab)?;
                            Ok((file_id, content_hash, content_size, source_uuid, pred))
                        },
                    )
                    .collect::<Result<Vec<_>>>()
            })
        })
        .await
        .context("Semantic Tone backfill worker panicked")??;

        if cancel_token
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            break;
        }

        let txn = main_db.begin().await?;
        for (file_id, content_hash, content_size, source_uuid, pred) in &predictions {
            if upsert_semantic_tone_preview_on(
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

/// List local files that still need full Semantic Tone analysis with the model `model_sha256`:
/// files with no full (non-preview) current-version `media_analysis_semantic_tone` row from
/// that model whose `source_hash`/`source_size` match the file's current
/// `content_hash`/`content_size`. Files with only a `61-D` preview row, files whose content
/// changed since their row was written, or files whose row came from another model are included.
/// Never inspects `bpm == 0.0` (beatless/short tracks with full `285-D` rows are complete).
pub async fn list_files_pending_semantic_tone(
    main_db: &MainDbConnection,
    model_sha256: &str,
) -> Result<Vec<media_files::Model>> {
    let current_for_model = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_full_semantic_tone_condition())
        .filter(media_analysis_semantic_tone::Column::ModelSha256.eq(model_sha256))
        .select_only()
        .column(media_analysis_semantic_tone::Column::FileId)
        .into_query();

    let files = media_files::Entity::find()
        .filter(media_files::Column::LocalAvailable.eq(true))
        .filter(media_files::Column::Id.not_in_subquery(current_for_model))
        .order_by_asc(media_files::Column::Id)
        .all(main_db)
        .await?;
    Ok(files)
}

fn resolve_file_path(lib_path: &Path, directory: &str, file_name: &str) -> PathBuf {
    let directory = directory.trim_start_matches(['/', '\\']);
    lib_path.join(directory).join(file_name)
}

/// Analyze pending local library tracks into full `285-D` Semantic Tone rows using the
/// embedded default model in a single-pass pipeline (GUI upgrade/pending path).
///
/// Tracks that already have a full (non-preview) V4 row for the default model and current
/// `(content_hash, content_size)` are skipped (including legitimate `bpm == 0.0` tracks).
/// Tracks with stale `< V4` rows or `61-D` preview rows are upgraded in place and stale
/// `< V4` rows are deleted atomically in the same transaction.
pub async fn analyze_pending_library_semantic_tone<F>(
    fsio: Arc<FsIo>,
    main_db: &DatabaseConnection,
    lib_path: &Path,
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
    let progress_callback = Arc::new(progress_callback);
    let current_for_model = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_full_semantic_tone_condition())
        .filter(media_analysis_semantic_tone::Column::ModelSha256.eq(model.sha256.as_str()))
        .select_only()
        .column(media_analysis_semantic_tone::Column::FileId)
        .into_query();

    let current_analysis = media_analysis::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis::Relation::MediaFiles.def(),
        )
        .filter(current_analysis_condition())
        .select_only()
        .column(media_analysis::Column::FileId)
        .into_query();

    let cursor_query = media_files::Entity::find()
        .filter(media_files::Column::LocalAvailable.eq(true))
        .filter(media_files::Column::ContentHash.is_not_null())
        .filter(media_files::Column::ContentSize.is_not_null())
        .filter(media_files::Column::ContentSize.gte(0))
        .filter(media_files::Column::Id.in_subquery(current_analysis))
        .filter(media_files::Column::Id.not_in_subquery(current_for_model));

    let lib_path = Arc::new(lib_path.to_path_buf());
    let model_sha: &'static str = model.sha256.as_str();
    parallel_media_files_processing!(
        main_db,
        batch_size,
        progress_callback,
        cancel_token,
        cursor_query,
        lib_path,
        fsio,
        move |fsio: &FsIo,
              file: &media_files::Model,
              lib_path: &Path,
              cancel_token: Option<CancellationToken>|
              -> Result<Option<SemanticToneFilePrediction>> {
            let (Some(digest), Some(size)) = (&file.content_hash, file.content_size) else {
                return Ok(None);
            };
            if digest.trim().is_empty() || size < 0 || file.file_name.trim().is_empty() {
                return Ok(None);
            }
            let expected = BlobRef {
                digest: digest.clone(),
                size: size as u64,
            };
            let file_path = resolve_file_path(lib_path, &file.directory, &file.file_name);
            let Some(out) = run_with_verified_content(fsio, &file_path, &expected, || {
                analyze_audio_and_semantic_tone_single_pass(
                    fsio,
                    &file_path,
                    1024,
                    512,
                    Some(model),
                    default_vocab(),
                    cancel_token,
                )
            })?
            else {
                return Ok(None);
            };
            Ok(out.and_then(|o| o.semantic_tone.map(|(_, pred)| pred)))
        },
        |db,
         file: media_files::Model,
         prediction_result: Result<Option<SemanticToneFilePrediction>>| async move {
            match prediction_result {
                Ok(Some(prediction)) => {
                    let (Some(content_hash), Some(content_size)) =
                        (&file.content_hash, file.content_size)
                    else {
                        return BatchResult::Processed;
                    };
                    match upsert_semantic_tone_prediction(
                        db,
                        file.id,
                        content_hash,
                        content_size,
                        &file.source_uuid,
                        model_sha,
                        &prediction,
                    )
                    .await
                    {
                        Ok(_) => BatchResult::Processed,
                        Err(error) => BatchResult::TaskFailed(error),
                    }
                }
                Ok(None) => BatchResult::Processed,
                Err(error) => BatchResult::FileFailed(error),
            }
        }
    )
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
    let model = Arc::new(
        SemanticToneStudentModel::load_from_file(model_path, true)
            .map_err(|e| anyhow::anyhow!("Failed to load RNST0001 model: {e}"))?,
    );
    let vocab = Arc::new(
        SemanticToneVocab::load_for_model(model_path)
            .map_err(|e| anyhow::anyhow!("Failed to load Semantic Tone vocab: {e}"))?,
    );

    let files = list_files_pending_semantic_tone(main_db, &model.sha256).await?;
    let mut analyzed = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    enum FileAnalyzeOutcome {
        Ready(SemanticToneFilePrediction),
        Skipped,
        Failed,
    }

    const TXN_BATCH_SIZE: usize = 64;
    let mut pending_writes: Vec<(i32, String, i64, String, SemanticToneFilePrediction)> =
        Vec::with_capacity(TXN_BATCH_SIZE);

    for file in files {
        let (Some(content_hash), Some(content_size)) = (file.content_hash, file.content_size)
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

        let fsio_cloned = fsio.clone();
        let model_arc = Arc::clone(&model);
        let vocab_arc = Arc::clone(&vocab);
        let outcome = tokio::task::spawn_blocking(move || {
            if !full_path.is_file() {
                return FileAnalyzeOutcome::Skipped;
            }
            let Ok(meta_before) = fs::metadata(&full_path) else {
                return FileAnalyzeOutcome::Skipped;
            };
            if meta_before.len() as i64 != content_size {
                return FileAnalyzeOutcome::Skipped;
            }

            match analyze_file_semantic_tone_with_vocab(
                &fsio_cloned,
                &full_path,
                &model_arc,
                &vocab_arc,
            ) {
                Ok(prediction) => {
                    // Verify the local file size & modified time did not change during analysis.
                    let Ok(meta_after) = fs::metadata(&full_path) else {
                        return FileAnalyzeOutcome::Skipped;
                    };
                    if meta_after.len() as i64 != content_size
                        || meta_after.modified().ok() != meta_before.modified().ok()
                    {
                        return FileAnalyzeOutcome::Skipped;
                    }
                    FileAnalyzeOutcome::Ready(prediction)
                }
                Err(_) => FileAnalyzeOutcome::Failed,
            }
        })
        .await
        .context("Semantic Tone analysis worker panicked")?;

        match outcome {
            FileAnalyzeOutcome::Ready(prediction) => {
                pending_writes.push((
                    file.id,
                    content_hash,
                    content_size,
                    file.source_uuid,
                    prediction,
                ));
                if pending_writes.len() >= TXN_BATCH_SIZE {
                    let txn = main_db.begin().await?;
                    for (file_id, hash, size, source_uuid, pred) in pending_writes.drain(..) {
                        if upsert_semantic_tone_prediction_on(
                            &txn,
                            file_id,
                            &hash,
                            size,
                            &source_uuid,
                            &model.sha256,
                            &pred,
                        )
                        .await?
                        {
                            analyzed += 1;
                        } else {
                            skipped += 1;
                        }
                    }
                    txn.commit().await?;
                }
            }
            FileAnalyzeOutcome::Skipped => skipped += 1,
            FileAnalyzeOutcome::Failed => failed += 1,
        }
    }

    if !pending_writes.is_empty() {
        let txn = main_db.begin().await?;
        for (file_id, hash, size, source_uuid, pred) in pending_writes.drain(..) {
            if upsert_semantic_tone_prediction_on(
                &txn,
                file_id,
                &hash,
                size,
                &source_uuid,
                &model.sha256,
                &pred,
            )
            .await?
            {
                analyzed += 1;
            } else {
                skipped += 1;
            }
        }
        txn.commit().await?;
    }

    Ok(SemanticToneAnalyzeSummary {
        analyzed,
        skipped,
        failed,
        model_sha256: model.sha256.clone(),
        input_dim: model.input_dim,
    })
}

const SEMANTIC_TONE_QUERY_CHUNK_SIZE: usize = 500;

/// Partial projection of `media_analysis_semantic_tone` omitting `embedding_blob`
/// when callers only evaluate tones, channels, tags, BPM, or key.
#[derive(FromQueryResult)]
struct SemanticToneMetadataRow {
    file_id: i32,
    model_sha256: String,
    bpm: f64,
    bpm_confidence: f64,
    feel_hz: f64,
    key_id: i32,
    tones_json: String,
    channels_json: String,
    tags_json: String,
}

/// Load current Semantic Tone records honoring the Migration 38 `INNER JOIN media_files` gate,
/// optionally scoped to `candidate_ids` (chunked by 500) and optionally omitting `embedding_blob`.
pub async fn load_current_semantic_tone_records_scoped(
    main_db: &MainDbConnection,
    candidate_ids: Option<&[i32]>,
    include_embedding: bool,
) -> Result<Vec<LoadedSemanticToneRecord>> {
    if let Some(ids) = candidate_ids
        && ids.is_empty()
    {
        return Ok(Vec::new());
    }

    if include_embedding {
        let mut models = Vec::new();
        match candidate_ids {
            Some(ids) => {
                for chunk in ids.chunks(SEMANTIC_TONE_QUERY_CHUNK_SIZE) {
                    let mut chunk_rows = media_analysis_semantic_tone::Entity::find()
                        .join(
                            JoinType::InnerJoin,
                            media_analysis_semantic_tone::Relation::MediaFiles.def(),
                        )
                        .filter(current_semantic_tone_condition())
                        .filter(
                            media_analysis_semantic_tone::Column::FileId
                                .is_in(chunk.iter().copied()),
                        )
                        .order_by_asc(media_analysis_semantic_tone::Column::FileId)
                        .all(main_db)
                        .await?;
                    models.append(&mut chunk_rows);
                }
                if ids.len() > SEMANTIC_TONE_QUERY_CHUNK_SIZE {
                    models.sort_unstable_by_key(|row| row.file_id);
                }
            }
            None => {
                models = media_analysis_semantic_tone::Entity::find()
                    .join(
                        JoinType::InnerJoin,
                        media_analysis_semantic_tone::Relation::MediaFiles.def(),
                    )
                    .filter(current_semantic_tone_condition())
                    .order_by_asc(media_analysis_semantic_tone::Column::FileId)
                    .all(main_db)
                    .await?;
            }
        }

        return tokio::task::spawn_blocking(move || {
            let mut out = Vec::with_capacity(models.len());
            for model in models {
                let Ok(embedding) = unpack_f32_blob(
                    &model.embedding_blob,
                    Some(usize::try_from(model.embedding_dim).unwrap_or(0)),
                ) else {
                    continue;
                };
                let tones: HashMap<String, f64> =
                    serde_json::from_str(&model.tones_json).unwrap_or_default();
                let channels: HashMap<String, f64> =
                    serde_json::from_str(&model.channels_json).unwrap_or_default();
                let tags: HashMap<String, f64> =
                    serde_json::from_str(&model.tags_json).unwrap_or_default();

                out.push(LoadedSemanticToneRecord {
                    file_id: model.file_id,
                    model_sha256: model.model_sha256,
                    bpm: model.bpm,
                    bpm_confidence: model.bpm_confidence,
                    feel_hz: model.feel_hz,
                    key_id: model.key_id,
                    tones,
                    channels,
                    tags,
                    embedding,
                });
            }
            out
        })
        .await
        .context("Semantic Tone unpack worker panicked");
    }

    let columns = [
        media_analysis_semantic_tone::Column::FileId,
        media_analysis_semantic_tone::Column::ModelSha256,
        media_analysis_semantic_tone::Column::Bpm,
        media_analysis_semantic_tone::Column::BpmConfidence,
        media_analysis_semantic_tone::Column::FeelHz,
        media_analysis_semantic_tone::Column::KeyId,
        media_analysis_semantic_tone::Column::TonesJson,
        media_analysis_semantic_tone::Column::ChannelsJson,
        media_analysis_semantic_tone::Column::TagsJson,
    ];

    let mut rows = Vec::new();
    match candidate_ids {
        Some(ids) => {
            for chunk in ids.chunks(SEMANTIC_TONE_QUERY_CHUNK_SIZE) {
                let mut chunk_rows = media_analysis_semantic_tone::Entity::find()
                    .join(
                        JoinType::InnerJoin,
                        media_analysis_semantic_tone::Relation::MediaFiles.def(),
                    )
                    .filter(current_semantic_tone_condition())
                    .filter(
                        media_analysis_semantic_tone::Column::FileId.is_in(chunk.iter().copied()),
                    )
                    .select_only()
                    .columns(columns)
                    .order_by_asc(media_analysis_semantic_tone::Column::FileId)
                    .into_model::<SemanticToneMetadataRow>()
                    .all(main_db)
                    .await?;
                rows.append(&mut chunk_rows);
            }
            if ids.len() > SEMANTIC_TONE_QUERY_CHUNK_SIZE {
                rows.sort_unstable_by_key(|row| row.file_id);
            }
        }
        None => {
            rows = media_analysis_semantic_tone::Entity::find()
                .join(
                    JoinType::InnerJoin,
                    media_analysis_semantic_tone::Relation::MediaFiles.def(),
                )
                .filter(current_semantic_tone_condition())
                .select_only()
                .columns(columns)
                .order_by_asc(media_analysis_semantic_tone::Column::FileId)
                .into_model::<SemanticToneMetadataRow>()
                .all(main_db)
                .await?;
        }
    }

    tokio::task::spawn_blocking(move || {
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let tones: HashMap<String, f64> =
                serde_json::from_str(&row.tones_json).unwrap_or_default();
            let channels: HashMap<String, f64> =
                serde_json::from_str(&row.channels_json).unwrap_or_default();
            let tags: HashMap<String, f64> =
                serde_json::from_str(&row.tags_json).unwrap_or_default();

            out.push(LoadedSemanticToneRecord {
                file_id: row.file_id,
                model_sha256: row.model_sha256,
                bpm: row.bpm,
                bpm_confidence: row.bpm_confidence,
                feel_hz: row.feel_hz,
                key_id: row.key_id,
                tones,
                channels,
                tags,
                embedding: Vec::new(),
            });
        }
        out
    })
    .await
    .context("Semantic Tone unpack worker panicked")
}

/// Load all current Semantic Tone records honoring the Migration 38 `INNER JOIN media_files` gate.
pub async fn load_current_semantic_tone_records(
    main_db: &MainDbConnection,
) -> Result<Vec<LoadedSemanticToneRecord>> {
    load_current_semantic_tone_records_scoped(main_db, None, true).await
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
    tokio::task::spawn_blocking(move || -> Result<Vec<(i32, f64)>> {
        let mut scored: Vec<(i32, f64)> = Vec::new();
        for rec in &records {
            let ctx = rec.as_track_context();
            let score = evaluate_dsl(&ast, &ctx).map_err(|e| anyhow::anyhow!("{e}"))?;
            if score >= min_score {
                scored.push((rec.file_id, score));
            }
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        scored.truncate(limit);
        Ok(scored)
    })
    .await
    .context("Semantic Tone DSL worker panicked")?
}

/// Run calibrated L2-normalized embedding k-NN for `seed_file_id` (ascending `file_id` ties),
/// restricting candidates strictly to the seed's `model_sha256` and embedding dimension.
pub async fn recommend_semantic_tone_knn(
    main_db: &MainDbConnection,
    seed_file_id: i32,
    k: usize,
    exclude_self: bool,
) -> Result<Vec<(u32, f32)>> {
    let seed_row: Option<(String, i32, Vec<u8>)> = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_semantic_tone_condition())
        .filter(media_analysis_semantic_tone::Column::FileId.eq(seed_file_id))
        .select_only()
        .columns([
            media_analysis_semantic_tone::Column::ModelSha256,
            media_analysis_semantic_tone::Column::EmbeddingDim,
            media_analysis_semantic_tone::Column::EmbeddingBlob,
        ])
        .into_tuple::<(String, i32, Vec<u8>)>()
        .one(main_db)
        .await?;

    let (seed_model, seed_dim_i32, seed_blob) =
        seed_row.context("Seed file_id has no current Semantic Tone analysis")?;
    let seed_embedding =
        unpack_f32_blob(&seed_blob, Some(usize::try_from(seed_dim_i32).unwrap_or(0)))
            .map_err(|_| anyhow::anyhow!("Seed file_id has no current Semantic Tone analysis"))?;
    let seed_dim = seed_embedding.len();

    let rows: Vec<(i32, i32, Vec<u8>)> = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_semantic_tone_condition())
        .filter(media_analysis_semantic_tone::Column::ModelSha256.eq(&seed_model))
        .filter(media_analysis_semantic_tone::Column::EmbeddingDim.eq(seed_dim_i32))
        .order_by_asc(media_analysis_semantic_tone::Column::FileId)
        .select_only()
        .columns([
            media_analysis_semantic_tone::Column::FileId,
            media_analysis_semantic_tone::Column::EmbeddingDim,
            media_analysis_semantic_tone::Column::EmbeddingBlob,
        ])
        .into_tuple::<(i32, i32, Vec<u8>)>()
        .all(main_db)
        .await?;

    let seed = u32::try_from(seed_file_id).context("Invalid seed_file_id")?;
    tokio::task::spawn_blocking(move || -> Result<Vec<(u32, f32)>> {
        let mut items: Vec<(u32, Vec<f32>)> = Vec::with_capacity(rows.len());
        for (file_id, embedding_dim, embedding_blob) in rows {
            let Ok(embedding) = unpack_f32_blob(
                &embedding_blob,
                Some(usize::try_from(embedding_dim).unwrap_or(0)),
            ) else {
                continue;
            };
            if embedding.len() != seed_dim {
                continue;
            }
            if let Ok(id) = u32::try_from(file_id) {
                items.push((id, embedding));
            }
        }

        let knn = CalibratedKnn::new_with_dim(seed_dim, items);
        knn.nearest_by_id(seed, k, exclude_self)
            .context("Seed file_id has no current Semantic Tone analysis")
    })
    .await
    .context("Semantic Tone k-NN worker panicked")?
}

/// Count occurrences of each qualified semantic tag (`mood:*`, `genre:*`, `instrument:*`)
/// in `media_analysis_semantic_tone` for the currently verified library tracks.
pub async fn list_semantic_tag_frequencies(
    main_db: &MainDbConnection,
) -> Result<Vec<(String, String, u32)>> {
    let tag_jsons: Vec<String> = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_semantic_tone_condition())
        .select_only()
        .column(media_analysis_semantic_tone::Column::TagsJson)
        .into_tuple::<String>()
        .all(main_db)
        .await?;

    tokio::task::spawn_blocking(move || {
        let mut counts: HashMap<(String, String), u32> = HashMap::new();
        for tags_json in tag_jsons {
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
        out
    })
    .await
    .context("Semantic Tone tag frequency worker panicked")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prediction_from_student_looks_up_vocals_by_name_not_index_zero() {
        let vocab = SemanticToneVocab {
            channels: vec!["morning".into(); 13],
            moods: vec!["calm".into()],
            genres: vec!["ambient".into()],
            // Intentionally put "vocals" at index 2 rather than index 0.
            instruments: vec!["piano".into(), "guitar".into(), "vocals".into()],
        };
        let pred = StudentPrediction {
            embedding: vec![0.0; 64],
            tones: vec![0.5; 6],
            channel_logits: vec![0.0; 13],
            channel_probs: vec![0.5; 13],
            mtg_tag_logits: vec![0.0],
            genre_logits: vec![0.0],
            // index 0 ("piano") has very negative logit; index 2 ("vocals") has strong positive logit.
            instrument_logits: vec![-10.0, -5.0, 3.0],
            all_tag_logits: vec![0.0, 0.0, -10.0, -5.0, 3.0],
        };

        let out = prediction_from_student(pred, &vocab, 120.0, 0.9, 2.0, 0);
        let vocal_prob =
            out.tags.get("vocal").copied().expect(
                "vocal alias tag must be populated from vocab.instrument_index(\"vocals\")",
            );
        assert!(
            vocal_prob > 0.9,
            "expected vocal prob from index 2 (>0.9), got {vocal_prob}"
        );
        assert!(!out.tags.contains_key("instrument:piano"));
        assert!(out.tags.get("instrument:vocals").copied().unwrap_or(0.0) > 0.9);
    }
}
