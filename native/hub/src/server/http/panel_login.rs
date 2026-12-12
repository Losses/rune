use std::{io::ErrorKind, path::Path, sync::Arc};

use axum::{Extension, Json};
use bcrypt::verify;
use serde::Deserialize;

use crate::server::ServerManager;

use super::register::AppError;
use tokio::{fs, task};

#[derive(Deserialize)]
pub struct LoginRequest {
    password: String,
}

#[derive(serde::Serialize)]
pub struct LoginResponse {
    token: String,
}

pub async fn login_handler(
    Extension(server_manager): Extension<Arc<ServerManager>>,
    Json(request): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    let node = server_manager
        .node()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let config_path = Path::new(&*node.config_path);
    let password_path = config_path.join("root_password.hash");

    let stored_hash = match fs::read_to_string(&password_path).await {
        Ok(hash) => hash,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(AppError::Unauthorized(
                "Root password not initialized".into(),
            ));
        }
        Err(_) => return Err(AppError::Internal("Failed to read password hash".into())),
    };

    let password = request.password;
    let valid = task::spawn_blocking(move || verify(&password, &stored_hash))
        .await
        .map_err(|_| AppError::Internal("Password verification task failed".into()))?
        .map_err(|_| AppError::Internal("Password verification failed".into()))?;

    if !valid {
        return Err(AppError::Unauthorized("Invalid password".into()));
    }

    let token = server_manager
        .generate_jwt_token(None)
        .map_err(|e| AppError::Internal(e.to_string()))?;

    Ok(Json(LoginResponse { token }))
}
