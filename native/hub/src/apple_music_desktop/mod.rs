//! Shared desktop Apple Music core and managed Linux browser host.
//!
//! All modules compile and pass unit tests across platforms without adding any new crate
//! dependency to `Cargo.lock`. On Linux, `NodeContext` instantiates [`DesktopAppleMusicHost`].
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

pub(crate) mod browser;
pub(crate) mod developer_token;
pub(crate) mod hmac_auth;
pub(crate) mod loopback;
pub(crate) mod process_tree;
pub(crate) mod supervisor;
pub(crate) mod token_store;

use rinf::{DartSignal, RustSignal};

use crate::messages::{
    DesktopAppleMusicAuthorizeRequest, DesktopAppleMusicAuthorizeResponse,
    DesktopAppleMusicCredentialRejectedRequest, DesktopAppleMusicCredentialRejectedResponse,
    DesktopAppleMusicStatusRequest, DesktopAppleMusicStatusResponse,
};
use crate::node::NodeSlot;

pub use supervisor::DesktopAppleMusicHost;

/// Receives desktop Apple Music control signals from Dart and answers with matching `request_id`.
///
/// On non-Linux platforms (or when no desktop host exists), immediately replies with
/// `available: false` / `unsupported`.
pub async fn receive_desktop_requests(node: &'static NodeSlot) {
    let status_task = tokio::spawn(receive_status_requests(node));
    let auth_task = tokio::spawn(receive_authorize_requests(node));
    let rejected_task = tokio::spawn(receive_credential_rejected_requests(node));
    let _ = tokio::join!(status_task, auth_task, rejected_task);
}

async fn receive_status_requests(node: &'static NodeSlot) {
    let receiver = DesktopAppleMusicStatusRequest::get_dart_signal_receiver();
    while let Some(signal) = receiver.recv().await {
        let request_id = signal.message.request_id;
        let response = match node
            .current()
            .await
            .ok()
            .and_then(|n| n.desktop_apple_music.clone())
        {
            Some(host) => {
                let status = host.status();
                DesktopAppleMusicStatusResponse {
                    request_id,
                    available: status.available,
                    can_authorize: status.can_authorize,
                    can_play: status.can_play,
                    authorized: status.authorized,
                    online: status.online,
                    failure_reason: status.failure_reason,
                }
            }
            None => DesktopAppleMusicStatusResponse {
                request_id,
                available: false,
                can_authorize: false,
                can_play: false,
                authorized: false,
                online: false,
                failure_reason: Some("unsupported_platform".to_owned()),
            },
        };
        response.send_signal_to_dart();
    }
}

async fn receive_authorize_requests(node: &'static NodeSlot) {
    let receiver = DesktopAppleMusicAuthorizeRequest::get_dart_signal_receiver();
    while let Some(signal) = receiver.recv().await {
        let request_id = signal.message.request_id;
        let interactive = signal.message.interactive;
        let response = match node
            .current()
            .await
            .ok()
            .and_then(|n| n.desktop_apple_music.clone())
        {
            Some(host) => {
                let outcome = host.authorize(interactive).await;
                DesktopAppleMusicAuthorizeResponse {
                    request_id,
                    authorized: outcome.authorized,
                    user_token: outcome.user_token,
                    developer_token: outcome.developer_token,
                    failure: outcome.failure,
                }
            }
            None => DesktopAppleMusicAuthorizeResponse {
                request_id,
                authorized: false,
                user_token: None,
                developer_token: None,
                failure: Some("unsupported_platform".to_owned()),
            },
        };
        response.send_signal_to_dart();
    }
}

async fn receive_credential_rejected_requests(node: &'static NodeSlot) {
    let receiver = DesktopAppleMusicCredentialRejectedRequest::get_dart_signal_receiver();
    while let Some(signal) = receiver.recv().await {
        let request_id = signal.message.request_id;
        let response = match node.current().await.ok() {
            Some(current_node) => match current_node.desktop_apple_music.clone() {
                Some(host) => {
                    let outcome = host.handle_credential_rejected(&current_node).await;
                    DesktopAppleMusicCredentialRejectedResponse {
                        request_id,
                        developer_token_refreshed: outcome.developer_token_refreshed,
                        user_token_cleared: outcome.user_token_cleared,
                    }
                }
                None => DesktopAppleMusicCredentialRejectedResponse {
                    request_id,
                    developer_token_refreshed: false,
                    user_token_cleared: false,
                },
            },
            None => DesktopAppleMusicCredentialRejectedResponse {
                request_id,
                developer_token_refreshed: false,
                user_token_cleared: false,
            },
        };
        response.send_signal_to_dart();
    }
}
