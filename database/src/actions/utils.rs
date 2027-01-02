use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use deunicode::deunicode;
use sea_orm::prelude::*;
use sea_orm::{
    DatabaseConnection, DatabaseTransaction, EntityTrait, SqliteTransactionMode,
    TransactionOptions, TransactionTrait,
};
use tokio_util::sync::CancellationToken;

/// Soft per-file timeout applied to background audio analysis so pathological
/// files cannot hold a worker slot indefinitely.
pub(crate) const PER_FILE_ANALYSIS_SOFT_TIMEOUT: Duration = Duration::from_secs(120);

/// RAII guard that cancels a child token after `timeout` elapses and aborts the
/// timer task immediately when the guard is dropped.
pub(crate) struct SoftTimeoutGuard {
    _handle: tokio::task::JoinHandle<()>,
}

impl Drop for SoftTimeoutGuard {
    fn drop(&mut self) {
        self._handle.abort();
    }
}

/// Create a child cancellation token that fires if either `parent` is cancelled
/// or `timeout` elapses.
pub(crate) fn with_soft_timeout(
    parent: Option<&CancellationToken>,
    timeout: Duration,
) -> (CancellationToken, SoftTimeoutGuard) {
    let child = match parent {
        Some(token) => token.child_token(),
        None => CancellationToken::new(),
    };
    let timer_token = child.clone();
    let handle = tokio::spawn(async move {
        tokio::time::sleep(timeout).await;
        timer_token.cancel();
    });
    (child, SoftTimeoutGuard { _handle: handle })
}

/// Open a write transaction using `BEGIN IMMEDIATE` on SQLite so the writer
/// reservation is acquired before any snapshot read. This lets SQLite honor
/// `busy_timeout` instead of failing immediately with `SQLITE_BUSY` when a
/// `DEFERRED` transaction tries to upgrade a stale WAL read snapshot.
pub(crate) async fn begin_immediate(db: &DatabaseConnection) -> Result<DatabaseTransaction, DbErr> {
    db.begin_with_options(TransactionOptions {
        sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
        ..TransactionOptions::default()
    })
    .await
}

/// Maximum concurrency for background CPU/decode workers so background indexing
/// and analysis never saturate UI/audio threads.
pub(crate) fn background_compute_concurrency() -> usize {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        2
    } else {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        (cores / 2).clamp(1, 4)
    }
}

/// Shared concurrency semaphore governing background CPU/decode workers.
///
/// Top-level async callers (`parallel_media_files!`, `run_analysis_audio_library`,
/// `semantic_tone`, [`run_background_compute`], and `fingerprint`) must acquire a
/// permit before dispatching `spawn_blocking` or Rayon `background_compute_pool()`
/// work so combined background CPU usage never exceeds
/// [`background_compute_concurrency`]. Do not acquire a permit inside a task that
/// already holds one, or it will deadlock.
pub(crate) fn background_compute_semaphore() -> &'static tokio::sync::Semaphore {
    static SEMAPHORE: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    SEMAPHORE.get_or_init(|| tokio::sync::Semaphore::new(background_compute_concurrency()))
}

/// Lower the current worker thread priority so background audio analysis yields
/// CPU time to UI and real-time audio threads.
pub(crate) fn set_low_thread_priority() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        unsafe extern "C" {
            fn setpriority(which: i32, who: u32, prio: i32) -> i32;
        }
        const PRIO_PROCESS: i32 = 0;
        // Best-effort nice adjustment on Linux/Android background threads.
        let _ = unsafe { setpriority(PRIO_PROCESS, 0, 10) };
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
        }
        const QOS_CLASS_BACKGROUND: u32 = 0x09;
        let _ = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_BACKGROUND, 0) };
    }
    #[cfg(target_os = "windows")]
    {
        unsafe extern "system" {
            fn GetCurrentThread() -> *mut core::ffi::c_void;
            fn SetThreadPriority(h_thread: *mut core::ffi::c_void, n_priority: i32) -> i32;
        }
        const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }
}

/// Shared bounded Rayon pool for background CPU-heavy tasks (semantic tone
/// backfill, fingerprint candidate matching).
pub(crate) fn background_compute_pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = background_compute_concurrency();
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|idx| format!("rune-bg-compute-{idx}"))
            .start_handler(|_| set_low_thread_priority())
            .build()
            .expect("failed to build background compute rayon thread pool")
    })
}

/// Acquire a [`background_compute_semaphore`] permit and execute `f` on the
/// dedicated low-priority [`background_compute_pool`] inside `spawn_blocking`.
///
/// Must only be called from top-level async tasks that do not already hold a
/// permit from [`background_compute_semaphore`].
pub(crate) async fn run_background_compute<F, R>(f: F) -> Result<R, tokio::task::JoinError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let permit = background_compute_semaphore().acquire().await.ok();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        background_compute_pool().install(f)
    })
    .await
}

pub trait DatabaseExecutor: Send + Sync {}

impl DatabaseExecutor for DatabaseConnection {}
impl DatabaseExecutor for DatabaseTransaction {}

pub fn first_char(s: &str) -> char {
    deunicode(s).chars().next().unwrap_or('#')
}

pub fn generate_group_name(x: &str) -> String {
    let c = first_char(x);

    if c.is_lowercase() {
        c.to_ascii_uppercase().to_string()
    } else if c.is_ascii_digit() || !c.is_alphabetic() {
        '#'.to_string()
    } else {
        c.to_string()
    }
}

#[async_trait]
pub trait CollectionDefinition: EntityTrait {
    fn group_column() -> Self::Column;
    fn id_column() -> Self::Column;

    fn visible() -> sea_orm::Condition {
        sea_orm::Condition::all()
    }
}

#[macro_export]
macro_rules! get_entity_to_cover_ids {
    ($db:expr, $entity_ids:expr, $item_entity:ident, $related_entity:ident, $relation_column_name:ident, $magic_cover_art_id:expr) => {{
        use sea_orm::sea_query::Expr;
        use sea_orm::{ColumnTrait, EntityTrait, JoinType, QueryFilter, QuerySelect};
        use std::collections::{HashMap, HashSet};
        use $crate::entities::{media_cover_art, media_files};

        let entity_ids: Vec<i32> = $entity_ids.clone();
        let mut entity_to_cover_ids: HashMap<i32, HashSet<i32>> = HashMap::new();
        for chunk in entity_ids.chunks(500) {
            let rows = <$item_entity::Entity>::find()
                .select_only()
                .column_as(<$item_entity::Column>::Id, "owner_id")
                .column_as(
                    Expr::col((media_cover_art::Entity, media_cover_art::Column::Id)),
                    "artwork_id",
                )
                .join(
                    JoinType::InnerJoin,
                    <$item_entity::Entity>::has_many($related_entity::Entity)
                        .from(<$item_entity::Column>::SourceUuid)
                        .to(<$related_entity::Column>::$relation_column_name)
                        .into(),
                )
                .join(
                    JoinType::InnerJoin,
                    <$related_entity::Entity>::belongs_to(media_files::Entity)
                        .from(<$related_entity::Column>::TrackUuid)
                        .to(media_files::Column::SourceUuid)
                        .into(),
                )
                .join(
                    JoinType::InnerJoin,
                    media_files::Entity::belongs_to(media_cover_art::Entity)
                        .from(media_files::Column::CoverArtUuid)
                        .to(media_cover_art::Column::SourceUuid)
                        .into(),
                )
                .filter(<$item_entity::Column>::Id.is_in(chunk.iter().copied()))
                .filter(media_cover_art::Column::Id.ne($magic_cover_art_id))
                .distinct()
                .into_tuple::<(i32, i32)>()
                .all($db)
                .await?;
            for (entity_id, cover_id) in rows {
                entity_to_cover_ids
                    .entry(entity_id)
                    .or_default()
                    .insert(cover_id);
            }
        }
        Ok::<HashMap<i32, HashSet<i32>>, sea_orm::DbErr>(entity_to_cover_ids)
    }};
}

#[macro_export]
macro_rules! get_cover_ids {
    ($fn_name:ident, $item_entity:ident, $related_entity:ident, $relation_column_name:ident) => {
        pub async fn $fn_name(
            db: &DatabaseConnection,
            entities: &[$item_entity::Model],
        ) -> Result<HashMap<i32, HashSet<i32>>, DbErr> {
            use $crate::get_entity_to_cover_ids;

            let entity_ids: Vec<i32> = entities.iter().map(|x| x.id).collect();
            let magic_cover_art_id = -1;

            get_entity_to_cover_ids!(
                db,
                entity_ids,
                $item_entity,
                $related_entity,
                $relation_column_name,
                magic_cover_art_id
            )
        }
    };
}

#[macro_export]
macro_rules! get_by_ids {
    ($fn_name:ident, $item_entity:ident) => {
        pub async fn $fn_name(
            db: &DatabaseConnection,
            ids: &[i32],
        ) -> Result<Vec<$item_entity::Model>, sea_orm::DbErr> {
            let mut unique_ids = ids.to_vec();
            unique_ids.sort_unstable();
            unique_ids.dedup();

            let mut items = Vec::with_capacity(unique_ids.len());
            for chunk in unique_ids.chunks(500) {
                let mut rows = <$item_entity::Entity>::find()
                    .filter(<$item_entity::Column>::Id.is_in(chunk.iter().copied()))
                    .all(db)
                    .await?;
                items.append(&mut rows);
            }

            Ok(items)
        }
    };
}

#[macro_export]
macro_rules! get_by_id {
    ($fn_name:ident, $item_entity:ident) => {
        pub async fn $fn_name(
            db: &DatabaseConnection,
            id: i32,
        ) -> Result<Option<$item_entity::Model>, sea_orm::DbErr> {
            let item = $item_entity::Entity::find()
                .filter($item_entity::Column::Id.eq(id))
                .one(db)
                .await?;

            Ok(item)
        }
    };
}

#[macro_export]
macro_rules! get_first_n {
    ($fn_name:ident, $item_entity:ident) => {
        pub async fn $fn_name(
            db: &DatabaseConnection,
            n: u64,
        ) -> Result<Vec<$item_entity::Model>, sea_orm::DbErr> {
            use sea_orm::QuerySelect;

            let item = $item_entity::Entity::find().limit(n).all(db).await?;

            Ok(item)
        }
    };
}

#[macro_export]
macro_rules! parallel_media_files_processing {
    (
        $main_db:expr,
        $batch_size:expr,
        $progress_callback:expr,
        $cancel_token:expr,
        $cursor_query:expr,
        $lib_path:expr,
        $fsio:expr,
        $process_fn:expr,
        $result_handler:expr
    ) => {
        $crate::parallel_media_files_processing!(
            $main_db,
            $batch_size,
            $progress_callback,
            $cancel_token,
            $cursor_query,
            $lib_path,
            $fsio,
            $process_fn,
            (),
            |db, file, analysis_result, _ctx| $result_handler(db, file, analysis_result),
            clone = []
        )
    };
    (
        $main_db:expr,
        $batch_size:expr,
        $progress_callback:expr,
        $cancel_token:expr,
        $cursor_query:expr,
        $lib_path:expr,
        $fsio:expr,
        $process_fn:expr,
        $result_handler:expr,
        clone = [$($cap:ident),* $(,)?]
    ) => {
        $crate::parallel_media_files_processing!(
            $main_db,
            $batch_size,
            $progress_callback,
            $cancel_token,
            $cursor_query,
            $lib_path,
            $fsio,
            $process_fn,
            (),
            |db, file, analysis_result, _ctx| $result_handler(db, file, analysis_result),
            clone = [$($cap),*]
        )
    };
    (
        $main_db:expr,
        $batch_size:expr,
        $progress_callback:expr,
        $cancel_token:expr,
        $cursor_query:expr,
        $lib_path:expr,
        $fsio:expr,
        $process_fn:expr,
        $handler_ctx:expr,
        $result_handler:expr
    ) => {
        $crate::parallel_media_files_processing!(
            $main_db,
            $batch_size,
            $progress_callback,
            $cancel_token,
            $cursor_query,
            $lib_path,
            $fsio,
            $process_fn,
            $handler_ctx,
            $result_handler,
            clone = []
        )
    };
    (
        $main_db:expr,
        $batch_size:expr,
        $progress_callback:expr,
        $cancel_token:expr,
        $cursor_query:expr,
        $lib_path:expr,
        $fsio:expr,
        $process_fn:expr,
        $handler_ctx:expr,
        $result_handler:expr,
        clone = [$($cap:ident),* $(,)?]
    ) => {{
        use async_channel;
        use log::{error, info, warn};
        use std::sync::Arc;
        use tokio::sync::{Mutex, Semaphore};
        use tokio::task::{self, JoinSet};
        use tokio_util::sync::CancellationToken;
        use $crate::actions::utils::ParallelMediaFilesResult;

        anyhow::ensure!($batch_size > 0, "Batch size must be positive");
        let cursor_query_clone = $cursor_query.clone();
        let (tx, rx) = async_channel::bounded($batch_size);
        info!("Batch size: {}", $batch_size);
        let total_tasks = cursor_query_clone.count($main_db).await? as usize;
        info!("Total tasks: {}", { total_tasks });
        let processed_count = Arc::new(Mutex::new(0));
        // SQLite has one writer. Queue writes before acquiring pool connections
        // so analysis workers cannot occupy the entire pool waiting for a lock.
        let result_lock = Arc::new(Mutex::new(()));
        let handler_ctx = $handler_ctx;

        let processor_cancel_token = match $cancel_token.as_ref() {
            Some(token) => token.child_token(),
            None => CancellationToken::new(),
        };
        let task_error = Arc::new(Mutex::new(None));
        let producer_cancel_token = processor_cancel_token.clone();
        let producer = {
            let cursor_query_clone = $cursor_query.clone();
            let tx = tx.clone(); // Clone sender for producer
            async move {
                let mut cursor = cursor_query_clone.cursor_by(media_files::Column::Id);
                loop {
                    if producer_cancel_token.is_cancelled() {
                        info!("Cancellation requested. Exiting producer loop.");
                        if let Err(e) = tx.send(None).await {
                            warn!("Failed to send termination signal: {:#?}", { e });
                        }
                        break;
                    }

                    let files = match cursor
                        .first($batch_size.try_into().unwrap())
                        .all($main_db)
                        .await
                    {
                        Ok(f) => f,
                        Err(e) => {
                            error!("Database error: {e:?}");
                            // Send termination signal on error
                            if let Err(e) = tx.send(None).await {
                                warn!("Failed to send termination signal: {:#?}", { e });
                            }
                            return Err(e);
                        }
                    };

                    if files.is_empty() {
                        info!("No more files to process. Exiting loop.");
                        // Handle the error gracefully
                        if let Err(e) = tx.send(None).await {
                            error!("Failed to send termination signal: {:#?}", e);
                        }
                        break;
                    }

                    for file in &files {
                        // Check cancellation before each send
                        if producer_cancel_token.is_cancelled() {
                            info!("Cancellation requested during file sending.");
                            if let Err(e) = tx.send(None).await {
                                warn!("Failed to send termination signal: {:#?}", { e });
                            }
                            return Ok(());
                        }

                        match tx.send(Some(file.clone())).await {
                            Ok(_) => {}
                            Err(e) => {
                                warn!("Failed to send file: {:#?}", { e });
                                return Ok(());
                            }
                        }
                    }

                    if let Some(last_file) = files.last() {
                        info!("Moving cursor after file ID: {}", last_file.id);
                        cursor.after(last_file.id);
                    } else {
                        break;
                    }
                }

                Ok(())
            }
        };

        let consumer_cancel_token = processor_cancel_token.clone();
        let max_decode_concurrency =
            ($batch_size).min($crate::actions::utils::background_compute_concurrency());
        let global_semaphore = $crate::actions::utils::background_compute_semaphore();
        let local_semaphore = Arc::new(Semaphore::new(max_decode_concurrency));
        let max_writer_queue = max_decode_concurrency.saturating_mul(2).max(2);
        let writer_queue_semaphore = Arc::new(Semaphore::new(max_writer_queue));
        let consumer = {
            let processed_count = Arc::clone(&processed_count);
            let progress_callback = Arc::clone(&$progress_callback);
            let task_error = Arc::clone(&task_error);
            async move {
                let mut active_tasks = JoinSet::new();

                while let Ok(file_option) = rx.recv().await {
                    match file_option {
                        Some(file) => {
                            if consumer_cancel_token.is_cancelled() {
                                info!("Cancellation requested. Exiting consumer loop.");
                                break;
                            }

                            let main_db = $main_db.clone();
                            let local_semaphore = local_semaphore.clone();
                            let local_permit = match local_semaphore.acquire_owned().await {
                                Ok(permit) => permit,
                                Err(e) => {
                                    error!("Failed to acquire local semaphore: {e:?}");
                                    continue;
                                }
                            };
                            let permit = match global_semaphore.acquire().await {
                                Ok(permit) => permit,
                                Err(e) => {
                                    drop(local_permit);
                                    error!("Failed to acquire global semaphore: {e:?}");
                                    continue;
                                }
                            };
                            if consumer_cancel_token.is_cancelled() {
                                drop(permit);
                                drop(local_permit);
                                info!("Cancellation requested before starting file work.");
                                break;
                            }

                            let lib_path = Arc::clone(&$lib_path);
                            let fsio = $fsio.clone();
                            $(let $cap = Arc::clone(&$cap);)*
                            let processed_count = Arc::clone(&processed_count);
                            let progress_callback = Arc::clone(&progress_callback);
                            let result_lock = Arc::clone(&result_lock);
                            let writer_queue_semaphore = Arc::clone(&writer_queue_semaphore);
                            let handler_ctx = handler_ctx.clone();
                            let task_error = Arc::clone(&task_error);
                            let processor_cancel_token = consumer_cancel_token.clone();
                            let (process_cancel_token, timeout_guard) =
                                $crate::actions::utils::with_soft_timeout(
                                    Some(&processor_cancel_token),
                                    $crate::actions::utils::PER_FILE_ANALYSIS_SOFT_TIMEOUT,
                                );
                            let file_clone = file.clone();
                            while let Some(result) = active_tasks.try_join_next() {
                                if let Err(e) = result {
                                    error!("Task join error: {e:?}");
                                }
                            }
                            active_tasks.spawn(async move {
                                let analysis_result = task::spawn_blocking(move || {
                                    let process_fn = $process_fn;
                                    process_fn(
                                        fsio.as_ref(),
                                        &file_clone,
                                        &lib_path,
                                        Some(process_cancel_token),
                                    )
                                    // Pass the cloned token
                                })
                                .await;
                                drop(timeout_guard);

                                // Bound the number of decoded outputs waiting on the
                                // SQLite writer lock before releasing the decode permit
                                // so CPU decoding overlaps with writes without unbounded memory.
                                let writer_permit = match writer_queue_semaphore
                                    .acquire_owned()
                                    .await
                                {
                                    Ok(permit) => Some(permit),
                                    Err(e) => {
                                        error!("Failed to acquire writer queue semaphore: {e:?}");
                                        None
                                    }
                                };

                                // Release the CPU/decode slot before waiting on the
                                // SQLite writer lock when concurrency > 1 so the next
                                // track can decode while this track persists its results.
                                // When concurrency is 1, hold the slot through the write
                                // so a write failure stops queued files immediately.
                                let permits = if max_decode_concurrency > 1 {
                                    drop(permit);
                                    drop(local_permit);
                                    None
                                } else {
                                    Some((permit, local_permit))
                                };

                                let handler_result = match analysis_result
                                    .with_context(|| "Failed to spawn analysis task")
                                {
                                    Ok(analysis_result) => {
                                        let _writer = result_lock.lock().await;
                                        let result = $result_handler(
                                            &main_db,
                                            file,
                                            analysis_result,
                                            handler_ctx,
                                        )
                                        .await;
                                        drop(_writer);
                                        drop(writer_permit);
                                        result
                                    }
                                    Err(e) => {
                                        drop(writer_permit);
                                        ParallelMediaFilesResult::FileFailed(e)
                                    }
                                };

                                match handler_result {
                                    ParallelMediaFilesResult::Processed => {}
                                    ParallelMediaFilesResult::FileFailed(error) => {
                                        warn!("File processing failed: {error:#}");
                                    }
                                    ParallelMediaFilesResult::TaskFailed(error) => {
                                        error!("Task processing failed: {error:#}");
                                        processor_cancel_token.cancel();
                                        let mut first_error = task_error.lock().await;
                                        if first_error.is_none() {
                                            *first_error = Some(error);
                                        }
                                    }
                                }

                                let mut count = processed_count.lock().await;
                                *count += 1;
                                progress_callback(*count, total_tasks);
                                drop(permits);
                            });
                        }
                        None => {
                            info!("No files left, waiting for active tasks to complete...");
                            break;
                        }
                    }
                }

                // Close the queue so a blocked producer can finish on cancellation.
                rx.close();
                while let Some(result) = active_tasks.join_next().await {
                    if let Err(e) = result {
                        error!("Task join error: {e:?}");
                    }
                }
                info!("Scanning task finished.");

                Ok::<(), sea_orm::DbErr>(())
            }
        };

        let (producer_result, consumer_result) = futures::join!(producer, consumer);

        producer_result?;
        consumer_result?;
        if let Some(error) = task_error.lock().await.take() {
            return Err(error);
        }
        let processed = *processed_count.lock().await;
        Ok(processed)
    }};
}

pub enum ParallelMediaFilesResult {
    Processed,
    FileFailed(anyhow::Error),
    TaskFailed(anyhow::Error),
}
