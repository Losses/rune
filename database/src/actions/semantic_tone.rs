//! Semantic Tone native-Rust analysis, Migration 38 provenance persistence, DSL querying,
//! and calibrated `64-D` L2-normalized k-NN recommendations.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use analysis::analysis::{
    NormalizedAnalysisResult, StreamingAnalyzer, analyze_audio, analyze_audio_from_bytes,
    normalize_analysis_result,
};
use anyhow::{Context, Result, ensure};
use chart_analyzer::{PriorValue, SemanticPrior, compat_v1, decode, front};
use chrono::Utc;
use fsio::FsIo;
use rayon::prelude::*;
use sea_orm::sea_query::{Alias, Condition, Expr, Func, OnConflict, Query};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, ExprTrait,
    FromQueryResult, JoinType, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait,
    RelationTrait, Statement, TransactionSession, TransactionTrait,
};
use semantic_tone::{
    BorrowedTrackContext, CURRENT_ANALYSIS_VERSION, CalibratedKnn, ChartFeatureInputs,
    ChartFeatureInputsV2Streaming, SEMANTIC_TONE_CHANNELS, SEMANTIC_TONE_FEATURE_DIM,
    SemanticToneStudentModel, SemanticToneVocab, StreamingV2Accumulator, StudentPrediction,
    TrackContext, active_default_model, assemble_semantic_tone_187,
    assemble_semantic_tone_285_streaming, default_vocab, estimate_key_from_chroma, evaluate_dsl,
    is_finite_187, is_finite_285, pack_f32_blob, parse_dsl, unpack_f32_blob,
};
use tokio_util::sync::CancellationToken;

use crate::actions::analysis::{AggregatedAnalysisResult, current_analysis_condition};
use crate::actions::file::run_with_verified_content_bytes;
use crate::actions::history::cosmos::project_tone;
use crate::actions::utils::{
    PER_FILE_ANALYSIS_SOFT_TIMEOUT, ParallelMediaFilesResult as BatchResult,
    background_compute_concurrency, background_compute_semaphore, begin_immediate,
    run_background_compute, with_soft_timeout,
};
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

static DEFAULT_MODEL_UNAVAILABLE_WARNED: AtomicBool = AtomicBool::new(false);

pub(crate) fn resolve_default_model() -> Option<Arc<SemanticToneStudentModel>> {
    match active_default_model() {
        Ok(model) => {
            DEFAULT_MODEL_UNAVAILABLE_WARNED.store(false, Ordering::Release);
            Some(model)
        }
        Err(err) => {
            if !DEFAULT_MODEL_UNAVAILABLE_WARNED.swap(true, Ordering::AcqRel) {
                log::warn!(
                    "Skipping Semantic Tone inference because the default model is unavailable: {err}"
                );
            }
            None
        }
    }
}

fn sigmoid_f64(x: f32) -> f64 {
    let xc = (x as f64).clamp(-60.0, 60.0);
    1.0 / (1.0 + (-xc).exp())
}

/// Which feature extraction made a persisted Semantic Tone row. It is recorded, never guessed:
/// a 5 s clip of the full extraction has a tempo of 0 as the 61-D fallback has, and a custom
/// 187-D run has a tempo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExtractionMode {
    /// The deployed 285-D features (`compat_v1` and the 61-D summary), decoded from the audio.
    Full285d,
    /// The 61-D `media_analysis` summary alone, no audio decoded.
    Fallback61d,
    /// A custom model that reads the first 187 features.
    Custom187d,
    /// A row written before the mode was recorded.
    Unknown,
}

impl ExtractionMode {
    pub const FULL_285D: &'static str = "full_285d";
    pub const FALLBACK_61D: &'static str = "fallback_61d";
    pub const CUSTOM_187D: &'static str = "custom_187d";
    pub const UNKNOWN: &'static str = "unknown";

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full285d => Self::FULL_285D,
            Self::Fallback61d => Self::FALLBACK_61D,
            Self::Custom187d => Self::CUSTOM_187D,
            Self::Unknown => Self::UNKNOWN,
        }
    }

    /// The mode a column holds; anything not known is `Unknown`.
    pub fn parse(s: &str) -> Self {
        match s {
            Self::FULL_285D => Self::Full285d,
            Self::FALLBACK_61D => Self::Fallback61d,
            Self::CUSTOM_187D => Self::Custom187d,
            _ => Self::Unknown,
        }
    }

    /// The mode of a decode-based run of `model`.
    pub fn of_model(model: &SemanticToneStudentModel) -> Self {
        if model.input_dim == 187 {
            Self::Custom187d
        } else {
            Self::Full285d
        }
    }
}

/// A fingerprint of a vocabulary: the hash of its tag names (channels, moods, genres, instruments
/// in order) and of the tone axes, in order. It is what `vocab_version` records, so that a
/// vocabulary that differs in one name or in order (a sidecar beside a custom model) is another
/// version, and its rows are neither "current" for the default vocabulary nor read as its prior.
pub fn vocab_fingerprint(vocab: &SemanticToneVocab) -> String {
    let mut hasher = blake3::Hasher::new();
    let mut part = |label: &str, names: &mut dyn Iterator<Item = &str>| {
        hasher.update(label.as_bytes());
        hasher.update(&[0x1f]);
        for name in names {
            hasher.update(name.as_bytes());
            hasher.update(&[0x1e]);
        }
        hasher.update(&[0x1d]);
    };
    part("channels", &mut vocab.channels.iter().map(String::as_str));
    part("moods", &mut vocab.moods.iter().map(String::as_str));
    part("genres", &mut vocab.genres.iter().map(String::as_str));
    part(
        "instruments",
        &mut vocab.instruments.iter().map(String::as_str),
    );
    part("tones", &mut TONE_NAMES.iter().copied());
    let hex = hasher.finalize().to_hex();
    format!("v1-{}", &hex.as_str()[..16])
}

/// The fingerprint of the embedded default vocabulary, which the 61-D scan paths record.
pub fn default_vocab_fingerprint() -> &'static str {
    static FINGERPRINT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FINGERPRINT.get_or_init(|| vocab_fingerprint(default_vocab()))
}
/// The model the calibration of `semantic_prior_from_probs` was fitted on: the SHA-256 of
/// `semantic_tone_285d_fp16.bin`, the same as the embedded default in `semantic-tone`. A row made by
/// another model with the same vocabulary does not carry the meaning the coefficients assume.
pub const CALIBRATED_MODEL_SHA256: &str =
    "fc1346aee9cd736ca2c15635873b49617c2cec250cf28e21a1cfdf6c04db10b2";
/// The version of the calibration of `semantic_prior_from_probs` (in the prior key).
pub const PRIOR_CALIBRATION_VERSION: &str = "v2-solo-1";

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
    /// How the row was extracted (`unknown` for a row written before it was recorded).
    pub extraction_mode: ExtractionMode,
    pub vocab_version: String,
    /// Whether `tones_json` and `tags_json` both parsed. The maps above are empty when they did
    /// not, which is not the same as a song with no tags: a prior is made of nothing then.
    pub json_ok: bool,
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

/// The 61-D `rune_61` summary of a normalised analysis, in the column order of `media_analysis`.
pub fn to_rune_61(norm: &NormalizedAnalysisResult) -> [f32; 61] {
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

/// The coarse-spectrum sink of the 285-D feature bank: each row is reduced to its 7 contrast
/// values as it comes ([`StreamingV2Accumulator`]), so the whole spectrum (about 10 MB a minute)
/// is never held. The accumulator is shared with [`Semantic285Stream`], which feeds it the
/// samples.
#[derive(Debug, Clone, Default)]
pub struct SemanticCoarseSink(Arc<Mutex<StreamingV2Accumulator>>);

impl SemanticCoarseSink {
    pub fn new() -> Self {
        Self::default()
    }
}

impl compat_v1::CoarseRowSink for SemanticCoarseSink {
    fn row(&mut self, row: &[f32]) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_coarse_frame(row);
    }
}

/// What the 285-D vector takes of the samples and the coarse rows that streamed by: upstream's
/// V4 accumulator (PCM peak and RMS, and the spectral contrast of the rows).
#[derive(Debug, Clone)]
pub struct StreamedInputs {
    pub streaming: StreamingV2Accumulator,
}

/// One pass over the samples of a song for the 285-D vector: the `compat_v1` extractor (the
/// front end and the tempo of `2527a29d3`, which the V4 features of `5390f6e64` equal bit for
/// bit) with a [`SemanticCoarseSink`], and the PCM statistics folded in the same callback. It
/// holds neither the PCM nor the coarse spectrum.
///
/// The live `front` and `back` are not used here: their defaults are the new analyzer's, not the ones the
/// model's training features were made with.
pub struct Semantic285Stream {
    extractor: compat_v1::Extractor<SemanticCoarseSink>,
    streaming: Arc<Mutex<StreamingV2Accumulator>>,
}

impl Default for Semantic285Stream {
    fn default() -> Self {
        Self::new()
    }
}

impl Semantic285Stream {
    pub fn new() -> Self {
        let sink = SemanticCoarseSink::new();
        let streaming = Arc::clone(&sink.0);
        Self {
            extractor: compat_v1::Extractor::with_sink(sink),
            streaming,
        }
    }

    /// The next samples of the song: mono, 22,050 Hz, in chunks of any size.
    pub fn push(&mut self, samples: &[f32]) {
        self.streaming
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_pcm_22k(samples);
        self.extractor.push(samples);
    }

    /// Mono 22,050 Hz samples taken so far.
    pub fn sample_count(&self) -> u64 {
        self.streaming
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sample_count()
    }

    /// The song is over.
    pub fn finish(self) -> (compat_v1::SemanticToneExtract, StreamedInputs) {
        let (extract, sink) = self.extractor.finish();
        drop(sink);
        let streaming = match Arc::try_unwrap(self.streaming) {
            Ok(m) => m.into_inner().unwrap_or_else(PoisonError::into_inner),
            Err(shared) => shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        };
        (extract, StreamedInputs { streaming })
    }
}

/// The inputs of the `187-D` Feature Bank (and the base of the `285-D` one) that `compat_v1` made.
fn v1_inputs_of(extract: &compat_v1::SemanticToneExtract) -> ChartFeatureInputs<'_> {
    let f = &extract.front;
    ChartFeatureInputs {
        bpm: extract.bpm,
        bpm_confidence: extract.bpm_confidence,
        feel_hz: extract.feel_hz,
        energy_p: &f.energy_p,
        energy_h: &f.energy_h,
        share_low: &f.share_low,
        share_mid: &f.share_mid,
        share_high: &f.share_high,
        loudness_db: &f.loud,
        centroid_hz: &f.cent,
        flux: &f.flux,
        onset_strength: &extract.onset_strength,
        raw_low: &f.raw_low,
        raw_mid: &f.raw_mid,
        raw_high: &f.raw_high,
        raw_harmonic: &f.raw_harmonic,
        chroma: &f.chroma,
        timbre: &f.timbre,
    }
}

/// The 285-D Semantic Tone feature vector of one song, from its `rune_61` summary, what streamed
/// by (its 22,050 Hz samples' statistics and its coarse spectrum's folds) and what `compat_v1`
/// made of them in one pass. The same assembly as upstream's V4 path
/// (`assemble_semantic_tone_285_streaming`), whose harmonic sub-band sums are the sums of the
/// front end's `h_low`, `h_mid` and `h_high` (the same HPSS energies upstream calls `harm_*`).
pub fn assemble_285_from_extract(
    rune_61: &[f32; 61],
    streamed: &StreamedInputs,
    extract: &compat_v1::SemanticToneExtract,
) -> semantic_tone::SemanticToneV2Output {
    let f = &extract.front;
    let v1_inputs = v1_inputs_of(extract);
    let perc_band_sums = [
        f.share_low.iter().sum::<f64>(),
        f.share_mid.iter().sum::<f64>(),
        f.share_high.iter().sum::<f64>(),
    ];
    // True HPSS harmonic sub-band energy sums (low <160 Hz, mid 160..4000 Hz, high >=5000 Hz).
    let harm_band_sums = [
        f.h_low.iter().sum::<f64>(),
        f.h_mid.iter().sum::<f64>(),
        f.h_high.iter().sum::<f64>(),
    ];

    let v2_inputs = ChartFeatureInputsV2Streaming {
        v1: v1_inputs,
        streaming: &streamed.streaming,
        perc_band_sums,
        harm_band_sums,
    };
    assemble_semantic_tone_285_streaming(rune_61, &v2_inputs)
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
    extract_semantic_tone_v4_features_single_pass_with_bytes(
        fsio,
        audio_path,
        None,
        window_size,
        overlap_size,
        clip_start_sec,
        clip_duration_sec,
        cancel_token,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_semantic_tone_v4_features_single_pass_with_bytes(
    fsio: &FsIo,
    audio_path: &Path,
    bytes: Option<Vec<u8>>,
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
    let mut stream_285 = Semantic285Stream::new();
    let mut raw_pos: u64 = 0;
    let mut resampled_pos: u64 = 0;
    let raw_done = AtomicBool::new(false);
    let resampled_done = AtomicBool::new(false);
    let early_stop = AtomicBool::new(false);

    let raw_sink = &mut |sr: u32, raw_mono: &[f32]| {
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
    };
    let resampled_sink = &mut |samples_22k: &[f32]| {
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
            stream_285.push(slice);
        }
    };
    let decode_res = if let Some(buf) = bytes {
        decode::decode_bytes_with_raw_and_resampled(
            buf,
            audio_path.extension().and_then(|e| e.to_str()),
            &cancel_flag,
            raw_sink,
            resampled_sink,
        )
    } else {
        decode::decode_with_raw_and_resampled(
            fsio,
            audio_path,
            &cancel_flag,
            raw_sink,
            resampled_sink,
        )
    };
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

    let (extract, streamed) = stream_285.finish();
    let v2_out = assemble_285_from_extract(&rune_61, &streamed, &extract);
    ensure!(is_finite_285(&v2_out.vector), "Non-finite 285-D vector");
    let key_id = (v2_out.estimated_key_index as i32)
        + if v2_out.estimated_mode == "minor" {
            12
        } else {
            0
        };
    let duration_sec = streamed.streaming.sample_count() as f64 / front::SR as f64;

    Ok(Some(ExtractedSemanticToneV4Features {
        normalized: norm_res,
        features_285: v2_out.vector,
        bpm: extract.bpm,
        bpm_confidence: extract.bpm_confidence,
        feel_hz: extract.feel_hz,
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
    analyze_audio_and_semantic_tone_single_pass_with_bytes(
        fsio,
        audio_path,
        None,
        window_size,
        overlap_size,
        model,
        vocab,
        cancel_token,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_audio_and_semantic_tone_single_pass_with_bytes(
    fsio: &FsIo,
    audio_path: &Path,
    bytes: Option<Vec<u8>>,
    window_size: usize,
    overlap_size: usize,
    model: Option<&SemanticToneStudentModel>,
    vocab: &SemanticToneVocab,
    cancel_token: Option<CancellationToken>,
) -> Result<Option<SinglePassAnalysisOutput>> {
    let Some(model) = model else {
        let raw_opt = if let Some(buf) = bytes {
            let ext = audio_path.extension().and_then(|e| e.to_str());
            analyze_audio_from_bytes(buf, ext, window_size, overlap_size, cancel_token)?
        } else {
            let path_str = audio_path
                .to_str()
                .context("Audio path is not valid UTF-8")?;
            analyze_audio(fsio, path_str, window_size, overlap_size, cancel_token)?
        };
        let Some(raw_res) = raw_opt else {
            return Ok(None);
        };
        return Ok(Some(SinglePassAnalysisOutput {
            normalized: normalize_analysis_result(&raw_res),
            semantic_tone: None,
        }));
    };

    if model.input_dim != SEMANTIC_TONE_FEATURE_DIM {
        let Some(extracted) = extract_semantic_tone_v4_features_single_pass_with_bytes(
            fsio,
            audio_path,
            bytes,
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
    let mut extractor = compat_v1::Extractor::new();

    let raw_sink = &mut |sr: u32, raw_mono: &[f32]| {
        if cancel_token
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            cancel_flag.store(true, Ordering::Relaxed);
            return;
        }
        streaming_analyzer.push_mono_samples(sr, raw_mono);
    };
    let resampled_sink = &mut |samples_22k: &[f32]| {
        if cancel_flag.load(Ordering::Relaxed) {
            return;
        }
        extractor.push(samples_22k);
    };
    let decode_res = if let Some(buf) = bytes {
        decode::decode_bytes_with_raw_and_resampled(
            buf,
            audio_path.extension().and_then(|e| e.to_str()),
            &cancel_flag,
            raw_sink,
            resampled_sink,
        )
    } else {
        decode::decode_with_raw_and_resampled(
            fsio,
            audio_path,
            &cancel_flag,
            raw_sink,
            resampled_sink,
        )
    };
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

    // The same `compat_v1` front end and tempo as the 285-D path (see `Semantic285Stream`).
    let (extract, ()) = extractor.finish();
    let v1_inputs = v1_inputs_of(&extract);

    let vec_187 = assemble_semantic_tone_187(&rune_61, &v1_inputs);
    ensure!(is_finite_187(&vec_187), "Non-finite 187-D vector");
    let pred = model
        .predict(&vec_187)
        .map_err(|e| anyhow::anyhow!("semantic-tone 187-D predict failed: {e}"))?;
    let mut chroma = [0.0f32; 12];
    chroma.copy_from_slice(&rune_61[10..22]);
    let (key_idx, mode) = estimate_key_from_chroma(&chroma);
    let key_id = (key_idx as i32) + if mode == "minor" { 12 } else { 0 };

    let prediction = prediction_from_student(
        pred,
        vocab,
        extract.bpm,
        extract.bpm_confidence,
        extract.feel_hz,
        key_id,
    );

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
    analyze_audio_and_default_semantic_tone_single_pass_with_bytes(
        fsio,
        audio_path,
        None,
        window_size,
        overlap_size,
        cancel_token,
    )
}

pub(crate) fn analyze_audio_and_default_semantic_tone_single_pass_with_bytes(
    fsio: &FsIo,
    audio_path: &Path,
    bytes: Option<Vec<u8>>,
    window_size: usize,
    overlap_size: usize,
    cancel_token: Option<CancellationToken>,
) -> Result<Option<SinglePassAnalysisOutput>> {
    let model = resolve_default_model();
    analyze_audio_and_semantic_tone_single_pass_with_bytes(
        fsio,
        audio_path,
        bytes,
        window_size,
        overlap_size,
        model.as_deref(),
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

/// Decode `audio_path` once for the legacy front end, make the 285-D (or 187-D) vector with the
/// 61-D `rune_61` summary and run `model`. Returns the prediction, the tempo (bpm, confidence,
/// feel) and the key id.
pub fn decode_and_predict_285(
    fsio: &FsIo,
    audio_path: &Path,
    rune_61: &[f32; 61],
    model: &SemanticToneStudentModel,
) -> Result<(StudentPrediction, f64, f64, f64, i32)> {
    let cancel = AtomicBool::new(false);
    // `compat_v1` is the analysis the deployed model was trained on (`2527a29d3`), frozen: it
    // makes the legacy front-end curves, the onset strength, the tempo and the coarse spectrum in
    // one pass. The feature bank takes the PCM's statistics and the coarse rows' folds as they
    // stream by: neither the 22,050 Hz samples nor the spectrum is held.
    let mut stream = Semantic285Stream::new();

    decode::decode_with(fsio, audio_path, &cancel, &mut |samples| {
        stream.push(samples);
    })?;

    let (extract, streamed) = stream.finish();
    let v2_out = assemble_285_from_extract(rune_61, &streamed, &extract);
    let (bpm, bpm_confidence, feel_hz) = (extract.bpm, extract.bpm_confidence, extract.feel_hz);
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
    Ok((pred, bpm, bpm_confidence, feel_hz, key_id))
}

/// The one step from a prediction's tag logits to the tag probabilities that are persisted in
/// `tags_json` and read back by `from_record`: an `f64` sigmoid of each logit, the ones under
/// `TAG_PERSIST_THRESHOLD` dropped. Tags are `mood:*`, `genre:*`, `instrument:*` and `vocal`. What
/// is stored is already a probability: nothing reading it applies a sigmoid again.
pub fn logits_to_thresholded_probs(
    pred: &StudentPrediction,
    vocab: &SemanticToneVocab,
) -> HashMap<String, f64> {
    let mut tags = HashMap::new();
    let mut put = |name: String, logit: f32| {
        let p = sigmoid_f64(logit);
        if p >= TAG_PERSIST_THRESHOLD {
            tags.insert(name, p);
        }
    };
    for (term, &logit) in vocab.moods.iter().zip(&pred.mtg_tag_logits) {
        put(format!("mood:{term}"), logit);
    }
    for (term, &logit) in vocab.genres.iter().zip(&pred.genre_logits) {
        put(format!("genre:{term}"), logit);
    }
    for (term, &logit) in vocab.instruments.iter().zip(&pred.instrument_logits) {
        put(format!("instrument:{term}"), logit);
    }
    // The vocal tag is the logit of the `vocals` instrument, found by its name in the vocabulary
    // (the first instrument is not always it).
    if let Some(vocals) = vocab.instrument_index("vocals")
        && let Some(&logit) = pred.instrument_logits.get(vocals)
    {
        put("vocal".to_owned(), logit);
    }
    tags
}

/// The tone axes of a prediction by name (what `tones_json` holds).
fn tones_of(pred: &StudentPrediction) -> HashMap<String, f64> {
    TONE_NAMES
        .iter()
        .zip(&pred.tones)
        .map(|(n, &v)| ((*n).to_owned(), f64::from(v)))
        .collect()
}

// ---- The semantic prior of a track. The heads that are made, what they are made of and the
// numbers come from an out-of-fold evaluation on the development tracks.
/// The tags that say a song has a drum kit or a drum machine.
const DRUM_TAGS: [&str; 4] = [
    "instrument:drums",
    "instrument:drum_machine",
    "instrument:percussion",
    "instrument:808",
];
/// The tags of a lone acoustic instrument.
const SOLO_TAGS: [&str; 3] = [
    "instrument:piano",
    "instrument:acoustic_guitar",
    "instrument:classical_guitar",
];
const CLASSICAL_TAG: &str = "genre:classical";
/// A tag probability under `TAG_PERSIST_THRESHOLD` is not stored, so a missing tag means "under
/// 0.05", not "0": the calibration reads it as this floor.
const PRIOR_TAG_FLOOR: f64 = 0.02;
/// The `acoustic_solo` head: the probability that the song has no drum kit (one acoustic
/// instrument, or classical music), a logistic of four named signals, fitted on the labelled
/// tracks of the development split (class-balanced, L2 `C = 1`), five-fold grouped out of fold in the
/// report: the logit of the strongest solo-instrument tag, of the classical genre tag and of the
/// strongest drum tag (each at least `PRIOR_TAG_FLOOR`), and the `acousticness` tone.
const SOLO_INTERCEPT: f64 = -2.720_776;
const SOLO_W_SOLO_TAG: f64 = 0.043_916;
const SOLO_W_CLASSICAL: f64 = 1.000_315;
const SOLO_W_ACOUSTICNESS: f64 = -0.532_418;
const SOLO_W_DRUM_TAG: f64 = -1.616_196;

fn max_prob(probs: &HashMap<String, f64>, names: &[&str]) -> Option<f64> {
    names
        .iter()
        .filter_map(|n| probs.get(*n).copied())
        // A probability out of range is rejected, not clamped into a confident 0 or 1.
        .filter(|p| p.is_finite() && (0.0..=1.0).contains(p))
        .reduce(f64::max)
}

/// A tag probability read for the calibration: `None` when a named tag is there but out of
/// range (the whole head is then rejected), the floor when none is there.
fn floored_logit(probs: &HashMap<String, f64>, names: &[&str]) -> Option<f64> {
    let in_range = |p: &f64| p.is_finite() && (0.0..=1.0).contains(p);
    if names
        .iter()
        .filter_map(|n| probs.get(*n))
        .any(|p| !in_range(p))
    {
        return None;
    }
    let p = max_prob(probs, names)
        .unwrap_or(0.0)
        .clamp(PRIOR_TAG_FLOOR, 1.0 - PRIOR_TAG_FLOOR);
    Some((p / (1.0 - p)).ln())
}

/// The `acoustic_solo` head (see the constants above): its value is the probability of no drum
/// kit, its confidence the probability of whichever side it is on (`max(p, 1 - p)`), so that a
/// head near even odds is rejected by the analysis (`Params::prior_min_conf`). `None` when the
/// `acousticness` tone is missing or out of range, or a tag probability is.
fn acoustic_solo_head(
    probs: &HashMap<String, f64>,
    tones: &HashMap<String, f64>,
) -> Option<PriorValue> {
    let acousticness = tones
        .get("acousticness")
        .copied()
        .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))?;
    let z = SOLO_INTERCEPT
        + SOLO_W_SOLO_TAG * floored_logit(probs, &SOLO_TAGS)?
        + SOLO_W_CLASSICAL * floored_logit(probs, &[CLASSICAL_TAG])?
        + SOLO_W_ACOUSTICNESS * acousticness
        + SOLO_W_DRUM_TAG * floored_logit(probs, &DRUM_TAGS)?;
    let value = 1.0 / (1.0 + (-z).exp());
    Some(PriorValue {
        value,
        confidence: value.max(1.0 - value),
    })
}

/// The prior from tag probabilities (`probs`, as persisted) and tone axes (`tones`). Both
/// `from_prediction` and `from_record` end here, so that a fresh prediction and the row written
/// from it give the same prior. Only the `acoustic_solo` head is made: the out-of-fold
/// study found no gain in the drum-tag head (a drum tag that is missing is no sign of no drums),
/// the instrumental head, the tempo hint or the beatless hint,
/// and the odd-meter and key hints are not made at all (the tempo and key of a record are the
/// analysis's own, so they must not come back as a prior). Nothing at all in `probs` and `tones`
/// gives the empty prior.
pub fn semantic_prior_from_probs(
    probs: &HashMap<String, f64>,
    tones: &HashMap<String, f64>,
) -> SemanticPrior {
    if probs.is_empty() && tones.is_empty() {
        return SemanticPrior::default();
    }
    SemanticPrior {
        acoustic_solo: acoustic_solo_head(probs, tones),
        ..SemanticPrior::default()
    }
}

/// The prior of a fresh prediction: its tag logits through `logits_to_thresholded_probs`.
pub fn semantic_prior_from_prediction(
    pred: &StudentPrediction,
    vocab: &SemanticToneVocab,
) -> SemanticPrior {
    semantic_prior_from_probs(&logits_to_thresholded_probs(pred, vocab), &tones_of(pred))
}

/// The prior of a stored row: `tags_json` holds probabilities already (no second sigmoid). A
/// row whose JSON did not parse gives the empty prior, not the prior of a song with no tags.
/// Never reads the record's `bpm`, `bpm_confidence`, `feel_hz` or `key_id`: the analysis made
/// them, so as a prior they would be circular.
pub fn semantic_prior_from_record(record: &LoadedSemanticToneRecord) -> SemanticPrior {
    if !record.json_ok {
        return SemanticPrior::default();
    }
    semantic_prior_from_probs(&record.tags, &record.tones)
}

/// The prior of the JSON of a row, parsed strictly: any text that is not a JSON object of numbers
/// gives the empty prior.
/// This is all or nothing on purpose: a prior steers the analysis, so a row that is half
/// readable must not steer it with half of its tags (the tests pin it). What the Lab shows is
/// the other way, item by item (see [`song_tone_of`]): a value it cannot read costs one line there.
pub fn semantic_prior_from_json(tags_json: &str, tones_json: &str) -> SemanticPrior {
    let (Ok(tags), Ok(tones)) = (
        serde_json::from_str::<HashMap<String, f64>>(tags_json),
        serde_json::from_str::<HashMap<String, f64>>(tones_json),
    ) else {
        return SemanticPrior::default();
    };
    semantic_prior_from_probs(&tags, &tones)
}

/// The persisted form of a model's output: tones and channels by name, the tag logits through
/// [`logits_to_thresholded_probs`], and the tempo and key (`0` for the 61-D fallback, which has
/// none).
pub fn prediction_from_student(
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

    let tags = logits_to_thresholded_probs(&pred, vocab);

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
    vocab_version: &str,
    extraction_mode: ExtractionMode,
    prediction: &SemanticToneFilePrediction,
    skip_if_full_exists: bool,
    verified_track_uuid: Option<&str>,
) -> Result<bool> {
    use media_analysis_semantic_tone::Column as C;

    let emb_blob =
        pack_f32_blob(&prediction.embedding).map_err(|e| anyhow::anyhow!("blob pack: {e}"))?;
    let tones_json = serde_json::to_string(&prediction.tones)?;
    let channels_json = serde_json::to_string(&prediction.channels)?;
    let tags_json = serde_json::to_string(&prediction.tags)?;
    let updated_at = Utc::now().to_rfc3339();

    let mut source_row = Query::select();
    source_row.exprs([
        Expr::val(file_id),
        Expr::val(CURRENT_ANALYSIS_VERSION),
        Expr::val(content_hash.to_owned()),
        Expr::val(content_size),
        Expr::val(source_uuid.to_owned()),
        Expr::val(model_sha256.to_owned()),
        Expr::val(vocab_version.to_owned()),
        Expr::val(extraction_mode.as_str()),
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
    ]);

    if verified_track_uuid.is_none() {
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
        source_row.and_where(Expr::exists(file_matches));
    }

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
            C::VocabVersion,
            C::ExtractionMode,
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
                    C::VocabVersion,
                    C::ExtractionMode,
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
                // Inside the `ON CONFLICT` itself (so that a scan and the CLI finishing in either
                // order cannot race), a `fallback_61d` row never replaces a `full_285d` or
                // `custom_187d` row of the same content, model and vocabulary. A row of another
                // content or model is replaced as ever.
                .action_and_where(Expr::cust(
                    "NOT (\"media_analysis_semantic_tone\".\"extraction_mode\" IN ('full_285d', 'custom_187d') \
                     AND \"excluded\".\"extraction_mode\" = 'fallback_61d' \
                     AND \"media_analysis_semantic_tone\".\"source_hash\" = \"excluded\".\"source_hash\" \
                     AND \"media_analysis_semantic_tone\".\"source_size\" = \"excluded\".\"source_size\" \
                     AND \"media_analysis_semantic_tone\".\"model_sha256\" = \"excluded\".\"model_sha256\" \
                     AND \"media_analysis_semantic_tone\".\"vocab_version\" = \"excluded\".\"vocab_version\")",
                ))
                .to_owned(),
        );

    let exec_res = db.execute(&insert).await?;
    let written = exec_res.rows_affected() > 0;
    if written {
        // A rescan can reassign the file's UUID without changing its bytes.
        // Keep the analysis provenance (including the preview prefix) above,
        // but bind the map to the catalog identity in this write transaction.
        let owned_track_uuid;
        let track_uuid = match verified_track_uuid {
            Some(uuid) => uuid,
            None => {
                owned_track_uuid = media_files::Entity::find_by_id(file_id)
                    .select_only()
                    .column(media_files::Column::SourceUuid)
                    .into_tuple::<String>()
                    .one(db)
                    .await?
                    .context("Missing media file after accepting a tone prediction")?;
                &owned_track_uuid
            }
        };
        project_tone(
            db,
            file_id,
            track_uuid,
            &prediction.tones,
            &prediction.channels,
            &prediction.tags,
        )
        .await?;
    }
    Ok(written)
}

#[allow(clippy::too_many_arguments)]
async fn upsert_semantic_tone_prediction_on(
    db: &impl ConnectionTrait,
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    vocab_version: &str,
    extraction_mode: ExtractionMode,
    prediction: &SemanticToneFilePrediction,
    verified_track_uuid: Option<&str>,
) -> Result<bool> {
    let clean_uuid = non_preview_source_uuid(source_uuid);
    let wrote = upsert_semantic_tone_row_inner(
        db,
        file_id,
        content_hash,
        content_size,
        clean_uuid,
        model_sha256,
        vocab_version,
        extraction_mode,
        prediction,
        false,
        verified_track_uuid.map(non_preview_source_uuid),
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

/// Upsert a full Semantic Tone prediction inside an existing write transaction where the
/// caller has already verified `media_files` for `file_id`.
///
/// Unlike [`upsert_semantic_tone_prediction`], this does not open a nested `SAVEPOINT`,
/// skips the redundant `media_files` existence and `source_uuid` lookups, and leaves
/// [`invalidate_semantic_tone_knn_cache`] to the caller once the outer transaction commits.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn upsert_semantic_tone_prediction_in_txn(
    db: &sea_orm::DatabaseTransaction,
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    prediction: &SemanticToneFilePrediction,
) -> Result<bool> {
    upsert_semantic_tone_prediction_on(
        db,
        file_id,
        content_hash,
        content_size,
        source_uuid,
        model_sha256,
        default_vocab_fingerprint(),
        ExtractionMode::Full285d,
        prediction,
        Some(source_uuid),
    )
    .await
}

/// Conditionally upsert a full Semantic Tone prediction honoring Migration 38 content-identity
/// gating and atomically cleaning up stale `analysis_version < CURRENT_ANALYSIS_VERSION` rows
/// for the same `file_id` inside the same transaction. The row is recorded with the embedded
/// default vocabulary and the full `285-D` mode.
pub async fn upsert_semantic_tone_prediction(
    db: &(impl ConnectionTrait + TransactionTrait),
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    prediction: &SemanticToneFilePrediction,
) -> Result<bool> {
    upsert_semantic_tone_prediction_with(
        db,
        file_id,
        content_hash,
        content_size,
        source_uuid,
        model_sha256,
        default_vocab_fingerprint(),
        ExtractionMode::Full285d,
        prediction,
    )
    .await
}

/// [`upsert_semantic_tone_prediction`] for a row made with another vocabulary or extraction mode
/// (the CLI's own model and vocabulary, or the `187-D` features): `vocab_version` is the
/// [`vocab_fingerprint`] of the vocabulary the tags are named by.
#[allow(clippy::too_many_arguments)]
pub async fn upsert_semantic_tone_prediction_with(
    db: &(impl ConnectionTrait + TransactionTrait),
    file_id: i32,
    content_hash: &str,
    content_size: i64,
    source_uuid: &str,
    model_sha256: &str,
    vocab_version: &str,
    extraction_mode: ExtractionMode,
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
        vocab_version,
        extraction_mode,
        prediction,
        None,
    )
    .await?;
    txn.commit().await?;
    if wrote {
        invalidate_semantic_tone_knn_cache_for_conn(db).await;
    }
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
        default_vocab_fingerprint(),
        ExtractionMode::Fallback61d,
        prediction,
        true,
        None,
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
    if wrote {
        invalidate_semantic_tone_knn_cache_for_conn(db).await;
    }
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
    let prediction = predict_semantic_tone_from_rune_61(&rune_61, model.as_ref(), vocab)?;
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

        let model_for_batch = Arc::clone(&model);
        let predictions = run_background_compute(move || {
            work_items
                .into_par_iter()
                .map(
                    |(file_id, content_hash, content_size, source_uuid, rune_61)| {
                        let pred = predict_semantic_tone_from_rune_61(
                            &rune_61,
                            model_for_batch.as_ref(),
                            vocab,
                        )?;
                        Ok((file_id, content_hash, content_size, source_uuid, pred))
                    },
                )
                .collect::<Result<Vec<_>>>()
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
        let mut batch_wrote = false;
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
                batch_wrote = true;
            }
        }
        txn.commit().await?;
        if batch_wrote {
            invalidate_semantic_tone_knn_cache_for_conn(main_db).await;
        }
        progress_callback(processed.min(total), total);
    }

    Ok(processed)
}

/// List local files that still need Semantic Tone analysis with the model `model_sha256`:
/// files with no current-version `media_analysis_semantic_tone` row from that model that a decode
/// made (`full_285d` or `custom_187d`; a `fallback_61d` or `unknown` row is upgraded) whose
/// `source_hash`/`source_size` match the file's current `content_hash`/`content_size`. Files
/// whose content changed since their row was written, or whose row came from another model,
/// are included again, and so are those whose row was made with another vocabulary
/// (`vocab_version`, see [`vocab_fingerprint`]). A `preview61:` row counts as unfinished: it is
/// no full row, and a `61-D` preview never blocks the full analysis.
pub async fn list_files_pending_semantic_tone(
    main_db: &MainDbConnection,
    model_sha256: &str,
    vocab_version: &str,
) -> Result<Vec<media_files::Model>> {
    let current_for_model = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_full_semantic_tone_condition())
        .filter(media_analysis_semantic_tone::Column::ModelSha256.eq(model_sha256))
        .filter(media_analysis_semantic_tone::Column::VocabVersion.eq(vocab_version))
        .filter(
            media_analysis_semantic_tone::Column::ExtractionMode
                .is_in([ExtractionMode::FULL_285D, ExtractionMode::CUSTOM_187D]),
        )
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

fn semantic_tone_subquery_for_model(
    model: &SemanticToneStudentModel,
) -> sea_orm::sea_query::SelectStatement {
    media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_full_semantic_tone_condition())
        .filter(media_analysis_semantic_tone::Column::ModelSha256.eq(model.sha256.as_str()))
        // The same "done" as `list_files_pending_semantic_tone`: the vocabulary and the
        // extraction that the default model is run with here.
        .filter(media_analysis_semantic_tone::Column::VocabVersion.eq(default_vocab_fingerprint()))
        .filter(
            media_analysis_semantic_tone::Column::ExtractionMode
                .is_in([ExtractionMode::FULL_285D, ExtractionMode::CUSTOM_187D]),
        )
        .select_only()
        .column(media_analysis_semantic_tone::Column::FileId)
        .into_query()
}

/// Subquery selecting `file_id`s that already hold a current full Semantic Tone row
/// produced by the embedded default model and default vocabulary.
pub(crate) fn current_default_semantic_tone_subquery() -> Option<sea_orm::sea_query::SelectStatement>
{
    resolve_default_model()
        .as_deref()
        .map(semantic_tone_subquery_for_model)
}

/// Analyze pending local library tracks into full `285-D` Semantic Tone rows using the
/// embedded default model in a single-pass pipeline (GUI upgrade/pending path).
///
/// Tracks that already have a full (non-preview) V4 row for the default model and current
/// `(content_hash, content_size)` are skipped (including legitimate `bpm == 0.0` tracks).
/// Number of pending Semantic Tone predictions persisted per `BEGIN IMMEDIATE` transaction.
pub(crate) const SEMANTIC_TONE_COMMIT_BATCH_SIZE: usize = 32;

/// Persist a batch of Semantic Tone predictions in a single `BEGIN IMMEDIATE`
/// transaction, invalidating the KNN cache once strictly after commit when at
/// least one row was written. Returns the number of rows written.
pub(crate) async fn upsert_semantic_tone_prediction_batch(
    main_db: &DatabaseConnection,
    model_sha256: &str,
    items: Vec<(media_files::Model, SemanticToneFilePrediction)>,
) -> Result<usize> {
    if items.is_empty() {
        return Ok(0);
    }
    let txn = begin_immediate(main_db).await?;
    let mut written = 0usize;
    for (file, prediction) in &items {
        let (Some(content_hash), Some(content_size)) = (&file.content_hash, file.content_size)
        else {
            continue;
        };
        if upsert_semantic_tone_prediction_in_txn(
            &txn,
            file.id,
            content_hash,
            content_size,
            &file.source_uuid,
            model_sha256,
            prediction,
        )
        .await?
        {
            written += 1;
        }
    }
    txn.commit().await?;
    if written > 0 {
        invalidate_semantic_tone_knn_cache_for_conn(main_db).await;
    }
    Ok(written)
}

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
    let current_for_model = semantic_tone_subquery_for_model(&model);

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
    let model_sha: Arc<str> = Arc::from(model.sha256.as_str());
    let model_sha_for_batch = Arc::clone(&model_sha);
    type PendingToneBatch = Arc<Mutex<Vec<(media_files::Model, SemanticToneFilePrediction)>>>;
    let pending: PendingToneBatch = Arc::new(Mutex::new(Vec::with_capacity(
        SEMANTIC_TONE_COMMIT_BATCH_SIZE,
    )));
    let pending_for_handler = Arc::clone(&pending);
    let processed: Result<usize> = parallel_media_files_processing!(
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
            let Some(out) = run_with_verified_content_bytes(
                fsio,
                &file_path,
                &expected,
                cancel_token.as_ref(),
                |bytes| {
                    analyze_audio_and_semantic_tone_single_pass_with_bytes(
                        fsio,
                        &file_path,
                        bytes,
                        1024,
                        512,
                        Some(model.as_ref()),
                        default_vocab(),
                        cancel_token.clone(),
                    )
                },
            )?
            else {
                return Ok(None);
            };
            Ok(out.and_then(|o| o.semantic_tone.map(|(_, pred)| pred)))
        },
        pending_for_handler,
        |db,
         file: media_files::Model,
         prediction_result: Result<Option<SemanticToneFilePrediction>>,
         pending: PendingToneBatch| async move {
            match prediction_result {
                Ok(Some(prediction)) => {
                    let flush_batch = {
                        let mut guard = pending.lock().unwrap_or_else(PoisonError::into_inner);
                        guard.push((file, prediction));
                        if guard.len() >= SEMANTIC_TONE_COMMIT_BATCH_SIZE {
                            Some(std::mem::take(&mut *guard))
                        } else {
                            None
                        }
                    };
                    if let Some(batch) = flush_batch {
                        match upsert_semantic_tone_prediction_batch(db, &model_sha_for_batch, batch)
                            .await
                        {
                            Ok(_) => BatchResult::Processed,
                            Err(error) => BatchResult::TaskFailed(error),
                        }
                    } else {
                        BatchResult::Processed
                    }
                }
                Ok(None) => BatchResult::Processed,
                Err(error) => BatchResult::FileFailed(error),
            }
        },
        clone = [model, model_sha_for_batch]
    );
    let remaining = {
        let mut guard = pending.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *guard)
    };
    if !remaining.is_empty() {
        match (
            upsert_semantic_tone_prediction_batch(main_db, &model_sha, remaining).await,
            &processed,
        ) {
            (Ok(_), _) => {}
            (Err(flush_err), Ok(_)) => return Err(flush_err),
            (Err(flush_err), Err(_)) => {
                log::error!(
                    "Failed to flush remaining semantic tone batch after error: {flush_err:#}"
                );
            }
        }
    }
    processed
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
    analyze_library_semantic_tone_cancellable(fsio, main_db, lib_path, model_path, None).await
}

/// Cancellable variant of [`analyze_library_semantic_tone`] that uses verified
/// single-read content capture and respects the shared background concurrency limit.
pub async fn analyze_library_semantic_tone_cancellable(
    fsio: &FsIo,
    main_db: &MainDbConnection,
    lib_path: &Path,
    model_path: &Path,
    cancel_token: Option<CancellationToken>,
) -> Result<SemanticToneAnalyzeSummary> {
    let model = Arc::new(
        SemanticToneStudentModel::load_from_file(model_path, true)
            .map_err(|e| anyhow::anyhow!("Failed to load RNST0001 model: {e}"))?,
    );
    let vocab = Arc::new(
        SemanticToneVocab::load_for_model(model_path)
            .map_err(|e| anyhow::anyhow!("Failed to load Semantic Tone vocab: {e}"))?,
    );

    let vocab_version = vocab_fingerprint(&vocab);
    let files = list_files_pending_semantic_tone(main_db, &model.sha256, &vocab_version).await?;
    let mode = ExtractionMode::of_model(&model);
    let vocab_version = vocab_version.as_str();
    let mut analyzed = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    enum FileAnalyzeOutcome {
        Ready(SemanticToneFilePrediction),
        Skipped,
        Failed,
    }

    type PendingSemanticToneWrite = (i32, String, i64, String, SemanticToneFilePrediction);
    type SemanticToneTaskOutput = (i32, String, i64, String, FileAnalyzeOutcome);

    const TXN_BATCH_SIZE: usize = 64;
    let mut pending_writes: Vec<PendingSemanticToneWrite> = Vec::with_capacity(TXN_BATCH_SIZE);

    async fn flush_semantic_tone_batch(
        main_db: &MainDbConnection,
        pending_writes: &mut Vec<PendingSemanticToneWrite>,
        model_sha256: &str,
        vocab_version: &str,
        mode: ExtractionMode,
        analyzed: &mut usize,
        skipped: &mut usize,
    ) -> Result<()> {
        if pending_writes.is_empty() {
            return Ok(());
        }
        let txn = begin_immediate(main_db).await?;
        let mut batch_wrote = false;
        for (file_id, hash, size, source_uuid, pred) in pending_writes.drain(..) {
            if upsert_semantic_tone_prediction_on(
                &txn,
                file_id,
                &hash,
                size,
                &source_uuid,
                model_sha256,
                vocab_version,
                mode,
                &pred,
                None,
            )
            .await?
            {
                *analyzed += 1;
                batch_wrote = true;
            } else {
                *skipped += 1;
            }
        }
        txn.commit().await?;
        if batch_wrote {
            invalidate_semantic_tone_knn_cache_for_conn(main_db).await;
        }
        Ok(())
    }

    let global_semaphore = background_compute_semaphore();
    let max_concurrency = background_compute_concurrency();
    let mut active_tasks: tokio::task::JoinSet<SemanticToneTaskOutput> =
        tokio::task::JoinSet::new();

    macro_rules! handle_completed_task {
        ($join_result:expr) => {{
            let (file_id, content_hash, content_size, source_uuid, outcome) =
                $join_result.context("Semantic tone worker task failed")?;
            match outcome {
                FileAnalyzeOutcome::Ready(prediction) => {
                    pending_writes.push((
                        file_id,
                        content_hash,
                        content_size,
                        source_uuid,
                        prediction,
                    ));
                    if pending_writes.len() >= TXN_BATCH_SIZE {
                        flush_semantic_tone_batch(
                            main_db,
                            &mut pending_writes,
                            &model.sha256,
                            vocab_version,
                            mode,
                            &mut analyzed,
                            &mut skipped,
                        )
                        .await?;
                    }
                }
                FileAnalyzeOutcome::Skipped => skipped += 1,
                FileAnalyzeOutcome::Failed => failed += 1,
            }
        }};
    }

    for chunk in files.chunks(TXN_BATCH_SIZE) {
        if cancel_token
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            break;
        }
        for file in chunk {
            if cancel_token
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                break;
            }
            let (Some(content_hash), Some(content_size)) =
                (file.content_hash.clone(), file.content_size)
            else {
                skipped += 1;
                continue;
            };
            if content_hash.trim().is_empty()
                || content_size < 0
                || file.file_name.trim().is_empty()
            {
                skipped += 1;
                continue;
            }

            while active_tasks.len() >= max_concurrency {
                if let Some(res) = active_tasks.join_next().await {
                    handle_completed_task!(res);
                }
            }

            let Ok(permit) = global_semaphore.acquire().await else {
                break;
            };
            if cancel_token
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                drop(permit);
                break;
            }

            let rel_dir = file.directory.trim_start_matches(['/', '\\']);
            let full_path = if rel_dir.is_empty() {
                lib_path.join(&file.file_name)
            } else {
                lib_path.join(rel_dir).join(&file.file_name)
            };

            let file_id = file.id;
            let source_uuid = file.source_uuid.clone();
            let fsio_cloned = fsio.clone();
            let model_arc = Arc::clone(&model);
            let vocab_arc = Arc::clone(&vocab);
            let expected = BlobRef {
                digest: content_hash.clone(),
                size: content_size as u64,
            };
            let (task_cancel, timeout_guard) =
                with_soft_timeout(cancel_token.as_ref(), PER_FILE_ANALYSIS_SOFT_TIMEOUT);
            active_tasks.spawn_blocking(move || {
                let outcome = match run_with_verified_content_bytes(
                    &fsio_cloned,
                    &full_path,
                    &expected,
                    Some(&task_cancel),
                    |bytes| {
                        analyze_audio_and_semantic_tone_single_pass_with_bytes(
                            &fsio_cloned,
                            &full_path,
                            bytes,
                            1024,
                            512,
                            Some(&model_arc),
                            &vocab_arc,
                            Some(task_cancel.clone()),
                        )
                    },
                ) {
                    Ok(Some(Some(out))) => match out.semantic_tone {
                        Some((_, prediction)) => FileAnalyzeOutcome::Ready(prediction),
                        None => FileAnalyzeOutcome::Skipped,
                    },
                    Ok(Some(None)) | Ok(None) => FileAnalyzeOutcome::Skipped,
                    Err(_) => FileAnalyzeOutcome::Failed,
                };
                drop(timeout_guard);
                drop(permit);
                (file_id, content_hash, content_size, source_uuid, outcome)
            });
        }
    }

    while let Some(res) = active_tasks.join_next().await {
        handle_completed_task!(res);
    }

    flush_semantic_tone_batch(
        main_db,
        &mut pending_writes,
        &model.sha256,
        vocab_version,
        mode,
        &mut analyzed,
        &mut skipped,
    )
    .await?;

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
    extraction_mode: String,
    vocab_version: String,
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
                let tones = serde_json::from_str::<HashMap<String, f64>>(&model.tones_json);
                let channels: HashMap<String, f64> =
                    serde_json::from_str(&model.channels_json).unwrap_or_default();
                let tags = serde_json::from_str::<HashMap<String, f64>>(&model.tags_json);
                // A row whose tones or tags do not parse is no data: `json_ok` says so, and is
                // not hidden by the empty maps below.
                let json_ok = tones.is_ok() && tags.is_ok();
                let (tones, tags) = (tones.unwrap_or_default(), tags.unwrap_or_default());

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
                    extraction_mode: ExtractionMode::parse(&model.extraction_mode),
                    vocab_version: model.vocab_version,
                    json_ok,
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
        media_analysis_semantic_tone::Column::ExtractionMode,
        media_analysis_semantic_tone::Column::VocabVersion,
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
            let tones = serde_json::from_str::<HashMap<String, f64>>(&row.tones_json);
            let channels: HashMap<String, f64> =
                serde_json::from_str(&row.channels_json).unwrap_or_default();
            let tags = serde_json::from_str::<HashMap<String, f64>>(&row.tags_json);
            let json_ok = tones.is_ok() && tags.is_ok();
            let (tones, tags) = (tones.unwrap_or_default(), tags.unwrap_or_default());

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
                extraction_mode: ExtractionMode::parse(&row.extraction_mode),
                vocab_version: row.vocab_version,
                json_ok,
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

const MAX_KNN_CACHE_ENTRIES: usize = 16;

type FileStamp = Option<(u64, u128)>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct KnnCacheKey {
    db_file: String,
    model_sha256: String,
    embedding_dim: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, FromQueryResult)]
struct KnnCacheSqlSignature {
    row_count: i64,
    min_file_id: i64,
    max_file_id: i64,
    sum_file_id: i64,
    max_row_id: i64,
    sum_row_id: i64,
    min_updated_at: String,
    max_updated_at: String,
    sum_source_size: i64,
    total_blob_bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct KnnCacheSignature {
    sql: KnnCacheSqlSignature,
    db_stamp: FileStamp,
    wal_stamp: FileStamp,
}

struct CachedKnnEntry {
    signature: KnnCacheSignature,
    knn: Arc<CalibratedKnn>,
    last_used: u64,
}

struct KnnCacheState {
    global_generation: u64,
    db_generations: HashMap<String, u64>,
    access_clock: u64,
    entries: HashMap<KnnCacheKey, CachedKnnEntry>,
}

fn knn_cache() -> &'static Mutex<KnnCacheState> {
    static CACHE: OnceLock<Mutex<KnnCacheState>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(KnnCacheState {
            global_generation: 0,
            db_generations: HashMap::new(),
            access_clock: 0,
            entries: HashMap::new(),
        })
    })
}

fn knn_build_locks() -> &'static Mutex<HashMap<KnnCacheKey, Arc<tokio::sync::Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<KnnCacheKey, Arc<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct KnnBuildLockGuard {
    key: KnnCacheKey,
    lock: Option<Arc<tokio::sync::Mutex<()>>>,
}

impl KnnBuildLockGuard {
    fn acquire(key: &KnnCacheKey) -> Self {
        let mut locks = knn_build_locks()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let lock = locks
            .entry(key.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        Self {
            key: key.clone(),
            lock: Some(lock),
        }
    }

    async fn lock(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        match self.lock.as_ref() {
            Some(mutex) => Some(mutex.lock().await),
            None => None,
        }
    }
}

impl Drop for KnnBuildLockGuard {
    fn drop(&mut self) {
        if let Some(lock) = self.lock.take() {
            drop(lock);
            let mut locks = knn_build_locks()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(existing) = locks.get(&self.key)
                && Arc::strong_count(existing) == 1
            {
                locks.remove(&self.key);
            }
        }
    }
}

#[cfg(test)]
fn knn_build_lock_contains(key: &KnnCacheKey) -> bool {
    let locks = knn_build_locks()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    locks.contains_key(key)
}

/// Clear all cached `CalibratedKnn` indices so subsequent queries rebuild from SQLite.
pub fn invalidate_semantic_tone_knn_cache() {
    let mut state = knn_cache().lock().unwrap_or_else(PoisonError::into_inner);
    state.global_generation = state.global_generation.wrapping_add(1);
    state.entries.clear();
}

/// Clear cached `CalibratedKnn` indices only for a specific SQLite database file path.
pub fn invalidate_semantic_tone_knn_cache_for_db(db_file: &str) {
    let mut state = knn_cache().lock().unwrap_or_else(PoisonError::into_inner);
    let gen_entry = state.db_generations.entry(db_file.to_owned()).or_insert(0);
    *gen_entry = gen_entry.wrapping_add(1);
    state.entries.retain(|k, _| k.db_file != db_file);
}

/// Clear cached `CalibratedKnn` indices for `main_db`'s underlying file when available,
/// falling back to global invalidation for in-memory connections.
pub(crate) async fn invalidate_semantic_tone_knn_cache_for_conn(main_db: &impl ConnectionTrait) {
    let db_file = query_db_file(main_db).await;
    if db_file.is_empty() {
        invalidate_semantic_tone_knn_cache();
    } else {
        invalidate_semantic_tone_knn_cache_for_db(&db_file);
    }
}

#[cfg(test)]
fn knn_cache_entry_count() -> usize {
    let state = knn_cache().lock().unwrap_or_else(PoisonError::into_inner);
    state.entries.len()
}

#[cfg(test)]
fn knn_cache_contains(db_file: &str, model_sha256: &str, embedding_dim: i32) -> bool {
    let key = KnnCacheKey {
        db_file: db_file.to_owned(),
        model_sha256: model_sha256.to_owned(),
        embedding_dim,
    };
    let state = knn_cache().lock().unwrap_or_else(PoisonError::into_inner);
    state.entries.contains_key(&key)
}

fn file_stamp(path: &Path) -> FileStamp {
    let meta = fs::metadata(path).ok()?;
    let len = meta.len();
    let modified_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((len, modified_nanos))
}

async fn query_db_file(main_db: &impl ConnectionTrait) -> String {
    let stmt = Statement::from_string(DbBackend::Sqlite, "PRAGMA database_list".to_owned());
    let Ok(rows) = main_db.query_all_raw(stmt).await else {
        return String::new();
    };
    for row in rows {
        if let Ok(name) = row.try_get::<String>("", "name")
            && name == "main"
        {
            return row.try_get::<String>("", "file").unwrap_or_default();
        }
    }
    String::new()
}

async fn query_knn_signature(
    main_db: &MainDbConnection,
    db_file: &str,
    model_sha256: &str,
    embedding_dim: i32,
) -> Result<KnnCacheSignature> {
    let db_stamp = file_stamp(Path::new(db_file));
    let wal_stamp = file_stamp(Path::new(&format!("{db_file}-wal")));
    let stmt = Statement::from_sql_and_values(
        DbBackend::Sqlite,
        r#"
        SELECT
            COUNT(*) AS row_count,
            COALESCE(MIN(ms.file_id), 0) AS min_file_id,
            COALESCE(MAX(ms.file_id), 0) AS max_file_id,
            CAST(COALESCE(TOTAL(ms.file_id), 0) AS INTEGER) AS sum_file_id,
            COALESCE(MAX(ms.id), 0) AS max_row_id,
            CAST(COALESCE(TOTAL(ms.id), 0) AS INTEGER) AS sum_row_id,
            COALESCE(MIN(ms.updated_at), '') AS min_updated_at,
            COALESCE(MAX(ms.updated_at), '') AS max_updated_at,
            CAST(COALESCE(TOTAL(ms.source_size), 0) AS INTEGER) AS sum_source_size,
            CAST(COALESCE(TOTAL(LENGTH(ms.embedding_blob)), 0) AS INTEGER) AS total_blob_bytes
        FROM media_analysis_semantic_tone AS ms
        INNER JOIN media_files AS mf ON mf.id = ms.file_id
        WHERE ms.analysis_version = ?
          AND ms.source_hash = mf.content_hash
          AND ms.source_size = mf.content_size
          AND ms.model_sha256 = ?
          AND ms.embedding_dim = ?
        "#,
        [
            CURRENT_ANALYSIS_VERSION.into(),
            model_sha256.to_owned().into(),
            embedding_dim.into(),
        ],
    );
    let sql = KnnCacheSqlSignature::find_by_statement(stmt)
        .one(main_db)
        .await?
        .context("Failed to compute Semantic Tone k-NN cache signature")?;
    Ok(KnnCacheSignature {
        sql,
        db_stamp,
        wal_stamp,
    })
}

async fn build_semantic_tone_knn(
    main_db: &MainDbConnection,
    model_sha256: &str,
    embedding_dim_i32: i32,
) -> Result<Arc<CalibratedKnn>> {
    let dim = usize::try_from(embedding_dim_i32).unwrap_or(0);
    let Some(expected_blob_bytes) = dim.checked_mul(4) else {
        return Ok(Arc::new(CalibratedKnn::from_flat(
            0,
            Vec::new(),
            Vec::new(),
        )));
    };
    let rows: Vec<(i32, i32, Vec<u8>)> = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_semantic_tone_condition())
        .filter(media_analysis_semantic_tone::Column::ModelSha256.eq(model_sha256))
        .filter(media_analysis_semantic_tone::Column::EmbeddingDim.eq(embedding_dim_i32))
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

    tokio::task::spawn_blocking(move || {
        let mut ids: Vec<u32> = Vec::with_capacity(rows.len());
        let mut vectors: Vec<f32> = Vec::with_capacity(rows.len().saturating_mul(dim));
        for (file_id, embedding_dim, embedding_blob) in rows {
            let Ok(id) = u32::try_from(file_id) else {
                continue;
            };
            let Ok(row_dim) = usize::try_from(embedding_dim) else {
                continue;
            };
            if row_dim != dim || embedding_blob.len() != expected_blob_bytes {
                continue;
            }
            let start = vectors.len();
            let mut valid = true;
            for &chunk in embedding_blob.as_chunks::<4>().0 {
                let v = f32::from_le_bytes(chunk);
                if !v.is_finite() {
                    valid = false;
                    break;
                }
                vectors.push(v);
            }
            if !valid {
                vectors.truncate(start);
                continue;
            }
            ids.push(id);
        }
        Arc::new(CalibratedKnn::from_flat(dim, ids, vectors))
    })
    .await
    .context("Semantic Tone k-NN build worker panicked")
}

/// Return a cached `Arc<CalibratedKnn>` for `(db_file, model_sha256, embedding_dim)` when its
/// SQLite metadata signature still matches, otherwise rebuild using `from_flat` under a
/// cancellation-safe per-key singleflight build lock.
/// In-memory SQLite DBs bypass the process-global cache entirely.
pub(crate) async fn get_or_build_semantic_tone_knn(
    main_db: &MainDbConnection,
    model_sha256: &str,
    embedding_dim_i32: i32,
) -> Result<Arc<CalibratedKnn>> {
    if embedding_dim_i32 <= 0 {
        return Ok(Arc::new(CalibratedKnn::from_flat(
            0,
            Vec::new(),
            Vec::new(),
        )));
    }

    let db_file = query_db_file(main_db).await;
    if db_file.is_empty() {
        return build_semantic_tone_knn(main_db, model_sha256, embedding_dim_i32).await;
    }

    let key = KnnCacheKey {
        db_file: db_file.clone(),
        model_sha256: model_sha256.to_owned(),
        embedding_dim: embedding_dim_i32,
    };

    // Always validate against the SQLite signature before serving a cached index so
    // same-tick / same-size in-place raw SQL or cross-connection mutations cannot serve stale data.
    let signature = query_knn_signature(main_db, &db_file, model_sha256, embedding_dim_i32).await?;
    {
        let mut state = knn_cache().lock().unwrap_or_else(PoisonError::into_inner);
        state.access_clock = state.access_clock.wrapping_add(1);
        let now = state.access_clock;
        if let Some(entry) = state.entries.get_mut(&key)
            && entry.signature == signature
        {
            entry.last_used = now;
            return Ok(Arc::clone(&entry.knn));
        }
    }

    // Cancellation-safe per-key singleflight build lock prevents thundering-herd rebuilds
    // for the same key while allowing independent keys to build concurrently.
    let build_lock = KnnBuildLockGuard::acquire(&key);
    let _guard = build_lock.lock().await;

    let signature = query_knn_signature(main_db, &db_file, model_sha256, embedding_dim_i32).await?;

    let (observed_global_gen, observed_db_gen) = {
        let mut state = knn_cache().lock().unwrap_or_else(PoisonError::into_inner);
        state.access_clock = state.access_clock.wrapping_add(1);
        let now = state.access_clock;
        if let Some(entry) = state.entries.get_mut(&key)
            && entry.signature == signature
        {
            entry.last_used = now;
            return Ok(Arc::clone(&entry.knn));
        }
        (
            state.global_generation,
            state.db_generations.get(&db_file).copied().unwrap_or(0),
        )
    };

    let knn = build_semantic_tone_knn(main_db, model_sha256, embedding_dim_i32).await?;

    let mut state = knn_cache().lock().unwrap_or_else(PoisonError::into_inner);
    let current_db_gen = state.db_generations.get(&db_file).copied().unwrap_or(0);
    if state.global_generation == observed_global_gen && current_db_gen == observed_db_gen {
        state.access_clock = state.access_clock.wrapping_add(1);
        let now = state.access_clock;
        if state.entries.len() >= MAX_KNN_CACHE_ENTRIES
            && !state.entries.contains_key(&key)
            && let Some(lru_key) = state
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone())
        {
            state.entries.remove(&lru_key);
        }
        state.entries.insert(
            key,
            CachedKnnEntry {
                signature,
                knn: Arc::clone(&knn),
                last_used: now,
            },
        );
    }
    Ok(knn)
}

/// Evaluate a Semantic Tone Tone+Operator DSL expression over all verified tracks, ranked descending.
pub async fn query_semantic_tone_dsl(
    main_db: &MainDbConnection,
    dsl_expr: &str,
    min_score: f64,
    limit: usize,
) -> Result<Vec<(i32, f64)>> {
    let ast = parse_dsl(dsl_expr).map_err(|e| anyhow::anyhow!("{e}"))?;
    let records =
        load_current_semantic_tone_records_scoped(main_db, None, ast.uses_embedding()).await?;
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
    let seed_row: Option<(String, i32)> = media_analysis_semantic_tone::Entity::find()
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
        ])
        .into_tuple::<(String, i32)>()
        .one(main_db)
        .await?;

    let (seed_model, seed_dim_i32) =
        seed_row.context("Seed file_id has no current Semantic Tone analysis")?;
    let seed = u32::try_from(seed_file_id).context("Invalid seed_file_id")?;
    let knn = get_or_build_semantic_tone_knn(main_db, &seed_model, seed_dim_i32).await?;

    tokio::task::spawn_blocking(move || -> Result<Vec<(u32, f32)>> {
        knn.nearest_by_id(seed, k, exclude_self)
            .context("Seed file_id has no current Semantic Tone analysis")
    })
    .await
    .context("Semantic Tone k-NN worker panicked")?
}

struct TagFrequencyVisitor<'a> {
    row_keys: &'a mut HashSet<String>,
}

impl<'de> serde::de::DeserializeSeed<'de> for TagFrequencyVisitor<'_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> std::result::Result<(), D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_map(self)
    }
}

impl<'de> serde::de::Visitor<'de> for TagFrequencyVisitor<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON object mapping qualified semantic tag keys to scores")
    }

    fn visit_map<A>(self, mut map: A) -> std::result::Result<(), A::Error>
    where
        A: serde::de::MapAccess<'de>,
    {
        while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
            let _ = map.next_value::<f64>()?;
            if let Some((kind, term)) = key.split_once(':')
                && matches!(kind, "mood" | "genre" | "instrument")
                && !term.is_empty()
                && !self.row_keys.contains(key.as_ref())
            {
                self.row_keys.insert(key.into_owned());
            }
        }
        Ok(())
    }
}

fn accumulate_tag_frequencies(
    tags_json: &str,
    row_keys: &mut HashSet<String>,
    counts: &mut HashMap<String, u32>,
) -> bool {
    row_keys.clear();
    let mut de = serde_json::Deserializer::from_str(tags_json);
    let parsed = serde::de::DeserializeSeed::deserialize(TagFrequencyVisitor { row_keys }, &mut de)
        .and_then(|()| de.end());
    if parsed.is_ok() {
        for key in row_keys.drain() {
            if let Some(count) = counts.get_mut(&key) {
                *count += 1;
            } else {
                counts.insert(key, 1);
            }
        }
        true
    } else {
        row_keys.clear();
        false
    }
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
        let mut counts: HashMap<String, u32> = HashMap::new();
        let mut row_keys: HashSet<String> = HashSet::new();
        for tags_json in tag_jsons {
            accumulate_tag_frequencies(&tags_json, &mut row_keys, &mut counts);
        }

        let mut out: Vec<(String, String, u32)> = counts
            .into_iter()
            .filter_map(|(key, count)| {
                let (kind, term) = key.split_once(':')?;
                Some((kind.to_owned(), term.to_owned(), count))
            })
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

/// What the lab shows of a song's Semantic Tone row: the 6 tone axes, the 13 channels with the
/// name and threshold the mix stations use, and the stored tags. Only a current `full_285d` row
/// of the default vocabulary is read (the tags of another vocabulary do not mean these names).
#[derive(Debug, Clone, PartialEq)]
pub struct SongTone {
    /// In the order of the tone axes, those the row has.
    pub tones: Vec<(String, f64)>,
    /// In the order of the channels, those the row has.
    pub channels: Vec<SongToneChannel>,
    /// As stored (`mood:…`, `genre:…`, `instrument:…`), the likeliest first, ties by name. The
    /// `vocal` alias is left out: it is `instrument:vocals` again.
    pub tags: Vec<(String, f64)>,
    /// Whether the row is of the model the prior calibration was fitted on.
    pub calibrated_model: bool,
}

/// One channel of a [`SongTone`]: its score, and the name and threshold the mix stations use.
#[derive(Debug, Clone, PartialEq)]
pub struct SongToneChannel {
    pub slug: String,
    pub name: String,
    /// A mood channel (the others are times of day).
    pub mood: bool,
    pub score: f64,
    pub threshold: f64,
}

/// The [`SongTone`] of a row's JSON and its mode, vocabulary and model, or none: another mode or
/// vocabulary, or nothing in it that parses (a value that is not finite is left out).
/// It reads item by item, for display; the prior of the same row is all or nothing (see
/// [`semantic_prior_from_json`]).
pub fn song_tone_of(
    tones_json: &str,
    channels_json: &str,
    tags_json: &str,
    extraction_mode: &str,
    vocab_version: &str,
    model_sha256: &str,
) -> Option<SongTone> {
    if ExtractionMode::parse(extraction_mode) != ExtractionMode::Full285d
        || vocab_version != default_vocab_fingerprint()
    {
        return None;
    }
    // Item by item: one `null` or a string in the object must not take the others with it.
    let parse = |json: &str| -> HashMap<String, f64> {
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(json)
        else {
            return HashMap::new();
        };
        map.into_iter()
            .filter_map(|(name, v)| Some((name, v.as_f64().filter(|v| v.is_finite())?)))
            .collect()
    };
    let (tones, channels, tags) = (parse(tones_json), parse(channels_json), parse(tags_json));
    let tones: Vec<(String, f64)> = TONE_NAMES
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), *tones.get(*name)?)))
        .collect();
    let channels: Vec<SongToneChannel> = SEMANTIC_TONE_CHANNELS
        .iter()
        .filter_map(|spec| {
            Some(SongToneChannel {
                slug: spec.slug.to_owned(),
                name: spec.display_name.to_owned(),
                mood: matches!(spec.category, semantic_tone::ChannelCategory::Mood),
                score: *channels.get(spec.slug)?,
                threshold: spec.threshold,
            })
        })
        .collect();
    let mut tags: Vec<(String, f64)> = tags.into_iter().filter(|(k, _)| k != "vocal").collect();
    tags.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if tones.is_empty() && channels.is_empty() && tags.is_empty() {
        return None;
    }
    Some(SongTone {
        tones,
        channels,
        tags,
        calibrated_model: model_sha256 == CALIBRATED_MODEL_SHA256,
    })
}

/// The [`SongTone`] of `file_id`, or none: no current full row, another vocabulary, or JSON that
/// does not parse. One row, without the embedding.
pub async fn load_song_tone(db: &impl ConnectionTrait, file_id: i32) -> Result<Option<SongTone>> {
    use media_analysis_semantic_tone::Column;
    let row = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_full_semantic_tone_condition())
        .filter(Column::FileId.eq(file_id))
        .select_only()
        .columns([
            Column::TonesJson,
            Column::ChannelsJson,
            Column::TagsJson,
            Column::ExtractionMode,
            Column::VocabVersion,
            Column::ModelSha256,
        ])
        .into_tuple::<(String, String, String, String, String, String)>()
        .one(db)
        .await?;
    Ok(row.and_then(|(tones, channels, tags, mode, vocab, model)| {
        song_tone_of(&tones, &channels, &tags, &mode, &vocab, &model)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_row(tags: &str) -> Option<SongTone> {
        song_tone_of(
            r#"{"valence":0.6,"arousal":0.4,"energy":0.5,"danceability":0.3,"acousticness":0.9,"instrumentalness":0.1}"#,
            r#"{"relax":0.7,"night":0.2,"energetic":0.1}"#,
            tags,
            ExtractionMode::FULL_285D,
            default_vocab_fingerprint(),
            CALIBRATED_MODEL_SHA256,
        )
    }

    #[test]
    fn song_tone_of_a_full_row_lists_axes_channels_and_tags() {
        let tone =
            full_row(r#"{"genre:jazz":0.4,"instrument:piano":0.9,"mood:calm":0.4}"#).unwrap();
        let axes: Vec<&str> = tone.tones.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(axes, TONE_NAMES);
        // Only the channels the row has, in the order of the channel table.
        let slugs: Vec<&str> = tone.channels.iter().map(|c| c.slug.as_str()).collect();
        let want: Vec<&str> = SEMANTIC_TONE_CHANNELS
            .iter()
            .map(|c| c.slug)
            .filter(|s| ["relax", "night", "energetic"].contains(s))
            .collect();
        assert_eq!(slugs, want);
        let relax = tone.channels.iter().find(|c| c.slug == "relax").unwrap();
        assert!(relax.mood && relax.score == 0.7 && relax.threshold > 0.0);
        assert!(
            !tone
                .channels
                .iter()
                .find(|c| c.slug == "night")
                .unwrap()
                .mood
        );
        // The likeliest first, equals by name.
        let tags: Vec<&str> = tone.tags.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(tags, ["instrument:piano", "genre:jazz", "mood:calm"]);
        assert!(tone.calibrated_model);
    }

    #[test]
    fn no_song_tone_for_another_mode_or_vocabulary() {
        let json = r#"{"valence":0.6}"#;
        let of = |mode: &str, vocab: &str| song_tone_of(json, "{}", "{}", mode, vocab, "m");
        assert!(of(ExtractionMode::FULL_285D, default_vocab_fingerprint()).is_some());
        assert!(of(ExtractionMode::FALLBACK_61D, default_vocab_fingerprint()).is_none());
        assert!(of(ExtractionMode::UNKNOWN, default_vocab_fingerprint()).is_none());
        assert!(of(ExtractionMode::FULL_285D, "another").is_none());
        let other_model = of(ExtractionMode::FULL_285D, default_vocab_fingerprint()).unwrap();
        assert!(!other_model.calibrated_model);
    }

    #[test]
    fn no_song_tone_for_json_that_does_not_parse() {
        let none = song_tone_of(
            "nope",
            "[1]",
            "",
            ExtractionMode::FULL_285D,
            default_vocab_fingerprint(),
            CALIBRATED_MODEL_SHA256,
        );
        assert_eq!(none, None);
        let tone = full_row(r#"{"mood:calm":1e999}"#).unwrap();
        assert!(
            tone.tags.is_empty(),
            "a value that is not finite is left out"
        );
        // A `null` or a string beside valid items leaves out only itself.
        let tone =
            full_row(r#"{"mood:calm":null,"mood:happy":0.4,"genre:rock":"x","genre:jazz":0.7}"#)
                .unwrap();
        let mut tags = tone.tags.clone();
        tags.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            tags,
            [
                ("genre:jazz".to_owned(), 0.7),
                ("mood:happy".to_owned(), 0.4)
            ]
        );
    }

    #[test]
    fn the_vocal_alias_is_left_out() {
        let tone = full_row(r#"{"vocal":0.8,"instrument:vocals":0.8}"#).unwrap();
        assert_eq!(tone.tags, [("instrument:vocals".to_owned(), 0.8)]);
    }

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

    async fn open_memory_migrated_db() -> MainDbConnection {
        use sea_orm::{ConnectOptions, Database};
        use sea_orm_migration::MigratorTrait;

        let mut opts = ConnectOptions::new("sqlite::memory:");
        opts.max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None);
        let db = Database::connect(opts).await.unwrap();
        migration::Migrator::up(&db, None).await.unwrap();
        db
    }

    async fn insert_test_track_with_tone(
        db: &MainDbConnection,
        id: i32,
        hash: &str,
        bpm: f64,
        energy: f64,
        tag_json: &str,
        embedding: Vec<f32>,
    ) {
        use sea_orm::ActiveValue::Set;
        let uuid = format!("uuid-{id}");
        media_files::Entity::insert(media_files::ActiveModel {
            id: Set(id),
            source_uuid: Set(uuid.clone()),
            file_name: Set(format!("track_{id}.flac")),
            directory: Set("/music".to_owned()),
            extension: Set("flac".to_owned()),
            file_hash: Set(hash.to_owned()),
            content_hash: Set(Some(hash.to_owned())),
            content_size: Set(Some(1000 + i64::from(id))),
            last_modified: Set("2026-01-01T00:00:00Z".to_owned()),
            sample_rate: Set(44_100),
            duration: Set(rust_decimal::Decimal::from(180)),
            local_available: Set(true),
            ..Default::default()
        })
        .exec(db)
        .await
        .unwrap();

        let pred = SemanticToneFilePrediction {
            bpm,
            bpm_confidence: 0.9,
            feel_hz: 2.0,
            key_id: 0,
            tones: HashMap::from([("energy".to_owned(), energy), ("valence".to_owned(), 0.5)]),
            channels: HashMap::from([("morning".to_owned(), energy)]),
            tags: serde_json::from_str(tag_json).unwrap(),
            embedding,
        };
        let wrote = upsert_semantic_tone_prediction(
            db,
            id,
            hash,
            1000 + i64::from(id),
            &uuid,
            "model-u08",
            &pred,
        )
        .await
        .unwrap();
        assert!(wrote);
    }

    #[tokio::test]
    async fn dsl_without_embedding_matches_full_load_bit_exact() {
        let db = open_memory_migrated_db().await;
        insert_test_track_with_tone(
            &db,
            1,
            "h1",
            120.0,
            0.8,
            r#"{"mood:happy":0.9,"genre:electronic":0.7}"#,
            vec![1.0, 0.0, 0.0, 0.0],
        )
        .await;
        insert_test_track_with_tone(
            &db,
            2,
            "h2",
            92.0,
            0.3,
            r#"{"mood:calm":0.85,"genre:ambient":0.8}"#,
            vec![0.0, 1.0, 0.0, 0.0],
        )
        .await;
        insert_test_track_with_tone(
            &db,
            3,
            "h3",
            128.0,
            0.65,
            r#"{"mood:happy":0.5,"genre:pop":0.6}"#,
            vec![0.7, 0.7, 0.0, 0.0],
        )
        .await;

        let full_records = load_current_semantic_tone_records_scoped(&db, None, true)
            .await
            .unwrap();
        for dsl in [
            "RANGE(bpm, 110, 135, 10)",
            "AND(GAUSS(energy, 0.7, 0.25), TAG(\"happy\", \"mood\"))",
            "OR(CHANNEL(\"morning\"), TAG(\"ambient\", \"genre\"))",
        ] {
            let ast = parse_dsl(dsl).unwrap();
            assert!(!ast.uses_embedding());
            let mut want: Vec<(i32, f64)> = full_records
                .iter()
                .map(|r| {
                    (
                        r.file_id,
                        evaluate_dsl(&ast, &r.as_track_context()).unwrap(),
                    )
                })
                .filter(|(_, s)| *s >= 0.0)
                .collect();
            want.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

            let got = query_semantic_tone_dsl(&db, dsl, 0.0, 10).await.unwrap();
            assert_eq!(got.len(), want.len(), "len mismatch for {dsl}");
            for ((gid, gs), (wid, ws)) in got.iter().zip(want.iter()) {
                assert_eq!(gid, wid, "id mismatch for {dsl}");
                assert_eq!(gs.to_bits(), ws.to_bits(), "score mismatch for {dsl}");
            }
        }

        // Embedding DSL must report uses_embedding() == true and still error cleanly without prototypes.
        let sim_dsl = "SIM(\"warm\")";
        assert!(parse_dsl(sim_dsl).unwrap().uses_embedding());
        assert!(
            query_semantic_tone_dsl(&db, sim_dsl, 0.0, 10)
                .await
                .is_err()
        );
    }

    async fn open_file_migrated_db(path: &Path) -> MainDbConnection {
        use sea_orm::{ConnectOptions, Database};
        use sea_orm_migration::MigratorTrait;

        let url = format!("sqlite://{}?mode=rwc", path.display());
        let mut opts = ConnectOptions::new(url);
        opts.max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None);
        let db = Database::connect(opts).await.unwrap();
        migration::Migrator::up(&db, None).await.unwrap();
        db
    }

    #[tokio::test]
    async fn knn_cache_hits_invalidates_and_isolates_multiple_dbs() {
        let dir = tempfile::tempdir().unwrap();
        let db_a = open_file_migrated_db(&dir.path().join("db_a.sqlite")).await;
        let db_b = open_file_migrated_db(&dir.path().join("db_b.sqlite")).await;

        // Populate db_a: track 1 is closest to track 2.
        insert_test_track_with_tone(&db_a, 1, "a1", 120.0, 0.5, "{}", vec![1.0, 0.0, 0.0, 0.0])
            .await;
        insert_test_track_with_tone(&db_a, 2, "a2", 120.0, 0.5, "{}", vec![0.99, 0.1, 0.0, 0.0])
            .await;
        insert_test_track_with_tone(&db_a, 3, "a3", 120.0, 0.5, "{}", vec![0.0, 1.0, 0.0, 0.0])
            .await;

        // Populate db_b with identical IDs/hashes/sizes/counts, but flipped embeddings: track 1 is closest to track 3.
        insert_test_track_with_tone(&db_b, 1, "a1", 120.0, 0.5, "{}", vec![1.0, 0.0, 0.0, 0.0])
            .await;
        insert_test_track_with_tone(&db_b, 2, "a2", 120.0, 0.5, "{}", vec![0.0, 1.0, 0.0, 0.0])
            .await;
        insert_test_track_with_tone(&db_b, 3, "a3", 120.0, 0.5, "{}", vec![0.99, 0.1, 0.0, 0.0])
            .await;

        let knn_a1 = get_or_build_semantic_tone_knn(&db_a, "model-u08", 4)
            .await
            .unwrap();
        let knn_a2 = get_or_build_semantic_tone_knn(&db_a, "model-u08", 4)
            .await
            .unwrap();
        assert!(
            Arc::ptr_eq(&knn_a1, &knn_a2),
            "repeated calls on unchanged db_a must hit Arc cache"
        );

        let rec_a = recommend_semantic_tone_knn(&db_a, 1, 2, true)
            .await
            .unwrap();
        let rec_b = recommend_semantic_tone_knn(&db_b, 1, 2, true)
            .await
            .unwrap();
        assert_eq!(rec_a[0].0, 2, "db_a must rank track 2 nearest to track 1");
        assert_eq!(rec_b[0].0, 3, "db_b must rank track 3 nearest to track 1");

        // Update track 3 in db_a to match track 1 closely; upsert must invalidate cache.
        let flipped_pred = SemanticToneFilePrediction {
            bpm: 120.0,
            bpm_confidence: 0.9,
            feel_hz: 2.0,
            key_id: 0,
            tones: HashMap::from([("energy".to_owned(), 0.5)]),
            channels: HashMap::new(),
            tags: HashMap::new(),
            embedding: vec![1.0, 0.0, 0.0, 0.0],
        };
        let wrote = upsert_semantic_tone_prediction(
            &db_a,
            3,
            "a3",
            1003,
            "uuid-3",
            "model-u08",
            &flipped_pred,
        )
        .await
        .unwrap();
        assert!(wrote);
        let rec_a_after_upsert = recommend_semantic_tone_knn(&db_a, 1, 2, true)
            .await
            .unwrap();
        assert_eq!(
            rec_a_after_upsert[0].0, 3,
            "cache must invalidate after upsert so track 3 becomes nearest"
        );

        // In-place raw SQL UPDATE of embedding_blob with same byte length and unchanged metadata columns
        // must immediately (zero sleep) invalidate the cached entry without serving stale data.
        let knn_before_inplace = get_or_build_semantic_tone_knn(&db_a, "model-u08", 4)
            .await
            .unwrap();
        let orthogonal_blob = pack_f32_blob(&[0.0, 1.0, 0.0, 0.0]).unwrap();
        db_a.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE media_analysis_semantic_tone SET embedding_blob = ? WHERE file_id = ?",
            [orthogonal_blob.into(), 3_i32.into()],
        ))
        .await
        .unwrap();
        let knn_after_inplace = get_or_build_semantic_tone_knn(&db_a, "model-u08", 4)
            .await
            .unwrap();
        assert!(
            !Arc::ptr_eq(&knn_before_inplace, &knn_after_inplace),
            "in-place raw SQL BLOB UPDATE must immediately invalidate cache"
        );
        let rec_a_after_inplace = recommend_semantic_tone_knn(&db_a, 1, 2, true)
            .await
            .unwrap();
        assert_eq!(
            rec_a_after_inplace[0].0, 2,
            "after in-place UPDATE of track 3 to orthogonal vector, track 2 must rank nearest"
        );

        // Delete track 3 via raw SQL (testing signature invalidation without explicit helper).
        media_analysis_semantic_tone::Entity::delete_many()
            .filter(media_analysis_semantic_tone::Column::FileId.eq(3))
            .exec(&db_a)
            .await
            .unwrap();
        let rec_a_after_delete = recommend_semantic_tone_knn(&db_a, 1, 2, true)
            .await
            .unwrap();
        assert_eq!(
            rec_a_after_delete
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            vec![2],
            "cache signature must detect raw SQL deletion of track 3"
        );
    }

    #[tokio::test]
    async fn knn_cache_per_db_invalidation_keeps_other_db_warm() {
        let dir = tempfile::tempdir().unwrap();
        let db_a = open_file_migrated_db(&dir.path().join("iso_a.sqlite")).await;
        let db_b = open_file_migrated_db(&dir.path().join("iso_b.sqlite")).await;

        insert_test_track_with_tone(&db_a, 1, "a1", 120.0, 0.5, "{}", vec![1.0, 0.0, 0.0, 0.0])
            .await;
        insert_test_track_with_tone(&db_b, 1, "b1", 120.0, 0.5, "{}", vec![0.0, 1.0, 0.0, 0.0])
            .await;

        let knn_a1 = get_or_build_semantic_tone_knn(&db_a, "model-iso", 4)
            .await
            .unwrap();
        let knn_b1 = get_or_build_semantic_tone_knn(&db_b, "model-iso", 4)
            .await
            .unwrap();

        invalidate_semantic_tone_knn_cache_for_conn(&db_a).await;

        let knn_a2 = get_or_build_semantic_tone_knn(&db_a, "model-iso", 4)
            .await
            .unwrap();
        let knn_b2 = get_or_build_semantic_tone_knn(&db_b, "model-iso", 4)
            .await
            .unwrap();

        assert!(
            !Arc::ptr_eq(&knn_a1, &knn_a2),
            "db_a must rebuild after per-db invalidation"
        );
        assert!(
            Arc::ptr_eq(&knn_b1, &knn_b2),
            "db_b must remain cached when only db_a is invalidated"
        );
    }

    #[tokio::test]
    async fn knn_cache_lru_evicts_oldest_not_all() {
        let dir = tempfile::tempdir().unwrap();
        let db = open_file_migrated_db(&dir.path().join("lru.sqlite")).await;
        let db_file = query_db_file(&db).await;

        invalidate_semantic_tone_knn_cache();
        for i in 0..MAX_KNN_CACHE_ENTRIES {
            let model = format!("lru-model-{i}");
            let _ = get_or_build_semantic_tone_knn(&db, &model, 4)
                .await
                .unwrap();
        }
        assert_eq!(knn_cache_entry_count(), MAX_KNN_CACHE_ENTRIES);

        // Touch model 0 so model 1 becomes the least recently used entry.
        let _ = get_or_build_semantic_tone_knn(&db, "lru-model-0", 4)
            .await
            .unwrap();

        // Inserting one more model must evict only lru-model-1.
        let _ = get_or_build_semantic_tone_knn(&db, "lru-model-new", 4)
            .await
            .unwrap();
        assert_eq!(knn_cache_entry_count(), MAX_KNN_CACHE_ENTRIES);
        assert!(knn_cache_contains(&db_file, "lru-model-0", 4));
        assert!(!knn_cache_contains(&db_file, "lru-model-1", 4));
        assert!(knn_cache_contains(&db_file, "lru-model-new", 4));
    }

    #[tokio::test]
    async fn knn_cache_singleflight_builds_identical_arc_under_concurrency() {
        let dir = tempfile::tempdir().unwrap();
        let db = open_file_migrated_db(&dir.path().join("sf.sqlite")).await;
        insert_test_track_with_tone(&db, 1, "s1", 120.0, 0.5, "{}", vec![1.0, 0.0, 0.0, 0.0]).await;
        insert_test_track_with_tone(&db, 2, "s2", 120.0, 0.5, "{}", vec![0.0, 1.0, 0.0, 0.0]).await;

        let mut handles = Vec::new();
        for _ in 0..8 {
            let db_clone = db.clone();
            handles.push(tokio::spawn(async move {
                get_or_build_semantic_tone_knn(&db_clone, "model-sf", 4)
                    .await
                    .unwrap()
            }));
        }
        let mut results = Vec::new();
        for h in handles {
            results.push(h.await.unwrap());
        }
        let first = &results[0];
        for other in &results[1..] {
            assert!(
                Arc::ptr_eq(first, other),
                "concurrent cold callers for the same key must share a single built Arc"
            );
        }
    }

    #[tokio::test]
    async fn knn_build_lock_guard_cleans_up_on_drop_and_cancel() {
        let key = KnnCacheKey {
            db_file: "/tmp/cancel-test.sqlite".to_owned(),
            model_sha256: "model-cancel".to_owned(),
            embedding_dim: 4,
        };
        assert!(!knn_build_lock_contains(&key));

        let holder = KnnBuildLockGuard::acquire(&key);
        let holder_mutex = holder.lock().await;
        assert!(knn_build_lock_contains(&key));

        let waiter_key = key.clone();
        let timed = tokio::time::timeout(std::time::Duration::from_millis(10), async move {
            let waiter = KnnBuildLockGuard::acquire(&waiter_key);
            let _waiter_guard = waiter.lock().await;
        })
        .await;
        assert!(timed.is_err(), "waiter must block while holder owns lock");
        // Waiter future was dropped on timeout; holder still owns the lock entry.
        assert!(knn_build_lock_contains(&key));

        drop(holder_mutex);
        drop(holder);
        assert!(
            !knn_build_lock_contains(&key),
            "dropping cancelled waiter and holder must prune lock map entry"
        );
    }

    #[test]
    fn streaming_tag_frequency_visitor_matches_hashmap_parse() {
        let samples = vec![
            r#"{"mood:calm":0.9,"genre:rock":0.8,"instrument:guitar":0.7,"other:ignored":1.0,"mood:":0.5}"#,
            r#"{"mood:calm":0.4,"genre:jazz":0.6,"instrument:piano\u0020solo":0.5}"#,
            // Duplicate keys within a single track must be counted only once.
            r#"{"mood:calm":0.2,"mood:calm":0.95,"genre:ambient":0.7}"#,
            // Mid-object malformed JSON must leave zero partial mutations.
            r#"{"mood:partial_should_not_count":0.9,"genre:broken":}"#,
            // Non-numeric value must reject the entire row atomically.
            r#"{"mood:non_numeric_before":0.9,"genre:bad":"not-a-number"}"#,
            // Trailing garbage after closing brace must reject the entire row atomically.
            r#"{"mood:trailing_garbage":0.9} trailing"#,
            r#"not-valid-json"#,
            r#"{}"#,
        ];

        let mut stream_counts: HashMap<String, u32> = HashMap::new();
        let mut row_keys: HashSet<String> = HashSet::new();
        for s in &samples {
            accumulate_tag_frequencies(s, &mut row_keys, &mut stream_counts);
        }

        let mut ref_counts: HashMap<String, u32> = HashMap::new();
        for s in &samples {
            let Ok(map) = serde_json::from_str::<HashMap<String, f64>>(s) else {
                continue;
            };
            for key in map.keys() {
                if let Some((kind, term)) = key.split_once(':')
                    && matches!(kind, "mood" | "genre" | "instrument")
                    && !term.is_empty()
                {
                    *ref_counts.entry(key.clone()).or_insert(0) += 1;
                }
            }
        }

        assert_eq!(stream_counts, ref_counts);
        assert_eq!(stream_counts.get("mood:calm"), Some(&3));
        assert_eq!(stream_counts.get("genre:ambient"), Some(&1));
        assert!(!stream_counts.contains_key("mood:partial_should_not_count"));
        assert!(!stream_counts.contains_key("mood:non_numeric_before"));
        assert!(!stream_counts.contains_key("mood:trailing_garbage"));
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    use chart_analyzer::compat_v1::{CollectRows, Extractor};
    use std::f32::consts::TAU;

    fn song(seconds: f64) -> Vec<f32> {
        let n = (seconds * 22_050.0) as usize;
        let mut seed = 99u64;
        (0..n)
            .map(|i| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let noise = ((seed >> 40) as f32 / (1u64 << 24) as f32) - 0.5;
                let t = i as f32 / 22_050.0;
                0.3 * (t * 440.0 * TAU).sin() + 0.2 * (t * 3500.0 * TAU).sin() + 0.1 * noise
            })
            .collect()
    }

    /// What the stream folds of the rows is what the accumulator folds of the same rows kept whole.
    #[test]
    fn the_stream_folds_the_coarse_rows_as_the_accumulator_does() {
        let x = song(9.0);
        let mut collect = Extractor::with_sink(CollectRows::default());
        for c in x.chunks(4096) {
            collect.push(c);
        }
        let (_, rows) = collect.finish();
        assert!(rows.rows.len() > 100);
        let mut want = StreamingV2Accumulator::new();
        want.push_pcm_22k(&x);
        for row in &rows.rows {
            want.push_coarse_frame(row);
        }
        for chunk in [1000usize, 4096, 22_050 * 20] {
            let mut s = Semantic285Stream::new();
            for c in x.chunks(chunk) {
                s.push(c);
            }
            assert_eq!(s.sample_count(), x.len() as u64);
            let (_, streamed) = s.finish();
            let bits = |v: [f32; 14]| v.map(f32::to_bits);
            assert_eq!(
                bits(streamed.streaming.spectral_contrast_14()),
                bits(want.spectral_contrast_14()),
                "chunk {chunk}"
            );
            assert_eq!(
                streamed.streaming.pcm_peak_and_rms(),
                want.pcm_peak_and_rms(),
                "chunk {chunk}"
            );
        }
        // No samples: nothing streamed.
        let (_, streamed) = Semantic285Stream::new().finish();
        assert_eq!(streamed.streaming.sample_count(), 0);
    }

    #[test]
    fn the_stream_assembles_the_same_vector_whatever_the_chunking() {
        let x = song(6.0);
        let rune_61 = [0.1f32; 61];
        let vector = |chunk: usize| {
            let mut s = Semantic285Stream::new();
            for c in x.chunks(chunk) {
                s.push(c);
            }
            let (extract, streamed) = s.finish();
            assemble_285_from_extract(&rune_61, &streamed, &extract).vector
        };
        let a = vector(333);
        let b = vector(22_050 * 10);
        assert!(a.iter().zip(&b).all(|(p, q)| p.to_bits() == q.to_bits()));
    }
}
