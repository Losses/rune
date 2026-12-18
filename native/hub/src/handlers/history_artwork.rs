//! Resolve visible History artwork in batches. UUIDs from the history ledger
//! are portable identities, never file paths or numeric library handles.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
};

use anyhow::Result;
use database::{
    actions::cover_art::bake_cover_art_by_cover_art_ids,
    entities::{audio_artists, media_cover_art, media_files, track_album_sources},
};
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect,
    sea_query::{Expr, Func},
};

use crate::{
    Session, Signal,
    library_pool::LibraryHandle,
    messages::{
        HistoryArtworkItem, HistoryArtworkRequest, HistoryArtworkResponse,
        HistoryEntityKindSignal as Kind,
    },
    request_error::ExpectedRequestError,
    utils::{GlobalParams, ParamsExtractor, process_cover_art_map, require_library},
};

use super::history::MAX_ENTITY_KEY_LEN;

const MAX_BATCH: usize = 128;
const MAX_COVER_KEY_LEN: usize = 128;

#[derive(Default)]
struct Lookup {
    tracks: HashMap<String, (i32, Option<i32>)>,
    artists: HashMap<String, i32>,
    albums: HashMap<String, i32>,
    covers: HashMap<String, i32>,
}

impl Lookup {
    fn cover_ids(&self) -> Vec<i32> {
        self.tracks
            .values()
            .filter_map(|(_, id)| *id)
            .chain(self.artists.values().copied())
            .chain(self.albums.values().copied())
            .chain(self.covers.values().copied())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect()
    }

    fn response(
        self,
        request: &HistoryArtworkRequest,
        paths: HashMap<i32, String>,
    ) -> HistoryArtworkResponse {
        let items = request
            .entities
            .iter()
            .map(|entity| {
                let (file_id, cover) = match entity.kind {
                    Kind::Track => self
                        .tracks
                        .get(&entity.key)
                        .map_or((None, None), |(id, cover)| (Some(*id), *cover)),
                    Kind::Album => (None, self.albums.get(&entity.key).copied()),
                    Kind::Artist => (None, self.artists.get(&entity.key).copied()),
                };
                HistoryArtworkItem {
                    entity: entity.clone(),
                    file_id,
                    path: cover.and_then(|id| paths.get(&id).cloned()),
                }
            })
            .collect();
        HistoryArtworkResponse {
            items,
            cover_paths: self
                .covers
                .into_iter()
                .filter_map(|(key, id)| paths.get(&id).map(|path| (key, path.clone())))
                .collect(),
            call_id: None,
        }
    }
}

/// At most one indexed query per type. Group before reading results to avoid
/// materializing every track by an artist, or any artwork BLOBs, here.
async fn lookup(db: &DatabaseConnection, request: &HistoryArtworkRequest) -> Result<Lookup> {
    use media_cover_art::Column as Art;
    use media_files::Column as File;
    if request.entities.len() + request.cover_art_uuids.len() > MAX_BATCH {
        return Err(ExpectedRequestError::invalid_input("Invalid History artwork batch").into());
    }
    // A long snapshot name is a miss for that slot. Keep it out of SQL
    // without dropping the other visible covers or shifting their indices.
    let keys = |kind: Kind| {
        request
            .entities
            .iter()
            .filter(|entity| entity.kind == kind && entity.key.len() <= MAX_ENTITY_KEY_LEN)
            .map(|entity| entity.key.as_str())
            .collect::<HashSet<_>>()
    };
    let mut result = Lookup::default();
    let tracks = keys(Kind::Track);
    if !tracks.is_empty() {
        let query = media_files::Entity::find()
            .select_only()
            .columns([File::SourceUuid, File::Id])
            .filter(File::SourceUuid.is_in(tracks));
        if request.bake_covers {
            result.tracks = query
                .left_join(media_cover_art::Entity)
                .column(Art::Id)
                .into_tuple::<(String, i32, Option<i32>)>()
                .all(db)
                .await?
                .into_iter()
                .map(|(key, id, art)| (key, (id, art)))
                .collect();
        } else {
            result.tracks = query
                .into_tuple::<(String, i32)>()
                .all(db)
                .await?
                .into_iter()
                .map(|(key, id)| (key, (id, None)))
                .collect();
        }
    }
    if !request.bake_covers {
        return Ok(result);
    }
    let representative = || {
        media_files::Entity::find()
            .select_only()
            .inner_join(media_cover_art::Entity)
            .filter(Art::LocalAvailable.eq(true))
            .expr_as(
                Func::min(Expr::col((media_cover_art::Entity, Art::Id))),
                "cover_id",
            )
    };
    let artists = keys(Kind::Artist);
    if !artists.is_empty() {
        let key = audio_artists::Column::ArtistUuid;
        result.artists = representative()
            .inner_join(audio_artists::Entity)
            .column(key)
            .filter(key.is_in(artists))
            .group_by(key)
            .into_tuple::<(i32, String)>()
            .all(db)
            .await?
            .into_iter()
            .map(|(id, key)| (key, id))
            .collect();
    }
    let albums = keys(Kind::Album);
    if !albums.is_empty() {
        let key = track_album_sources::Column::AlbumUuid;
        result.albums = representative()
            .inner_join(track_album_sources::Entity)
            .column(key)
            .filter(key.is_in(albums))
            .group_by(key)
            .into_tuple::<(i32, String)>()
            .all(db)
            .await?
            .into_iter()
            .map(|(id, key)| (key, id))
            .collect();
    }
    let covers: HashSet<_> = request
        .cover_art_uuids
        .iter()
        .filter(|key| key.len() <= MAX_COVER_KEY_LEN)
        .map(String::as_str)
        .collect();
    if !covers.is_empty() {
        result.covers = media_cover_art::Entity::find()
            .select_only()
            .columns([Art::SourceUuid, Art::Id])
            .filter(Art::SourceUuid.is_in(covers))
            .filter(Art::LocalAvailable.eq(true))
            .into_tuple::<(String, i32)>()
            .all(db)
            .await?
            .into_iter()
            .collect();
    }
    Ok(result)
}

impl ParamsExtractor for HistoryArtworkRequest {
    type Params = Option<LibraryHandle>;

    fn extract_params(&self, all_params: &GlobalParams) -> Self::Params {
        all_params.library.clone()
    }
}

impl Signal for HistoryArtworkRequest {
    type Params = Option<LibraryHandle>;
    type Response = HistoryArtworkResponse;

    async fn handle(
        &self,
        library: Self::Params,
        session: Option<Session>,
        request: &Self,
    ) -> Result<Option<Self::Response>> {
        let library = require_library(library)?;
        let found = lookup(&library.main_db, request).await?;
        let paths = bake_cover_ids_with(found.cover_ids(), |ids| {
            bake_cover_art_by_cover_art_ids(&library.fsio, &library.main_db, ids)
        })
        .await;
        let paths = process_cover_art_map(paths, library.library_id, session.as_ref());
        Ok(Some(found.response(request, paths)))
    }
}

async fn bake_cover_ids_with<F, Fut>(cover_ids: Vec<i32>, mut bake: F) -> HashMap<i32, String>
where
    F: FnMut(Vec<i32>) -> Fut,
    Fut: Future<Output = Result<HashMap<i32, String>>>,
{
    if cover_ids.is_empty() {
        return HashMap::new();
    }
    match bake(cover_ids.clone()).await {
        Ok(paths) => paths,
        Err(batch_error) => {
            if cover_ids.len() == 1 {
                log::warn!(
                    "Failed to bake history cover art {}: {batch_error:#}",
                    cover_ids[0]
                );
                return HashMap::new();
            }
            log::warn!(
                "Batch cover art bake failed for {} history covers; retrying individually: {batch_error:#}",
                cover_ids.len()
            );
            let mut paths = HashMap::new();
            for cover_id in cover_ids {
                match bake(vec![cover_id]).await {
                    Ok(baked) => paths.extend(baked),
                    Err(error) => {
                        log::warn!("Failed to bake history cover art {cover_id}: {error:#}");
                    }
                }
            }
            paths
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::HistoryEntityRefSignal;
    use sea_orm::{ConnectionTrait, Database};

    #[tokio::test]
    async fn batch_resolves_each_identity_and_keeps_missing_items_in_position() -> Result<()> {
        let db = Database::connect("sqlite::memory:").await?;
        // Only the columns probed by the resolver. It must not read media
        // metadata or cover BLOBs, even for artists with multiple tracks.
        db.execute_unprepared(
            "CREATE TABLE media_files (id INTEGER, source_uuid TEXT, cover_art_uuid TEXT);
             CREATE TABLE media_cover_art (id INTEGER, source_uuid TEXT, local_available INTEGER);
             CREATE TABLE music_metadata_audio_artists (track_uuid TEXT, artist_uuid TEXT);
             CREATE TABLE music_metadata_track_album_sources (track_uuid TEXT, album_uuid TEXT);
             INSERT INTO media_files VALUES (10, 'a', NULL), (11, 'b', 'art'), (12, 'c', 'remote');
             INSERT INTO media_cover_art VALUES (2, 'art', 1), (1, 'remote', 0);
             INSERT INTO music_metadata_audio_artists VALUES ('a', 'artist'), ('b', 'artist'), ('c', 'artist');
             INSERT INTO music_metadata_track_album_sources VALUES ('b', 'album');",
        ).await?;
        let mut request = HistoryArtworkRequest {
            entities: [
                (Kind::Track, "a"),
                (Kind::Track, "missing"),
                (Kind::Artist, "artist"),
                (Kind::Album, "album"),
                (Kind::Track, "b"),
            ]
            .into_iter()
            .map(|(kind, key)| HistoryEntityRefSignal {
                kind,
                key: key.to_owned(),
            })
            .collect(),
            cover_art_uuids: vec!["art".to_owned()],
            bake_covers: true,
            call_id: Some(17),
        };
        let found = lookup(&db, &request).await?;
        assert_eq!(found.cover_ids(), vec![2]);
        let response = found.response(&request, HashMap::from([(2, "/art".to_owned())]));
        assert_eq!(response.cover_paths["art"], "/art");
        assert_eq!(response.items.len(), 5);
        assert_eq!(response.items[0].file_id, Some(10));
        assert!(response.items[0].path.is_none());
        assert!(response.items[1].file_id.is_none());
        for item in &response.items[2..] {
            assert_eq!(item.path.as_deref(), Some("/art"));
        }
        assert!(response.items[3].file_id.is_none());
        assert_eq!(response.items[4].file_id, Some(11));
        request.bake_covers = false;
        let ids = lookup(&db, &request).await?;
        assert!(ids.cover_ids().is_empty());
        assert_eq!(ids.tracks["b"], (11, None));

        request.bake_covers = true;
        request.entities[1].key = "艺".repeat(MAX_ENTITY_KEY_LEN / 3 + 1);
        request
            .cover_art_uuids
            .push("c".repeat(MAX_COVER_KEY_LEN + 1));
        let partial = lookup(&db, &request)
            .await?
            .response(&request, HashMap::from([(2, "/art".to_owned())]));
        assert_eq!(partial.cover_paths["art"], "/art");
        assert_eq!(partial.items.len(), request.entities.len());
        assert!(partial.items[1].file_id.is_none());
        assert_eq!(partial.items[4].path.as_deref(), Some("/art"));

        request.cover_art_uuids = vec!["art".to_owned(); MAX_BATCH];
        assert!(lookup(&db, &request).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn single_cover_bake_error_preserves_other_paths_and_keeps_failed_cover_retryable() {
        let mut calls = Vec::new();
        let baked = bake_cover_ids_with(vec![1, 2, 3], |ids| {
            calls.push(ids.clone());
            async move {
                if ids.contains(&2) {
                    anyhow::bail!("simulated write failure for cover 2");
                }
                Ok(ids
                    .into_iter()
                    .map(|id| (id, format!("/cache/{id}.img")))
                    .collect())
            }
        })
        .await;

        assert_eq!(calls, vec![vec![1, 2, 3], vec![1], vec![2], vec![3]]);
        assert_eq!(baked.get(&1).map(String::as_str), Some("/cache/1.img"));
        assert!(!baked.contains_key(&2));
        assert_eq!(baked.get(&3).map(String::as_str), Some("/cache/3.img"));
    }
}
