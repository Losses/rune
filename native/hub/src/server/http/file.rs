use std::{
    path::{Component, Path as FilePath, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use axum::{
    body::Body,
    extract::{Extension, Path, State},
    http::{HeaderMap, Method, Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use database::entities::media_cover_art;
use database::error::ExpectedError;
use fsio::FsIo;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::server::{ServerState, access::AuthorizedLibrary};
use crate::service::station_covers::is_station_cover_filename;
use futures::StreamExt;

/// Canonicalize a requested media path and require it to remain within the library root.
pub fn canonicalize_media_path(
    fsio: &FsIo,
    media_root: &FilePath,
    requested: &FilePath,
) -> Result<PathBuf> {
    if requested
        .components()
        .any(|component| component == Component::ParentDir)
    {
        return Err(invalid_media_path().into());
    }

    let root = fsio
        .canonicalize_path(media_root)
        .map_err(|_| invalid_media_path())?;
    let requested_path = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        media_root.join(requested)
    };
    let canonical = fsio
        .canonicalize_path(&requested_path)
        .map_err(|_| invalid_media_path())?;
    if !canonical.starts_with(&root) {
        return Err(invalid_media_path().into());
    }
    Ok(canonical)
}

fn invalid_media_path() -> ExpectedError {
    ExpectedError::InvalidInput {
        detail: "path is outside the library media root or does not exist".into(),
    }
}

pub async fn file_handler(
    method: Method,
    headers: HeaderMap,
    Path(file_path): Path<String>,
    State(state): State<Arc<ServerState>>,
    Extension(AuthorizedLibrary(authorized_library)): Extension<AuthorizedLibrary>,
) -> impl IntoResponse {
    let cover_temp_dir = &state.app_state.cover_temp_dir;

    // Parse the request path, splitting it into prefix and actual file path
    let path_parts: Vec<&str> = file_path.splitn(2, '/').collect();
    if path_parts.len() != 2 {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let (prefix, relative_path) = (path_parts[0], path_parts[1]);

    if prefix == "cache" {
        let Some(file_name) = FilePath::new(relative_path)
            .file_name()
            .and_then(|name| name.to_str())
        else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let belongs_to_library = is_station_cover_filename(file_name)
            || media_cover_art::Entity::find()
                .filter(media_cover_art::Column::ContentHash.eq(file_name))
                .filter(media_cover_art::Column::LocalAvailable.eq(true))
                .one(&*authorized_library.main_db)
                .await
                .ok()
                .flatten()
                .is_some();
        if !belongs_to_library {
            return StatusCode::NOT_FOUND.into_response();
        }
    }

    // Determine the actual root directory based on the prefix
    let library = match prefix {
        "library" => Some(authorized_library),
        "cache" => None,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };

    // Canonicalize and validate off the async runtime so storage I/O never blocks workers.
    let relative = relative_path.to_owned();
    let validation = if let Some(lib) = library.as_ref() {
        let fsio = Arc::clone(&lib.fsio);
        let media_root = PathBuf::from(&lib.media_root);
        tokio::task::spawn_blocking(move || {
            let canonical = canonicalize_media_path(&fsio, &media_root, FilePath::new(&relative))
                .map_err(|_| StatusCode::FORBIDDEN)?;
            if !canonical.is_file() {
                return Err(StatusCode::NOT_FOUND);
            }
            Ok(canonical)
        })
        .await
    } else {
        let root_dir = cover_temp_dir.clone();
        tokio::task::spawn_blocking(move || {
            let canonical_root =
                dunce::canonicalize(&root_dir).map_err(|_| StatusCode::FORBIDDEN)?;
            let requested_path = root_dir.join(&relative);
            let canonical =
                dunce::canonicalize(&requested_path).map_err(|_| StatusCode::FORBIDDEN)?;
            // Security check: Ensure the accessed path does not go beyond the specified directory
            if !canonical.starts_with(&canonical_root) {
                return Err(StatusCode::FORBIDDEN);
            }
            if !canonical.is_file() {
                return Err(StatusCode::NOT_FOUND);
            }
            Ok(canonical)
        })
        .await
    };
    let canonical_path = match validation {
        Ok(Ok(path)) => path,
        Ok(Err(status)) => return status.into_response(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };

    // Serve the validated file itself so its name is never re-interpreted as URI syntax.
    let service = ServeFile::new(&canonical_path);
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
    let request = match builder.body(Body::empty()) {
        Ok(request) => request,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };

    match service.oneshot(request).await {
        Ok(response) => {
            let (parts, body) = response.into_parts();
            let boxed_body =
                Body::from_stream(Body::new(body).into_data_stream().map(move |chunk| {
                    let _lease = &library;
                    chunk
                }));
            Response::from_parts(parts, boxed_body)
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}
