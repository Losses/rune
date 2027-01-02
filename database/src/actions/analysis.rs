use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

use anyhow::{Context, Result};
use chrono::Utc;
use fsio::FsIo;
use log::{error, info, warn};
use rust_decimal::prelude::FromPrimitive;
use rust_decimal::prelude::ToPrimitive;
use sea_orm::entity::prelude::*;
use sea_orm::sea_query::{Condition, Expr, OnConflict};
use sea_orm::{
    ActiveValue, ConnectionTrait, ExprTrait, JoinType, QueryOrder, QuerySelect, QueryTrait,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use seq_macro::seq;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use uuid::Uuid;

use crate::actions::file::{FileReadCancelled, run_with_captured_content_bytes};
use crate::actions::semantic_tone::{
    SinglePassAnalysisOutput, analyze_audio_and_default_semantic_tone_single_pass_with_bytes,
    current_default_semantic_tone_subquery, invalidate_semantic_tone_knn_cache,
    upsert_semantic_tone_prediction_in_txn,
};
use crate::actions::utils::{
    PER_FILE_ANALYSIS_SOFT_TIMEOUT, background_compute_concurrency, background_compute_semaphore,
    begin_immediate, with_soft_timeout,
};
use crate::entities::{media_analysis, media_analysis_failures, media_files};
use crate::sync::model::BlobRef;

/// Number of analyzed tracks committed in a single SQLite write transaction.
/// Decoupled from worker `batch_size` so small concurrency settings still batch commits.
pub(crate) const ANALYSIS_COMMIT_BATCH_SIZE: usize = 32;

/// Summary counts from a library analysis run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AnalysisRunReport {
    /// Total candidate files processed (including skipped, failed, or discarded).
    pub processed: usize,
    /// Number of analysis rows actually persisted to SQLite.
    pub persisted: usize,
}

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

/// Sort lightweight `(id, content_size)` candidates in descending `content_size`
/// order (Longest Processing Time first) with ascending `id` tie-breaking.
pub(crate) fn sort_candidates_lpt(candidates: &mut [(i32, Option<i64>)]) {
    candidates.sort_by(|a, b| {
        b.1.unwrap_or(0)
            .cmp(&a.1.unwrap_or(0))
            .then_with(|| a.0.cmp(&b.0))
    });
}

fn current_failure_subquery() -> sea_orm::sea_query::SelectStatement {
    media_analysis_failures::Entity::find()
        .join(
            JoinType::InnerJoin,
            media_analysis_failures::Relation::MediaFiles.def(),
        )
        .filter(
            Condition::all()
                .add(
                    media_analysis_failures::Column::AnalysisVersion
                        .eq(analysis::CURRENT_ANALYSIS_VERSION),
                )
                .add(
                    Expr::col((
                        media_analysis_failures::Entity,
                        media_analysis_failures::Column::SourceHash,
                    ))
                    .equals((media_files::Entity, media_files::Column::ContentHash)),
                )
                .add(
                    Expr::col((
                        media_analysis_failures::Entity,
                        media_analysis_failures::Column::SourceSize,
                    ))
                    .equals((media_files::Entity, media_files::Column::ContentSize)),
                ),
        )
        .select_only()
        .column(media_analysis_failures::Column::FileId)
        .into_query()
}

fn classify_analysis_error(error: &anyhow::Error) -> &'static str {
    for cause in error.chain() {
        if cause.is::<FileReadCancelled>() {
            return "cancelled";
        }
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            return match io_err.kind() {
                std::io::ErrorKind::NotFound => "missing_file",
                std::io::ErrorKind::PermissionDenied => "permission_denied",
                std::io::ErrorKind::TimedOut => "soft_timeout",
                std::io::ErrorKind::Interrupted => "cancelled",
                _ => "io_error",
            };
        }
    }
    let msg = format!("{error:#}").to_ascii_lowercase();
    if msg.contains("unsupported format") || msg.contains("no supported audio tracks") {
        "unsupported_format"
    } else if msg.contains("permission denied") {
        "permission_denied"
    } else if msg.contains("not found") || msg.contains("no such file") {
        "missing_file"
    } else if msg.contains("timed out") || msg.contains("timeout") {
        "soft_timeout"
    } else if msg.contains("cancel") {
        "cancelled"
    } else if msg.contains("decode") || msg.contains("codec") {
        "decode_error"
    } else if msg.contains("invalid audio") || msg.contains("corrupt") {
        "invalid_audio"
    } else if msg.contains("i/o error") || msg.contains("input/output error") {
        "io_error"
    } else {
        "analysis_error"
    }
}

/// Returns `true` only for deterministic content/codec failures
/// that should be persisted in `media_analysis_failures` to avoid retry storms.
/// Transient or unclassified failures (`missing_file`, `permission_denied`,
/// `io_error`, `soft_timeout`, `cancelled`, `analysis_error`) are never
/// persisted so future runs retry them.
pub(crate) fn is_persistent_analysis_failure(error_kind: &str) -> bool {
    matches!(
        error_kind,
        "decode_error" | "unsupported_format" | "invalid_audio"
    )
}

async fn persist_analysis_failure_if_not_cancelled(
    db: &DatabaseConnection,
    file: &media_files::Model,
    error: &anyhow::Error,
    file_cancel: &CancellationToken,
    processor_cancel: &CancellationToken,
) -> Result<()> {
    if file_cancel.is_cancelled() || processor_cancel.is_cancelled() {
        return Ok(());
    }
    persist_analysis_failure(db, file, error).await
}

async fn persist_analysis_failure(
    db: &DatabaseConnection,
    file: &media_files::Model,
    error: &anyhow::Error,
) -> Result<()> {
    let error_kind = classify_analysis_error(error);
    if !is_persistent_analysis_failure(error_kind) {
        return Ok(());
    }
    let (Some(source_hash), Some(source_size)) = (&file.content_hash, file.content_size) else {
        return Ok(());
    };
    if source_hash.trim().is_empty() || source_size < 0 {
        return Ok(());
    }
    let now = Utc::now().to_rfc3339();
    let model = media_analysis_failures::ActiveModel {
        file_id: ActiveValue::Set(file.id),
        source_hash: ActiveValue::Set(source_hash.clone()),
        source_size: ActiveValue::Set(source_size),
        analysis_version: ActiveValue::Set(analysis::CURRENT_ANALYSIS_VERSION),
        error_kind: ActiveValue::Set(error_kind.to_owned()),
        failed_at: ActiveValue::Set(now),
        ..Default::default()
    };
    let txn = begin_immediate(db).await?;
    media_analysis_failures::Entity::insert(model)
        .on_conflict(
            OnConflict::columns([
                media_analysis_failures::Column::FileId,
                media_analysis_failures::Column::AnalysisVersion,
            ])
            .update_columns([
                media_analysis_failures::Column::SourceHash,
                media_analysis_failures::Column::SourceSize,
                media_analysis_failures::Column::ErrorKind,
                media_analysis_failures::Column::FailedAt,
            ])
            .to_owned(),
        )
        .exec(&txn)
        .await?;
    txn.commit().await?;
    Ok(())
}

/// Analyze the audio library by fetching pending `(id, content_size)` candidates once,
/// dispatching them in Longest Processing Time (LPT) descending size order, skipping
/// previously failed files matching `(file_id, source_hash, source_size, analysis_version)`,
/// and committing normalized results in decoupled `BEGIN IMMEDIATE` batches.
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
        .filter(media_files::Column::Id.not_in_subquery(current_analysis))
        .filter(media_files::Column::Id.not_in_subquery(current_failure_subquery()));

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
    .map(|report| report.processed)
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
    analysis_audio_library_with_semantic_tone_report(
        fsio,
        main_db,
        lib_path,
        batch_size,
        progress_callback,
        cancel_token,
    )
    .await
    .map(|report| report.processed)
}

/// Same as [`analysis_audio_library_with_semantic_tone`] but also returns the exact
/// number of rows persisted so callers can skip downstream recommendation sync on no-op runs.
pub async fn analysis_audio_library_with_semantic_tone_report<F>(
    fsio: Arc<FsIo>,
    main_db: &DatabaseConnection,
    lib_path: &Path,
    batch_size: usize,
    progress_callback: F,
    cancel_token: Option<CancellationToken>,
) -> Result<AnalysisRunReport>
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
        .filter(pending_condition)
        .filter(media_files::Column::Id.not_in_subquery(current_failure_subquery()));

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
) -> Result<AnalysisRunReport>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    anyhow::ensure!(batch_size > 0, "Batch size must be positive");
    let progress_callback = Arc::new(progress_callback);
    let lib_path = Arc::new(lib_path.to_path_buf());

    info!("Starting audio library analysis with worker batch size: {batch_size}");

    // Single lightweight candidate fetch eliminates repeated COUNT(*) + dual NOT IN
    // cursor queries. Sort descending by content_size (LPT) to minimize tail latency.
    let mut candidates: Vec<(i32, Option<i64>)> = cursor_query
        .select_only()
        .column(media_files::Column::Id)
        .column(media_files::Column::ContentSize)
        .into_tuple::<(i32, Option<i64>)>()
        .all(main_db)
        .await?;
    sort_candidates_lpt(&mut candidates);
    let total_tasks = candidates.len();
    info!("Total analysis tasks: {total_tasks}");

    if total_tasks == 0 {
        return Ok(AnalysisRunReport::default());
    }

    let processor_cancel_token = match cancel_token.as_ref() {
        Some(token) => token.child_token(),
        None => CancellationToken::new(),
    };
    let max_decode_concurrency = batch_size.min(background_compute_concurrency());
    let global_semaphore = background_compute_semaphore();
    let local_semaphore = Arc::new(tokio::sync::Semaphore::new(max_decode_concurrency));
    let writer_lock = Arc::new(AsyncMutex::new(()));
    let processed_count = Arc::new(AtomicUsize::new(0));
    let persisted_count = Arc::new(AtomicUsize::new(0));
    let task_error: Arc<AsyncMutex<Option<anyhow::Error>>> = Arc::new(AsyncMutex::new(None));

    // Decouple commit batching from worker batch_size for concurrent runs, while
    // flushing immediately when batch_size == 1 so write failures stop queued files
    // before the next file is dispatched.
    let commit_batch_size = if batch_size == 1 {
        1
    } else {
        ANALYSIS_COMMIT_BATCH_SIZE
    };
    let pending: Arc<
        std::sync::Mutex<Vec<(media_files::Model, BlobRef, SinglePassAnalysisOutput)>>,
    > = Arc::new(std::sync::Mutex::new(Vec::with_capacity(commit_batch_size)));

    let prefetch_chunk_size = batch_size.clamp(ANALYSIS_COMMIT_BATCH_SIZE, 500);
    let mut active_tasks: JoinSet<()> = JoinSet::new();

    for id_chunk in candidates.chunks(prefetch_chunk_size) {
        if processor_cancel_token.is_cancelled() {
            break;
        }
        let chunk_ids: Vec<i32> = id_chunk.iter().map(|(id, _)| *id).collect();
        let rows = media_files::Entity::find()
            .filter(media_files::Column::Id.is_in(chunk_ids.iter().copied()))
            .all(main_db)
            .await?;
        let mut by_id: HashMap<i32, media_files::Model> =
            rows.into_iter().map(|m| (m.id, m)).collect();

        for &id in &chunk_ids {
            if processor_cancel_token.is_cancelled() {
                break;
            }
            let Some(file) = by_id.remove(&id) else {
                let done = processed_count.fetch_add(1, AtomicOrdering::AcqRel) + 1;
                progress_callback(done, total_tasks);
                continue;
            };

            let Ok(local_permit) = local_semaphore.clone().acquire_owned().await else {
                break;
            };
            let Ok(global_permit) = global_semaphore.acquire().await else {
                drop(local_permit);
                break;
            };
            if processor_cancel_token.is_cancelled() {
                drop(global_permit);
                drop(local_permit);
                break;
            }

            while let Some(res) = active_tasks.try_join_next() {
                if let Err(e) = res {
                    error!("Analysis task join error: {e:?}");
                }
            }

            let main_db = main_db.clone();
            let fsio = Arc::clone(&fsio);
            let lib_path = Arc::clone(&lib_path);
            let progress_callback = Arc::clone(&progress_callback);
            let writer_lock = Arc::clone(&writer_lock);
            let processed_count = Arc::clone(&processed_count);
            let persisted_count = Arc::clone(&persisted_count);
            let pending = Arc::clone(&pending);
            let task_error = Arc::clone(&task_error);
            let processor_cancel = processor_cancel_token.clone();
            let (file_cancel, timeout_guard) =
                with_soft_timeout(Some(&processor_cancel), PER_FILE_ANALYSIS_SOFT_TIMEOUT);
            let file_clone = file.clone();

            active_tasks.spawn(async move {
                let file_cancel_check = file_cancel.clone();
                let analysis_result = tokio::task::spawn_blocking(move || {
                    analysis_file(fsio.as_ref(), &file_clone, &lib_path, Some(file_cancel))
                })
                .await;
                drop(timeout_guard);

                let permits = if max_decode_concurrency > 1 {
                    drop(global_permit);
                    drop(local_permit);
                    None
                } else {
                    Some((global_permit, local_permit))
                };

                match analysis_result.context("Failed to spawn analysis task") {
                    Ok(Ok(Some((source, output)))) => {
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
                            let _writer = writer_lock.lock().await;
                            match insert_analysis_result_batch(&main_db, batch).await {
                                Ok(written) => {
                                    persisted_count.fetch_add(written, AtomicOrdering::AcqRel);
                                }
                                Err(err) => {
                                    error!("Analysis batch commit failed: {err:#}");
                                    processor_cancel.cancel();
                                    let mut first = task_error.lock().await;
                                    if first.is_none() {
                                        *first = Some(err);
                                    }
                                }
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(err)) => {
                        if file_cancel_check.is_cancelled() || processor_cancel.is_cancelled() {
                            warn!(
                                "Skipping analysis failure persistence for cancelled file {}: {err:#}",
                                file.id
                            );
                        } else {
                            warn!("File analysis failed for file {}: {err:#}", file.id);
                            let _writer = writer_lock.lock().await;
                            if let Err(persist_err) = persist_analysis_failure_if_not_cancelled(
                                &main_db,
                                &file,
                                &err,
                                &file_cancel_check,
                                &processor_cancel,
                            )
                            .await
                            {
                                warn!(
                                    "Failed to persist analysis failure for file {}: {persist_err:#}",
                                    file.id
                                );
                            }
                        }
                    }
                    Err(err) => {
                        warn!("Analysis worker join failed for file {}: {err:#}", file.id);
                    }
                }

                let done = processed_count.fetch_add(1, AtomicOrdering::AcqRel) + 1;
                progress_callback(done, total_tasks);
                drop(permits);
            });
        }
    }

    while let Some(res) = active_tasks.join_next().await {
        if let Err(e) = res {
            error!("Analysis task join error: {e:?}");
        }
    }

    let remaining = {
        let mut guard = pending.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    };
    if !remaining.is_empty() {
        let _writer = writer_lock.lock().await;
        match insert_analysis_result_batch(main_db, remaining).await {
            Ok(written) => {
                persisted_count.fetch_add(written, AtomicOrdering::AcqRel);
            }
            Err(flush_err) => {
                let has_prior_error = task_error.lock().await.is_some();
                if has_prior_error {
                    error!("Failed to flush remaining analysis batch after error: {flush_err:#}");
                } else {
                    return Err(flush_err);
                }
            }
        }
    }

    if let Some(err) = task_error.lock().await.take() {
        return Err(err);
    }

    Ok(AnalysisRunReport {
        processed: processed_count.load(AtomicOrdering::Acquire),
        persisted: persisted_count.load(AtomicOrdering::Acquire),
    })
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
fn analysis_file(
    fsio: &FsIo,
    file: &media_files::Model,
    lib_path: &Path,
    cancel_token: Option<CancellationToken>,
) -> Result<Option<(BlobRef, SinglePassAnalysisOutput)>> {
    let file_path = resolve_analysis_path(lib_path, &file.directory, &file.file_name);
    let expected = verified_source(file);

    let Some((source, analysis_result)) = run_with_captured_content_bytes(
        fsio,
        &file_path,
        expected.as_ref(),
        cancel_token.as_ref(),
        |bytes| {
            analyze_audio_and_default_semantic_tone_single_pass_with_bytes(
                fsio,
                &file_path,
                bytes,
                1024,
                512,
                cancel_token.clone(),
            )
        },
    )?
    else {
        info!(
            "Discarding analysis for file {} because its source changed or task was cancelled",
            file.id
        );
        return Ok(None);
    };

    Ok(analysis_result.map(|output| (source, output)))
}

/// Persist one verified analysis result inside an active `BEGIN IMMEDIATE` write
/// transaction. Returns `(wrote_analysis, wrote_semantic_tone)` so the caller can
/// track persisted row counts and invalidate the KNN cache strictly after commit.
async fn insert_analysis_result_on(
    txn: &sea_orm::DatabaseTransaction,
    observed: &media_files::Model,
    computed_source: &BlobRef,
    output: &SinglePassAnalysisOutput,
) -> Result<(bool, bool)> {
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
        return Ok((false, false));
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
        return Ok((false, false));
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
            return Ok((false, false));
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

    // Remove older analysis versions; current version is upserted via the unique
    // (file_id, analysis_version) index.
    media_analysis::Entity::delete_many()
        .filter(media_analysis::Column::FileId.eq(current.id))
        .filter(media_analysis::Column::AnalysisVersion.lt(analysis::CURRENT_ANALYSIS_VERSION))
        .exec(txn)
        .await?;

    let update_cols: Vec<media_analysis::Column> = [
        media_analysis::Column::SourceHash,
        media_analysis::Column::SourceSize,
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
        media_analysis::Column::PerceptualSpread,
        media_analysis::Column::PerceptualSharpness,
        media_analysis::Column::SourceUuid,
    ]
    .into_iter()
    .chain(seq!(N in 0..12 {[ #(media_analysis::Column::Chroma~N,)* ]}))
    .chain(seq!(N in 0..24 {[ #(media_analysis::Column::PerceptualLoudness~N,)* ]}))
    .chain(seq!(N in 0..13 {[ #(media_analysis::Column::Mfcc~N,)* ]}))
    .collect();

    media_analysis::Entity::insert(new_analysis)
        .on_conflict(
            OnConflict::columns([
                media_analysis::Column::FileId,
                media_analysis::Column::AnalysisVersion,
            ])
            .update_columns(update_cols)
            .to_owned(),
        )
        .exec(txn)
        .await?;

    // Clear any stale failure record now that analysis succeeded for this file/version.
    media_analysis_failures::Entity::delete_many()
        .filter(media_analysis_failures::Column::FileId.eq(current.id))
        .filter(
            media_analysis_failures::Column::AnalysisVersion.eq(analysis::CURRENT_ANALYSIS_VERSION),
        )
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
    Ok((true, wrote_semantic_tone))
}

/// Insert a batch of normalized analysis results (and optional Semantic Tone predictions)
/// in a single `BEGIN IMMEDIATE` SQLite transaction, invalidating the KNN cache strictly
/// after commit when at least one Semantic Tone row was written.
///
/// Returns the number of analysis rows persisted. If the batched transaction fails and
/// contains more than one item, rolls back and retries each item in its own `BEGIN IMMEDIATE`
/// transaction so valid tracks are not lost due to a single failing item.
pub(crate) async fn insert_analysis_result_batch(
    main_db: &DatabaseConnection,
    items: Vec<(media_files::Model, BlobRef, SinglePassAnalysisOutput)>,
) -> Result<usize> {
    if items.is_empty() {
        return Ok(0);
    }
    let batch_res: Result<(usize, bool)> = async {
        let txn = begin_immediate(main_db).await?;
        let mut written = 0usize;
        let mut wrote_semantic_tone = false;
        for (observed, computed_source, output) in &items {
            let (wrote_analysis, wrote_tone) =
                insert_analysis_result_on(&txn, observed, computed_source, output).await?;
            if wrote_analysis {
                written += 1;
            }
            wrote_semantic_tone |= wrote_tone;
        }
        txn.commit().await?;
        Ok((written, wrote_semantic_tone))
    }
    .await;

    match batch_res {
        Ok((written, wrote_semantic_tone)) => {
            if wrote_semantic_tone {
                invalidate_semantic_tone_knn_cache();
            }
            Ok(written)
        }
        Err(batch_err) if items.len() > 1 => {
            let mut first_err = None;
            let mut wrote_any_semantic_tone = false;
            for (observed, computed_source, output) in &items {
                let item_res: Result<bool> = async {
                    let txn = begin_immediate(main_db).await?;
                    let (_, wrote_tone) =
                        insert_analysis_result_on(&txn, observed, computed_source, output).await?;
                    txn.commit().await?;
                    Ok(wrote_tone)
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
#[cfg(test)]
async fn insert_analysis_result(
    main_db: &DatabaseConnection,
    observed: &media_files::Model,
    computed_source: BlobRef,
    output: SinglePassAnalysisOutput,
) -> Result<()> {
    let txn = begin_immediate(main_db).await?;
    let (_, wrote_semantic_tone) =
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

fn analysis_feature_columns() -> Vec<media_analysis::Column> {
    [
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
    .collect()
}

fn decode_row_f64(row: &sea_orm::QueryResult, idx: usize) -> Result<Option<f64>> {
    row.try_get_by_index::<Option<f64>>(idx)
        .or_else(|_| {
            row.try_get_by_index::<Option<Decimal>>(idx)
                .map(|d| d.and_then(|v| v.to_f64()))
        })
        .with_context(|| format!("Unable to decode analysis column {idx}"))
}

/// Computes the centralized analysis result from the database using raw `Option<f64>`
/// column decoding to bypass per-cell `Decimal` conversion overhead.
pub async fn get_centralized_analysis_result(
    main_db: &DatabaseConnection,
    file_ids: Vec<i32>,
) -> Result<AggregatedAnalysisResult> {
    let mut unique_ids = file_ids;
    unique_ids.sort_unstable();
    unique_ids.dedup();

    let columns = analysis_feature_columns();
    let mut sums = [0.0f64; 61];
    let mut counts = [0usize; 61];

    for chunk in unique_ids.chunks(500) {
        let stmt = media_analysis::Entity::find()
            .join(
                JoinType::InnerJoin,
                media_analysis::Relation::MediaFiles.def(),
            )
            .filter(current_analysis_condition())
            .filter(media_analysis::Column::FileId.is_in(chunk.iter().copied()))
            .select_only()
            .columns(columns.iter().copied())
            .build(main_db.get_database_backend());

        let rows = main_db.query_all_raw(stmt).await?;
        for row in &rows {
            for i in 0..61 {
                if let Some(value) = decode_row_f64(row, i)? {
                    sums[i] += value;
                    counts[i] += 1;
                }
            }
        }
    }

    let mean = |idx: usize| -> f64 {
        if counts[idx] > 0 {
            sums[idx] / counts[idx] as f64
        } else {
            0.0
        }
    };

    Ok(AggregatedAnalysisResult {
        rms: mean(0),
        zcr: mean(1),
        energy: mean(2),
        spectral_centroid: mean(3),
        spectral_flatness: mean(4),
        spectral_slope: mean(5),
        spectral_rolloff: mean(6),
        spectral_spread: mean(7),
        spectral_skewness: mean(8),
        spectral_kurtosis: mean(9),
        chroma: std::array::from_fn(|i| mean(10 + i)),
        perceptual_spread: mean(22),
        perceptual_sharpness: mean(23),
        perceptual_loudness: std::array::from_fn(|i| mean(24 + i)),
        mfcc: std::array::from_fn(|i| mean(48 + i)),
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

    #[test]
    fn sort_candidates_lpt_orders_descending_by_size_then_ascending_by_id() {
        let mut items = vec![
            (3, Some(100)),
            (1, None),
            (5, Some(500)),
            (2, Some(500)),
            (4, Some(250)),
        ];
        sort_candidates_lpt(&mut items);
        assert_eq!(
            items,
            vec![
                (2, Some(500)),
                (5, Some(500)),
                (4, Some(250)),
                (3, Some(100)),
                (1, None),
            ]
        );
    }

    #[tokio::test]
    async fn failed_analysis_is_persisted_skipped_and_cleared_on_content_change() -> Result<()> {
        let _ = migration::initialize_node_id(Uuid::new_v4().to_string());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;

        let temp_dir = tempfile::tempdir()?;
        let corrupt_path = temp_dir.path().join("corrupt.ogg");
        std::fs::write(&corrupt_path, b"not-a-valid-ogg-stream")?;
        let fsio = Arc::new(FsIo::new());
        let corrupt_blob = hash_file(&fsio, &corrupt_path)?;

        let file = media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set("corrupt.ogg".into()),
            directory: Set(String::new()),
            extension: Set("ogg".into()),
            file_hash: Set("corrupt-file-hash".into()),
            last_modified: Set("2027".into()),
            sample_rate: Set(44100),
            duration: Set(1.into()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            local_available: Set(true),
            content_hash: Set(Some(corrupt_blob.digest.clone())),
            content_size: Set(Some(corrupt_blob.size as i64)),
            ..Default::default()
        })
        .exec_with_returning(&db)
        .await?;

        // First run attempts the corrupt file, persists a failure row, and persists 0 analysis rows.
        let first = analysis_audio_library_with_semantic_tone_report(
            Arc::clone(&fsio),
            &db,
            temp_dir.path(),
            2,
            empty_progress_callback,
            None,
        )
        .await?;
        assert_eq!(first.processed, 1);
        assert_eq!(first.persisted, 0);
        assert_eq!(
            media_analysis_failures::Entity::find().count(&db).await?,
            1,
            "failed file must be recorded in media_analysis_failures"
        );

        // Second run skips the previously failed file with 0 re-attempts.
        let second = analysis_audio_library_with_semantic_tone_report(
            Arc::clone(&fsio),
            &db,
            temp_dir.path(),
            2,
            empty_progress_callback,
            None,
        )
        .await?;
        assert_eq!(second.processed, 0);
        assert_eq!(second.persisted, 0);

        // Changing content_hash/content_size re-enables analysis for the file.
        let new_hash = "c".repeat(64);
        media_files::Entity::update_many()
            .col_expr(media_files::Column::ContentHash, Expr::value(new_hash))
            .col_expr(media_files::Column::ContentSize, Expr::value(Some(999)))
            .filter(media_files::Column::Id.eq(file.id))
            .exec(&db)
            .await?;

        let reenabled = media_files::Entity::find()
            .filter(media_files::Column::LocalAvailable.eq(true))
            .filter(media_files::Column::Id.not_in_subquery(current_failure_subquery()))
            .all(&db)
            .await?;
        assert_eq!(reenabled.len(), 1);
        assert_eq!(reenabled[0].id, file.id);

        Ok(())
    }

    #[tokio::test]
    async fn insert_analysis_result_upserts_and_clears_failure_row() -> Result<()> {
        let _ = migration::initialize_node_id(Uuid::new_v4().to_string());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;

        let hash = "d".repeat(64);
        let file = media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set("track.ogg".into()),
            directory: Set(String::new()),
            extension: Set("ogg".into()),
            file_hash: Set("file-hash".into()),
            last_modified: Set("2027".into()),
            sample_rate: Set(44100),
            duration: Set(1.into()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            local_available: Set(true),
            content_hash: Set(Some(hash.clone())),
            content_size: Set(Some(100)),
            ..Default::default()
        })
        .exec_with_returning(&db)
        .await?;

        media_analysis_failures::Entity::insert(media_analysis_failures::ActiveModel {
            file_id: Set(file.id),
            source_hash: Set(hash.clone()),
            source_size: Set(100),
            analysis_version: Set(analysis::CURRENT_ANALYSIS_VERSION),
            error_kind: Set("decode_error".into()),
            failed_at: Set("2027-01-02T00:00:00Z".into()),
            ..Default::default()
        })
        .exec(&db)
        .await?;

        for centroid in [0.25f32, 0.75f32] {
            insert_analysis_result(
                &db,
                &file,
                BlobRef {
                    digest: hash.clone(),
                    size: 100,
                },
                SinglePassAnalysisOutput {
                    normalized: normalized_result(centroid),
                    semantic_tone: None,
                },
            )
            .await?;
        }

        let rows = media_analysis::Entity::find().all(&db).await?;
        assert_eq!(
            rows.len(),
            1,
            "ON CONFLICT must keep a single row per (file_id, version)"
        );
        assert_eq!(
            media_analysis_failures::Entity::find().count(&db).await?,
            0,
            "successful analysis must clear prior failure row"
        );
        Ok(())
    }

    #[test]
    fn single_pass_bytes_reuse_matches_path_analysis_when_model_is_none() -> Result<()> {
        let fsio = FsIo::new();
        let fixture = audio_fixture();
        let bytes = std::fs::read(&fixture)?;
        let ext = fixture.extension().and_then(|e| e.to_str());
        let path_str = fixture.to_str().expect("utf-8 fixture path");

        let from_path = analysis::analysis::analyze_audio(&fsio, path_str, 1024, 512, None)?
            .expect("path analysis result");
        let from_bytes = analysis::analysis::analyze_audio_from_bytes(bytes, ext, 1024, 512, None)?
            .expect("bytes analysis result");

        assert_eq!(from_path.rms.to_bits(), from_bytes.rms.to_bits());
        assert_eq!(from_path.energy.to_bits(), from_bytes.energy.to_bits());
        assert_eq!(from_path.zcr, from_bytes.zcr);
        assert_eq!(
            from_path.spectral_centroid.to_bits(),
            from_bytes.spectral_centroid.to_bits()
        );
        Ok(())
    }

    #[tokio::test]
    async fn transient_analysis_failures_are_not_persisted_and_retry() -> Result<()> {
        for transient in [
            "missing_file",
            "permission_denied",
            "io_error",
            "soft_timeout",
            "cancelled",
            "analysis_error",
        ] {
            assert!(
                !is_persistent_analysis_failure(transient),
                "{transient} must not be persisted"
            );
        }
        for persistent in ["decode_error", "unsupported_format", "invalid_audio"] {
            assert!(
                is_persistent_analysis_failure(persistent),
                "{persistent} must be persisted"
            );
        }

        let _ = migration::initialize_node_id(Uuid::new_v4().to_string());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;

        let temp_dir = tempfile::tempdir()?;
        let missing_path = temp_dir.path().join("temporarily_missing.ogg");
        let fsio = Arc::new(FsIo::new());

        let file = media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set("temporarily_missing.ogg".into()),
            directory: Set(String::new()),
            extension: Set("ogg".into()),
            file_hash: Set("missing-file-hash".into()),
            last_modified: Set("2027".into()),
            sample_rate: Set(44100),
            duration: Set(1.into()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            local_available: Set(true),
            content_hash: Set(Some("e".repeat(64))),
            content_size: Set(Some(1234)),
            ..Default::default()
        })
        .exec_with_returning(&db)
        .await?;

        // Direct check: permission_denied IO error must never be persisted.
        let perm_err: anyhow::Error =
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "permission denied").into();
        assert_eq!(classify_analysis_error(&perm_err), "permission_denied");
        persist_analysis_failure(&db, &file, &perm_err).await?;
        assert_eq!(
            media_analysis_failures::Entity::find().count(&db).await?,
            0,
            "permission_denied must not be persisted"
        );

        // First run encounters a missing file (transient) -> 0 failure rows persisted.
        let first = analysis_audio_library_with_semantic_tone_report(
            Arc::clone(&fsio),
            &db,
            temp_dir.path(),
            2,
            empty_progress_callback,
            None,
        )
        .await?;
        assert_eq!(first.processed, 1);
        assert_eq!(first.persisted, 0);
        assert_eq!(
            media_analysis_failures::Entity::find().count(&db).await?,
            0,
            "missing_file must not be persisted in media_analysis_failures"
        );

        // Second run still retries because no failure row was recorded.
        let second = analysis_audio_library_with_semantic_tone_report(
            Arc::clone(&fsio),
            &db,
            temp_dir.path(),
            2,
            empty_progress_callback,
            None,
        )
        .await?;
        assert_eq!(second.processed, 1);
        assert_eq!(second.persisted, 0);

        // Once the file appears with matching bytes, the retry proceeds normally.
        let fixture = audio_fixture();
        std::fs::copy(&fixture, &missing_path)?;
        let blob = hash_file(&fsio, &missing_path)?;
        media_files::Entity::update_many()
            .col_expr(media_files::Column::ContentHash, Expr::value(blob.digest))
            .col_expr(
                media_files::Column::ContentSize,
                Expr::value(Some(blob.size as i64)),
            )
            .filter(media_files::Column::Id.eq(file.id))
            .exec(&db)
            .await?;

        let third = analysis_audio_library_with_semantic_tone_report(
            Arc::clone(&fsio),
            &db,
            temp_dir.path(),
            2,
            empty_progress_callback,
            None,
        )
        .await?;
        assert_eq!(third.processed, 1);
        assert_eq!(third.persisted, 1);

        Ok(())
    }

    #[tokio::test]
    async fn wrapped_io_and_cancel_errors_classify_via_chain_and_skip_persistence() -> Result<()> {
        let _ = migration::initialize_node_id(Uuid::new_v4().to_string());
        let db = Database::connect("sqlite::memory:").await?;
        Migrator::up(&db, None).await?;

        let file = media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set("wrapped.ogg".into()),
            directory: Set(String::new()),
            extension: Set("ogg".into()),
            file_hash: Set("wrapped-file-hash".into()),
            last_modified: Set("2027".into()),
            sample_rate: Set(44100),
            duration: Set(1.into()),
            source_uuid: Set(Uuid::new_v4().to_string()),
            local_available: Set(true),
            content_hash: Set(Some("1".repeat(64))),
            content_size: Set(Some(2048)),
            ..Default::default()
        })
        .exec_with_returning(&db)
        .await?;

        let wrapped_cases = [
            (
                anyhow::Error::from(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "peer reset",
                ))
                .context("outer decode wrapper"),
                "io_error",
            ),
            (
                anyhow::Error::from(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "missing on disk",
                ))
                .context("outer decode wrapper"),
                "missing_file",
            ),
            (
                anyhow::Error::from(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "denied by OS",
                ))
                .context("outer decode wrapper"),
                "permission_denied",
            ),
            (
                anyhow::Error::from(FileReadCancelled).context("outer read wrapper"),
                "cancelled",
            ),
            (
                anyhow::anyhow!("unexpected internal failure"),
                "analysis_error",
            ),
        ];

        for (err, expected_kind) in wrapped_cases {
            assert_eq!(classify_analysis_error(&err), expected_kind);
            assert!(!is_persistent_analysis_failure(expected_kind));
            persist_analysis_failure(&db, &file, &err).await?;
        }
        assert_eq!(
            media_analysis_failures::Entity::find().count(&db).await?,
            0,
            "wrapped io, cancelled, and catch-all analysis_error must never be persisted"
        );

        let decode_err = anyhow::anyhow!("decode failed for corrupt frame");
        assert_eq!(classify_analysis_error(&decode_err), "decode_error");

        // When file_cancel is cancelled, even a decode-like error must not be persisted.
        let file_cancel = CancellationToken::new();
        let processor_cancel = CancellationToken::new();
        file_cancel.cancel();
        persist_analysis_failure_if_not_cancelled(
            &db,
            &file,
            &decode_err,
            &file_cancel,
            &processor_cancel,
        )
        .await?;
        assert_eq!(media_analysis_failures::Entity::find().count(&db).await?, 0);

        // When processor_cancel is cancelled, even a decode-like error must not be persisted.
        let file_cancel = CancellationToken::new();
        let processor_cancel = CancellationToken::new();
        processor_cancel.cancel();
        persist_analysis_failure_if_not_cancelled(
            &db,
            &file,
            &decode_err,
            &file_cancel,
            &processor_cancel,
        )
        .await?;
        assert_eq!(media_analysis_failures::Entity::find().count(&db).await?, 0);

        // When neither token is cancelled, deterministic decode_error IS persisted.
        let file_cancel = CancellationToken::new();
        let processor_cancel = CancellationToken::new();
        persist_analysis_failure_if_not_cancelled(
            &db,
            &file,
            &decode_err,
            &file_cancel,
            &processor_cancel,
        )
        .await?;
        assert_eq!(media_analysis_failures::Entity::find().count(&db).await?, 1);

        Ok(())
    }
}
