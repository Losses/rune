use std::sync::Arc;

use axum::{
    Json,
    body::Body,
    extract::{Extension, Path as AxumPath},
    http::{HeaderMap, Method, Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use mimetype_detector::detect;
use serde::Serialize;
use tokio::io::AsyncReadExt;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{
    messages::{Album, Artist, MediaFile},
    server::{ServerManager, access::AuthorizedLibrary},
    utils::parse_media_files,
};
use database::actions::{cover_art::bake_cover_art_by_file_ids, metadata::get_parsed_file_by_id};
use tokio::fs;

#[derive(Serialize)]
pub struct MediaMetadataResponse {
    pub file: MediaFile,
    pub artists: Vec<Artist>,
    pub album: Album,
}

pub async fn get_media_metadata_handler(
    Extension(AuthorizedLibrary(library)): Extension<AuthorizedLibrary>,
    Extension(server_manager): Extension<Arc<ServerManager>>,
    AxumPath(file_id): AxumPath<i64>,
) -> Result<Json<MediaMetadataResponse>, (StatusCode, String)> {
    let file_id_i32 = file_id
        .try_into()
        .map_err(|_| (StatusCode::BAD_REQUEST, "File ID out of range".to_string()))?;
    let (media_file, artists, album) =
        get_parsed_file_by_id(&library.main_db, file_id_i32)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let parsed_files = parse_media_files(
        &library.fsio,
        &library.main_db,
        &server_manager
            .node()
            .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?
            .node_id,
        &library.library_id.to_string(),
        vec![media_file],
        Arc::new(library.media_root.clone()),
    )
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let media_file = parsed_files.first().cloned().ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("Parsed Files not found for file_id: {file_id}"),
        )
    })?;

    let album = album.ok_or((
        StatusCode::NOT_FOUND,
        format!("Parsed album not found for file_id: {file_id}"),
    ))?;

    Ok(Json(MediaMetadataResponse {
        file: media_file,
        artists: artists
            .into_iter()
            .map(|x| Artist {
                id: x.id,
                name: x.name,
            })
            .collect(),
        album: Album {
            id: album.id,
            name: album.name,
        },
    }))
}

pub async fn get_cover_art_handler(
    Extension(AuthorizedLibrary(library)): Extension<AuthorizedLibrary>,
    method: Method,
    headers: HeaderMap,
    AxumPath(file_id): AxumPath<i64>,
) -> Result<Response, (StatusCode, String)> {
    let file_id_i32 = file_id
        .try_into()
        .map_err(|_| (StatusCode::BAD_REQUEST, "File ID out of range".to_string()))?;
    let cover_art_map =
        bake_cover_art_by_file_ids(&library.fsio, &library.main_db, vec![file_id_i32])
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let cover_path = cover_art_map
        .get(&file_id_i32)
        .cloned()
        .ok_or_else(|| (StatusCode::NOT_FOUND, "Cover art not found".to_string()))?;

    // Read only a small prefix for MIME detection instead of buffering the full file.
    let mut header_buf = [0u8; 512];
    let bytes_read = {
        let mut file = fs::File::open(&cover_path).await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to open cover art file: {e}"),
            )
        })?;
        file.read(&mut header_buf).await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to read cover art header: {e}"),
            )
        })?
    };
    let content_type = detect(&header_buf[..bytes_read])
        .to_string()
        .parse()
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to parse mime resolving result: {e}"),
            )
        })?;

    let service = ServeFile::new(&cover_path);
    let mut builder = Request::builder().method(method).uri("/");
    for name in [
        header::RANGE,
        header::IF_RANGE,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
    ] {
        for value in headers.get_all(&name) {
            builder = builder.header(&name, value);
        }
    }
    let request = builder
        .body(Body::empty())
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;

    let mut response = service
        .oneshot(request)
        .await
        .map_err(|_| (StatusCode::NOT_FOUND, "Cover art not found".to_string()))?
        .into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, content_type);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(response)
}
