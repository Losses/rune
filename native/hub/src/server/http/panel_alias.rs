use std::sync::Arc;

use axum::{Json, extract::Extension, http::StatusCode};
use serde::Deserialize;

use crate::server::ServerManager;

use super::register::AppError;

#[derive(Deserialize)]
pub struct UpdateAliasRequest {
    alias: String,
}

pub async fn update_alias_handler(
    Extension(server_manager): Extension<Arc<ServerManager>>,
    Json(payload): Json<UpdateAliasRequest>,
) -> Result<StatusCode, AppError> {
    server_manager
        .update_device_alias(&payload.alias)
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;

    Ok(StatusCode::NO_CONTENT)
}
