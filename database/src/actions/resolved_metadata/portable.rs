//! Publish the resolved catalog through the current sync protocol.

use std::{
    collections,
    collections::{BTreeSet, HashMap},
};

use anyhow::Result;
use metadata::{artist, genre, resolve::LocalMetadata};
use sea_orm::{
    DatabaseTransaction, ExprTrait, Set,
    prelude::*,
    sea_query::{Expr, OnConflict, Order, Query},
};
use tokio_util::sync::CancellationToken;

use crate::actions::{metadata::get_metadata_summary_by_file_ids, utils::generate_group_name};
use crate::entities::{
    audio_artists, genres, media_file_genres, media_files,
    music_metadata::{album_evidence, credits, legacy_names},
    portable_albums, portable_artists, track_album_sources,
};

use super::CreditScope;
use crate::sync::model::{Collection, ObjectKey, PendingAuthor, author_sources_on};

pub(in crate::actions) type ParentCache = HashMap<(u8, String), (Uuid, String)>;
pub(in crate::actions) type ParentCacheDelta = Vec<((u8, String), (Uuid, String))>;

#[derive(Default)]
struct PortableBatchBuffer {
    artists: Vec<portable_artists::ActiveModel>,
    albums: Vec<portable_albums::ActiveModel>,
    genres: Vec<genres::ActiveModel>,
    audio_artists: Vec<audio_artists::ActiveModel>,
    file_genres: Vec<media_file_genres::ActiveModel>,
    track_albums: Vec<track_album_sources::ActiveModel>,
}

impl PortableBatchBuffer {
    async fn flush_on(self, tx: &DatabaseTransaction) -> Result<()> {
        const CHUNK: usize = 64;
        for chunk in self.artists.chunks(CHUNK) {
            portable_artists::Entity::insert_many(chunk.iter().cloned())
                .on_conflict(
                    OnConflict::column(portable_artists::Column::SourceUuid)
                        .do_nothing()
                        .to_owned(),
                )
                .exec_without_returning(tx)
                .await?;
        }
        for chunk in self.albums.chunks(CHUNK) {
            portable_albums::Entity::insert_many(chunk.iter().cloned())
                .on_conflict(
                    OnConflict::column(portable_albums::Column::SourceUuid)
                        .do_nothing()
                        .to_owned(),
                )
                .exec_without_returning(tx)
                .await?;
        }
        for chunk in self.genres.chunks(CHUNK) {
            genres::Entity::insert_many(chunk.iter().cloned())
                .on_conflict(
                    OnConflict::column(genres::Column::SourceUuid)
                        .do_nothing()
                        .to_owned(),
                )
                .exec_without_returning(tx)
                .await?;
        }
        for chunk in self.audio_artists.chunks(CHUNK) {
            audio_artists::Entity::insert_many(chunk.iter().cloned())
                .exec_without_returning(tx)
                .await?;
        }
        for chunk in self.file_genres.chunks(CHUNK) {
            media_file_genres::Entity::insert_many(chunk.iter().cloned())
                .exec_without_returning(tx)
                .await?;
        }
        for chunk in self.track_albums.chunks(CHUNK) {
            track_album_sources::Entity::insert_many(chunk.iter().cloned())
                .exec_without_returning(tx)
                .await?;
        }
        Ok(())
    }
}

/// Publish a batch of brand-new files in one pass using bulk `insert_many`
/// statements for parents and memberships. Callers must wrap this in a
/// savepoint and fall back to per-file `publish_track_in_batch` on error.
#[allow(clippy::too_many_arguments)]
pub(in crate::actions) async fn publish_fresh_batch(
    txn: &DatabaseTransaction,
    items: &[(&media_files::Model, &LocalMetadata)],
    cancel_token: Option<&CancellationToken>,
    authored_parents: &mut BTreeSet<ObjectKey>,
    parent_cache: &mut ParentCache,
    pending_authors: &mut Vec<PendingAuthor>,
) -> Result<()> {
    use migration::catalog_identity::{self, ParentKind};
    use sea_orm::QuerySelect;

    if items.is_empty() {
        return Ok(());
    }
    let file_ids: Vec<i32> = items.iter().map(|(file, _)| file.id).collect();
    let mut album_titles: HashMap<i32, String> = HashMap::with_capacity(file_ids.len());
    for chunk in file_ids.chunks(64) {
        let rows = album_evidence::Entity::find()
            .select_only()
            .columns([
                album_evidence::Column::FileId,
                album_evidence::Column::TagTitle,
                album_evidence::Column::Title,
                album_evidence::Column::TitlePriority,
            ])
            .filter(album_evidence::Column::FileId.is_in(chunk.iter().copied()))
            .into_tuple::<(i32, Option<String>, String, i32)>()
            .all(txn)
            .await?;
        for (id, tag_title, title, title_priority) in rows {
            album_titles.insert(id, portable_album_title(tag_title, title, title_priority));
        }
    }

    let mut buffer = PortableBatchBuffer::default();
    let mut new_cache = Vec::new();
    for (file, metadata) in items {
        anyhow::ensure!(
            !cancel_token.is_some_and(CancellationToken::is_cancelled),
            "operation cancelled"
        );
        let file_id: Uuid = file.source_uuid.parse()?;
        let disc = i32::try_from(metadata.disc.disc_number).ok();
        let track = metadata
            .audio
            .track_number
            .and_then(|t| i32::try_from(t).ok());
        let track_number = track.and_then(|t| disc.unwrap_or(0).checked_mul(1000)?.checked_add(t));

        // Artists
        let artist_names: collections::BTreeSet<String> = metadata.artist_names().collect();
        anyhow::ensure!(
            artist_names.len() <= 128,
            "too many artists for a single track"
        );
        let mut desired_artists = HashMap::new();
        for name in artist_names {
            let (id, name) = parent_for_tags(
                txn,
                ParentKind::Artist,
                &name,
                &file.source_uuid,
                true,
                parent_cache,
                &mut new_cache,
            )
            .await?;
            let artist_key = ObjectKey {
                collection: Collection::Artists,
                id,
            };
            if authored_parents.insert(artist_key.clone()) {
                buffer.artists.push(portable_artists::ActiveModel {
                    name: Set(name.clone()),
                    group: Set(generate_group_name(&name)),
                    source_uuid: Set(id.to_string()),
                    ..Default::default()
                });
                pending_authors.push(PendingAuthor::Source(artist_key));
            }
            desired_artists.insert(id.to_string(), id);
        }
        for (parent, parent_id) in desired_artists {
            let id = catalog_identity::membership(file_id, ParentKind::Artist, parent_id);
            buffer.audio_artists.push(audio_artists::ActiveModel {
                track_uuid: Set(file.source_uuid.clone()),
                artist_uuid: Set(parent),
                source_uuid: Set(id.to_string()),
                ..Default::default()
            });
            pending_authors.push(PendingAuthor::Source(ObjectKey {
                collection: Collection::FileArtists,
                id,
            }));
        }

        // Album
        let tag_title = album_titles.remove(&file.id).unwrap_or_default();
        let (album_id, album_name) = parent_for_tags(
            txn,
            ParentKind::Album,
            &tag_title,
            &file.source_uuid,
            true,
            parent_cache,
            &mut new_cache,
        )
        .await?;
        let album_key = ObjectKey {
            collection: Collection::Albums,
            id: album_id,
        };
        if authored_parents.insert(album_key.clone()) {
            buffer.albums.push(portable_albums::ActiveModel {
                group: Set(generate_group_name(&album_name)),
                name: Set(album_name),
                source_uuid: Set(album_id.to_string()),
                ..Default::default()
            });
            pending_authors.push(PendingAuthor::Source(album_key));
        }
        buffer.track_albums.push(track_album_sources::ActiveModel {
            track_uuid: Set(file.source_uuid.clone()),
            album_uuid: Set(album_id.to_string()),
            track_number: Set(track_number),
            source_uuid: Set(file.source_uuid.clone()),
            ..Default::default()
        });

        // Genres
        let mut unique_genres = Vec::new();
        if let Some(genres) = metadata.audio.base.genres.as_deref() {
            for g in genres {
                if !unique_genres.contains(g) {
                    unique_genres.push(g.clone());
                }
            }
        }
        let genre_str = unique_genres.join("\\\\").to_uppercase();
        let genre_names: collections::BTreeSet<_> =
            genre::split_genres(&genre_str).into_iter().collect();
        anyhow::ensure!(
            genre_names.len() <= 128,
            "too many genres for a single track"
        );
        let mut desired_genres = HashMap::new();
        for name in genre_names {
            let (id, name) = parent_for_tags(
                txn,
                ParentKind::Genre,
                &name,
                &file.source_uuid,
                true,
                parent_cache,
                &mut new_cache,
            )
            .await?;
            let genre_key = ObjectKey {
                collection: Collection::Genres,
                id,
            };
            if authored_parents.insert(genre_key.clone()) {
                buffer.genres.push(genres::ActiveModel {
                    name: Set(name.clone()),
                    group: Set(generate_group_name(&name)),
                    source_uuid: Set(id.to_string()),
                    ..Default::default()
                });
                pending_authors.push(PendingAuthor::Source(genre_key));
            }
            desired_genres.insert(id.to_string(), id);
        }
        for (parent, parent_id) in desired_genres {
            let id = catalog_identity::membership(file_id, ParentKind::Genre, parent_id);
            buffer.file_genres.push(media_file_genres::ActiveModel {
                track_uuid: Set(file.source_uuid.clone()),
                genre_uuid: Set(parent),
                source_uuid: Set(id.to_string()),
                ..Default::default()
            });
            pending_authors.push(PendingAuthor::Source(ObjectKey {
                collection: Collection::FileGenres,
                id,
            }));
        }

        pending_authors.push(PendingAuthor::Source(ObjectKey {
            collection: Collection::Tracks,
            id: file_id,
        }));
        pending_authors.push(PendingAuthor::Source(ObjectKey {
            collection: Collection::TrackAlbums,
            id: file_id,
        }));
    }

    buffer.flush_on(txn).await?;
    parent_cache.extend(new_cache);
    Ok(())
}

fn parent_kind_tag(kind: migration::catalog_identity::ParentKind) -> u8 {
    use migration::catalog_identity::ParentKind;
    match kind {
        ParentKind::Album => 0,
        ParentKind::Artist => 1,
        ParentKind::Genre => 2,
    }
}

async fn parent_for_tags(
    tx: &DatabaseTransaction,
    kind: migration::catalog_identity::ParentKind,
    name: &str,
    track: &str,
    is_new_file: bool,
    parent_cache: &ParentCache,
    new_parent_cache: &mut ParentCacheDelta,
) -> Result<(Uuid, String)> {
    use migration::catalog_identity::{ParentKind, parent};
    use sea_orm::sea_query::IntoTableRef;

    let cache_key = (parent_kind_tag(kind), name.to_owned());
    if is_new_file {
        if let Some(cached) = parent_cache.get(&cache_key) {
            return Ok(cached.clone());
        }
        if let Some((_, cached)) = new_parent_cache.iter().find(|(k, _)| *k == cache_key) {
            return Ok(cached.clone());
        }
    }

    // Names in synced payloads define their UUIDs. Retain their original bytes on the wire.
    let (tag, table, identity, label, handle, membership, owner, target) = match kind {
        ParentKind::Album => (
            "album",
            portable_albums::Entity.into_table_ref(),
            portable_albums::Column::SourceUuid.as_column_ref(),
            portable_albums::Column::Name.as_column_ref(),
            portable_albums::Column::Id.as_column_ref(),
            track_album_sources::Entity.into_table_ref(),
            track_album_sources::Column::TrackUuid.as_column_ref(),
            track_album_sources::Column::AlbumUuid.as_column_ref(),
        ),
        ParentKind::Artist => (
            "artist",
            portable_artists::Entity.into_table_ref(),
            portable_artists::Column::SourceUuid.as_column_ref(),
            portable_artists::Column::Name.as_column_ref(),
            portable_artists::Column::Id.as_column_ref(),
            audio_artists::Entity.into_table_ref(),
            audio_artists::Column::TrackUuid.as_column_ref(),
            audio_artists::Column::ArtistUuid.as_column_ref(),
        ),
        ParentKind::Genre => (
            "genre",
            genres::Entity.into_table_ref(),
            genres::Column::SourceUuid.as_column_ref(),
            genres::Column::Name.as_column_ref(),
            genres::Column::Id.as_column_ref(),
            media_file_genres::Entity.into_table_ref(),
            media_file_genres::Column::TrackUuid.as_column_ref(),
            media_file_genres::Column::GenreUuid.as_column_ref(),
        ),
    };
    let canonical = parent(kind, name);
    let imported = Query::select()
        .column(legacy_names::Column::SourceUuid)
        .from(legacy_names::Entity)
        .and_where(legacy_names::Column::Kind.eq(tag))
        .and_where(legacy_names::Column::Name.eq(name))
        .to_owned();
    let assigned = Query::select()
        .expr(Expr::val(1))
        .from(membership)
        .and_where(Expr::col(owner).eq(track))
        .and_where(Expr::col(target).eq(Expr::col(identity.clone())))
        .to_owned();

    // Preserve this file's membership when normalized names collide across old rows.
    let found = tx
        .query_one(
            Query::select()
                .expr_as(Expr::col(identity.clone()), "source_uuid")
                .expr_as(Expr::col(label), "name")
                .from(table)
                .and_where(
                    Expr::col(identity.clone())
                        .eq(canonical.to_string())
                        .or(Expr::col(identity).in_subquery(imported)),
                )
                .order_by_expr(Expr::exists(assigned), Order::Desc)
                .order_by(handle, Order::Asc)
                .limit(1),
        )
        .await?;
    let resolved = match found {
        Some(row) => (
            row.try_get::<String>("", "source_uuid")?.parse()?,
            row.try_get("", "name")?,
        ),
        None => (canonical, name.to_owned()),
    };
    if is_new_file {
        new_parent_cache.push((cache_key, resolved.clone()));
    }
    Ok(resolved)
}

#[allow(dead_code)]
pub(in crate::actions) async fn publish_track(
    txn: &DatabaseTransaction,
    file_id: i32,
    cancel_token: Option<&CancellationToken>,
    store: &crate::sync::SeaOrmSyncStore,
    resolved: Option<&LocalMetadata>,
) -> Result<bool> {
    let empty = BTreeSet::new();
    let empty_cache = ParentCache::new();
    let mut newly_authored = Vec::new();
    let mut new_parent_cache = Vec::new();
    let mut pending_authors = Vec::new();
    let published = publish_track_in_batch(
        txn,
        file_id,
        None,
        false,
        cancel_token,
        resolved,
        &empty,
        &mut newly_authored,
        &empty_cache,
        &mut new_parent_cache,
        &mut pending_authors,
    )
    .await?;
    if published {
        author_sources_on(txn, store, &pending_authors).await?;
    }
    Ok(published)
}

struct TrackPublishFields {
    id: i32,
    file_uuid: String,
    track_number: Option<i32>,
    genre: String,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::actions) async fn publish_track_in_batch(
    txn: &DatabaseTransaction,
    file_id: i32,
    file: Option<&media_files::Model>,
    is_new_file: bool,
    cancel_token: Option<&CancellationToken>,
    resolved: Option<&LocalMetadata>,
    authored_parents: &BTreeSet<ObjectKey>,
    newly_authored_parents: &mut Vec<ObjectKey>,
    parent_cache: &ParentCache,
    new_parent_cache: &mut ParentCacheDelta,
    pending_authors: &mut Vec<PendingAuthor>,
) -> Result<bool> {
    let mut fields = if let (Some(file), Some(metadata)) = (file, resolved)
        && !file.source_uuid.is_empty()
    {
        let disc = i32::try_from(metadata.disc.disc_number).ok();
        let track = metadata
            .audio
            .track_number
            .and_then(|t| i32::try_from(t).ok());
        let track_number = track.and_then(|t| disc.unwrap_or(0).checked_mul(1000)?.checked_add(t));
        let mut unique_genres = Vec::new();
        if let Some(genres) = metadata.audio.base.genres.as_deref() {
            for g in genres {
                if !unique_genres.contains(g) {
                    unique_genres.push(g.clone());
                }
            }
        }
        TrackPublishFields {
            id: file.id,
            file_uuid: file.source_uuid.clone(),
            track_number,
            genre: unique_genres.join("\\\\").to_uppercase(),
        }
    } else {
        let Some(mut summary) = get_metadata_summary_by_file_ids(txn, vec![file_id])
            .await?
            .into_iter()
            .next()
        else {
            return Ok(false);
        };
        if summary.file_uuid.is_empty() {
            let id = Uuid::new_v4().to_string();
            media_files::Entity::update_many()
                .col_expr(media_files::Column::SourceUuid, Expr::value(id.clone()))
                .filter(media_files::Column::Id.eq(summary.id))
                .exec(txn)
                .await?;
            summary.file_uuid = id;
        }
        TrackPublishFields {
            id: summary.id,
            file_uuid: summary.file_uuid,
            track_number: summary.track_number,
            genre: summary.genre,
        }
    };
    if fields.file_uuid.is_empty() {
        let id = Uuid::new_v4().to_string();
        media_files::Entity::update_many()
            .col_expr(media_files::Column::SourceUuid, Expr::value(id.clone()))
            .filter(media_files::Column::Id.eq(fields.id))
            .exec(txn)
            .await?;
        fields.file_uuid = id;
    }

    let artist_names = match resolved {
        Some(metadata) => metadata.artist_names().collect(),
        None => tag_artists(txn, file_id).await?,
    };
    process_artists(
        txn,
        &fields,
        artist_names,
        is_new_file,
        cancel_token,
        authored_parents,
        newly_authored_parents,
        parent_cache,
        new_parent_cache,
        pending_authors,
    )
    .await?;
    let album_id = process_album(
        txn,
        &fields,
        is_new_file,
        authored_parents,
        parent_cache,
        new_parent_cache,
    )
    .await?;
    process_genres(
        txn,
        &fields,
        is_new_file,
        cancel_token,
        authored_parents,
        newly_authored_parents,
        parent_cache,
        new_parent_cache,
        pending_authors,
    )
    .await?;
    let track_id: Uuid = fields.file_uuid.parse()?;
    pending_authors.push(PendingAuthor::Source(ObjectKey {
        collection: Collection::Tracks,
        id: track_id,
    }));
    let album_key = ObjectKey {
        collection: Collection::Albums,
        id: album_id,
    };
    if !authored_parents.contains(&album_key) {
        pending_authors.push(PendingAuthor::Source(album_key.clone()));
        newly_authored_parents.push(album_key);
    }
    pending_authors.push(PendingAuthor::Source(ObjectKey {
        collection: Collection::TrackAlbums,
        id: track_id,
    }));
    Ok(true)
}

async fn tag_artists(
    txn: &DatabaseTransaction,
    file_id: i32,
) -> Result<collections::BTreeSet<String>> {
    use credits::Column as C;
    use sea_orm::QuerySelect;

    // Match inline scanning by splitting each source credit independently.
    let credits = credits::Entity::find()
        .select_only()
        .column(C::CreditedAs)
        .filter(C::FileId.eq(file_id))
        .filter(C::Scope.eq(CreditScope::Audio as i32))
        .filter(C::Role.eq("Primary Artist"))
        .filter(C::SourceKind.eq("audio_tag"))
        .into_tuple::<String>()
        .all(txn)
        .await?;
    Ok(credits
        .iter()
        .flat_map(|name| artist::split_artists(name))
        .collect())
}

#[allow(clippy::too_many_arguments)]
async fn process_artists(
    tx: &DatabaseTransaction,
    summary: &TrackPublishFields,
    names: collections::BTreeSet<String>,
    is_new_file: bool,
    cancel_token: Option<&CancellationToken>,
    authored_parents: &BTreeSet<ObjectKey>,
    newly_authored_parents: &mut Vec<ObjectKey>,
    parent_cache: &ParentCache,
    new_parent_cache: &mut ParentCacheDelta,
    pending_authors: &mut Vec<PendingAuthor>,
) -> Result<()> {
    use migration::catalog_identity::{self, ParentKind};
    use sea_orm::QuerySelect;
    anyhow::ensure!(
        !cancel_token.is_some_and(|token| token.is_cancelled()),
        "operation cancelled"
    );
    anyhow::ensure!(names.len() <= 128, "too many artists for a single track");
    let file_id: Uuid = summary.file_uuid.parse()?;
    let mut desired = HashMap::new();
    for name in names {
        let (id, name) = parent_for_tags(
            tx,
            ParentKind::Artist,
            &name,
            &summary.file_uuid,
            is_new_file,
            parent_cache,
            new_parent_cache,
        )
        .await?;
        let artist_key = ObjectKey {
            collection: Collection::Artists,
            id,
        };
        if !authored_parents.contains(&artist_key) {
            portable_artists::Entity::insert(portable_artists::ActiveModel {
                name: Set(name.clone()),
                group: Set(generate_group_name(&name)),
                source_uuid: Set(id.to_string()),
                ..Default::default()
            })
            .on_conflict(
                OnConflict::column(portable_artists::Column::SourceUuid)
                    .do_nothing()
                    .to_owned(),
            )
            .exec_without_returning(tx)
            .await?;
            pending_authors.push(PendingAuthor::Source(artist_key.clone()));
            newly_authored_parents.push(artist_key);
        }

        desired.insert(id.to_string(), id);
    }
    let existing = if is_new_file {
        Vec::new()
    } else {
        audio_artists::Entity::find()
            .filter(audio_artists::Column::TrackUuid.eq(&summary.file_uuid))
            .limit(129)
            .all(tx)
            .await?
    };
    anyhow::ensure!(
        existing.len() <= 128,
        "too many existing artists for a single track"
    );
    for row in existing {
        if desired.remove(&row.artist_uuid).is_some() {
            pending_authors.push(PendingAuthor::Source(ObjectKey {
                collection: Collection::FileArtists,
                id: row.source_uuid.parse()?,
            }));
        } else {
            pending_authors.push(PendingAuthor::Remove(ObjectKey {
                collection: Collection::FileArtists,
                id: row.source_uuid.parse()?,
            }));

            audio_artists::Entity::delete_by_id(row.id).exec(tx).await?;
        }
    }
    for (parent, parent_id) in desired {
        let id = catalog_identity::membership(file_id, ParentKind::Artist, parent_id);
        audio_artists::Entity::insert(audio_artists::ActiveModel {
            track_uuid: Set(summary.file_uuid.clone()),
            artist_uuid: Set(parent),
            source_uuid: Set(id.to_string()),
            ..Default::default()
        })
        .exec(tx)
        .await?;

        pending_authors.push(PendingAuthor::Source(ObjectKey {
            collection: Collection::FileArtists,
            id,
        }));
    }
    Ok(())
}

/// The name a track's shared album is published under.
///
/// Existing devices key their album assignments by the original tag spelling, so a track
/// with an album tag keeps it. A local track without any album tag takes the folder name
/// the catalog shows for it, as synced devices cannot see the folder.
fn portable_album_title(tag_title: Option<String>, title: String, title_priority: i32) -> String {
    // The catalog ignores a blank album tag, and so does the published name.
    match tag_title.filter(|tag_title| !tag_title.trim().is_empty()) {
        Some(tag_title) => tag_title,
        // A nonzero priority means no tag gave the title: it is the folder name, or the
        // placeholder for a track without a folder, which is never published.
        None if title_priority != 0 && title != "Unknown Album" => title,
        None => String::new(),
    }
}

async fn process_album(
    tx: &DatabaseTransaction,
    summary: &TrackPublishFields,
    is_new_file: bool,
    authored_parents: &BTreeSet<ObjectKey>,
    parent_cache: &ParentCache,
    new_parent_cache: &mut ParentCacheDelta,
) -> Result<Uuid> {
    use migration::catalog_identity::ParentKind;
    use sea_orm::QuerySelect;
    let title = album_evidence::Entity::find_by_id(summary.id)
        .select_only()
        .columns([
            album_evidence::Column::TagTitle,
            album_evidence::Column::Title,
            album_evidence::Column::TitlePriority,
        ])
        .into_tuple::<(Option<String>, String, i32)>()
        .one(tx)
        .await?
        .map(|(tag_title, title, title_priority)| {
            portable_album_title(tag_title, title, title_priority)
        })
        .unwrap_or_default();
    let (album_id, title) = parent_for_tags(
        tx,
        ParentKind::Album,
        &title,
        &summary.file_uuid,
        is_new_file,
        parent_cache,
        new_parent_cache,
    )
    .await?;
    let album_key = ObjectKey {
        collection: Collection::Albums,
        id: album_id,
    };
    if !authored_parents.contains(&album_key) {
        portable_albums::Entity::insert(portable_albums::ActiveModel {
            group: Set(generate_group_name(&title)),
            name: Set(title),
            source_uuid: Set(album_id.to_string()),
            ..Default::default()
        })
        .on_conflict(
            OnConflict::column(portable_albums::Column::SourceUuid)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(tx)
        .await?;
    }
    track_album_sources::Entity::insert(track_album_sources::ActiveModel {
        track_uuid: Set(summary.file_uuid.clone()),
        album_uuid: Set(album_id.to_string()),
        track_number: Set(summary.track_number),
        source_uuid: Set(summary.file_uuid.clone()),
        ..Default::default()
    })
    .on_conflict(
        OnConflict::column(track_album_sources::Column::TrackUuid)
            .update_columns([
                track_album_sources::Column::AlbumUuid,
                track_album_sources::Column::TrackNumber,
            ])
            .to_owned(),
    )
    .exec_without_returning(tx)
    .await?;
    Ok(album_id)
}

#[allow(clippy::too_many_arguments)]
async fn process_genres(
    tx: &DatabaseTransaction,
    summary: &TrackPublishFields,
    is_new_file: bool,
    cancel_token: Option<&CancellationToken>,
    authored_parents: &BTreeSet<ObjectKey>,
    newly_authored_parents: &mut Vec<ObjectKey>,
    parent_cache: &ParentCache,
    new_parent_cache: &mut ParentCacheDelta,
    pending_authors: &mut Vec<PendingAuthor>,
) -> Result<()> {
    use migration::catalog_identity::{self, ParentKind};
    use sea_orm::QuerySelect;
    anyhow::ensure!(
        !cancel_token.is_some_and(|token| token.is_cancelled()),
        "operation cancelled"
    );
    let names: collections::BTreeSet<_> = genre::split_genres(&summary.genre).into_iter().collect();
    anyhow::ensure!(names.len() <= 128, "too many genres for a single track");
    let file_id: Uuid = summary.file_uuid.parse()?;
    let mut desired = HashMap::new();
    for name in names {
        let (id, name) = parent_for_tags(
            tx,
            ParentKind::Genre,
            &name,
            &summary.file_uuid,
            is_new_file,
            parent_cache,
            new_parent_cache,
        )
        .await?;
        let genre_key = ObjectKey {
            collection: Collection::Genres,
            id,
        };
        if !authored_parents.contains(&genre_key) {
            genres::Entity::insert(genres::ActiveModel {
                name: Set(name.clone()),
                group: Set(generate_group_name(&name)),
                source_uuid: Set(id.to_string()),
                ..Default::default()
            })
            .on_conflict(
                OnConflict::column(genres::Column::SourceUuid)
                    .do_nothing()
                    .to_owned(),
            )
            .exec_without_returning(tx)
            .await?;
            pending_authors.push(PendingAuthor::Source(genre_key.clone()));
            newly_authored_parents.push(genre_key);
        }

        desired.insert(id.to_string(), id);
    }
    let existing = if is_new_file {
        Vec::new()
    } else {
        media_file_genres::Entity::find()
            .filter(media_file_genres::Column::TrackUuid.eq(&summary.file_uuid))
            .limit(129)
            .all(tx)
            .await?
    };
    anyhow::ensure!(
        existing.len() <= 128,
        "too many existing genres for a single track"
    );
    for row in existing {
        if desired.remove(&row.genre_uuid).is_some() {
            pending_authors.push(PendingAuthor::Source(ObjectKey {
                collection: Collection::FileGenres,
                id: row.source_uuid.parse()?,
            }));
        } else {
            pending_authors.push(PendingAuthor::Remove(ObjectKey {
                collection: Collection::FileGenres,
                id: row.source_uuid.parse()?,
            }));

            media_file_genres::Entity::delete_by_id(row.id)
                .exec(tx)
                .await?;
        }
    }
    for (parent, parent_id) in desired {
        let id = catalog_identity::membership(file_id, ParentKind::Genre, parent_id);
        media_file_genres::Entity::insert(media_file_genres::ActiveModel {
            track_uuid: Set(summary.file_uuid.clone()),
            genre_uuid: Set(parent),
            source_uuid: Set(id.to_string()),
            ..Default::default()
        })
        .exec(tx)
        .await?;

        pending_authors.push(PendingAuthor::Source(ObjectKey {
            collection: Collection::FileGenres,
            id,
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::portable_album_title;

    #[test]
    fn album_tags_keep_their_name_and_untagged_tracks_take_the_folder() {
        let name = |tag: Option<&str>, title: &str, priority| {
            portable_album_title(tag.map(str::to_owned), title.to_owned(), priority)
        };
        assert_eq!(name(Some("Tagged"), "Tagged", 0), "Tagged");
        assert_eq!(name(None, "Road Trip", 1), "Road Trip");
        // A title from another album tag key keeps the name devices already know.
        assert_eq!(name(None, "Other key", 0), "");
        assert_eq!(name(None, "Unknown Album", 1), "");
        assert_eq!(name(Some(" "), "Road Trip", 1), "Road Trip");
    }
}
