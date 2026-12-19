//! `extraction_mode` provenance, the order-proof upsert, the single logits-to-probabilities step,
//! the semantic prior of a row and the runtime resolver, through real SQLite.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use chart_analyzer::{PriorValue, SemanticPrior};
use database::actions::semantic_prior::{
    PRIOR_RUNTIME_ENABLED, PriorTier, TIER2_QUANTIZATION_VERIFIED, TIER2_RUNTIME_ENABLED,
    complete_rune_61, resolve_semantic_prior, resolve_semantic_prior_with, semantic_prior_key,
};
use database::actions::semantic_tone::{
    CALIBRATED_MODEL_SHA256, ExtractionMode, Semantic285Stream, SemanticToneFilePrediction,
    assemble_285_from_extract, default_vocab_fingerprint, list_files_pending_semantic_tone,
    load_current_semantic_tone_records, load_song_tone, logits_to_thresholded_probs,
    prediction_from_student, semantic_prior_from_json, semantic_prior_from_prediction,
    semantic_prior_from_probs, semantic_prior_from_record, to_rune_61,
    upsert_semantic_tone_prediction_with, vocab_fingerprint,
};
use database::entities::{media_analysis, media_analysis_semantic_tone, media_files};
use database::test_fixtures::{causal_library::local_file, fixtures};
use fsio::FsIo;
use rust_decimal::Decimal;
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectOptions, Database, DatabaseConnection,
    EntityTrait, IntoActiveModel, QueryFilter,
};
use semantic_tone::{
    SemanticToneStudentModel, SemanticToneVocab, StudentPrediction, default_model,
};
use seq_macro::seq;
use uuid::Uuid;

/// The model the prior calibration was fitted on: only its rows are read as priors.
const MODEL: &str = CALIBRATED_MODEL_SHA256;

/// The calibration is of the model this build embeds: a new model must be refit before the constant
/// moves, or its rows would be read as priors with a stale fit.
#[test]
fn the_calibrated_model_is_the_embedded_one() {
    // The sidecar is plain text, so this holds without the Git LFS weights too.
    let meta: serde_json::Value = serde_json::from_str(include_str!(
        "../../semantic-tone/weights/semantic_tone_285d_fp16.meta.json"
    ))
    .expect("the model sidecar is JSON");
    assert_eq!(meta["sha256"].as_str(), Some(CALIBRATED_MODEL_SHA256));
    // With the weights present, the loaded model says the same.
    if let Ok(model) = default_model() {
        assert_eq!(model.sha256, CALIBRATED_MODEL_SHA256);
    }
}

async fn setup() -> Result<DatabaseConnection> {
    // One connection that never expires: every pooled connection of `sqlite::memory:` is its own
    // empty database, and the quantisation test runs for longer than the pool's idle timeout.
    let mut options = ConnectOptions::new("sqlite::memory:");
    options
        .max_connections(1)
        .min_connections(1)
        .idle_timeout(None)
        .max_lifetime(None);
    let db = Database::connect(options).await?;
    fixtures::migrate(&db, Uuid::new_v4()).await?;
    Ok(db)
}

async fn file(db: &DatabaseConnection, id: i32) -> Result<media_files::Model> {
    let model = local_file(db, id, Uuid::new_v4(), &format!("prior-{id}.flac")).await?;
    let mut active = model.into_active_model();
    active.content_hash = ActiveValue::Set(Some(format!("hash-{id}")));
    active.content_size = ActiveValue::Set(Some(50_000 + i64::from(id)));
    Ok(active.update(db).await?)
}

fn prediction(bpm: f64, tags: &[(&str, f64)]) -> SemanticToneFilePrediction {
    SemanticToneFilePrediction {
        bpm,
        bpm_confidence: if bpm > 0.0 { 0.9 } else { 0.0 },
        feel_hz: if bpm > 0.0 { 2.0 } else { 0.0 },
        key_id: 0,
        tones: [("acousticness".to_owned(), 0.5)].into(),
        channels: HashMap::new(),
        tags: tags.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect(),
        embedding: vec![0.1; 64],
    }
}

async fn upsert(
    db: &DatabaseConnection,
    f: &media_files::Model,
    mode: ExtractionMode,
    pred: &SemanticToneFilePrediction,
) -> Result<bool> {
    upsert_semantic_tone_prediction_with(
        db,
        f.id,
        f.content_hash.as_deref().unwrap(),
        f.content_size.unwrap(),
        &f.source_uuid,
        MODEL,
        default_vocab_fingerprint(),
        mode,
        pred,
    )
    .await
}

async fn row(db: &DatabaseConnection, id: i32) -> Result<media_analysis_semantic_tone::Model> {
    Ok(media_analysis_semantic_tone::Entity::find()
        .filter(media_analysis_semantic_tone::Column::FileId.eq(id))
        .one(db)
        .await?
        .expect("a row"))
}

#[tokio::test]
async fn a_scan_then_the_cli_upgrades_the_61d_row() -> Result<()> {
    let db = setup().await?;
    let f = file(&db, 1).await?;
    assert!(
        upsert(
            &db,
            &f,
            ExtractionMode::Fallback61d,
            &prediction(0.0, &[("vocal", 0.6)])
        )
        .await?
    );
    assert_eq!(row(&db, 1).await?.extraction_mode, "fallback_61d");
    assert!(
        upsert(
            &db,
            &f,
            ExtractionMode::Full285d,
            &prediction(120.0, &[("instrument:drums", 0.9)])
        )
        .await?
    );
    let r = row(&db, 1).await?;
    assert_eq!(r.extraction_mode, "full_285d");
    assert_eq!(r.bpm, 120.0);
    assert!(r.tags_json.contains("instrument:drums"));
    Ok(())
}

#[tokio::test]
async fn the_cli_then_a_scan_never_downgrades_the_285d_row() -> Result<()> {
    let db = setup().await?;
    let f = file(&db, 1).await?;
    assert!(
        upsert(
            &db,
            &f,
            ExtractionMode::Full285d,
            &prediction(120.0, &[("instrument:drums", 0.9)])
        )
        .await?
    );
    // The scan finishes after: same content, model and vocabulary.
    assert!(
        !upsert(
            &db,
            &f,
            ExtractionMode::Fallback61d,
            &prediction(0.0, &[("vocal", 0.6)])
        )
        .await?
    );
    let r = row(&db, 1).await?;
    assert_eq!(r.extraction_mode, "full_285d");
    assert_eq!(r.bpm, 120.0);
    assert!(r.tags_json.contains("instrument:drums"));
    // A custom 187-D row is kept the same way.
    let g = file(&db, 2).await?;
    assert!(upsert(&db, &g, ExtractionMode::Custom187d, &prediction(100.0, &[])).await?);
    assert!(!upsert(&db, &g, ExtractionMode::Fallback61d, &prediction(0.0, &[])).await?);
    assert_eq!(row(&db, 2).await?.extraction_mode, "custom_187d");
    // The 285-D run still replaces a 285-D row (a rerun).
    assert!(upsert(&db, &f, ExtractionMode::Full285d, &prediction(121.0, &[])).await?);
    assert_eq!(row(&db, 1).await?.bpm, 121.0);
    Ok(())
}

#[tokio::test]
async fn changed_content_or_model_replaces_even_a_285d_row() -> Result<()> {
    let db = setup().await?;
    let f = file(&db, 1).await?;
    assert!(upsert(&db, &f, ExtractionMode::Full285d, &prediction(120.0, &[])).await?);
    // The content changes (a rescan updates `media_files`), then a scan writes the 61-D row.
    let mut active = f.clone().into_active_model();
    active.content_hash = ActiveValue::Set(Some("hash-changed".to_owned()));
    active.content_size = ActiveValue::Set(Some(77_777));
    let changed = active.update(&db).await?;
    assert!(
        upsert(
            &db,
            &changed,
            ExtractionMode::Fallback61d,
            &prediction(0.0, &[])
        )
        .await?
    );
    let r = row(&db, 1).await?;
    assert_eq!(r.extraction_mode, "fallback_61d");
    assert_eq!(r.source_hash, "hash-changed");
    // Another model's 61-D row replaces too.
    assert!(
        upsert(
            &db,
            &changed,
            ExtractionMode::Full285d,
            &prediction(90.0, &[])
        )
        .await?
    );
    let replaced = upsert_semantic_tone_prediction_with(
        &db,
        changed.id,
        "hash-changed",
        77_777,
        &changed.source_uuid,
        "another-model",
        default_vocab_fingerprint(),
        ExtractionMode::Fallback61d,
        &prediction(0.0, &[]),
    )
    .await?;
    assert!(replaced);
    assert_eq!(row(&db, 1).await?.model_sha256, "another-model");
    Ok(())
}

#[tokio::test]
async fn a_5s_285d_clip_is_not_taken_for_61d_and_pending_follows_the_mode() -> Result<()> {
    let db = setup().await?;
    // All three rows have bpm = confidence = feel = 0 except the custom one.
    let short = file(&db, 1).await?;
    let fallback = file(&db, 2).await?;
    let custom = file(&db, 3).await?;
    let unknown = file(&db, 4).await?;
    let none = file(&db, 5).await?;
    assert!(upsert(&db, &short, ExtractionMode::Full285d, &prediction(0.0, &[])).await?);
    assert!(
        upsert(
            &db,
            &fallback,
            ExtractionMode::Fallback61d,
            &prediction(0.0, &[])
        )
        .await?
    );
    assert!(
        upsert(
            &db,
            &custom,
            ExtractionMode::Custom187d,
            &prediction(100.0, &[])
        )
        .await?
    );
    // A row from before the column: written with no mode, so `unknown`.
    media_analysis_semantic_tone::ActiveModel {
        file_id: ActiveValue::Set(unknown.id),
        analysis_version: ActiveValue::Set(semantic_tone::CURRENT_ANALYSIS_VERSION),
        source_hash: ActiveValue::Set(unknown.content_hash.clone().unwrap()),
        source_size: ActiveValue::Set(unknown.content_size.unwrap()),
        source_uuid: ActiveValue::Set(unknown.source_uuid.clone()),
        model_sha256: ActiveValue::Set(MODEL.to_owned()),
        bpm: ActiveValue::Set(0.0),
        bpm_confidence: ActiveValue::Set(0.0),
        feel_hz: ActiveValue::Set(0.0),
        key_id: ActiveValue::Set(0),
        tones_json: ActiveValue::Set("{}".to_owned()),
        channels_json: ActiveValue::Set("{}".to_owned()),
        tags_json: ActiveValue::Set("{}".to_owned()),
        embedding_dim: ActiveValue::Set(0),
        embedding_blob: ActiveValue::Set(vec![]),
        updated_at: ActiveValue::Set("2026-12-10T00:00:00Z".to_owned()),
        ..Default::default()
    }
    .insert(&db)
    .await?;
    assert_eq!(row(&db, 1).await?.extraction_mode, "full_285d");
    assert_eq!(row(&db, 2).await?.extraction_mode, "fallback_61d");
    assert_eq!(row(&db, 3).await?.extraction_mode, "custom_187d");
    assert_eq!(row(&db, 4).await?.extraction_mode, "unknown");
    assert_eq!(row(&db, 1).await?.bpm, 0.0);

    // The decode run still owes the fallback, the unknown and the unanalysed file, even with the
    // same model hash; the 285-D clip and the custom row are done.
    let pending: Vec<i32> =
        list_files_pending_semantic_tone(&db, MODEL, default_vocab_fingerprint())
            .await?
            .into_iter()
            .map(|f| f.id)
            .collect();
    assert_eq!(pending, vec![2, 4, none.id]);
    Ok(())
}

fn vocab() -> SemanticToneVocab {
    SemanticToneVocab {
        channels: vec![],
        moods: vec!["happy".to_owned()],
        genres: vec!["rock".to_owned()],
        instruments: vec![
            "vocals".to_owned(),
            "drums".to_owned(),
            "piano".to_owned(),
            "guitar".to_owned(),
        ],
    }
}

fn logit_of(p: f64) -> f32 {
    (p / (1.0 - p)).ln() as f32
}

fn student(instrument_logits: Vec<f32>) -> StudentPrediction {
    StudentPrediction {
        tones: vec![0.5, 0.5, 0.5, 0.5, 0.5, 0.9],
        channel_logits: vec![],
        channel_probs: vec![],
        mtg_tag_logits: vec![0.0],
        genre_logits: vec![-10.0],
        instrument_logits,
        all_tag_logits: vec![],
        embedding: vec![0.1; 64],
    }
}

#[tokio::test]
async fn a_zero_logit_is_half_once_and_the_threshold_is_005_through_sqlite() -> Result<()> {
    let db = setup().await?;
    let f = file(&db, 1).await?;
    // vocals -10 (dropped), drums 0.0 (0.5), piano 0.049 (dropped), guitar 0.051 (kept).
    let pred = student(vec![-10.0, 0.0, logit_of(0.049), logit_of(0.051)]);
    let vocab = vocab();
    let probs = logits_to_thresholded_probs(&pred, &vocab);
    assert_eq!(probs["instrument:drums"], 0.5);
    assert_eq!(probs["mood:happy"], 0.5);
    assert!(!probs.contains_key("instrument:piano"));
    assert!(probs.contains_key("instrument:guitar"));
    assert!(!probs.contains_key("genre:rock"));
    assert!(!probs.contains_key("vocal"));

    let file_pred = prediction_from_student(pred.clone(), &vocab, 0.0, 0.0, 0.0, 0);
    assert_eq!(file_pred.tags, probs);
    assert!(upsert(&db, &f, ExtractionMode::Full285d, &file_pred).await?);

    let records = load_current_semantic_tone_records(&db).await?;
    assert_eq!(records.len(), 1);
    let rec = &records[0];
    assert!(rec.json_ok);
    assert_eq!(rec.extraction_mode, ExtractionMode::Full285d);
    // Read back as stored: no second sigmoid (sigmoid(0.5) would be 0.622459).
    assert_eq!(rec.tags["instrument:drums"], 0.5);
    assert!(!rec.tags.contains_key("instrument:piano"));
    assert!((rec.tags["instrument:guitar"] - 0.051).abs() < 1e-6);
    assert_eq!(
        semantic_prior_from_record(rec),
        semantic_prior_from_prediction(&pred, &vocab)
    );
    Ok(())
}

fn tones(acousticness: f64) -> HashMap<String, f64> {
    [("acousticness".to_owned(), acousticness)].into()
}

#[test]
fn the_prior_of_a_record_never_reads_the_circular_fields() {
    let probs: HashMap<String, f64> = [("instrument:drums".to_owned(), 0.8)].into();
    let p = semantic_prior_from_probs(&probs, &tones(0.5));
    // Only the acoustic-solo head is made: the drum-tag head had no out-of-fold gain.
    assert!(p.acoustic_solo.is_some() && p.drum_presence.is_none());
    assert!(p.instrumental.is_none() && p.tempo_hint_bpm.is_none() && p.key_hint.is_none());
    assert!(p.beatless_hint.is_none() && p.odd_meter_hint.is_none());
    // Nothing known is no prior, not a prior of "no drums".
    assert_eq!(
        semantic_prior_from_probs(&HashMap::new(), &HashMap::new()),
        SemanticPrior::default()
    );
}

#[test]
fn the_acoustic_solo_head_is_a_calibrated_monotone_function_of_its_signals() {
    let head = |tags: &[(&str, f64)], acousticness: f64| {
        let probs: HashMap<String, f64> = tags.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect();
        semantic_prior_from_probs(&probs, &tones(acousticness))
            .acoustic_solo
            .expect("a head")
    };
    // No tag at all (each read as the 0.02 floor) and even acousticness: the intercept and the
    // floor logits, worked out here from the constants of the calibration.
    let floor = (0.02f64 / 0.98).ln();
    let z = -2.720_776 + (0.043_916 + 1.000_315 - 1.616_196) * floor - 0.532_418 * 0.5;
    let p = 1.0 / (1.0 + (-z).exp());
    let none = head(&[], 0.5);
    assert!((none.value - p).abs() < 1e-9, "{} vs {p}", none.value);
    assert_eq!(none.confidence, p.max(1.0 - p));
    // A piano and the classical genre each raise it; a drum tag lowers it. The `acousticness`
    // weight has no stable sign on the V2 fit, so no sign is pinned for it here.
    let piano = head(&[("instrument:piano", 0.9)], 0.5);
    let classical = head(&[("genre:classical", 0.9)], 0.5);
    let drums = head(&[("instrument:drums", 0.9)], 0.5);
    assert!(piano.value > none.value && classical.value > none.value);
    assert!(drums.value < none.value);
    // A solo piano of a classical record is a confident "no kit"; a drum track is a confident "kit".
    let solo = head(&[("instrument:piano", 0.9), ("genre:classical", 0.9)], 0.9);
    assert!(solo.value > 0.99 && solo.confidence > 0.99);
    let kit = head(&[("instrument:drums", 0.9), ("genre:rock", 0.9)], 0.1);
    assert!(kit.value < 0.01 && kit.confidence > 0.99);
    // The confidence is that of the side the value is on, so it is never under half.
    for tags in [&[][..], &[("instrument:piano", 0.5)][..]] {
        for a in [0.0, 0.3, 0.7, 1.0] {
            let h = head(tags, a);
            assert!((0.5..=1.0).contains(&h.confidence) && (0.0..=1.0).contains(&h.value));
        }
    }
    // A missing or out-of-range acousticness tone rejects the head instead of guessing it.
    let probs: HashMap<String, f64> = [("instrument:piano".to_owned(), 0.9)].into();
    for bad in [None, Some(-0.1), Some(1.5), Some(f64::NAN)] {
        let t: HashMap<String, f64> = bad
            .map(|v| [("acousticness".to_owned(), v)].into())
            .unwrap_or_default();
        assert!(
            semantic_prior_from_probs(&probs, &t)
                .acoustic_solo
                .is_none()
        );
    }
}

#[test]
fn malformed_json_is_the_empty_prior_not_an_empty_map() {
    let good = r#"{"instrument:drums":0.9}"#;
    let tones = r#"{"acousticness":0.5}"#;
    assert_ne!(
        semantic_prior_from_json(good, tones),
        SemanticPrior::default()
    );
    for bad in ["{not json", "", "[1,2]", r#"{"a":"x"}"#, "null"] {
        assert_eq!(
            semantic_prior_from_json(bad, tones),
            SemanticPrior::default(),
            "{bad}"
        );
        assert_eq!(
            semantic_prior_from_json(good, bad),
            SemanticPrior::default(),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn the_resolver_uses_a_current_285d_row_and_nothing_else() -> Result<()> {
    let db = setup().await?;
    let fsio = FsIo::new();
    let tags = [("instrument:drums", 0.9)];
    let path = std::path::Path::new("/nonexistent.flac");

    let full = file(&db, 1).await?;
    let fallback = file(&db, 2).await?;
    let unanalysed = file(&db, 3).await?;
    let stale = file(&db, 4).await?;
    let broken = file(&db, 5).await?;
    upsert(
        &db,
        &full,
        ExtractionMode::Full285d,
        &prediction(0.0, &tags),
    )
    .await?;
    upsert(
        &db,
        &fallback,
        ExtractionMode::Fallback61d,
        &prediction(0.0, &tags),
    )
    .await?;
    upsert(
        &db,
        &stale,
        ExtractionMode::Full285d,
        &prediction(0.0, &tags),
    )
    .await?;
    upsert(
        &db,
        &broken,
        ExtractionMode::Full285d,
        &prediction(0.0, &tags),
    )
    .await?;
    media_analysis_semantic_tone::Entity::update_many()
        .col_expr(
            media_analysis_semantic_tone::Column::TagsJson,
            sea_orm::sea_query::Expr::value("{not json"),
        )
        .filter(media_analysis_semantic_tone::Column::FileId.eq(broken.id))
        .exec(&db)
        .await?;
    // The file changed after its row was written.
    let mut active = stale.clone().into_active_model();
    active.content_hash = ActiveValue::Set(Some("changed".to_owned()));
    let stale = active.update(&db).await?;

    let r = resolve_semantic_prior_with(&db, &fsio, &full, path, true).await?;
    assert_eq!(r.tier, PriorTier::Cached285d);
    assert!(r.prior.as_ref().unwrap().acoustic_solo.is_some());
    assert_eq!(
        r.prior_key,
        semantic_prior_key(
            "t1",
            "hash-1",
            50_001,
            ExtractionMode::Full285d,
            MODEL,
            default_vocab_fingerprint()
        )
    );
    for f in [&fallback, &unanalysed, &stale, &broken] {
        let r = resolve_semantic_prior_with(&db, &fsio, f, path, true).await?;
        assert_eq!(r.tier, PriorTier::PureDsp, "file {}", f.id);
        // No prior, but the key still names the content.
        assert!(r.prior.is_none());
        assert_eq!(
            r.prior_key,
            format!(
                "t3|{}|{}",
                f.content_hash.as_deref().unwrap(),
                f.content_size.unwrap()
            ),
            "file {}",
            f.id
        );
    }
    // The runtime switch is on: the public resolver reads the row, and with the switch
    // given as off it is the pure analysis, even for this row.
    const { assert!(PRIOR_RUNTIME_ENABLED) };
    let on = resolve_semantic_prior(&db, &fsio, &full, path).await?;
    assert_eq!(on.tier, PriorTier::Cached285d);
    assert_eq!(on.prior_key, r.prior_key);
    let off = resolve_semantic_prior_with(&db, &fsio, &full, path, false).await?;
    assert!(off.prior.is_none() && off.prior_key == "t3|hash-1|50001");
    // A row of another model with the same vocabulary is not read: the calibration was fitted on one
    // model. Tier 2 is off at runtime, so the file has no prior and keeps its content key.
    const { assert!(!TIER2_RUNTIME_ENABLED && TIER2_QUANTIZATION_VERIFIED) };
    upsert_semantic_tone_prediction_with(
        &db,
        full.id,
        "hash-1",
        50_001,
        &full.source_uuid,
        "newer-model",
        default_vocab_fingerprint(),
        ExtractionMode::Full285d,
        &prediction(0.0, &tags),
    )
    .await?;
    let r2 = resolve_semantic_prior_with(&db, &fsio, &full, path, true).await?;
    assert_eq!(r2.tier, PriorTier::PureDsp);
    assert!(r2.prior.is_none());
    assert_eq!(r2.prior_key, "t3|hash-1|50001");
    // The calibrated model's run replaces it, and then the row is read again.
    upsert_semantic_tone_prediction_with(
        &db,
        full.id,
        "hash-1",
        50_001,
        &full.source_uuid,
        MODEL,
        default_vocab_fingerprint(),
        ExtractionMode::Full285d,
        &prediction(0.0, &tags),
    )
    .await?;
    let r3 = resolve_semantic_prior_with(&db, &fsio, &full, path, true).await?;
    assert_eq!(r3.tier, PriorTier::Cached285d);
    assert_eq!(r3.prior_key, r.prior_key);
    Ok(())
}

#[allow(clippy::eq_op)] // `seq!` writes `N == 0` with N a literal
async fn insert_analysis(
    db: &DatabaseConnection,
    f: &media_files::Model,
    null_mfcc: bool,
) -> Result<()> {
    let mut row = media_analysis::ActiveModel {
        file_id: ActiveValue::Set(f.id),
        analysis_version: ActiveValue::Set(analysis::CURRENT_ANALYSIS_VERSION),
        source_hash: ActiveValue::Set(f.content_hash.clone()),
        source_size: ActiveValue::Set(f.content_size),
        rms: ActiveValue::Set(Decimal::from_f32(0.18)),
        zcr: ActiveValue::Set(Decimal::from_f32(0.08)),
        energy: ActiveValue::Set(Decimal::from_f32(0.3)),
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
        row.chroma~N = ActiveValue::Set(Decimal::from_f32(if N == 0 { 0.8 } else { 0.1 }));
    });
    seq!(N in 0..24 {
        row.perceptual_loudness~N = ActiveValue::Set(Decimal::from_f32(0.25));
    });
    seq!(N in 0..13 {
        row.mfcc~N = ActiveValue::Set(Decimal::from_f32(0.1 * (N as f32 + 1.0)));
    });
    if null_mfcc {
        row.mfcc7 = ActiveValue::Set(None);
    }
    row.insert(db).await?;
    Ok(())
}

#[tokio::test]
async fn a_61d_row_with_a_missing_value_is_not_complete() -> Result<()> {
    let db = setup().await?;
    let whole = file(&db, 1).await?;
    let holed = file(&db, 2).await?;
    insert_analysis(&db, &whole, false).await?;
    insert_analysis(&db, &holed, true).await?;
    let get = |id: i32| {
        let db = db.clone();
        async move {
            media_analysis::Entity::find()
                .filter(media_analysis::Column::FileId.eq(id))
                .one(&db)
                .await
        }
    };
    let v = complete_rune_61(&get(1).await?.unwrap()).expect("complete");
    assert!((v[0] - 0.18).abs() < 1e-6 && v.iter().all(|x| x.is_finite()));
    assert!(complete_rune_61(&get(2).await?.unwrap()).is_none());
    Ok(())
}

/// The real 285-D model, where it is: `SEMANTIC_TONE_MODEL_PATH` (a `.bin`), or the embedded one
/// when its Git LFS file is there. `None` in a checkout that has neither.
fn real_model() -> Option<SemanticToneStudentModel> {
    if let Ok(path) = std::env::var("SEMANTIC_TONE_MODEL_PATH") {
        return Some(
            SemanticToneStudentModel::load_from_file(&path, true)
                .unwrap_or_else(|e| panic!("SEMANTIC_TONE_MODEL_PATH {path}: {e}")),
        );
    }
    default_model().ok().cloned()
}

/// Real audio for the quantisation check: the lines of `SEMANTIC_TONE_QUANT_TRACKS` (a file of
/// paths), or `SEMANTIC_TONE_QUANT_COUNT` (40) dev tracks spread over the corpora of the pinned
/// eval split under `RUNE_EVAL_DATA`. Empty where there is no such variable or no data.
fn quantisation_tracks() -> Vec<std::path::PathBuf> {
    if let Ok(list) = std::env::var("SEMANTIC_TONE_QUANT_TRACKS") {
        let text = std::fs::read_to_string(&list).unwrap_or_else(|e| panic!("{list}: {e}"));
        return text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(Into::into)
            .collect();
    }
    let Some(root) = std::env::var_os("RUNE_EVAL_DATA").map(std::path::PathBuf::from) else {
        return vec![];
    };
    let Ok(split) = std::fs::read(root.join("split.json")) else {
        return vec![];
    };
    let Ok(split) = serde_json::from_slice::<serde_json::Value>(&split) else {
        return vec![];
    };
    let mut dev: Vec<&String> = split["assignments"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, v)| v.as_str() == Some("dev"))
        .map(|(k, _)| k)
        .collect();
    dev.sort();
    let count: usize = std::env::var("SEMANTIC_TONE_QUANT_COUNT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40);
    let step = (dev.len() / count.max(1)).max(1);
    dev.into_iter()
        .step_by(step)
        .take(count)
        .map(std::path::PathBuf::from)
        .filter(|p| p.exists())
        .collect()
}

/// The 61 values of `rune_61` as a `media_analysis` row, each through `Decimal::from_f32` like the
/// scan writes them.
#[allow(clippy::identity_op)] // `seq!` writes `10 + 0` with N a literal
async fn insert_rune_61(
    db: &DatabaseConnection,
    f: &media_files::Model,
    v: &[f32; 61],
) -> Result<()> {
    let d = |x: f32| ActiveValue::Set(Decimal::from_f32(x));
    let mut row = media_analysis::ActiveModel {
        file_id: ActiveValue::Set(f.id),
        analysis_version: ActiveValue::Set(analysis::CURRENT_ANALYSIS_VERSION),
        source_hash: ActiveValue::Set(f.content_hash.clone()),
        source_size: ActiveValue::Set(f.content_size),
        rms: d(v[0]),
        zcr: d(v[1]),
        energy: d(v[2]),
        spectral_centroid: d(v[3]),
        spectral_flatness: d(v[4]),
        spectral_slope: d(v[5]),
        spectral_rolloff: d(v[6]),
        spectral_spread: d(v[7]),
        spectral_skewness: d(v[8]),
        spectral_kurtosis: d(v[9]),
        perceptual_spread: d(v[22]),
        perceptual_sharpness: d(v[23]),
        source_uuid: ActiveValue::Set(Uuid::new_v4().to_string()),
        ..Default::default()
    };
    seq!(N in 0..12 { row.chroma~N = d(v[10 + N]); });
    seq!(N in 0..24 { row.perceptual_loudness~N = d(v[24 + N]); });
    seq!(N in 0..13 { row.mfcc~N = d(v[48 + N]); });
    row.insert(db).await?;
    Ok(())
}

/// Whether two priors have the same heads with the same values to `1e-4` (stored `Decimal` values
/// move a probability by about `1e-7`), and the analysis would believe the same ones.
fn priors_agree(a: &SemanticPrior, b: &SemanticPrior) -> bool {
    let near = |x: &Option<PriorValue>, y: &Option<PriorValue>| match (x, y) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            (x.value - y.value).abs() <= 1e-4 && (x.confidence - y.confidence).abs() <= 1e-4
        }
        _ => false,
    };
    let params = chart_analyzer::Params::default();
    near(&a.drum_presence, &b.drum_presence)
        && near(&a.acoustic_solo, &b.acoustic_solo)
        && near(&a.instrumental, &b.instrumental)
        && a.sanitize(&params).acoustic_solo.is_some()
            == b.sanitize(&params).acoustic_solo.is_some()
}

#[tokio::test]
#[allow(clippy::assertions_on_constants)] // the switch is a constant on purpose
async fn tier2_decimal_quantisation_keeps_thresholded_predictions() -> Result<()> {
    // What `Decimal::from_f32` keeps of an `f32`: rounded to its shortest decimal form.
    let mut worst = 0.0f64;
    for i in 0..2000u32 {
        let x = ((i as f32) * 0.000_731 - 0.7) * (1.0 + (i % 7) as f32);
        let back = Decimal::from_f32(x).unwrap().to_f64().unwrap() as f32;
        let rel = f64::from((back - x).abs()) / f64::from(x.abs()).max(1e-6);
        worst = worst.max(rel);
    }
    assert!(worst < 1e-6, "relative error of the stored values: {worst}");

    // Where the weights are (Git LFS, not in every checkout), the thresholded predictions and the
    // priors of a fresh analysis and of the same analysis through the stored `Decimal` columns
    // must agree on real audio before the Tier 2 switch may be on. A checkout without the weights
    // or the audio skips the check (CI without Git LFS).
    let Some(model) = real_model() else {
        eprintln!("model not materialised: Tier 2 quantisation not checked here");
        return Ok(());
    };
    let tracks = quantisation_tracks();
    if tracks.is_empty() {
        eprintln!("no real audio (SEMANTIC_TONE_QUANT_TRACKS, RUNE_EVAL_DATA): not checked here");
        return Ok(());
    }
    let vocab = semantic_tone::default_vocab();
    let db = setup().await?;
    let fsio = FsIo::new();
    let (mut tag_set_differs, mut prior_differs, mut checked) = (0, 0, 0);
    let (mut worst_dprob, mut worst_dvalue) = (0.0f64, 0.0f64);
    for (n, path) in tracks.iter().enumerate() {
        let id = i32::try_from(n)? + 1;
        let f = file(&db, id).await?;
        let path_str = path.to_str().expect("UTF-8 path");
        // The fresh path: the 61-D summary of `analyze_audio`, the 285-D vector, the model.
        let raw =
            analysis::analysis::analyze_audio(&fsio, path_str, 1024, 512, None)?.expect("analysis");
        let fresh = to_rune_61(&analysis::analysis::normalize_analysis_result(&raw));
        // The Tier 2 path: the 61 values written as the scan writes them, read back as the
        // resolver reads them.
        insert_rune_61(&db, &f, &fresh).await?;
        let row = media_analysis::Entity::find()
            .filter(media_analysis::Column::FileId.eq(id))
            .one(&db)
            .await?
            .expect("row");
        let stored = complete_rune_61(&row).expect("a complete row");
        // One decode serves both vectors: only the 61 values differ between them.
        let mut stream = Semantic285Stream::new();
        chart_analyzer::decode::decode_with(&fsio, path, &AtomicBool::new(false), &mut |s| {
            stream.push(s);
        })?;
        let (extract, streamed) = stream.finish();
        let predict = |r: &[f32; 61]| -> Result<StudentPrediction> {
            let v = assemble_285_from_extract(r, &streamed, &extract);
            model.predict(&v.vector).map_err(|e| anyhow::anyhow!("{e}"))
        };
        let (pa, pb) = (predict(&fresh)?, predict(&stored)?);
        let (ta, tb) = (
            logits_to_thresholded_probs(&pa, vocab),
            logits_to_thresholded_probs(&pb, vocab),
        );
        let (mut ka, mut kb): (Vec<_>, Vec<_>) = (ta.keys().collect(), tb.keys().collect());
        ka.sort();
        kb.sort();
        tag_set_differs += usize::from(ka != kb);
        for (k, v) in &ta {
            worst_dprob = worst_dprob.max((v - tb.get(k).copied().unwrap_or(0.0)).abs());
        }
        let (ra, rb) = (
            semantic_prior_from_prediction(&pa, vocab),
            semantic_prior_from_prediction(&pb, vocab),
        );
        prior_differs += usize::from(!priors_agree(&ra, &rb));
        if let (Some(x), Some(y)) = (&ra.acoustic_solo, &rb.acoustic_solo) {
            worst_dvalue = worst_dvalue.max((x.value - y.value).abs());
        }
        checked += 1;
    }
    eprintln!(
        "Tier 2 quantisation on {checked} real tracks: {tag_set_differs} changed their thresholded \
         tag set, {prior_differs} their prior; worst tag probability change {worst_dprob:e}, worst \
         head value change {worst_dvalue:e}"
    );
    assert!(
        (tag_set_differs == 0 && prior_differs == 0) || !TIER2_QUANTIZATION_VERIFIED,
        "{tag_set_differs} tag sets and {prior_differs} priors of {checked} real tracks changed through Decimal storage"
    );
    Ok(())
}

#[tokio::test]
async fn a_row_of_another_vocabulary_is_neither_current_nor_a_prior() -> Result<()> {
    let db = setup().await?;
    let fsio = FsIo::new();
    let path = std::path::Path::new("/nonexistent.flac");
    let f = file(&db, 1).await?;
    let tags = [("instrument:drums", 0.9)];
    // A custom model's vocabulary that differs from the default one in a single name.
    let mut other = default_vocab_clone();
    other.instruments[0] = "not-the-default-first-instrument".to_owned();
    let other_fp = vocab_fingerprint(&other);
    assert_ne!(other_fp, default_vocab_fingerprint());
    // The same names in another order are another vocabulary too.
    let mut swapped = default_vocab_clone();
    swapped.instruments.swap(0, 1);
    assert_ne!(vocab_fingerprint(&swapped), default_vocab_fingerprint());
    // The fingerprint is a function of the names, not of the process.
    assert_eq!(
        vocab_fingerprint(&default_vocab_clone()),
        default_vocab_fingerprint()
    );
    upsert_semantic_tone_prediction_with(
        &db,
        f.id,
        "hash-1",
        50_001,
        &f.source_uuid,
        MODEL,
        &other_fp,
        ExtractionMode::Full285d,
        &prediction(0.0, &tags),
    )
    .await?;
    // Same model, content and mode, other vocabulary: the default-vocabulary run still owes the
    // file, and the resolver does not read the row.
    let pending: Vec<i32> =
        list_files_pending_semantic_tone(&db, MODEL, default_vocab_fingerprint())
            .await?
            .into_iter()
            .map(|f| f.id)
            .collect();
    assert_eq!(pending, vec![1]);
    let r = resolve_semantic_prior_with(&db, &fsio, &f, path, true).await?;
    assert_eq!(r.tier, PriorTier::PureDsp);
    assert!(r.prior.is_none());
    // ... while a run with that vocabulary has nothing to do.
    let pending = list_files_pending_semantic_tone(&db, MODEL, &other_fp).await?;
    assert!(pending.is_empty());
    // The default vocabulary's own run replaces the row, and then it is read.
    upsert_semantic_tone_prediction_with(
        &db,
        f.id,
        "hash-1",
        50_001,
        &f.source_uuid,
        MODEL,
        default_vocab_fingerprint(),
        ExtractionMode::Full285d,
        &prediction(0.0, &tags),
    )
    .await?;
    let r = resolve_semantic_prior_with(&db, &fsio, &f, path, true).await?;
    assert_eq!(r.tier, PriorTier::Cached285d);
    Ok(())
}

fn default_vocab_clone() -> SemanticToneVocab {
    let d = semantic_tone::default_vocab();
    SemanticToneVocab {
        channels: d.channels.clone(),
        moods: d.moods.clone(),
        genres: d.genres.clone(),
        instruments: d.instruments.clone(),
    }
}

#[tokio::test]
async fn an_out_of_range_tag_probability_is_rejected_not_clamped() -> Result<()> {
    let db = setup().await?;
    let f = file(&db, 1).await?;
    // A negative drum probability and a solo probability of 9 (a corrupt row): neither becomes a
    // confident 0 or 1.
    let tags = [("instrument:drums", -1.0), ("instrument:piano", 9.0)];
    assert!(upsert(&db, &f, ExtractionMode::Full285d, &prediction(0.0, &tags)).await?);
    let records = load_current_semantic_tone_records(&db).await?;
    let from_record = semantic_prior_from_record(&records[0]);
    let probs: HashMap<String, f64> = tags.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect();
    let from_probs = semantic_prior_from_probs(&probs, &tones(0.5));
    let from_json = semantic_prior_from_json(
        r#"{"instrument:drums":-1.0,"instrument:piano":9.0}"#,
        r#"{"acousticness":0.5}"#,
    );
    assert_eq!(from_record, from_probs);
    assert_eq!(from_json, from_probs);
    // The tag probabilities out of range reject the head: no confident 0 or 1, no prior at all.
    assert_eq!(from_probs, SemanticPrior::default());
    // A logit far out of range still gives a probability in range (the one sigmoid step).
    let pred = student(vec![1.0e30, -1.0e30, f32::MAX, f32::MIN]);
    let probs = logits_to_thresholded_probs(&pred, &vocab());
    assert!(probs.values().all(|p| (0.0..=1.0).contains(p)));
    Ok(())
}

#[tokio::test]
async fn load_song_tone_reads_one_current_row() -> Result<()> {
    let db = setup().await?;
    let f = file(&db, 1).await?;
    assert_eq!(load_song_tone(&db, 1).await?, None);
    let mut pred = prediction(120.0, &[("instrument:piano", 0.9), ("vocal", 0.5)]);
    pred.channels = [("relax".to_owned(), 0.8)].into();
    assert!(upsert(&db, &f, ExtractionMode::Full285d, &pred).await?);
    let tone = load_song_tone(&db, 1).await?.expect("a current full row");
    assert_eq!(tone.tones, [("acousticness".to_owned(), 0.5)]);
    assert_eq!(tone.channels.len(), 1);
    assert_eq!(tone.tags, [("instrument:piano".to_owned(), 0.9)]);
    // A 61-D preview row is not a Semantic Tone V2 row.
    let g = file(&db, 2).await?;
    assert!(upsert(&db, &g, ExtractionMode::Fallback61d, &pred).await?);
    assert_eq!(load_song_tone(&db, 2).await?, None);
    Ok(())
}
