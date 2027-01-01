//! The shared runtime resolver of a track's semantic prior : which prior the
//! chart analysis of a file may use, and a key that names what the prior depends on so that a
//! retained chart made without it (or with another one) can be told stale.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use chart_analyzer::SemanticPrior;
use fsio::FsIo;
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, JoinType, QueryFilter, QuerySelect, RelationTrait,
};
use semantic_tone::default_vocab;
use seq_macro::seq;

use crate::actions::analysis::current_analysis_condition;
use crate::actions::semantic_tone::{
    CALIBRATED_MODEL_SHA256, ExtractionMode, PRIOR_CALIBRATION_VERSION, SongTone,
    current_full_semantic_tone_condition, decode_and_predict_285, default_vocab_fingerprint,
    resolve_default_model, semantic_prior_from_json, semantic_prior_from_prediction, song_tone_of,
};
use crate::entities::{media_analysis, media_analysis_semantic_tone, media_files};

/// Whether the quantisation of Tier 2 (a 285-D prediction made from the stored `rune_61` row, whose
/// values went through `Decimal`) is shown to change nothing. It was measured on real audio: no
/// thresholded tag set and no prior changed on 100 dev tracks (offline) and 40 tracks through SQLite
/// (`tier2_decimal_quantisation_keeps_thresholded_predictions`). That test needs the model weights
/// (Git LFS) and the eval audio; a checkout without them skips it, so CI without LFS does not
/// re-check this. This records a fact; it does not turn Tier 2 on, see [`TIER2_RUNTIME_ENABLED`].
pub const TIER2_QUANTIZATION_VERIFIED: bool = true;

/// Whether the runtime resolver may use Tier 2. It is **off**: the app scan writes only
/// `fallback_61d` rows, so Tier 2 would apply to nearly every track, at about twice the CPU of the
/// chart analysis and 4 to 6 times its peak memory (up to 347 MB on a 12 min track), and its result is
/// not stored. Neither fits the +2 % backend budget. Turning it on needs the 285-D row to be written
/// in the background (then it is Tier 1) or the decode to be shared with the scan.
pub const TIER2_RUNTIME_ENABLED: bool = false;

/// Whether the runtime resolver reads semantic priors at all. On the development tracks the `None`
/// protocol is byte-identical to the base and the `Some` protocol has no drum-cell regression, the
/// no-drum cells gain, and the Tier 1 cost is within +2 % (an end-to-end SQLite measurement).
/// That budget holds for Tier 1 only. The held-out tracks have one drum-tagged track that fails the
/// event-keeping gate, so this switch is a product call. While it is `false`, [`resolve_semantic_prior`] returns the pure signal analysis (still
/// keyed by the file's content). The tiers are tested through [`resolve_semantic_prior_with`].
pub const PRIOR_RUNTIME_ENABLED: bool = true;

/// Which way a prior was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriorTier {
    /// A current `full_285d` row of this content: no audio was decoded.
    Cached285d,
    /// A 285-D prediction made now from a complete, current `media_analysis` row.
    OnTheFly285d,
    /// No prior: not analysed, no model, an `unknown` or `fallback_61d` row, a stale or
    /// incomplete row, or JSON that does not parse. The analysis is the pure signal's.
    PureDsp,
}

/// A track's resolved semantic prior and what it was made from.
#[derive(Debug, Clone)]
pub struct ResolvedSemanticPrior {
    pub prior: Option<SemanticPrior>,
    /// Names what the prior depends on: the content (hash and size), the extraction mode, the
    /// model, the vocabulary and the calibration version; empty with no prior. A retained chart
    /// made with another key is stale.
    pub prior_key: String,
    pub tier: PriorTier,
    /// The song's Semantic Tone, read from the same row as the prior in Tier 1 (the lab shows
    /// it). Only meaningful where `tone_read` is set; unset when the row was not read (no
    /// content hash, the prior switched off), so that a caller that wants the tone reads it itself.
    pub song_tone: Option<SongTone>,
    pub tone_read: bool,
}

impl ResolvedSemanticPrior {
    /// No prior and no known content: the pure signal analysis, and an empty key.
    pub fn pure_dsp() -> Self {
        Self {
            prior: None,
            prior_key: String::new(),
            tier: PriorTier::PureDsp,
            song_tone: None,
            tone_read: false,
        }
    }

    /// No prior for the content `(content_hash, content_size)`: the key still names the content,
    /// so that a retained chart of another content (or one made before the content was known)
    /// is not taken for this one.
    pub fn pure_dsp_of(content_hash: &str, content_size: i64) -> Self {
        Self {
            prior: None,
            prior_key: format!("t3|{content_hash}|{content_size}"),
            tier: PriorTier::PureDsp,
            song_tone: None,
            tone_read: false,
        }
    }
}

/// The prior key of a row (see [`ResolvedSemanticPrior::prior_key`]).
pub fn semantic_prior_key(
    tier: &str,
    content_hash: &str,
    content_size: i64,
    mode: ExtractionMode,
    model_sha256: &str,
    vocab_version: &str,
) -> String {
    format!(
        "{tier}|{content_hash}|{content_size}|{}|{model_sha256}|{vocab_version}|{PRIOR_CALIBRATION_VERSION}",
        mode.as_str()
    )
}

/// The 61-D `rune_61` vector of a `media_analysis` row, or `None` when any of its 61 values is
/// missing (NULL) or not finite: unlike `AggregatedAnalysisResult::from`, a missing value is not
/// read as 0.
pub fn complete_rune_61(m: &media_analysis::Model) -> Option<[f32; 61]> {
    use rust_decimal::prelude::ToPrimitive;
    let mut v: Vec<Option<rust_decimal::Decimal>> = vec![
        m.rms,
        m.zcr,
        m.energy,
        m.spectral_centroid,
        m.spectral_flatness,
        m.spectral_slope,
        m.spectral_rolloff,
        m.spectral_spread,
        m.spectral_skewness,
        m.spectral_kurtosis,
    ];
    seq!(N in 0..12 { v.push(m.chroma~N); });
    v.push(m.perceptual_spread);
    v.push(m.perceptual_sharpness);
    seq!(N in 0..24 { v.push(m.perceptual_loudness~N); });
    seq!(N in 0..13 { v.push(m.mfcc~N); });
    let floats: Vec<f32> = v
        .into_iter()
        .map(|d| d.and_then(|d| d.to_f64()).map(|x| x as f32))
        .collect::<Option<Vec<f32>>>()?;
    let out: [f32; 61] = floats.try_into().ok()?;
    out.iter().all(|x| x.is_finite()).then_some(out)
}

/// The semantic prior of the file `file` (at `audio_path`), in three tiers:
///
/// 1. A current `full_285d` row of this content (its `source_hash`/`source_size` are the file's
///    `content_hash`/`content_size`): the prior of the row, no audio decoded.
/// 2. Only when [`TIER2_QUANTIZATION_VERIFIED`] and [`TIER2_RUNTIME_ENABLED`]: a complete, current `media_analysis` row, the
///    default model and a file to decode: a 285-D prediction made now from the stored 61-D summary.
/// 3. Anything else, `None`: the pure signal analysis.
///
/// A streamed track (no file) never gets here; the caller passes `None`.
///
/// While [`PRIOR_RUNTIME_ENABLED`] is `false` this is always the pure signal analysis.
pub async fn resolve_semantic_prior(
    db: &impl ConnectionTrait,
    fsio: &FsIo,
    file: &media_files::Model,
    audio_path: &Path,
) -> Result<ResolvedSemanticPrior> {
    resolve_semantic_prior_with(db, fsio, file, audio_path, PRIOR_RUNTIME_ENABLED).await
}

/// [`resolve_semantic_prior`] with the switch given: `enabled == false` is the pure signal
/// analysis keyed by the file's content. Tier 2 follows [`TIER2_RUNTIME_ENABLED`].
pub async fn resolve_semantic_prior_with(
    db: &impl ConnectionTrait,
    fsio: &FsIo,
    file: &media_files::Model,
    audio_path: &Path,
    enabled: bool,
) -> Result<ResolvedSemanticPrior> {
    resolve_semantic_prior_with_tiers(db, fsio, file, audio_path, enabled, TIER2_RUNTIME_ENABLED)
        .await
}

/// [`resolve_semantic_prior_with`] with the Tier 2 switch given as well (for tests of Tier 2, which
/// is off at runtime). Tier 2 also needs [`TIER2_QUANTIZATION_VERIFIED`].
pub async fn resolve_semantic_prior_with_tiers(
    db: &impl ConnectionTrait,
    fsio: &FsIo,
    file: &media_files::Model,
    audio_path: &Path,
    enabled: bool,
    tier2_enabled: bool,
) -> Result<ResolvedSemanticPrior> {
    let (Some(content_hash), Some(content_size)) = (&file.content_hash, file.content_size) else {
        return Ok(ResolvedSemanticPrior::pure_dsp());
    };
    if content_hash.trim().is_empty() || content_size < 0 {
        return Ok(ResolvedSemanticPrior::pure_dsp());
    }
    let dsp = || ResolvedSemanticPrior::pure_dsp_of(content_hash, content_size);
    if !enabled {
        return Ok(dsp());
    }

    // Tier 1.
    let row = media_analysis_semantic_tone::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_semantic_tone::Relation::MediaFiles.def(),
        )
        .filter(current_full_semantic_tone_condition())
        .filter(media_analysis_semantic_tone::Column::FileId.eq(file.id))
        .one(db)
        .await?;
    // The row's Semantic Tone for the lab: one read of the row serves it and the prior.
    let tone = row.as_ref().and_then(|row| {
        song_tone_of(
            &row.tones_json,
            &row.channels_json,
            &row.tags_json,
            &row.extraction_mode,
            &row.vocab_version,
            &row.model_sha256,
        )
    });
    let with_tone = |mut resolved: ResolvedSemanticPrior| {
        resolved.song_tone = tone.clone();
        resolved.tone_read = true;
        resolved
    };

    if let Some(row) = row
        && ExtractionMode::parse(&row.extraction_mode) == ExtractionMode::Full285d
        // A row of another vocabulary (a sidecar beside a custom model) is not read: its tag names
        // do not mean what the default calibration's do.
        && row.vocab_version == default_vocab_fingerprint()
        // ... and neither is a row of another model: the calibration was fitted on one.
        && row.model_sha256 == CALIBRATED_MODEL_SHA256
    {
        let prior = semantic_prior_from_json(&row.tags_json, &row.tones_json);
        if prior == SemanticPrior::default() {
            return Ok(with_tone(dsp()));
        }
        return Ok(ResolvedSemanticPrior {
            prior_key: semantic_prior_key(
                "t1",
                &row.source_hash,
                row.source_size,
                ExtractionMode::Full285d,
                &row.model_sha256,
                &row.vocab_version,
            ),
            prior: Some(prior),
            tier: PriorTier::Cached285d,
            song_tone: tone.clone(),
            tone_read: true,
        });
    }

    // Tier 2.
    if !(TIER2_QUANTIZATION_VERIFIED && tier2_enabled) {
        return Ok(with_tone(dsp()));
    }
    let Some(model) = resolve_default_model() else {
        return Ok(with_tone(dsp()));
    };
    if model.input_dim != 285 || model.sha256 != CALIBRATED_MODEL_SHA256 {
        return Ok(with_tone(dsp()));
    }
    let analysis_row = media_analysis::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis::Relation::MediaFiles.def(),
        )
        .filter(current_analysis_condition())
        .filter(media_analysis::Column::FileId.eq(file.id))
        .one(db)
        .await?;
    let Some(rune_61) = analysis_row.as_ref().and_then(complete_rune_61) else {
        return Ok(with_tone(dsp()));
    };
    let (fsio, path) = (fsio.clone(), audio_path.to_path_buf());
    let model_for_predict = Arc::clone(&model);
    let predicted = tokio::task::spawn_blocking(move || {
        let (pred, ..) =
            decode_and_predict_285(&fsio, &path, &rune_61, model_for_predict.as_ref())?;
        Ok::<_, anyhow::Error>(semantic_prior_from_prediction(&pred, default_vocab()))
    })
    .await
    .context("Semantic prior worker panicked")?;
    let Ok(prior) = predicted else {
        return Ok(with_tone(dsp()));
    };
    if prior == SemanticPrior::default() {
        return Ok(with_tone(dsp()));
    }
    Ok(ResolvedSemanticPrior {
        prior_key: semantic_prior_key(
            "t2",
            content_hash,
            content_size,
            ExtractionMode::Full285d,
            &model.sha256,
            default_vocab_fingerprint(),
        ),
        prior: Some(prior),
        tier: PriorTier::OnTheFly285d,
        song_tone: tone,
        tone_read: true,
    })
}
