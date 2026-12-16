//! Audio content endpoints mounted by an authenticated caller.

use anyhow::Result;
use axum::body::Body;
use axum::extract;
use axum::http as axum_http;
use axum::http::Response;
use axum::response;
use axum::{
    Router,
    extract::State,
    http::{
        StatusCode,
        header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, RANGE},
    },
    routing::get,
};
use database::{
    actions::{cover_art::verify_body, file},
    entities,
    sync::{
        LibrarySyncStore,
        model::{Collection, ObjectKey, Payload},
    },
};
use entities::media_cover_art::Column;
use entities::media_cover_art::Entity;
use fsio::OpenMode;
use futures::stream;
use std::io;
use std::io::Error;
use std::io::ErrorKind;
use std::path as std_path;
use std::sync::Arc;
use tokio::sync as tokio_sync;
use tokio::task;

/// The application replaces a library only while its background workers are stopped.
#[derive(Clone)]
pub struct SharedLibrary(pub Arc<tokio_sync::RwLock<LibrarySyncStore>>);

/// Context for the audio routes. Mount these routes only after authenticating the peer.
#[derive(Clone)]
pub struct BlobContext {
    pub store: Arc<tokio_sync::RwLock<LibrarySyncStore>>,
    pub db: sea_orm::DatabaseConnection,
    pub fsio: Arc<fsio::FsIo>,
    pub root: std_path::PathBuf,
    pub node_id: uuid::Uuid,
    pub upload_lock: Arc<tokio_sync::Mutex<()>>,
    pub notify: Arc<dyn Fn() + Send + Sync>,
}

pub fn blob_router(context: BlobContext) -> Router {
    Router::new()
        .route("/sync/artworks/{id}", get(get_artwork))
        .route("/sync/blobs/{digest}", get(get_blob).head(head_blob))
        .with_state(context)
}

#[derive(serde::Deserialize)]
struct ArtworkPath {
    id: uuid::Uuid,
}
#[derive(serde::Deserialize)]
struct BlobPath {
    digest: String,
}

async fn get_artwork(
    State(context): State<BlobContext>,
    extract::Path(ArtworkPath { id }): extract::Path<ArtworkPath>,
) -> Result<response::Response, StatusCode> {
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    let store = context.store.read().await;
    let record = store
        .get(&ObjectKey {
            collection: Collection::Artworks,
            id,
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let Some(Payload::Artwork(artwork)) = record.value else {
        return Err(StatusCode::NOT_FOUND);
    };
    let body = artwork
        .body()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let rows = Entity::find()
        .filter(Column::SourceUuid.eq(id.to_string()))
        .all(&context.db)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if rows.len() != 1 {
        return Err(StatusCode::NOT_FOUND);
    }
    let bytes = rows.into_iter().next().unwrap().binary;
    let bytes = if bytes.len() >= 64 * 1024 {
        let digest = body.digest;
        let size = body.size;
        task::spawn_blocking(move || {
            verify_body(id, &digest, size, &bytes)?;
            Ok::<_, anyhow::Error>(bytes)
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::NOT_FOUND)?
    } else {
        verify_body(id, &body.digest, body.size, &bytes).map_err(|_| StatusCode::NOT_FOUND)?;
        bytes
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_LENGTH, bytes.len())
        .body(Body::from(bytes))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[derive(serde::Deserialize)]
struct HeadQuery {
    track_id: uuid::Uuid,
}
async fn head_blob(
    State(context): State<BlobContext>,
    extract::Path(BlobPath { digest }): extract::Path<BlobPath>,
    extract::Query(query): extract::Query<HeadQuery>,
) -> Result<StatusCode, StatusCode> {
    file::validate_digest(&digest).map_err(|_| StatusCode::BAD_REQUEST)?;
    let store = context.store.read().await;
    let record = store
        .get(&ObjectKey {
            collection: Collection::Tracks,
            id: query.track_id,
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let Some(Payload::Track(track)) = record.value else {
        return Err(StatusCode::NOT_FOUND);
    };
    let blob = track
        .blob()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .filter(|blob| blob.digest == digest)
        .ok_or(StatusCode::NOT_FOUND)?;
    if file::local_audio_path(
        &context.db,
        &context.fsio,
        &context.root,
        query.track_id,
        &blob,
    )
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .is_some()
    {
        Ok(StatusCode::OK)
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

async fn get_blob(
    State(context): State<BlobContext>,
    extract::Path(BlobPath { digest }): extract::Path<BlobPath>,
    headers: axum_http::HeaderMap,
) -> Result<response::Response, StatusCode> {
    use std::io::{Read, Seek, SeekFrom};
    let path = file::cached_blob_path(&context.db, &context.fsio, &context.root, &digest)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let fsio = context.fsio.clone();
    let (file, size) = task::spawn_blocking(move || {
        let mut file = fsio
            .open(&path, OpenMode::Read)
            .map_err(|_| StatusCode::NOT_FOUND)?;
        let size = file
            .seek(SeekFrom::End(0))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok::<_, StatusCode>((file, size))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    let requested = headers
        .get(RANGE)
        .map(|h| h.to_str().ok().and_then(|r| parse_range(r, size)));
    let (start, length, partial) = match requested {
        None => (0, size, false),
        Some(Some((start, end))) => (start, end - start + 1, true),
        Some(None) => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(CONTENT_RANGE, format!("bytes */{size}"))
                .header(ACCEPT_RANGES, "bytes")
                .body(Body::empty())
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
        }
    };
    let mut file = task::spawn_blocking(move || {
        let mut file = file;
        file.seek(SeekFrom::Start(start))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok::<_, StatusCode>(file)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    let (tx, rx) = tokio_sync::mpsc::channel::<Result<axum::body::Bytes, io::Error>>(4);
    task::spawn_blocking(move || {
        let mut remaining = length;
        let mut scratch = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let to_read = (remaining as usize).min(scratch.len());
            match file.read(&mut scratch[..to_read]) {
                Ok(0) => {
                    let _ = tx.blocking_send(Err(Error::new(
                        ErrorKind::UnexpectedEof,
                        "audio file shortened",
                    )));
                    return;
                }
                Ok(count) => {
                    remaining -= count as u64;
                    let chunk = axum::body::Bytes::copy_from_slice(&scratch[..count]);
                    if tx.blocking_send(Ok(chunk)).is_err() {
                        return;
                    }
                }
                Err(err) => {
                    let _ = tx.blocking_send(Err(err));
                    return;
                }
            }
        }
    });
    let chunks = stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let mut response = Response::builder()
        .status(if partial {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(CONTENT_LENGTH, length)
        .header(ACCEPT_RANGES, "bytes");
    if partial {
        response = response.header(
            CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", start + length - 1),
        );
    }
    response
        .body(Body::from_stream(chunks))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn parse_range(value: &str, size: u64) -> Option<(u64, u64)> {
    if size == 0 {
        return None;
    }
    let range = value.strip_prefix("bytes=")?;
    let (first, last) = range.split_once('-')?;
    if first.is_empty() {
        let suffix: u64 = last.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        return Some((size.saturating_sub(suffix), size - 1));
    }
    let start: u64 = first.parse().ok()?;
    if start >= size {
        return None;
    }
    let end = if last.is_empty() {
        size - 1
    } else {
        last.parse::<u64>().ok()?.min(size - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}
