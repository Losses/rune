//! Local album, disc, and audio metadata catalog.

mod artist_identity;
mod columns;
mod credits;
pub(super) mod cue;
mod details;
pub(crate) use details::encode_provenance;
pub(crate) mod lifecycle;
pub(super) mod portable;
pub(crate) mod queries;
mod recording_identity;
mod recordings;
pub use recordings::{
    recording_metadata, register_recording_source, replace_recording_credit_source,
    update_recording_source_quality,
};
mod release_group;
pub(super) mod summary;
pub(crate) mod synced;
mod tracks;
pub(in crate::actions) use tracks::release_durations;
pub use tracks::{disc_track_ids, release_track_metadata};

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::Result;
use metadata::{
    model::{
        AlbumMetadata, AlbumSource, AudioEncodingInfo, AudioMetadata, Credit, DiscMetadata,
        FieldSource, MetadataBase, MetadataSourceKind,
    },
    resolve::LocalMetadata,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, ExprTrait, FromQueryResult, QueryResult,
    SqliteTransactionMode, TransactionOptions, TransactionSession, TransactionTrait, Value,
    sea_query::{
        Alias, Asterisk, BinOper, Expr, InsertStatement, IntoTableRef, LikeExpr, OnConflict, Order,
        Query, SelectStatement,
    },
};
use uuid::Uuid;

use crate::entities::{
    media_files,
    music_metadata::{
        album_evidence, album_summaries, albums as orm_albums, audio as orm_audio, dirty_summaries,
        dirty_tracks as orm_dirty_tracks, disc_evidence, discs as orm_discs,
    },
};
use details::Selection;

type Winners = BTreeMap<&'static str, i32>;

/// The scope of a credit contributed by one indexed audio file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum CreditScope {
    Album = 0,
    Disc = 1,
    Audio = 2,
}

/// Replace the credits contributed by one provider within a write transaction.
pub async fn replace_credit_source(
    db: &DatabaseTransaction,
    track_id: Uuid,
    scope: CreditScope,
    source: MetadataSourceKind,
    provider: &str,
    values: &[Credit],
) -> Result<bool> {
    let tx = db.begin().await?;
    let updated = credits::replace_source(&tx, track_id, scope, source, provider, values).await?;
    tx.commit().await?;
    Ok(updated)
}

const AUDIO_COLUMNS: &[&[&str]] = &[
    &[
        "file_id",
        "id",
        "disc_id",
        "recording_id",
        "recording_mbid",
        "recording_isrc",
        "recording_content_hash",
        "recording_content_size",
        "release_track_mbid",
        "title",
        "track_title_key",
        "duration_ms",
        "import_date",
    ],
    columns::COMMON,
    columns::AUDIO,
    columns::ENCODING,
];
const ALBUM_COLUMNS: &[&[&str]] = &[
    &[
        "file_id",
        "title",
        "tag_title",
        "title_priority",
        "version_priority",
    ],
    columns::COMMON,
    columns::ALBUM,
];
const DISC_COLUMNS: &[&[&str]] = &[
    &["file_id", "title", "title_priority"],
    columns::COMMON,
    columns::DISC,
];

fn evidence_upsert(
    table: impl IntoTableRef,
    columns: &[&[&str]],
    values: Vec<Value>,
) -> Result<InsertStatement> {
    let names = columns.iter().flat_map(|group| group.iter().copied());
    let updates = names
        .clone()
        .filter(|name| !matches!(*name, "file_id" | "import_date"));
    let mut query = Query::insert();
    query
        .into_table(table)
        .columns(names.map(Alias::new))
        .values(values.into_iter().map(Expr::val))?
        .on_conflict(
            OnConflict::column(Alias::new("file_id"))
                .update_columns(updates.map(Alias::new))
                .to_owned(),
        );
    Ok(query)
}

async fn evidence_upsert_batch(
    db: &DatabaseTransaction,
    table: impl IntoTableRef + Clone,
    columns: &[&[&str]],
    rows: &[Vec<Value>],
    chunk_size: usize,
) -> Result<()> {
    let names: Vec<&str> = columns
        .iter()
        .flat_map(|group| group.iter().copied())
        .collect();
    let updates: Vec<Alias> = names
        .iter()
        .copied()
        .filter(|name| !matches!(*name, "file_id" | "import_date"))
        .map(Alias::new)
        .collect();
    for chunk in rows.chunks(chunk_size) {
        let mut query = Query::insert();
        query
            .into_table(table.clone())
            .columns(names.iter().copied().map(Alias::new));
        for values in chunk {
            query.values(values.iter().cloned().map(Expr::val))?;
        }
        query.on_conflict(
            OnConflict::column(Alias::new("file_id"))
                .update_columns(updates.clone())
                .to_owned(),
        );
        db.execute(&query).await?;
    }
    Ok(())
}

pub(super) fn column(column: impl ColumnTrait) -> Expr {
    Expr::col(column.as_column_ref())
}

pub(super) fn nocase(expr: Expr) -> Expr {
    expr.binary(BinOper::Custom("COLLATE"), Expr::custom_keyword("NOCASE"))
}

pub(super) fn like_pattern(pattern: &str) -> LikeExpr {
    LikeExpr::new(pattern).escape('!')
}

pub(super) async fn query_models<T: FromQueryResult>(
    db: &impl ConnectionTrait,
    query: &SelectStatement,
) -> Result<Vec<T>> {
    db.query_all(query)
        .await?
        .iter()
        .map(|row| Ok(T::from_query_result(row, "")?))
        .collect()
}

pub(super) fn scalar(query: SelectStatement) -> Expr {
    Expr::SubQuery(None, Box::new(query.into()))
}

#[allow(dead_code)]
pub(super) async fn contains(db: &impl ConnectionTrait, file_id: i32) -> Result<bool> {
    use crate::entities::music_metadata::native_audio;
    Ok(db
        .query_one(
            Query::select()
                .expr(Expr::val(1))
                .from(native_audio::Entity)
                .and_where(native_audio::Column::FileId.eq(file_id)),
        )
        .await?
        .is_some())
}

pub(super) async fn batch_contains(
    db: &impl ConnectionTrait,
    file_ids: &[i32],
) -> Result<HashSet<i32>> {
    use crate::entities::music_metadata::native_audio;
    use sea_orm::{EntityTrait, QueryFilter, QuerySelect};
    if file_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut present = HashSet::with_capacity(file_ids.len());
    for chunk in file_ids.chunks(500) {
        let rows: Vec<i32> = native_audio::Entity::find()
            .select_only()
            .column(native_audio::Column::FileId)
            .filter(native_audio::Column::FileId.is_in(chunk.iter().copied()))
            .into_tuple()
            .all(db)
            .await?;
        present.extend(rows);
    }
    Ok(present)
}

/// Rows per multi-row INSERT statement issued while reconciling a batch.
pub(super) const INSERT_CHUNK: usize = 64;

/// Catalog work one scan batch has already written for its earlier files.
///
/// Entries are recorded only once every write for a file succeeded, so a caller that rolls
/// back its per-file savepoint after an error never leaves an entry behind.
#[derive(Clone, Default)]
pub(super) struct StoreBatchCache {
    ensured_discs: HashSet<(Uuid, i32)>,
    queued_scopes: HashSet<String>,
    editions: HashMap<(String, release_group::ReleaseKeys), Uuid>,
}

#[cfg(test)]
pub(super) async fn store(
    db: &DatabaseTransaction,
    file: &media_files::Model,
    metadata: &LocalMetadata,
    moved_from: Option<&str>,
) -> Result<()> {
    store_in_batch(
        db,
        file,
        metadata,
        moved_from,
        false,
        &mut StoreBatchCache::default(),
    )
    .await
}

/// Store one file of a scan batch. `is_new_file` declares that `file.id` was inserted in this
/// transaction and still has no `music_metadata_*` rows, which makes replacing its previous
/// evidence unnecessary.
pub(super) async fn store_in_batch(
    db: &DatabaseTransaction,
    file: &media_files::Model,
    metadata: &LocalMetadata,
    moved_from: Option<&str>,
    is_new_file: bool,
    cache: &mut StoreBatchCache,
) -> Result<()> {
    store_on(db, file, metadata, moved_from, false, is_new_file, cache).await?;
    Ok(())
}

/// Store a batch of brand-new local files in one pass using chunked multi-row
/// inserts across all `music_metadata_*` evidence tables. Callers must wrap
/// this in a savepoint and fall back to per-file `store_in_batch` on error.
pub(super) async fn store_fresh_batch(
    db: &DatabaseTransaction,
    items: &[(&media_files::Model, &LocalMetadata)],
    cache: &mut StoreBatchCache,
) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let import_date = jiff::Timestamp::now().to_string();
    let mut audio_rows = Vec::with_capacity(items.len());
    let mut album_rows = Vec::with_capacity(items.len());
    let mut disc_rows = Vec::with_capacity(items.len());
    let mut file_ids = Vec::with_capacity(items.len());
    let mut release_key_items = Vec::with_capacity(items.len());
    let mut meta_items = Vec::with_capacity(items.len());

    for &(file, metadata) in items {
        let file_id = file.id;
        let source_uuid = file.source_uuid.parse()?;
        let (album, disc, audio) = (&metadata.album, &metadata.disc, &metadata.audio);
        let AlbumSource::Local { directory_path } = &album.source else {
            anyhow::bail!("expected local album source");
        };
        let mut keys = release_group::ReleaseKeys::from_track(metadata);
        let local_key = keys.local_key(directory_path);
        let scope = release_group::directory_scope(directory_path, local_key.as_deref());
        let edition_key = (scope.clone(), keys.cache_key());
        let album_id = match cache.editions.get(&edition_key) {
            Some(&id) => id,
            None => {
                let id = release_group::album_id(
                    db,
                    directory_path,
                    local_key.as_deref(),
                    file_id,
                    &keys,
                    None,
                )
                .await?;
                cache.editions.insert(edition_key, id);
                id
            }
        };
        let disc_key = (album_id, disc.disc_number as i32);
        let disc_id = if cache.ensured_discs.contains(&disc_key) {
            disc_id(album_id, disc.disc_number)
        } else {
            let id = ensure_disc(db, album_id, disc.disc_number).await?;
            lifecycle::queue_disc(db, &id).await?;
            cache.ensured_discs.insert(disc_key);
            id
        };
        if !cache.queued_scopes.contains(&scope) {
            release_group::queue(db, &scope).await?;
            cache.queued_scopes.insert(scope);
        }
        let ids = metadata::model::RecordingIdentifiers {
            musicbrainz_id: external_uuid(&audio.base, "musicbrainz:recording"),
            isrc: audio.isrc.as_deref().and_then(recording_identity::isrc),
        };
        let recording_id = recording_identity::prepare_source(
            db,
            None,
            recording_identity::audio_fallback(source_uuid),
            &ids,
            false,
        )
        .await?;

        let mut values = vec![
            file_id.into(),
            source_uuid.to_string().into(),
            disc_id.into(),
            recording_id.to_string().into(),
            ids.musicbrainz_id.map(|id| id.to_string()).into(),
            ids.isrc.into(),
            file.content_hash.clone().into(),
            file.content_size.into(),
            external_uuid(&audio.base, "musicbrainz:release-track")
                .map(|id| id.to_string())
                .into(),
            audio.title.clone().into(),
            tracks::title_key(&audio.title).into(),
            columns::bind_duration(audio.base.duration_ms)?,
            import_date.clone().into(),
        ];
        columns::bind_common(&audio.base, &mut values)?;
        columns::bind_audio(audio, &mut values)?;
        columns::bind_encoding(
            audio
                .encoding
                .as_ref()
                .unwrap_or(&AudioEncodingInfo::default()),
            &mut values,
        )?;
        audio_rows.push(values);

        let mut values = vec![
            file_id.into(),
            release_group::album_title(metadata).into(),
            metadata
                .diagnostics
                .raw_tags
                .get("ALBUM")
                .and_then(|values| values.last())
                .cloned()
                .into(),
            release_group::title_priority(metadata).into(),
            release_group::version_priority(metadata).into(),
        ];
        columns::bind_common(&album.base, &mut values)?;
        columns::bind_album(album, &mut values)?;
        album_rows.push(values);

        let mut values = vec![
            file_id.into(),
            disc.title.clone().into(),
            title_rank(disc).into(),
        ];
        columns::bind_common(&disc.base, &mut values)?;
        columns::bind_disc(disc, &mut values)?;
        disc_rows.push(values);

        file_ids.push(file_id);
        release_key_items.push((file_id, album_id, keys));
        meta_items.push((file_id, metadata));
    }

    evidence_upsert_batch(db, orm_audio::Entity, AUDIO_COLUMNS, &audio_rows, 16).await?;
    evidence_upsert_batch(db, album_evidence::Entity, ALBUM_COLUMNS, &album_rows, 20).await?;
    evidence_upsert_batch(db, disc_evidence::Entity, DISC_COLUMNS, &disc_rows, 32).await?;

    use crate::entities::music_metadata::native_audio;
    for chunk in file_ids.chunks(128) {
        let mut insert = Query::insert();
        insert
            .into_table(native_audio::Entity)
            .columns([native_audio::Column::FileId]);
        for &file_id in chunk {
            insert.values_panic([Expr::val(file_id)]);
        }
        db.execute(insert.on_conflict(OnConflict::new().do_nothing().to_owned()))
            .await?;
    }

    release_group::store_fresh_batch(db, &release_key_items).await?;
    credits::store_fresh_batch(db, &meta_items).await?;
    details::store_fresh_batch(db, &meta_items).await?;
    Ok(())
}

async fn store_on(
    db: &DatabaseTransaction,
    file: &media_files::Model,
    metadata: &LocalMetadata,
    moved_from: Option<&str>,
    managed: bool,
    is_new_file: bool,
    cache: &mut StoreBatchCache,
) -> Result<String> {
    let file_id = file.id;
    let source_uuid = file.source_uuid.parse()?;
    let (album, disc, audio) = (&metadata.album, &metadata.disc, &metadata.audio);
    let AlbumSource::Local { directory_path } = &album.source else {
        anyhow::bail!("expected local album source");
    };
    let mut keys = release_group::ReleaseKeys::from_track(metadata);
    let managed_key = if managed {
        Some(release_group::managed_key(db, source_uuid, &keys).await?)
    } else {
        keys.local_key(directory_path)
    };

    // Only new local files can reuse a match without checking previous membership.
    let local_scope = release_group::directory_scope(directory_path, managed_key.as_deref());
    let edition_key = (!managed && moved_from.is_none() && is_new_file)
        .then(|| (local_scope.clone(), keys.cache_key()));
    let album_id = match edition_key.as_ref().and_then(|key| cache.editions.get(key)) {
        Some(&id) => id,
        None => {
            release_group::album_id(
                db,
                directory_path,
                managed_key.as_deref(),
                file_id,
                &keys,
                moved_from,
            )
            .await?
        }
    };
    let scope = if managed {
        db.query_one(
            Query::select()
                .column(orm_albums::Column::DirectoryScope)
                .from(orm_albums::Entity)
                .and_where(Expr::col(orm_albums::Column::Id).eq(Expr::val(album_id.to_string()))),
        )
        .await?
        .ok_or_else(|| anyhow::anyhow!("indexed edition disappeared"))?
        .try_get::<String>("", "directory_scope")?
    } else {
        local_scope
    };
    let disc_key = (album_id, disc.disc_number as i32);
    let disc_cached = cache.ensured_discs.contains(&disc_key);
    let disc_id = if disc_cached {
        disc_id(album_id, disc.disc_number)
    } else {
        ensure_disc(db, album_id, disc.disc_number).await?
    };
    if is_new_file {
        // A just-inserted file has no previous disc or release track to move,
        // and the first file for this disc already queued it in this batch.
        if !disc_cached {
            lifecycle::queue_disc(db, &disc_id).await?;
        }
    } else {
        tracks::prepare_move(db, file_id, &disc_id).await?;
    }
    let ids = metadata::model::RecordingIdentifiers {
        musicbrainz_id: external_uuid(&audio.base, "musicbrainz:recording"),
        isrc: audio.isrc.as_deref().and_then(recording_identity::isrc),
    };
    let recording_id = if is_new_file {
        recording_identity::prepare_source(
            db,
            None,
            recording_identity::audio_fallback(source_uuid),
            &ids,
            false,
        )
        .await?
    } else {
        recording_identity::prepare_audio(
            db,
            source_uuid,
            &ids,
            (file.content_hash.as_deref(), file.content_size),
        )
        .await?
    };

    // The conflict clause preserves the original import date.
    let mut values = vec![
        file_id.into(),
        source_uuid.to_string().into(),
        disc_id.into(),
        recording_id.to_string().into(),
        ids.musicbrainz_id.map(|id| id.to_string()).into(),
        ids.isrc.into(),
        file.content_hash.clone().into(),
        file.content_size.into(),
        external_uuid(&audio.base, "musicbrainz:release-track")
            .map(|id| id.to_string())
            .into(),
        audio.title.clone().into(),
        tracks::title_key(&audio.title).into(),
        columns::bind_duration(audio.base.duration_ms)?,
        jiff::Timestamp::now().to_string().into(),
    ];
    columns::bind_common(&audio.base, &mut values)?;
    columns::bind_audio(audio, &mut values)?;
    columns::bind_encoding(
        audio
            .encoding
            .as_ref()
            .unwrap_or(&AudioEncodingInfo::default()),
        &mut values,
    )?;
    db.execute(&evidence_upsert(orm_audio::Entity, AUDIO_COLUMNS, values)?)
        .await?;
    // Replace all evidence for this track within the caller's scan transaction.
    let mut values = vec![
        file_id.into(),
        release_group::album_title(metadata).into(),
        metadata
            .diagnostics
            .raw_tags
            .get("ALBUM")
            .and_then(|values| values.last())
            .cloned()
            .into(),
        release_group::title_priority(metadata).into(),
        release_group::version_priority(metadata).into(),
    ];
    columns::bind_common(&album.base, &mut values)?;
    columns::bind_album(album, &mut values)?;
    db.execute(&evidence_upsert(
        album_evidence::Entity,
        ALBUM_COLUMNS,
        values,
    )?)
    .await?;
    let mut values = vec![
        file_id.into(),
        disc.title.clone().into(),
        title_rank(disc).into(),
    ];
    columns::bind_common(&disc.base, &mut values)?;
    columns::bind_disc(disc, &mut values)?;
    db.execute(&evidence_upsert(
        disc_evidence::Entity,
        DISC_COLUMNS,
        values,
    )?)
    .await?;
    use crate::entities::music_metadata::native_audio;
    db.execute(
        Query::insert()
            .into_table(native_audio::Entity)
            .columns([native_audio::Column::FileId])
            .values_panic([Expr::val(file_id)])
            .on_conflict(OnConflict::new().do_nothing().to_owned()),
    )
    .await?;
    release_group::store(db, file_id, album_id, keys, is_new_file).await?;
    if !cache.queued_scopes.contains(&scope) {
        release_group::queue(db, &scope).await?;
    }
    credits::store(db, file_id, metadata, is_new_file).await?;
    details::store(db, file_id, metadata, is_new_file).await?;
    cache.ensured_discs.insert(disc_key);
    cache.queued_scopes.insert(scope.clone());
    if let Some(key) = edition_key {
        cache.editions.insert(key, album_id);
    }
    Ok(scope)
}

pub(in crate::actions) async fn store_download(
    db: &DatabaseTransaction,
    file: &media_files::Model,
    metadata: &LocalMetadata,
) -> Result<()> {
    let scope = store_on(
        db,
        file,
        metadata,
        None,
        true,
        false,
        &mut StoreBatchCache::default(),
    )
    .await?;
    recording_identity::reconcile(db).await?;
    release_group::refresh_scope(db, &scope).await
}

pub(crate) async fn reconcile_recordings(db: &impl ConnectionTrait) -> Result<()> {
    recording_identity::reconcile(db).await?;
    tracks::reconcile(db).await?;
    summary::reconcile(db).await
}

pub(super) async fn ensure_tracks_current(db: &sea_orm::DatabaseConnection) -> Result<()> {
    if db
        .query_one(
            Query::select()
                .expr(Expr::val(1))
                .from(orm_dirty_tracks::Entity)
                .union(
                    sea_orm::sea_query::UnionType::All,
                    Query::select()
                        .expr(Expr::val(1))
                        .from(dirty_summaries::Entity)
                        .to_owned(),
                )
                .limit(1),
        )
        .await?
        .is_some()
    {
        // Acquire the writer reservation before reading the queues so SQLite can wait for sync.
        let tx = db
            .begin_with_options(TransactionOptions {
                sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
                ..Default::default()
            })
            .await?;
        tracks::reconcile(&tx).await?;
        summary::reconcile(&tx).await?;
        tx.commit().await?;
    }
    Ok(())
}

pub(crate) async fn project_synced_track(
    db: &DatabaseTransaction,
    track: Uuid,
) -> Result<(), sea_orm::DbErr> {
    let key = track.to_string();
    let previous = lifecycle::audio_disc(db, &key).await?;
    if previous.is_some() {
        recording_identity::invalidate_stale_file(db, &key)
            .await
            .map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?;
    }
    if let Some(projected) = synced::project(db, track, previous.is_none()).await? {
        lifecycle::finish_portable_projection(
            db,
            projected.file_id,
            &projected.album_id,
            &projected.disc_id,
            previous,
        )
        .await
        .map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?;
    }
    Ok(())
}

pub(super) async fn track_album_directory(
    db: &impl ConnectionTrait,
    file_id: i32,
) -> Result<Option<String>> {
    let row = db
        .query_one(
            Query::select()
                .column(orm_albums::Column::DirectoryPath.as_column_ref())
                .from(orm_audio::Entity)
                .inner_join(
                    orm_discs::Entity,
                    column(orm_discs::Column::Id).eq(column(orm_audio::Column::DiscId)),
                )
                .inner_join(
                    orm_albums::Entity,
                    column(orm_albums::Column::Id).eq(column(orm_discs::Column::AlbumId)),
                )
                .and_where(orm_audio::Column::FileId.eq(file_id)),
        )
        .await?;
    row.map(|row| Ok(row.try_get("", "directory_path")?))
        .transpose()
}

/// A disc ID is stable for its assigned release and medium number.
fn disc_id(album: Uuid, number: u32) -> String {
    Uuid::new_v5(&album, &number.to_be_bytes()).to_string()
}

async fn ensure_disc(db: &DatabaseTransaction, album: Uuid, number: u32) -> Result<String> {
    let id = disc_id(album, number);
    db.execute(
        Query::insert()
            .into_table(orm_discs::Entity)
            .columns([
                orm_discs::Column::Id,
                orm_discs::Column::AlbumId,
                orm_discs::Column::DiscNumber,
            ])
            .values_panic([
                Expr::val(id.clone()),
                Expr::val(album.to_string()),
                Expr::val(i64::from(number)),
            ])
            .on_conflict(OnConflict::new().do_nothing().to_owned()),
    )
    .await?;
    Ok(id)
}

pub(super) async fn reconcile_releases(
    db: &sea_orm::DatabaseConnection,
    store: &crate::sync::SeaOrmSyncStore,
    cancellation: Option<&tokio_util::sync::CancellationToken>,
) -> Result<()> {
    release_group::reconcile(db, store, cancellation).await
}

/// Retrieve resolved track metadata using its catalog UUID.
pub async fn audio_metadata(db: &impl TransactionTrait, id: Uuid) -> Result<Option<AudioMetadata>> {
    let tx = db.begin().await?;
    recording_identity::reconcile(&tx).await?;
    let recording: Expr = Expr::case(
        queries::matches_content(),
        column(orm_audio::Column::RecordingId),
    )
    .finally(Expr::val(None::<String>))
    .into();
    let row = tx
        .query_one(
            Query::select()
                .column((orm_audio::Entity, Asterisk))
                .column(orm_discs::Column::AlbumId.as_column_ref())
                .expr_as(recording, "current_recording_id")
                .from(orm_audio::Entity)
                .inner_join(
                    orm_discs::Entity,
                    column(orm_discs::Column::Id).eq(column(orm_audio::Column::DiscId)),
                )
                .left_join(
                    media_files::Entity,
                    column(media_files::Column::Id).eq(column(orm_audio::Column::FileId)),
                )
                .and_where(orm_audio::Column::Id.eq(id.to_string())),
        )
        .await?;
    let Some(row) = row else {
        tx.commit().await?;
        return Ok(None);
    };

    // Load the scalar row and its multi-valued fields from the same read snapshot.
    let file_id = row.try_get("", "file_id")?;
    let mut audio = AudioMetadata {
        base: MetadataBase {
            id,
            duration_ms: columns::duration(&row)?,
            import_date: row.try_get("", "import_date")?,
            ..Default::default()
        },
        title: row.try_get("", "title")?,
        disc_id: Some(uuid(&row, "disc_id")?),
        recording_id: optional_uuid(&row, "current_recording_id")?,
        album_id: Some(uuid(&row, "album_id")?),
        ..Default::default()
    };

    let mut winners = Winners::new();
    columns::fill_common(&mut audio.base, &row, file_id, &mut winners)?;
    columns::fill_audio(&mut audio, &row, file_id, &mut winners)?;
    let mut encoding = AudioEncodingInfo::default();
    columns::fill_encoding(&mut encoding, &row, file_id, &mut winners)?;
    audio.encoding = (encoding != AudioEncodingInfo::default()).then_some(encoding);
    let lists = details::load(
        &tx,
        Selection::Audio(file_id),
        None,
        &mut audio.base,
        &winners,
    )
    .await?;
    audio.fingerprints = lists.fingerprints;
    tx.commit().await?;
    Ok(Some(audio))
}

/// Retrieve a disc, resolving title priority across all indexed tracks.
pub async fn disc_metadata(db: &impl TransactionTrait, id: Uuid) -> Result<Option<DiscMetadata>> {
    let tx = db.begin().await?;
    tracks::reconcile(&tx).await?;
    let rows = tx
        .query_all(
            Query::select()
                .column((disc_evidence::Entity, Asterisk))
                .columns(
                    [orm_discs::Column::AlbumId, orm_discs::Column::DiscNumber]
                        .map(|c| c.as_column_ref()),
                )
                .expr_as(column(orm_audio::Column::Id), "audio_id")
                .column(orm_audio::Column::DurationMs.as_column_ref())
                .from(orm_audio::Entity)
                .inner_join(
                    orm_discs::Entity,
                    column(orm_discs::Column::Id).eq(column(orm_audio::Column::DiscId)),
                )
                .inner_join(
                    disc_evidence::Entity,
                    column(disc_evidence::Column::FileId).eq(column(orm_audio::Column::FileId)),
                )
                .and_where(orm_audio::Column::DiscId.eq(id.to_string()))
                .order_by_expr(orm_audio::Column::TrackNumber.is_null(), Order::Asc)
                .order_by(orm_audio::Column::TrackNumber.as_column_ref(), Order::Asc)
                .order_by(orm_audio::Column::FileId.as_column_ref(), Order::Asc),
        )
        .await?;
    let Some(first) = rows.first() else {
        tx.commit().await?;
        return Ok(None);
    };

    // Other shared disc fields use the first track as their source.
    let first_file: i32 = first.try_get("", "file_id")?;
    let mut disc = DiscMetadata {
        base: MetadataBase {
            id,
            ..Default::default()
        },
        album_id: uuid(first, "album_id")?,
        disc_number: first.try_get::<i64>("", "disc_number")?.try_into()?,
        track_count: None,
        ..Default::default()
    };
    let mut winners = Winners::new();
    columns::fill_common(&mut disc.base, first, first_file, &mut winners)?;

    let mut best = i32::MAX;
    let mut duration = Duration::default();
    for row in &rows {
        let file_id = row.try_get("", "file_id")?;
        columns::fill_disc(&mut disc, row, file_id, &mut winners)?;
        let priority: i32 = row.try_get("", "title_priority")?;
        if priority < best {
            best = priority;
            disc.title = row.try_get("", "title")?;
            winners.insert("title", file_id);
        }
    }

    let logical_tracks = tracks::duration_rows(&tx, id, false).await?;
    disc.track_count = Some(logical_tracks.len().try_into()?);
    for row in &logical_tracks {
        duration.add(row)?;
    }

    details::load(
        &tx,
        Selection::Disc(id),
        Some(first_file),
        &mut disc.base,
        &winners,
    )
    .await?;
    duration.finish(&mut disc.base);
    tx.commit().await?;
    Ok(Some(disc))
}

fn title_rank(disc: &DiscMetadata) -> i32 {
    const ALIASES: &[&str] = &[
        "DISCSUBTITLE",
        "SETSUBTITLE",
        "SET SUBTITLE",
        "TSST",
        "DISCNAME",
    ];
    if disc.title.is_none() {
        return ALIASES.len() as i32 + 1;
    }
    disc.base
        .provenance
        .as_ref()
        .and_then(|p| p.get("title"))
        .into_iter()
        .flatten()
        .filter_map(|source| source.key.as_deref())
        .filter_map(|key| {
            let key = ["TXXX:", "----:com.apple.iTunes:", "freeform:"]
                .iter()
                .find_map(|prefix| key.strip_prefix(prefix))
                .unwrap_or(key);
            ALIASES
                .iter()
                .position(|alias| key.eq_ignore_ascii_case(alias))
        })
        .min()
        .unwrap_or(ALIASES.len()) as i32
}

#[derive(Default)]
struct Duration {
    total: Option<u64>,
    sources: Vec<FieldSource>,
}

impl Duration {
    fn add(&mut self, row: &QueryResult) -> Result<()> {
        let Some(duration) = columns::duration(row)? else {
            return Ok(());
        };
        self.total = Some(self.total.unwrap_or_default().saturating_add(duration));
        self.sources.push(FieldSource {
            kind: MetadataSourceKind::Aggregate,
            key: None,
            path: None,
            pattern: None,
            entity_id: Some(uuid(row, "audio_id")?),
            confidence: None,
        });
        Ok(())
    }

    fn finish(self, base: &mut MetadataBase) {
        base.duration_ms = self.total;
        if !self.sources.is_empty() {
            base.provenance
                .get_or_insert_default()
                .insert("duration_ms".to_owned(), self.sources);
        }
    }
}

fn uuid(row: &QueryResult, column: &str) -> Result<Uuid> {
    Ok(row.try_get::<String>("", column)?.parse()?)
}

fn optional_uuid(row: &QueryResult, column: &str) -> Result<Option<Uuid>> {
    Ok(row
        .try_get::<Option<String>>("", column)?
        .map(|value| value.parse())
        .transpose()?)
}

pub(super) fn external_uuid(base: &MetadataBase, namespace: &str) -> Option<Uuid> {
    let mut values = base
        .identifiers
        .as_ref()?
        .get(namespace)?
        .iter()
        .flat_map(|value| value.split([';', ',', '\0']))
        .filter_map(|value| Uuid::parse_str(value.trim()).ok())
        .filter(|id| !id.is_nil());
    let first = values.next()?;
    values.all(|id| id == first).then_some(first)
}

/// Retrieve a release and its current indexed totals.
pub async fn album_metadata(db: &impl TransactionTrait, id: Uuid) -> Result<Option<AlbumMetadata>> {
    let tx = db.begin().await?;
    tracks::reconcile(&tx).await?;
    let rows = tx
        .query_all(
            Query::select()
                .column((album_evidence::Entity, Asterisk))
                .expr_as(column(orm_audio::Column::Id), "audio_id")
                .column(orm_audio::Column::DurationMs.as_column_ref())
                .column(orm_discs::Column::DiscNumber.as_column_ref())
                .columns(
                    [
                        orm_albums::Column::DirectoryPath,
                        orm_albums::Column::NeedsReview,
                    ]
                    .map(|c| c.as_column_ref()),
                )
                .expr_as(column(album_summaries::Column::Title), "display_title")
                .expr_as(column(album_summaries::Column::Version), "display_version")
                .expr_as(
                    column(album_summaries::Column::CatalogNumber),
                    "display_catalog_number",
                )
                .expr_as(
                    column(album_summaries::Column::ReleaseDate),
                    "display_release_date",
                )
                .expr_as(
                    column(album_summaries::Column::ReleaseType),
                    "display_release_type",
                )
                .expr_as(
                    column(album_summaries::Column::TrackCount),
                    "display_track_count",
                )
                .from(orm_albums::Entity)
                .inner_join(
                    orm_discs::Entity,
                    column(orm_discs::Column::AlbumId).eq(column(orm_albums::Column::Id)),
                )
                .inner_join(
                    orm_audio::Entity,
                    column(orm_audio::Column::DiscId).eq(column(orm_discs::Column::Id)),
                )
                .inner_join(
                    album_evidence::Entity,
                    column(album_evidence::Column::FileId).eq(column(orm_audio::Column::FileId)),
                )
                .left_join(
                    album_summaries::Entity,
                    column(album_summaries::Column::AlbumId)
                        .eq(column(orm_albums::Column::Id))
                        .and(Expr::not_exists(
                            Query::select()
                                .column(dirty_summaries::Column::AlbumId.as_column_ref())
                                .from(dirty_summaries::Entity)
                                .and_where(
                                    column(dirty_summaries::Column::AlbumId)
                                        .eq(column(orm_albums::Column::Id)),
                                )
                                .to_owned(),
                        )),
                )
                .and_where(orm_albums::Column::Id.eq(id.to_string()))
                .order_by(orm_discs::Column::DiscNumber.as_column_ref(), Order::Asc)
                .order_by_expr(orm_audio::Column::TrackNumber.is_null(), Order::Asc)
                .order_by(orm_audio::Column::TrackNumber.as_column_ref(), Order::Asc)
                .order_by(orm_audio::Column::FileId.as_column_ref(), Order::Asc),
        )
        .await?;

    let Some(first) = rows.first() else {
        tx.commit().await?;
        return Ok(None);
    };
    let mut album = empty_album(id, first)?;
    let mut winners = Winners::from([("title", first.try_get("", "file_id")?)]);
    let mut title_priority: i32 = first.try_get("", "title_priority")?;
    let mut version_priority = i32::MAX;
    let mut duration = Duration::default();
    let mut last_disc = None;
    let mut disc_count = 0;

    // Fill missing scalars from the next track with evidence in release order.
    for row in &rows {
        let file_id = row.try_get("", "file_id")?;
        let priority: i32 = row.try_get("", "title_priority")?;
        if priority < title_priority {
            title_priority = priority;
            album.title = row.try_get("", "title")?;
            winners.insert("title", file_id);
        }
        columns::fill_common(&mut album.base, row, file_id, &mut winners)?;
        columns::fill_album(&mut album, row, file_id, &mut winners)?;
        let priority: i32 = row.try_get("", "version_priority")?;
        if priority < version_priority
            && let Some(version) = row.try_get::<Option<String>>("", "version")?
        {
            version_priority = priority;
            album.base.version = Some(version);
            winners.insert("version", file_id);
        }
        let disc: i64 = row.try_get("", "disc_number")?;
        if last_disc.replace(disc) != Some(disc) {
            disc_count += 1;
        }
    }

    let logical_tracks = tracks::duration_rows(&tx, id, true).await?;
    for row in &logical_tracks {
        duration.add(row)?;
    }

    let lists = details::load(&tx, Selection::Album(id), None, &mut album.base, &winners).await?;
    album.labels = lists.album.labels;
    album.extra_resources = lists.album.extra_resources;
    album.release_secondary_types = lists.album.secondary_types;
    album.disc_count = album.disc_count.or(Some(disc_count));
    album.total_tracks = Some(logical_tracks.len().try_into()?);
    if let Some(title) = first.try_get::<Option<String>>("", "display_title")? {
        album.title = title;
        album.base.version = first.try_get("", "display_version")?;
        album.catalog_number = first.try_get("", "display_catalog_number")?;
        album.base.release_date = first.try_get("", "display_release_date")?;
        album.release_type = first
            .try_get::<Option<String>>("", "display_release_type")?
            .as_deref()
            .and_then(metadata::model::ReleaseType::from_label);
        album.total_tracks = first
            .try_get::<Option<i64>>("", "display_track_count")?
            .map(u32::try_from)
            .transpose()?;
    }
    duration.finish(&mut album.base);
    tx.commit().await?;
    Ok(Some(album))
}

fn empty_album(id: Uuid, row: &QueryResult) -> Result<AlbumMetadata> {
    Ok(AlbumMetadata {
        base: MetadataBase {
            id,
            ..Default::default()
        },
        title: row.try_get("", "title")?,
        needs_review: row.try_get("", "needs_review")?,
        source: AlbumSource::Local {
            directory_path: row.try_get("", "directory_path")?,
        },
        extra_resources: None,
        barcode: None,
        catalog_number: None,
        labels: None,
        release_country: None,
        release_type: None,
        release_secondary_types: Default::default(),
        release_status: None,

        // Totals, release flags, and loudness are resolved after reading the evidence.
        disc_count: None,
        total_tracks: None,
        declared_track_count: None,
        replaygain_album_gain_db: None,
        replaygain_album_peak: None,
        replaygain_reference_lufs: None,
    })
}

/// List releases grouped by the resolved album identity.
pub async fn album_ids(db: &impl ConnectionTrait) -> Result<Vec<Uuid>> {
    db.query_all(
        Query::select()
            .column(orm_albums::Column::Id)
            .from(orm_albums::Entity)
            .order_by(orm_albums::Column::DirectoryPath, Order::Asc)
            .order_by(orm_albums::Column::Id, Order::Asc),
    )
    .await?
    .iter()
    .map(|row| uuid(row, "id"))
    .collect()
}

/// List persisted discs in release order.
pub async fn disc_ids(db: &impl ConnectionTrait, album: Uuid) -> Result<Vec<Uuid>> {
    db.query_all(
        Query::select()
            .column(orm_discs::Column::Id)
            .from(orm_discs::Entity)
            .and_where(Expr::col(orm_discs::Column::AlbumId).eq(Expr::val(album.to_string())))
            .order_by(orm_discs::Column::DiscNumber, Order::Asc),
    )
    .await?
    .iter()
    .map(|row| uuid(row, "id"))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::music_metadata::{
        credits as orm_credits, details as orm_details, recordings as orm_recordings,
        release_tracks as orm_release_tracks, track_release_keys as orm_track_release_keys,
        values as orm_values,
    };
    use anyhow::Context;
    use metadata::{
        model::{MetadataLink, MetadataLinkRelation},
        resolve::ParseDiagnostics,
    };
    use sea_orm::{
        Database, DatabaseConnection, EntityTrait, Iterable, QueryOrder, Set,
        entity::prelude::Decimal,
    };
    use std::sync::{Arc, Mutex};

    const DIRECTORY: &str = "/library/fresh album";
    const EDITION: Uuid = Uuid::from_u128(0x2f1d4c9a_7b3e_4f52_9a1c_6d8e0f123456);
    const ARTIST: Uuid = Uuid::from_u128(0x7a4b1c2d_3e4f_4051_8293_a4b5c6d7e8f9);

    /// Every row of a table in a total order, so two databases can be compared directly.
    async fn rows<E: EntityTrait>(db: &impl ConnectionTrait) -> Result<Vec<E::Model>>
    where
        E::Column: Iterable,
    {
        let mut query = E::find();
        for column in E::Column::iter() {
            query = query.order_by_asc(column);
        }
        Ok(query.all(db).await?)
    }

    /// The import date records when a run happened, not what it persisted.
    async fn audio_rows(db: &impl ConnectionTrait) -> Result<Vec<orm_audio::Model>> {
        Ok(rows::<orm_audio::Entity>(db)
            .await?
            .into_iter()
            .map(|mut row| {
                row.import_date = String::new();
                row
            })
            .collect())
    }

    async fn migrated() -> Result<DatabaseConnection> {
        let db = Database::connect("sqlite::memory:").await?;
        migration::up_with_actor(&db, Some("test-node"), None).await?;
        Ok(db)
    }

    async fn insert_file(
        db: &impl ConnectionTrait,
        name: &str,
        source: Uuid,
    ) -> Result<media_files::Model> {
        let id = media_files::Entity::insert(media_files::ActiveModel {
            file_name: Set(name.to_owned()),
            directory: Set(DIRECTORY.to_owned()),
            extension: Set("flac".to_owned()),
            file_hash: Set(name.to_owned()),
            last_modified: Set("2026-01-01T00:00:00Z".to_owned()),
            sample_rate: Set(44_100),
            duration: Set(Decimal::from(180)),
            local_available: Set(true),
            content_hash: Set(Some(format!("content-{name}"))),
            content_size: Set(Some(4_096)),
            source_uuid: Set(source.to_string()),
            ..Default::default()
        })
        .exec(db)
        .await?
        .last_insert_id;
        media_files::Entity::find_by_id(id)
            .one(db)
            .await?
            .context("inserted file disappeared")
    }

    /// Give both databases the same edition UUID, so every derived UUID is deterministic too.
    async fn seed_edition(db: &DatabaseConnection) -> Result<()> {
        let tx = db.begin().await?;
        tx.execute(
            Query::insert()
                .into_table(orm_albums::Entity)
                .columns([orm_albums::Column::Id, orm_albums::Column::DirectoryPath])
                .values_panic([Expr::val(EDITION.to_string()), Expr::val(DIRECTORY)]),
        )
        .await?;
        ensure_disc(&tx, EDITION, 1).await?;
        tx.commit().await?;
        Ok(())
    }

    fn tag(key: &str) -> FieldSource {
        FieldSource {
            kind: MetadataSourceKind::AudioTag,
            key: Some(key.to_owned()),
            path: None,
            pattern: None,
            entity_id: None,
            confidence: None,
        }
    }

    fn credit(credited_as: &str, role: &str) -> Credit {
        Credit {
            credited_as: credited_as.to_owned(),
            role: role.to_owned(),
            artist_id: None,
            instrument: None,
            source: tag("ARTIST"),
            source_provider: None,
        }
    }

    /// Two tracks of one freshly scanned medium, differing only in their own evidence.
    fn track(index: u32) -> LocalMetadata {
        let album = AlbumMetadata {
            base: MetadataBase {
                credits: Some(vec![credit("Fresh Artist", "Primary Artist")]),
                genres: Some(vec!["Ambient".to_owned()]),
                identifiers: Some(BTreeMap::from([(
                    "musicbrainz:artist".to_owned(),
                    vec![ARTIST.to_string()],
                )])),
                links: Some(vec![MetadataLink {
                    relation: MetadataLinkRelation::Official,
                    url: "https://example.test/fresh".to_owned(),
                    title: None,
                }]),
                provenance: Some(BTreeMap::from([("title".to_owned(), vec![tag("ALBUM")])])),
                ..Default::default()
            },
            title: "Fresh Album".to_owned(),
            needs_review: false,
            source: AlbumSource::Local {
                directory_path: DIRECTORY.to_owned(),
            },
            extra_resources: None,
            barcode: None,
            catalog_number: Some("FRESH-001".to_owned()),
            labels: Some(vec!["Fresh Label".to_owned()]),
            release_country: None,
            release_type: None,
            release_secondary_types: BTreeMap::new(),
            release_status: None,
            disc_count: None,
            total_tracks: None,
            declared_track_count: None,
            replaygain_album_gain_db: None,
            replaygain_album_peak: None,
            replaygain_reference_lufs: None,
        };
        let disc = DiscMetadata {
            base: MetadataBase {
                provenance: Some(BTreeMap::from([(
                    "title".to_owned(),
                    vec![tag("DISCSUBTITLE")],
                )])),
                ..Default::default()
            },
            title: Some("Second Medium".to_owned()),
            disc_number: 2,
            ..Default::default()
        };
        let audio = AudioMetadata {
            base: MetadataBase {
                credits: Some(vec![credit("Fresh Artist", "Primary Artist")]),
                duration_ms: Some(180_000),
                identifiers: Some(BTreeMap::from([
                    (
                        "musicbrainz:recording".to_owned(),
                        vec![Uuid::new_v5(&EDITION, &index.to_be_bytes()).to_string()],
                    ),
                    (
                        "musicbrainz:release-track".to_owned(),
                        vec![Uuid::new_v5(&ARTIST, &index.to_be_bytes()).to_string()],
                    ),
                ])),
                provenance: Some(BTreeMap::from([("title".to_owned(), vec![tag("TITLE")])])),
                ..Default::default()
            },
            title: format!("Track {index}"),
            track_number: Some(index),
            track_total: Some(2),
            disc_number: Some(2),
            isrc: Some(format!("USABC123456{index}")),
            codec: Some("flac".to_owned()),
            sample_rate: Some(44_100),
            encoding: Some(AudioEncodingInfo {
                encoder: Some("test encoder".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        };
        LocalMetadata {
            album,
            disc,
            audio,
            diagnostics: ParseDiagnostics {
                raw_tags: BTreeMap::from([("ALBUM".to_owned(), vec!["Fresh Album".to_owned()])]),
                ..Default::default()
            },
            embedded_picture: None,
        }
    }

    #[tokio::test]
    async fn batch_store_persists_what_per_file_store_persists() -> Result<()> {
        let metadata = [track(1), track(2)];
        let per_file = migrated().await?;
        let mut batched = migrated().await?;
        let mut sources = Vec::new();
        for db in [&per_file, &batched] {
            seed_edition(db).await?;
            sources.push([
                insert_file(db, "01.flac", Uuid::new_v5(&EDITION, b"one")).await?,
                insert_file(db, "02.flac", Uuid::new_v5(&EDITION, b"two")).await?,
            ]);
        }
        let batched_files = sources.pop().context("batched files")?;
        let per_file_files = sources.pop().context("per-file files")?;

        for (file, metadata) in per_file_files.iter().zip(&metadata) {
            let tx = per_file.begin().await?;
            store(&tx, file, metadata, None).await?;
            tx.commit().await?;
        }
        let mut cache = StoreBatchCache::default();
        for (file, metadata) in batched_files.iter().zip(&metadata) {
            let tx = batched.begin().await?;
            store_in_batch(&tx, file, metadata, None, true, &mut cache).await?;
            tx.commit().await?;
        }
        assert_eq!(cache.ensured_discs.len(), 1);
        assert_eq!(cache.queued_scopes.len(), 1);
        assert_eq!(cache.editions.len(), 1);

        let statements = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&statements);
        batched.set_metric_callback(move |info| {
            sink.lock().unwrap().push(info.statement.sql.clone());
        });
        reconcile_recordings(&per_file).await?;
        reconcile_recordings(&batched).await?;

        // Two tracks fit one chunk, so each reconcile insert must carry both rows.
        let inserts = |table: &str| {
            statements
                .lock()
                .unwrap()
                .iter()
                .filter(|sql| sql.starts_with(&format!("INSERT INTO \"{table}\"")))
                .cloned()
                .collect::<Vec<_>>()
        };
        let recording_inserts = inserts("music_metadata_recordings");
        let track_inserts = inserts("music_metadata_release_tracks");
        assert_eq!(recording_inserts.len(), 2, "{recording_inserts:?}");
        assert_eq!(track_inserts.len(), 1, "{track_inserts:?}");
        for sql in recording_inserts.iter().chain(&track_inserts) {
            assert!(sql.contains("), ("), "expected a multi-row insert: {sql}");
        }

        // Both runs must have persisted evidence, not just agreeing empty tables.
        assert_eq!(audio_rows(&per_file).await?.len(), 2);
        assert_eq!(rows::<orm_discs::Entity>(&per_file).await?.len(), 2);
        assert_eq!(
            rows::<orm_release_tracks::Entity>(&per_file).await?.len(),
            2
        );
        assert!(!rows::<orm_credits::Entity>(&per_file).await?.is_empty());
        assert!(!rows::<orm_details::Entity>(&per_file).await?.is_empty());
        assert!(!rows::<orm_values::Entity>(&per_file).await?.is_empty());

        assert_eq!(
            audio_rows(&per_file).await?,
            audio_rows(&batched).await?,
            "audio"
        );
        assert_eq!(
            rows::<orm_albums::Entity>(&per_file).await?,
            rows::<orm_albums::Entity>(&batched).await?,
            "albums"
        );
        assert_eq!(
            rows::<orm_discs::Entity>(&per_file).await?,
            rows::<orm_discs::Entity>(&batched).await?,
            "discs"
        );
        assert_eq!(
            rows::<album_evidence::Entity>(&per_file).await?,
            rows::<album_evidence::Entity>(&batched).await?,
            "album evidence"
        );
        assert_eq!(
            rows::<disc_evidence::Entity>(&per_file).await?,
            rows::<disc_evidence::Entity>(&batched).await?,
            "disc evidence"
        );
        assert_eq!(
            rows::<orm_credits::Entity>(&per_file).await?,
            rows::<orm_credits::Entity>(&batched).await?,
            "credits"
        );
        assert_eq!(
            rows::<orm_details::Entity>(&per_file).await?,
            rows::<orm_details::Entity>(&batched).await?,
            "details"
        );
        assert_eq!(
            rows::<orm_values::Entity>(&per_file).await?,
            rows::<orm_values::Entity>(&batched).await?,
            "values"
        );
        assert_eq!(
            rows::<orm_recordings::Entity>(&per_file).await?,
            rows::<orm_recordings::Entity>(&batched).await?,
            "recordings"
        );
        assert_eq!(
            rows::<orm_release_tracks::Entity>(&per_file).await?,
            rows::<orm_release_tracks::Entity>(&batched).await?,
            "release tracks"
        );
        assert_eq!(
            rows::<orm_dirty_tracks::Entity>(&per_file).await?,
            rows::<orm_dirty_tracks::Entity>(&batched).await?,
            "dirty tracks"
        );
        assert_eq!(
            rows::<orm_track_release_keys::Entity>(&per_file).await?,
            rows::<orm_track_release_keys::Entity>(&batched).await?,
            "release keys"
        );
        Ok(())
    }

    #[tokio::test]
    async fn edition_lookup_runs_once_per_directory_and_release_keys() -> Result<()> {
        let metadata = [track(1), track(2)];
        let mut databases = Vec::new();
        let mut files = Vec::new();
        let mut statements = Vec::new();
        for _ in 0..2 {
            let mut db = migrated().await?;
            let calls = Arc::new(Mutex::new(Vec::<String>::new()));
            let sink = Arc::clone(&calls);
            db.set_metric_callback(move |info| {
                sink.lock().unwrap().push(info.statement.sql.clone());
            });
            files.push([
                insert_file(&db, "01.flac", Uuid::new_v5(&EDITION, b"one")).await?,
                insert_file(&db, "02.flac", Uuid::new_v5(&EDITION, b"two")).await?,
            ]);
            databases.push(db);
            statements.push(calls);
        }
        let batched_statements = statements.pop().context("batched statements")?;
        let per_file_statements = statements.pop().context("per-file statements")?;
        let batched_files = files.pop().context("batched files")?;
        let per_file_files = files.pop().context("per-file files")?;
        let batched = &databases[1];
        let per_file = &databases[0];

        for (file, metadata) in per_file_files.iter().zip(&metadata) {
            let tx = per_file.begin().await?;
            store(&tx, file, metadata, None).await?;
            tx.commit().await?;
        }
        let mut cache = StoreBatchCache::default();
        for (file, metadata) in batched_files.iter().zip(&metadata) {
            let tx = batched.begin().await?;
            store_in_batch(&tx, file, metadata, None, true, &mut cache).await?;
            tx.commit().await?;
        }
        assert_eq!(cache.editions.len(), 1);

        let edition_selects = |calls: &Arc<Mutex<Vec<String>>>| {
            calls
                .lock()
                .unwrap()
                .iter()
                .filter(|sql| {
                    sql.contains("SELECT DISTINCT") && sql.contains("\"music_metadata_editions\"")
                })
                .count()
        };
        assert_eq!(edition_selects(&per_file_statements), 2);
        assert_eq!(edition_selects(&batched_statements), 1);

        // The cached lookup must resolve to the same single edition, not a second one.
        assert_eq!(rows::<orm_albums::Entity>(per_file).await?.len(), 1);
        assert_eq!(rows::<orm_albums::Entity>(batched).await?.len(), 1);
        assert_eq!(rows::<orm_discs::Entity>(per_file).await?.len(), 1);
        assert_eq!(rows::<orm_discs::Entity>(batched).await?.len(), 1);
        assert_eq!(
            rows::<orm_track_release_keys::Entity>(per_file)
                .await?
                .len(),
            rows::<orm_track_release_keys::Entity>(batched).await?.len(),
        );
        Ok(())
    }
}
