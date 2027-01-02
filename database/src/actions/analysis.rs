use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use fsio::FsIo;
use log::info;
use paste::paste;
use rust_decimal::prelude::FromPrimitive;
use rust_decimal::prelude::ToPrimitive;
use sea_orm::entity::prelude::*;
use sea_orm::sea_query::{Condition, Expr};
use sea_orm::{
    ActiveValue, ConnectionTrait, ExprTrait, JoinType, QueryOrder, QuerySelect, QueryTrait,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use seq_macro::seq;
use tokio_util::sync::CancellationToken;

use uuid::Uuid;

use crate::actions::file::run_with_captured_content_bytes;
use crate::actions::semantic_tone::{
    SinglePassAnalysisOutput, analyze_audio_and_default_semantic_tone_single_pass_with_bytes,
    current_default_semantic_tone_subquery, invalidate_semantic_tone_knn_cache,
    upsert_semantic_tone_prediction_in_txn,
};
use crate::actions::utils::{ParallelMediaFilesResult as BatchResult, begin_immediate};
use crate::entities::{media_analysis, media_files};
use crate::parallel_media_files_processing;
use crate::sync::model::BlobRef;

/// Number of analyzed tracks committed in a single SQLite write transaction.
pub(crate) const ANALYSIS_COMMIT_BATCH_SIZE: usize = 32;

pub fn empty_progress_callback(_processed: usize, _total: usize) {}

/// Match analysis rows that describe the file's current content.
///
/// A row is current only when it recorded the content hash and size it was
/// computed from and both still match the file. Rows without a recorded
/// identity (including every row written before migration 38) are never
/// current, so they are analyzed again.
pub(crate) fn current_analysis_condition() -> Condition {
    Condition::all()
        .add(media_analysis::Column::AnalysisVersion.eq(analysis::CURRENT_ANALYSIS_VERSION))
        .add(
            Expr::col((media_analysis::Entity, media_analysis::Column::SourceHash))
                .equals((media_files::Entity, media_files::Column::ContentHash)),
        )
        .add(
            Expr::col((media_analysis::Entity, media_analysis::Column::SourceSize))
                .equals((media_files::Entity, media_files::Column::ContentSize)),
        )
}

/// Analyze the audio library by reading existing files, checking if they have been analyzed,
/// and performing audio analysis if not. The function uses cursor pagination to process files
/// in batches for memory efficiency and utilizes multi-core parallelism for faster processing.
/// The analysis results are normalized before being stored in the database.
///
/// # Arguments
/// * `main_db` - A reference to the database connection.
/// * `lib_path` - The root path for the audio files.
/// * `batch_size` - The number of files to process in each batch.
/// * `progress_callback` - A callback function to report progress.
/// * `cancel_token` - An optional cancellation token to support task cancellation.
///
/// # Returns
/// * `Result<(), sea_orm::DbErr>` - A result indicating success or failure.
#[allow(clippy::too_many_arguments)]
pub async fn analysis_audio_library<F>(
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
        .filter(media_files::Column::Id.not_in_subquery(current_analysis));

    run_analysis_audio_library(
        fsio,
        main_db,
        lib_path,
        batch_size,
        progress_callback,
        cancel_token,
        cursor_query,
    )
    .await
}

/// Analyze local library files that either lack a current acoustic `media_analysis` row
/// or have verified content identity but lack a current default-model Semantic Tone row.
///
/// Using the union predicate `(L \ A) ∪ ((L ∩ H) \ S)` avoids a redundant second table
/// scan and second `COUNT(*)` pass when Stage 1 single-pass analysis already writes both
/// rows in the same transaction.
pub async fn analysis_audio_library_with_semantic_tone<F>(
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
    let current_analysis = media_analysis::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis::Relation::MediaFiles.def(),
        )
        .filter(current_analysis_condition())
        .select_only()
        .column(media_analysis::Column::FileId)
        .into_query();

    let pending_condition = match current_default_semantic_tone_subquery() {
        Some(current_for_model) => Condition::any()
            .add(media_files::Column::Id.not_in_subquery(current_analysis))
            .add(
                Condition::all()
                    .add(media_files::Column::ContentHash.is_not_null())
                    .add(media_files::Column::ContentSize.is_not_null())
                    .add(media_files::Column::ContentSize.gte(0))
                    .add(media_files::Column::Id.not_in_subquery(current_for_model)),
            ),
        None => Condition::all().add(media_files::Column::Id.not_in_subquery(current_analysis)),
    };

    let cursor_query = media_files::Entity::find()
        .filter(media_files::Column::LocalAvailable.eq(true))
        .filter(pending_condition);

    run_analysis_audio_library(
        fsio,
        main_db,
        lib_path,
        batch_size,
        progress_callback,
        cancel_token,
        cursor_query,
    )
    .await
}

async fn run_analysis_audio_library<F>(
    fsio: Arc<FsIo>,
    main_db: &DatabaseConnection,
    lib_path: &Path,
    batch_size: usize,
    progress_callback: F,
    cancel_token: Option<CancellationToken>,
    cursor_query: sea_orm::Select<media_files::Entity>,
) -> Result<usize>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    let progress_callback = Arc::new(progress_callback);

    info!("Starting audio library analysis with batch size: {batch_size}");

    let lib_path = Arc::new(lib_path.to_path_buf());
    let commit_batch_size = ANALYSIS_COMMIT_BATCH_SIZE.min(batch_size.max(1));
    let pending: Arc<
        std::sync::Mutex<Vec<(media_files::Model, BlobRef, SinglePassAnalysisOutput)>>,
    > = Arc::new(std::sync::Mutex::new(Vec::with_capacity(commit_batch_size)));
    let pending_for_handler = Arc::clone(&pending);
    let processed: Result<usize> = parallel_media_files_processing!(
        main_db,
        batch_size,
        progress_callback,
        cancel_token,
        cursor_query,
        lib_path,
        fsio,
        move |fsio, file, lib_path, cancel_token| {
            analysis_file(fsio, file, lib_path, cancel_token)
        },
        pending_for_handler,
        |db,
         file: media_files::Model,
         analysis_result: Result<Option<(BlobRef, SinglePassAnalysisOutput)>>,
         pending: Arc<
            std::sync::Mutex<Vec<(media_files::Model, BlobRef, SinglePassAnalysisOutput)>>,
        >| async move {
            match analysis_result {
                Ok(analysis_result) => {
                    if let Some((source, output)) = analysis_result {
                        let flush_batch = {
                            let mut guard = pending.lock().unwrap_or_else(|e| e.into_inner());
                            guard.push((file, source, output));
                            if guard.len() >= commit_batch_size {
                                Some(std::mem::take(&mut *guard))
                            } else {
                                None
                            }
                        };
                        if let Some(batch) = flush_batch {
                            match insert_analysis_result_batch(db, batch).await {
                                Ok(()) => BatchResult::Processed,
                                Err(error) => BatchResult::TaskFailed(error),
                            }
                        } else {
                            BatchResult::Processed
                        }
                    } else {
                        BatchResult::Processed
                    }
                }
                Err(error) => BatchResult::FileFailed(error),
            }
        }
    );
    let remaining = {
        let mut guard = pending.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    };
    if !remaining.is_empty() {
        match (
            insert_analysis_result_batch(main_db, remaining).await,
            &processed,
        ) {
            (Ok(()), _) => {}
            (Err(flush_err), Ok(_)) => return Err(flush_err),
            (Err(flush_err), Err(_)) => {
                log::error!("Failed to flush remaining analysis batch after error: {flush_err:#}");
            }
        }
    }
    processed
}

/// The content identity a file must still have for its analysis to be stored.
fn verified_source(file: &media_files::Model) -> Option<BlobRef> {
    match (&file.content_hash, file.content_size) {
        (Some(digest), Some(size)) if size >= 0 => Some(BlobRef {
            digest: digest.clone(),
            size: size as u64,
        }),
        _ => None,
    }
}

/// Join a file's directory and name onto the library root.
///
/// Leading separators in `directory` are trimmed so a leading slash never
/// turns the join into an absolute path that discards `lib_path`.
fn resolve_analysis_path(lib_path: &Path, directory: &str, file_name: &str) -> PathBuf {
    let directory = directory.trim_start_matches(['/', '\\']);
    lib_path.join(directory).join(file_name)
}

/// Process a file if it has not been analyzed yet. Perform audio analysis and store the results
/// in the database.
///
/// The result is bound to the bytes that were analyzed: the file is hashed
/// before and after the computation, and a result whose bytes no longer match
/// the observed file is discarded.
///
/// # Arguments
/// * `db` - A reference to the database connection.
/// * `file` - A reference to the file model.
/// * `root_path` - The root path for the audio files.
/// * `cancel_token` - An optional cancellation token to support task cancellation.
fn analysis_file(
    fsio: &FsIo,
    file: &media_files::Model,
    lib_path: &Path,
    cancel_token: Option<CancellationToken>,
) -> Result<Option<(BlobRef, SinglePassAnalysisOutput)>> {
    // Construct the full path to the file
    let file_path = resolve_analysis_path(lib_path, &file.directory, &file.file_name);

    let expected = verified_source(file);

    // The file row can be older than the bytes at the path. Only analyze the
    // content the row describes, or capture the identity once when a remote
    // scan deferred full-file hashing.
    let Some((source, analysis_result)) =
        run_with_captured_content_bytes(fsio, &file_path, expected.as_ref(), |bytes| {
            analyze_audio_and_default_semantic_tone_single_pass_with_bytes(
                fsio,
                &file_path,
                bytes,
                1024, // Example window size
                512,  // Example overlap size
                cancel_token,
            )
        })?
    else {
        info!(
            "Discarding analysis for file {} because its source changed before or during analysis",
            file.id
        );
        return Ok(None);
    };

    Ok(analysis_result.map(|output| (source, output)))
}

/// Persist one verified analysis result inside an active `BEGIN IMMEDIATE` write
/// transaction. Returns `true` when a semantic tone row was written so the caller
/// can invalidate the KNN cache strictly after the outer transaction commits.
async fn insert_analysis_result_on(
    txn: &sea_orm::DatabaseTransaction,
    observed: &media_files::Model,
    computed_source: &BlobRef,
    output: &SinglePassAnalysisOutput,
) -> Result<bool> {
    let result = &output.normalized;
    let semantic_tone = &output.semantic_tone;
    let current = media_files::Entity::find_by_id(observed.id)
        .one(txn)
        .await?;
    let Some(current) = current else {
        info!(
            "Discarding analysis for file {} because the file disappeared",
            observed.id
        );
        return Ok(false);
    };
    if current.source_uuid != observed.source_uuid
        || current.last_modified != observed.last_modified
        || current.content_hash != observed.content_hash
        || current.content_size != observed.content_size
        || !current.local_available
    {
        info!(
            "Discarding analysis for file {} because its source changed during analysis",
            observed.id
        );
        return Ok(false);
    }
    let (source_hash, source_size) = match (current.content_hash.clone(), current.content_size) {
        (Some(hash), Some(size)) => (hash, size),
        (None, _) if observed.content_hash.is_none() => {
            let size = i64::try_from(computed_source.size)
                .context("Analyzed file size exceeds supported range")?;
            media_files::Entity::update_many()
                .col_expr(
                    media_files::Column::ContentHash,
                    Expr::value(Some(computed_source.digest.clone())),
                )
                .col_expr(media_files::Column::ContentSize, Expr::value(Some(size)))
                .filter(media_files::Column::Id.eq(current.id))
                .exec(txn)
                .await?;
            (computed_source.digest.clone(), size)
        }
        _ => {
            info!(
                "Discarding analysis for file {} because it has no verified content identity",
                observed.id
            );
            return Ok(false);
        }
    };

    let mut new_analysis = media_analysis::ActiveModel {
        file_id: ActiveValue::Set(current.id),
        analysis_version: ActiveValue::Set(analysis::CURRENT_ANALYSIS_VERSION),
        source_hash: ActiveValue::Set(Some(source_hash.clone())),
        source_size: ActiveValue::Set(Some(source_size)),
        rms: ActiveValue::Set(Decimal::from_f32(result.raw.rms)),
        zcr: ActiveValue::Set(Decimal::from_f32(result.zcr)),
        energy: ActiveValue::Set(Decimal::from_f32(result.energy)),
        spectral_centroid: ActiveValue::Set(Decimal::from_f32(result.spectral_centroid)),
        spectral_flatness: ActiveValue::Set(Decimal::from_f32(result.spectral_flatness)),
        spectral_slope: ActiveValue::Set(Decimal::from_f32(result.spectral_slope)),
        spectral_rolloff: ActiveValue::Set(Decimal::from_f32(result.spectral_rolloff)),
        spectral_spread: ActiveValue::Set(Decimal::from_f32(result.spectral_spread)),
        spectral_skewness: ActiveValue::Set(Decimal::from_f32(result.spectral_skewness)),
        spectral_kurtosis: ActiveValue::Set(Decimal::from_f32(result.spectral_kurtosis)),
        perceptual_spread: ActiveValue::Set(Decimal::from_f32(result.raw.perceptual_spread)),
        perceptual_sharpness: ActiveValue::Set(Decimal::from_f32(result.raw.perceptual_sharpness)),
        source_uuid: ActiveValue::Set(
            Uuid::new_v5(
                &Uuid::NAMESPACE_OID,
                format!(
                    "RUNE_ANALYSIS::v{}::{}",
                    analysis::CURRENT_ANALYSIS_VERSION,
                    if current.file_hash.is_empty() {
                        &current.source_uuid
                    } else {
                        &current.file_hash
                    }
                )
                .as_bytes(),
            )
            .to_string(),
        ),
        ..Default::default()
    };

    seq!(N in 0..12 {
        new_analysis.chroma~N = ActiveValue::Set(Decimal::from_f32(result.chroma[N]));
    });

    seq!(N in 0..24 {
        new_analysis.perceptual_loudness~N = ActiveValue::Set(Decimal::from_f32(result.raw.perceptual_loudness[N]));
    });

    seq!(N in 0..13 {
        new_analysis.mfcc~N = ActiveValue::Set(Decimal::from_f32(result.raw.mfcc[N]));
    });

    media_analysis::Entity::delete_many()
        .filter(media_analysis::Column::FileId.eq(current.id))
        .filter(media_analysis::Column::AnalysisVersion.lte(analysis::CURRENT_ANALYSIS_VERSION))
        .exec(txn)
        .await?;
    media_analysis::Entity::insert(new_analysis)
        .exec(txn)
        .await?;
    let mut wrote_semantic_tone = false;
    if let Some((model_sha256, prediction)) = &semantic_tone {
        wrote_semantic_tone = upsert_semantic_tone_prediction_in_txn(
            txn,
            current.id,
            &source_hash,
            source_size,
            &current.source_uuid,
            model_sha256,
            prediction,
        )
        .await?;
    }
    Ok(wrote_semantic_tone)
}

/// Insert a batch of normalized analysis results (and optional Semantic Tone predictions)
/// in a single `BEGIN IMMEDIATE` SQLite transaction, invalidating the KNN cache strictly
/// after commit when at least one Semantic Tone row was written.
///
/// If the batched transaction fails and contains more than one item, rolls back and
/// retries each item in its own `BEGIN IMMEDIATE` transaction so valid tracks are not
/// lost due to a single failing item.
pub(crate) async fn insert_analysis_result_batch(
    main_db: &DatabaseConnection,
    items: Vec<(media_files::Model, BlobRef, SinglePassAnalysisOutput)>,
) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let batch_res: Result<bool> = async {
        let txn = begin_immediate(main_db).await?;
        let mut wrote_semantic_tone = false;
        for (observed, computed_source, output) in &items {
            wrote_semantic_tone |=
                insert_analysis_result_on(&txn, observed, computed_source, output).await?;
        }
        txn.commit().await?;
        Ok(wrote_semantic_tone)
    }
    .await;

    match batch_res {
        Ok(wrote_semantic_tone) => {
            if wrote_semantic_tone {
                invalidate_semantic_tone_knn_cache();
            }
            Ok(())
        }
        Err(batch_err) if items.len() > 1 => {
            let mut first_err = None;
            let mut wrote_any_semantic_tone = false;
            for (observed, computed_source, output) in &items {
                let item_res: Result<bool> = async {
                    let txn = begin_immediate(main_db).await?;
                    let wrote =
                        insert_analysis_result_on(&txn, observed, computed_source, output).await?;
                    txn.commit().await?;
                    Ok(wrote)
                }
                .await;
                match item_res {
                    Ok(wrote) => {
                        wrote_any_semantic_tone |= wrote;
                    }
                    Err(err) => {
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                }
            }
            if wrote_any_semantic_tone {
                invalidate_semantic_tone_knn_cache();
            }
            Err(first_err.unwrap_or(batch_err))
        }
        Err(batch_err) => Err(batch_err),
    }
}

/// Insert the normalized analysis result (and single-pass full Semantic Tone prediction,
/// if available) into the database.
///
/// # Arguments
/// * `main_db` - A reference to the database connection.
/// * `observed` - The file row the analysis was started from.
/// * `computed_source` - The verified content identity captured during analysis.
/// * `output` - The single-pass normalized acoustic analysis and optional Semantic Tone prediction.
#[cfg(test)]
async fn insert_analysis_result(
    main_db: &DatabaseConnection,
    observed: &media_files::Model,
    computed_source: BlobRef,
    output: SinglePassAnalysisOutput,
) -> Result<()> {
    // Only the small replacement is transactional; decoding and DSP happen beforehand.
    // Acquire the SQLite writer reservation up front so a concurrent writer causes
    // busy_timeout waiting instead of an immediate SQLITE_BUSY snapshot upgrade error.
    let txn = begin_immediate(main_db).await?;
    let wrote_semantic_tone =
        insert_analysis_result_on(&txn, observed, &computed_source, &output).await?;
    txn.commit().await?;
    if wrote_semantic_tone {
        invalidate_semantic_tone_knn_cache();
    }
    Ok(())
}

/// Struct to store mean values of analysis results.
#[derive(Debug)]
pub struct AggregatedAnalysisResult {
    pub rms: f64,
    pub zcr: f64,
    pub energy: f64,
    pub spectral_centroid: f64,
    pub spectral_flatness: f64,
    pub spectral_slope: f64,
    pub spectral_rolloff: f64,
    pub spectral_spread: f64,
    pub spectral_skewness: f64,
    pub spectral_kurtosis: f64,
    pub chroma: [f64; 12],
    pub perceptual_spread: f64,
    pub perceptual_sharpness: f64,
    pub perceptual_loudness: [f64; 24],
    pub mfcc: [f64; 13],
}

impl From<AggregatedAnalysisResult> for [f32; 61] {
    fn from(val: AggregatedAnalysisResult) -> Self {
        let mut out = [0.0f32; 61];
        out[0] = val.rms as f32;
        out[1] = val.zcr as f32;
        out[2] = val.energy as f32;
        out[3] = val.spectral_centroid as f32;
        out[4] = val.spectral_flatness as f32;
        out[5] = val.spectral_slope as f32;
        out[6] = val.spectral_rolloff as f32;
        out[7] = val.spectral_spread as f32;
        out[8] = val.spectral_skewness as f32;
        out[9] = val.spectral_kurtosis as f32;
        for (dst, src) in out[10..22].iter_mut().zip(val.chroma.iter()) {
            *dst = *src as f32;
        }
        out[22] = val.perceptual_spread as f32;
        out[23] = val.perceptual_sharpness as f32;
        for (dst, src) in out[24..48].iter_mut().zip(val.perceptual_loudness.iter()) {
            *dst = *src as f32;
        }
        for (dst, src) in out[48..61].iter_mut().zip(val.mfcc.iter()) {
            *dst = *src as f32;
        }
        out
    }
}

impl From<media_analysis::Model> for AggregatedAnalysisResult {
    fn from(model: media_analysis::Model) -> Self {
        AggregatedAnalysisResult {
            rms: model.rms.unwrap_or_default().to_f64().unwrap_or_default(),
            zcr: model.zcr.unwrap_or_default().to_f64().unwrap_or_default(),
            energy: model
                .energy
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            spectral_centroid: model
                .spectral_centroid
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            spectral_flatness: model
                .spectral_flatness
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            spectral_slope: model
                .spectral_slope
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            spectral_rolloff: model
                .spectral_rolloff
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            spectral_spread: model
                .spectral_spread
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            spectral_skewness: model
                .spectral_skewness
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            spectral_kurtosis: model
                .spectral_kurtosis
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            chroma: {
                let mut chroma_array = [0.0; 12];
                seq!(N in 0..=11 {
                    chroma_array[N] = model.chroma~N.map(|d| d.to_f64().unwrap_or(0.0)).unwrap_or(0.0);
                });
                chroma_array
            },
            perceptual_spread: model
                .perceptual_spread
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            perceptual_sharpness: model
                .perceptual_sharpness
                .unwrap_or_default()
                .to_f64()
                .unwrap_or_default(),
            perceptual_loudness: {
                let mut loudness_array = [0.0; 24];
                seq!(N in 0..=23 {
                    loudness_array[N] = model.perceptual_loudness~N.map(|d| d.to_f64().unwrap_or(0.0)).unwrap_or(0.0);
                });
                loudness_array
            },
            mfcc: {
                let mut mfcc_array = [0.0; 13];
                seq!(N in 0..=12 {
                    mfcc_array[N] = model.mfcc~N.map(|d| d.to_f64().unwrap_or(0.0)).unwrap_or(0.0);
                });
                mfcc_array
            },
        }
    }
}

/// Macro to process individual fields by updating their sum and count.
macro_rules! process_field {
    ($sum:expr, $count:expr, $result:expr, $field:ident) => {
        if let Some(value) = $result.$field {
            $sum.$field += value
                .to_f64()
                .context("Unable to convert analysis parameter to f64")?;
            $count.$field += 1.0;
        }
    };
}

/// Macro to process array fields by updating their sum and count.
macro_rules! process_array {
    ($sum:expr, $count:expr, $result:expr, $field_prefix:ident, $size:expr) => {
        seq!(N in 0..$size {
            paste! {
                if let Some(value) = $result.[<$field_prefix N>] {
                    $sum.[<$field_prefix>][N] += value
                        .to_f64()
                        .context("Unable to convert analysis parameter to f64")?;
                    $count.[<$field_prefix>][N] += 1.0;
                }
            }
        });
    };
}

/// Macro to calculate the mean of individual fields.
macro_rules! calculate_mean {
    ($sum:expr, $count:expr, $field:ident) => {
        if $count.$field > 0.0 {
            $sum.$field / $count.$field
        } else {
            0.0
        }
    };
}

/// Macro to calculate the mean of array fields.
macro_rules! calculate_array_mean {
    ($sum:expr, $count:expr, $field:ident, $size:expr) => {{
        let mut result = [0.0; $size];
        for i in 0..$size {
            result[i] = if $count.$field[i] > 0.0 {
                $sum.$field[i] / $count.$field[i]
            } else {
                0.0
            };
        }
        result
    }};
}

pub async fn if_analyze_exists(main_db: &DatabaseConnection, file_id: i32) -> Result<bool> {
    Ok(media_analysis::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis::Relation::MediaFiles.def(),
        )
        .filter(current_analysis_condition())
        .filter(media_analysis::Column::FileId.eq(file_id))
        .exists(main_db)
        .await?)
}

pub async fn has_any_analysis(main_db: &DatabaseConnection) -> Result<bool> {
    Ok(media_analysis::Entity::find()
        .select_only()
        .column(media_analysis::Column::Id)
        .join(
            JoinType::InnerJoin,
            media_analysis::Relation::MediaFiles.def(),
        )
        .filter(current_analysis_condition())
        .limit(1)
        .into_tuple::<i32>()
        .one(main_db)
        .await?
        .is_some())
}

pub async fn get_analyze_count(main_db: &DatabaseConnection) -> Result<u64> {
    Ok(media_analysis::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis::Relation::MediaFiles.def(),
        )
        .filter(current_analysis_condition())
        .count(main_db)
        .await?)
}

/// Computes the centralized analysis result from the database.
///
/// This function retrieves analysis results based on specified file IDs,
/// sums the parameters, and calculates averages while handling potential `None` values.
///
/// # Arguments
///
/// * `main_db` - A reference to the database connection.
/// * `file_ids` - A vector of file IDs to filter the analysis results.
///
/// # Returns
///
/// * `AnalysisResultMean` - A struct containing the mean values of the analysis results.
///
pub async fn get_centralized_analysis_result(
    main_db: &DatabaseConnection,
    file_ids: Vec<i32>,
) -> Result<AggregatedAnalysisResult> {
    let mut unique_ids = file_ids;
    unique_ids.sort_unstable();
    unique_ids.dedup();

    let mut analysis_results = Vec::new();
    for chunk in unique_ids.chunks(500) {
        let mut rows = media_analysis::Entity::find()
            .join(
                JoinType::InnerJoin,
                media_analysis::Relation::MediaFiles.def(),
            )
            .filter(current_analysis_condition())
            .filter(media_analysis::Column::FileId.is_in(chunk.iter().copied()))
            .all(main_db)
            .await?;
        analysis_results.append(&mut rows);
    }

    let mut sum = AggregatedAnalysisResult {
        rms: 0.0,
        zcr: 0.0,
        energy: 0.0,
        spectral_centroid: 0.0,
        spectral_flatness: 0.0,
        spectral_slope: 0.0,
        spectral_rolloff: 0.0,
        spectral_spread: 0.0,
        spectral_skewness: 0.0,
        spectral_kurtosis: 0.0,
        chroma: [0.0; 12],
        perceptual_spread: 0.0,
        perceptual_sharpness: 0.0,
        perceptual_loudness: [0.0; 24],
        mfcc: [0.0; 13],
    };

    let mut count = AggregatedAnalysisResult {
        rms: 0.0,
        zcr: 0.0,
        energy: 0.0,
        spectral_centroid: 0.0,
        spectral_flatness: 0.0,
        spectral_slope: 0.0,
        spectral_rolloff: 0.0,
        spectral_spread: 0.0,
        spectral_skewness: 0.0,
        spectral_kurtosis: 0.0,
        chroma: [0.0; 12],
        perceptual_spread: 0.0,
        perceptual_sharpness: 0.0,
        perceptual_loudness: [0.0; 24],
        mfcc: [0.0; 13],
    };

    for result in analysis_results {
        process_field!(sum, count, result, rms);
        process_field!(sum, count, result, zcr);
        process_field!(sum, count, result, energy);
        process_field!(sum, count, result, spectral_centroid);
        process_field!(sum, count, result, spectral_flatness);
        process_field!(sum, count, result, spectral_slope);
        process_field!(sum, count, result, spectral_rolloff);
        process_field!(sum, count, result, spectral_spread);
        process_field!(sum, count, result, spectral_skewness);
        process_field!(sum, count, result, spectral_kurtosis);
        process_field!(sum, count, result, perceptual_spread);
        process_field!(sum, count, result, perceptual_sharpness);

        process_array!(sum, count, result, perceptual_loudness, 24);
        process_array!(sum, count, result, mfcc, 13);
        process_array!(sum, count, result, chroma, 12);
    }

    Ok(AggregatedAnalysisResult {
        rms: calculate_mean!(sum, count, rms),
        zcr: calculate_mean!(sum, count, zcr),
        energy: calculate_mean!(sum, count, energy),
        spectral_centroid: calculate_mean!(sum, count, spectral_centroid),
        spectral_flatness: calculate_mean!(sum, count, spectral_flatness),
        spectral_slope: calculate_mean!(sum, count, spectral_slope),
        spectral_rolloff: calculate_mean!(sum, count, spectral_rolloff),
        spectral_spread: calculate_mean!(sum, count, spectral_spread),
        spectral_skewness: calculate_mean!(sum, count, spectral_skewness),
        spectral_kurtosis: calculate_mean!(sum, count, spectral_kurtosis),
        perceptual_spread: calculate_mean!(sum, count, perceptual_spread),
        perceptual_sharpness: calculate_mean!(sum, count, perceptual_sharpness),
        chroma: calculate_array_mean!(sum, count, chroma, 12),
        perceptual_loudness: calculate_array_mean!(sum, count, perceptual_loudness, 24),
        mfcc: calculate_array_mean!(sum, count, mfcc, 13),
    })
}

pub async fn get_percentile(
    main_db: &DatabaseConnection,
    n: usize,
    column: media_analysis::Column,
    percentile: f64,
) -> Result<f32> {
    // Check if values are empty
    if n == 0 {
        return Ok(0.0);
    }

    // Calculate the rank
    let rank = percentile * (n as f64 - 1.0);
    let index = rank.round() as u64;

    let result = media_analysis::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis::Relation::MediaFiles.def(),
        )
        .filter(current_analysis_condition())
        .select_only()
        .order_by_asc(column)
        .column(column)
        .offset(index)
        .limit(1)
        .into_tuple::<f32>()
        .one(main_db)
        .await
        .context("Unable to get analysis percentile value")?;

    Ok(result.unwrap_or_default())
}

pub async fn get_percentile_analysis_result(
    main_db: &DatabaseConnection,
    percentile: f64,
) -> Result<[f32; 61]> {
    let columns: Vec<media_analysis::Column> = [
        media_analysis::Column::Rms,
        media_analysis::Column::Zcr,
        media_analysis::Column::Energy,
        media_analysis::Column::SpectralCentroid,
        media_analysis::Column::SpectralFlatness,
        media_analysis::Column::SpectralSlope,
        media_analysis::Column::SpectralRolloff,
        media_analysis::Column::SpectralSpread,
        media_analysis::Column::SpectralSkewness,
        media_analysis::Column::SpectralKurtosis,
    ]
    .into_iter()
    .chain(seq!(N in 0..12 {[
        #(media_analysis::Column::Chroma~N,)*
    ]}))
    .chain([
        media_analysis::Column::PerceptualSpread,
        media_analysis::Column::PerceptualSharpness,
    ])
    .chain(seq!(N in 0..24 {[
        #(media_analysis::Column::PerceptualLoudness~N,)*
    ]}))
    .chain(seq!(N in 0..13 {[
        #(media_analysis::Column::Mfcc~N,)*
    ]}))
    .collect();

    let stmt = media_analysis::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis::Relation::MediaFiles.def(),
        )
        .filter(current_analysis_condition())
        .select_only()
        .columns(columns)
        .build(main_db.get_database_backend());

    let rows = main_db.query_all_raw(stmt).await?;
    let n = rows.len();
    if n == 0 {
        return Ok([0.0; 61]);
    }

    let index = (percentile * (n as f64 - 1.0)).round() as usize;
    if index >= n {
        return Ok([0.0; 61]);
    }

    let mut buckets: [Vec<Option<f64>>; 61] = std::array::from_fn(|_| Vec::with_capacity(n));
    for row in &rows {
        for (i, col) in buckets.iter_mut().enumerate() {
            let value = row
                .try_get_by_index::<Option<f64>>(i)
                .or_else(|_| {
                    row.try_get_by_index::<Option<Decimal>>(i)
                        .map(|d| d.and_then(|v| v.to_f64()))
                })
                .with_context(|| format!("Unable to decode analysis column {i}"))?;
            col.push(value);
        }
    }

    let mut virtual_point = [0.0f32; 61];
    for (col_idx, col) in buckets.iter_mut().enumerate() {
        let (_, nth, _) = col.select_nth_unstable_by(index, |a, b| match (a, b) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(x), Some(y)) => x.total_cmp(y),
        });
        virtual_point[col_idx] = nth.unwrap_or(0.0) as f32;
    }

    Ok(virtual_point)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::file::hash_file;
    use crate::test_fixtures::fixtures::{audio_fixture, audio_fixture_at};
    use analysis::analysis::{
        AnalysisParameter, AnalysisResult, AudioStat, NormalizedAnalysisResult,
        normalize_analysis_result,
    };
    use migration::{Migrator, MigratorTrait};
    use sea_orm::{Database, Set};

    fn normalized_result(spectral_centroid: f32) -> NormalizedAnalysisResult {
        normalize_analysis_result(&AnalysisResult {
            stat: AudioStat {
                sample_rate: 44100,
                duration: 1.0,
                total_samples: 44100,
            },
            parameters: AnalysisParameter {
                window_size: 1024,
                overlap_size: 512,
            },
            rms: 0.0,
            zcr: 0,
            energy: 0.0,
            spectral_centroid,
            spectral_flatness: 0.0,
            spectral_flux: 0.0,
            spectral_slope: 0.0,
            spectral_rolloff: 0.0,
            spectral_spread: 0.0,
            spectral_skewness: 0.0,
            spectral_kurtosis: 0.0,
            chromagram: [0.0; 12],
            perceptual_spread: 0.0,
            perceptual_sharpness: 0.0,
            perceptual_loudness: [0.0; 24],
            mfcc: [0.0; 13],
        })
    }

    #[tokio::test]
    async fn stale_result_is_not_stored_after_the_source_changes() -> Result<()> {
        let _ = migration::initialize_node_id(Uuid::new_v4().to_string());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;
        let observed = media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set("track.ogg".into()),
            directory: Set(String::new()),
            extension: Set("ogg".into()),
            file_hash: Set("old-file-hash".into()),
            last_modified: Set("old".into()),
            sample_rate: Set(44100),
            duration: Set(1.into()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            local_available: Set(true),
            content_hash: Set(Some("a".repeat(64))),
            content_size: Set(Some(100)),
            ..Default::default()
        })
        .exec_with_returning(&db)
        .await?;

        // A rescan observes new bytes while the old analysis is still running.
        media_files::Entity::update_many()
            .col_expr(media_files::Column::FileHash, Expr::value("new-file-hash"))
            .col_expr(media_files::Column::LastModified, Expr::value("new"))
            .col_expr(
                media_files::Column::ContentHash,
                Expr::value("b".repeat(64)),
            )
            .col_expr(media_files::Column::ContentSize, Expr::value(Some(200)))
            .filter(media_files::Column::Id.eq(observed.id))
            .exec(&db)
            .await?;

        insert_analysis_result(
            &db,
            &observed,
            BlobRef {
                digest: "a".repeat(64),
                size: 100,
            },
            SinglePassAnalysisOutput {
                normalized: normalized_result(0.5),
                semantic_tone: None,
            },
        )
        .await?;

        assert_eq!(
            media_analysis::Entity::find().count(&db).await?,
            0,
            "an old computation must not become current after a rescan"
        );
        Ok(())
    }

    #[tokio::test]
    async fn analysis_of_bytes_that_do_not_match_the_file_row_is_discarded() -> Result<()> {
        let fsio = FsIo::new();
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("track.ogg");
        std::fs::copy(audio_fixture_at(1), &path)?;
        let expected = hash_file(&fsio, &audio_fixture())?;
        let observed = media_files::Model {
            id: 1,
            file_name: "track.ogg".into(),
            directory: String::new(),
            extension: "ogg".into(),
            file_hash: "file-hash".into(),
            last_modified: "2020".into(),
            change_token: None,
            cover_art_uuid: None,
            cover_art_checked_at: None,
            sample_rate: 44100,
            duration: 1.into(),
            local_available: true,
            content_hash: Some(expected.digest),
            content_size: Some(expected.size as i64),
            source_uuid: Uuid::new_v4().to_string(),
        };

        assert!(
            analysis_file(&fsio, &observed, dir.path(), None)?.is_none(),
            "analysis must not describe bytes that differ from the observed file"
        );
        Ok(())
    }

    #[test]
    fn resolve_analysis_path_keeps_leading_slash_directories_under_lib_root() {
        let root = Path::new("/music/library");
        assert_eq!(
            resolve_analysis_path(root, "", "track.flac"),
            PathBuf::from("/music/library/track.flac")
        );
        assert_eq!(
            resolve_analysis_path(root, "Artist/Album", "track.flac"),
            PathBuf::from("/music/library/Artist/Album/track.flac")
        );
        assert_eq!(
            resolve_analysis_path(root, "/Artist/Album", "track.flac"),
            PathBuf::from("/music/library/Artist/Album/track.flac")
        );
        assert_eq!(
            resolve_analysis_path(root, "\\Artist/Album", "track.flac"),
            PathBuf::from("/music/library/Artist/Album/track.flac")
        );
    }

    #[tokio::test]
    async fn get_centralized_analysis_result_deduplicates_ids_across_chunks() -> Result<()> {
        let _ = migration::initialize_node_id(Uuid::new_v4().to_string());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;

        let hash1 = "a".repeat(64);
        let hash2 = "b".repeat(64);
        let file1 = media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set("track1.ogg".into()),
            directory: Set(String::new()),
            extension: Set("ogg".into()),
            file_hash: Set("file-hash-1".into()),
            last_modified: Set("2020".into()),
            sample_rate: Set(44100),
            duration: Set(1.into()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            local_available: Set(true),
            content_hash: Set(Some(hash1.clone())),
            content_size: Set(Some(100)),
            ..Default::default()
        })
        .exec_with_returning(&db)
        .await?;

        let file2 = media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set("track2.ogg".into()),
            directory: Set(String::new()),
            extension: Set("ogg".into()),
            file_hash: Set("file-hash-2".into()),
            last_modified: Set("2020".into()),
            sample_rate: Set(44100),
            duration: Set(1.into()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            local_available: Set(true),
            content_hash: Set(Some(hash2.clone())),
            content_size: Set(Some(200)),
            ..Default::default()
        })
        .exec_with_returning(&db)
        .await?;

        for (file, hash, size, rms_val) in [
            (&file1, &hash1, 100i64, "0.2"),
            (&file2, &hash2, 200i64, "0.8"),
        ] {
            media_analysis::Entity::insert(media_analysis::ActiveModel {
                file_id: ActiveValue::Set(file.id),
                analysis_version: ActiveValue::Set(analysis::CURRENT_ANALYSIS_VERSION),
                source_hash: ActiveValue::Set(Some(hash.clone())),
                source_size: ActiveValue::Set(Some(size)),
                rms: ActiveValue::Set(Some(rms_val.parse().unwrap())),
                source_uuid: ActiveValue::Set(Uuid::new_v4().to_string()),
                ..Default::default()
            })
            .exec(&db)
            .await?;
        }

        // Put `file1.id` across the 500-item chunk boundary (chunk 0 and chunk 1)
        // along with `file2.id` so duplicates would skew the centroid without dedup.
        let mut ids = vec![file1.id; 500];
        ids.push(file1.id);
        ids.push(file2.id);

        let result = get_centralized_analysis_result(&db, ids).await?;
        assert!(
            (result.rms - 0.5).abs() < 1e-6,
            "expected deduplicated mean 0.5, got {}",
            result.rms
        );
        Ok(())
    }

    #[tokio::test]
    async fn insert_analysis_result_waits_for_concurrent_writer_in_wal_mode() -> Result<()> {
        use sea_orm::SqlxSqliteConnector;
        use sea_orm::sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;
        use tokio::sync::Barrier;

        let _ = migration::initialize_node_id(Uuid::new_v4().to_string());
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("wal_analysis.db");

        let connect_options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(connect_options)
            .await?;
        let db = SqlxSqliteConnector::from_sqlx_sqlite_pool(pool);
        Migrator::up(&db, None).await?;

        let mut files = Vec::new();
        for idx in 0..4 {
            let digest = format!("{idx:064x}");
            let file = media_files::Entity::insert(media_files::ActiveModel {
                file_name: Set(format!("track-{idx}.ogg")),
                directory: Set(String::new()),
                extension: Set("ogg".into()),
                file_hash: Set(format!("file-hash-{idx}")),
                last_modified: Set("2020".into()),
                sample_rate: Set(44100),
                duration: Set(1.into()),
                source_uuid: Set(Uuid::new_v4().to_string()),
                local_available: Set(true),
                content_hash: Set(Some(digest.clone())),
                content_size: Set(Some(100)),
                ..Default::default()
            })
            .exec_with_returning(&db)
            .await?;
            files.push((file, digest));
        }

        // Hold an active WAL writer lock on one connection while multiple
        // insert_analysis_result calls start concurrently on the other pool
        // connections. With BEGIN DEFERRED, reading before writing would fail
        // immediately with SQLITE_BUSY (code 5) once the writer commits; with
        // BEGIN IMMEDIATE, SQLite honors busy_timeout and all inserts succeed.
        let writer = begin_immediate(&db).await?;
        let dummy = media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set("concurrent.ogg".into()),
            directory: Set(String::new()),
            extension: Set("ogg".into()),
            file_hash: Set("concurrent-hash".into()),
            last_modified: Set("2020".into()),
            sample_rate: Set(44100),
            duration: Set(1.into()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            local_available: Set(true),
            content_hash: Set(Some("f".repeat(64))),
            content_size: Set(Some(100)),
            ..Default::default()
        })
        .exec_with_returning(&writer)
        .await?;

        let barrier = Arc::new(Barrier::new(files.len() + 1));
        let writer_releasing = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();
        for (file, digest) in &files {
            let db_clone = db.clone();
            let file_clone = file.clone();
            let digest_clone = digest.clone();
            let barrier_clone = Arc::clone(&barrier);
            let writer_releasing_clone = Arc::clone(&writer_releasing);
            handles.push(tokio::spawn(async move {
                barrier_clone.wait().await;
                let res = insert_analysis_result(
                    &db_clone,
                    &file_clone,
                    BlobRef {
                        digest: digest_clone,
                        size: 100,
                    },
                    SinglePassAnalysisOutput {
                        normalized: normalized_result(0.5),
                        semantic_tone: None,
                    },
                )
                .await;
                assert!(
                    writer_releasing_clone.load(Ordering::Acquire),
                    "insert_analysis_result returned before concurrent writer released its lock"
                );
                res
            }));
        }

        barrier.wait().await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        writer_releasing.store(true, Ordering::Release);
        writer.commit().await?;
        assert!(dummy.id > 0);

        for handle in handles {
            handle.await??;
        }

        assert_eq!(
            media_analysis::Entity::find().count(&db).await?,
            files.len() as u64,
            "all concurrent analysis inserts must succeed without SQLITE_BUSY"
        );
        db.close().await?;
        Ok(())
    }
}
