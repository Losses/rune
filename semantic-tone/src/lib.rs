//! `semantic-tone`: Native-Rust Semantic Tone DSP inference, 187-D / 285-D feature assemblers,
//! Tone+Operator DSL, 13 Semantic Tone channels, Rune Migration 44 bridge, `fearless_simd` kernels,
//! BatchTopK SAE steering, and calibrated k-NN.

pub mod dsl;
pub mod features;
pub mod knn;
pub mod model;
pub mod rune_bridge;
pub mod sae;
pub mod sha256;
pub mod simd_kernels;
pub mod vocab;

pub use dsl::{
    BorrowedTrackContext, ChannelCategory, ChannelRef, DslError, Expr, MAX_DSL_DEPTH,
    RuneMixClause, SEMANTIC_TONE_CHANNELS, SemanticToneChannelSpec, TrackContext, TrackContextRef,
    deserialize_mix_clauses, evaluate_dsl, find_channel, parse_dsl, score_all_channels,
    serialize_mix_clauses,
};
pub use features::{
    ChartFeatureInputs, ChartFeatureInputsV2, ChartFeatureInputsV2Streaming, NormalizeMode,
    SEMANTIC_TONE_FEATURE_DIM, SEMANTIC_TONE_V2_FEATURE_DIM, SemanticToneV2Output,
    StreamingV2Accumulator, assemble_semantic_tone_187, assemble_semantic_tone_285,
    assemble_semantic_tone_285_streaming, estimate_key_from_chroma, is_finite_187, is_finite_285,
    op_difference, op_log_axis, op_lpf_1, op_max_index, op_normalize, op_quantile_order,
    op_standardize, summarize_curve,
};
pub use knn::{CalibratedKnn, l2_normalize};
pub use model::{
    DEFAULT_MODEL_SHA256, ModelError, ModelSource, SemanticToneStudentModel, StudentPrediction,
    active_default_model, active_model_source, default_model, is_default_model_available,
    is_git_lfs_pointer, loaded_model_source, probe_model_source, reload_default_model,
    set_external_model_dir, validate_model_dir,
};
pub use rune_bridge::{
    CREATE_MEDIA_ANALYSIS_SEMANTIC_TONE_INDEX_SQL, CREATE_MEDIA_ANALYSIS_SEMANTIC_TONE_SQL,
    CURRENT_ANALYSIS_VERSION, LEGACY_ANALYSIS_VERSION, MIGRATION_44_NAME,
    SELECT_CURRENT_SEMANTIC_TONE_SQL, SemanticToneAnalysisRow, UPSERT_SEMANTIC_TONE_SQL,
    pack_f32_blob, unpack_f32_blob,
};
pub use sae::{
    BatchTopKSae, DEFAULT_SAE_CONCEPTS_ENCODER, DEFAULT_SAE_SHA256, MAX_JSON_DEPTH,
    MAX_SAE_CONCEPTS_JSON_BYTES, PROJECTOR_MAGIC, PROJECTOR_SCHEMA_VERSION, ParsedTensor,
    SaeConceptAtom, SaeConceptCatalog, SaeConceptEntry, SaeError, SaeOutput, SaeSteerOutput,
    SafetensorsArchive, SemanticToneClapProjector, external_clap_dir, external_sae_dir,
    load_active_clap_projector, load_active_sae, parse_safetensors, set_external_clap_dir,
    set_external_sae_dir, validate_clap_dir, validate_sae_dir,
};
pub use sha256::{sha256, sha256_hex};
pub use simd_kernels::{
    SimdKernels, dot_f32, global_kernels, l2_distance_sq_f32, l2_normalize_f32, matvec_f32,
    zscore_f32,
};
pub use vocab::{SemanticToneVocab, default_vocab, normalize_tag_slug};
