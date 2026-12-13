use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use futures::{SinkExt, StreamExt};
use log::error;
use rinf::DartSignal;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use hub::{
    backends::remote::{RemoteStream, decode_message, encode_message, encode_request},
    messages::RemoteRequestFailed,
    request_error::ExpectedRequestError,
    rpc::{RequestScope, TargetRequest},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

type ResponseFrame = (String, Vec<u8>);
type ResponseChannels = Arc<Mutex<HashMap<Uuid, oneshot::Sender<ResponseFrame>>>>;

struct PendingRequestGuard {
    channels: ResponseChannels,
    uuid: Uuid,
}

impl Drop for PendingRequestGuard {
    fn drop(&mut self) {
        self.channels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.uuid);
    }
}

pub struct WSConnection {
    tx: mpsc::Sender<Vec<u8>>,
    response_channels: ResponseChannels,
    library_id: Uuid,
}

impl WSConnection {
    pub async fn connect(stream: RemoteStream, library_id: Uuid) -> Result<Self> {
        let (write, mut read) = stream.split();

        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(32);
        let response_channels = Arc::new(Mutex::new(
            HashMap::<Uuid, oneshot::Sender<ResponseFrame>>::new(),
        ));
        let response_channels_clone = response_channels.clone();

        // Handle outgoing messages
        tokio::spawn(async move {
            let mut write = write;
            while let Some(message) = rx.recv().await {
                if let Err(e) = write.send(Message::Binary(message.into())).await {
                    eprintln!("Failed to send message: {e}");
                    break;
                }
            }
        });

        // Handle incoming messages
        tokio::spawn(async move {
            while let Some(msg) = read.next().await {
                match msg {
                    Ok(Message::Binary(payload)) => {
                        if let Some((type_name, payload, uuid)) = decode_message(&payload) {
                            let sender = response_channels_clone
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .remove(&uuid);
                            if let Some(sender) = sender {
                                let _ = sender.send((type_name, payload));
                            }
                        }
                    }
                    Ok(Message::Close(_)) => break,
                    Err(e) => {
                        error!("Error receiving message: {e}");
                        break;
                    }
                    _ => {}
                }
            }
            // Drop all pending response senders so awaiting callers receive an error immediately.
            response_channels_clone
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
        });

        Ok(Self {
            tx,
            response_channels,
            library_id,
        })
    }

    pub async fn request<R>(&self, request: &R) -> Result<R::Response>
    where
        R: TargetRequest + DartSignal + Serialize,
        R::Response: for<'a> Deserialize<'a>,
    {
        let (response_tx, response_rx) = oneshot::channel();
        let uuid = Uuid::new_v4();

        {
            self.response_channels
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(uuid, response_tx);
        }
        let _cleanup = PendingRequestGuard {
            channels: Arc::clone(&self.response_channels),
            uuid,
        };

        let payload = rinf::serialize(&request).with_context(|| "Failed to serialize request")?;
        let frame = encode_client_request::<R>(R::wire_name(), &payload, uuid, self.library_id);
        self.tx.send(frame).await?;

        let (name, response) = tokio::time::timeout(REQUEST_TIMEOUT, response_rx)
            .await
            .map_err(|_| anyhow!("Request timed out waiting for response"))?
            .map_err(|_| anyhow!("No response received"))?;
        if name == "RemoteRequestFailed" {
            let failure = rinf::deserialize::<RemoteRequestFailed>(&response)?;
            return Err(ExpectedRequestError::Remote {
                kind: failure.kind,
                detail: failure.detail,
                cause: failure.cause,
            }
            .into());
        }
        if name != R::response_name() {
            return Err(ExpectedRequestError::UnexpectedResponse {
                expected: R::response_name().to_owned(),
                actual: name,
            }
            .into());
        }
        let decoded = rinf::deserialize::<R::Response>(&response[..])?;

        Ok(decoded)
    }

    pub async fn request_simple<R>(&self, request: &R) -> Result<()>
    where
        R: TargetRequest<Response = ()> + DartSignal + Serialize,
    {
        self.request(request).await
    }
}

fn encode_client_request<R: TargetRequest>(
    name: &str,
    payload: &[u8],
    request_id: Uuid,
    library_id: Uuid,
) -> Vec<u8> {
    if R::SCOPE == RequestScope::Library {
        encode_request(name, payload, request_id, library_id)
    } else {
        encode_message(name, payload, Some(request_id))
    }
}

#[cfg(test)]
mod tests {
    use super::encode_client_request;
    use hub::{
        TypedRequest,
        backends::remote::decode_message_with_library_id,
        messages::{FetchAllPlaylistsRequest, PauseRequest},
    };
    use uuid::Uuid;

    #[test]
    fn client_requests_address_library_scope_and_leave_session_scope_unaddressed() {
        let library_id = Uuid::new_v4();
        let request_id = Uuid::new_v4();
        let library_frame = encode_client_request::<FetchAllPlaylistsRequest>(
            FetchAllPlaylistsRequest::wire_name(),
            &[],
            request_id,
            library_id,
        );
        assert_eq!(
            decode_message_with_library_id(&library_frame),
            Some((
                FetchAllPlaylistsRequest::wire_name().to_owned(),
                Vec::new(),
                request_id,
                Some(library_id),
            ))
        );

        let session_frame = encode_client_request::<PauseRequest>(
            PauseRequest::wire_name(),
            &[],
            request_id,
            library_id,
        );
        assert_eq!(
            decode_message_with_library_id(&session_frame),
            Some((
                PauseRequest::wire_name().to_owned(),
                Vec::new(),
                request_id,
                None,
            ))
        );
    }
}
