//! Secure loopback HTTP + WebSocket host for the managed desktop Apple Music browser.
//!
//! Security properties verified against RFC v2 P0-1 / P0-4 and Wave 1/2A tests:
//! - Binds exclusively to `127.0.0.1:<port>` (never `localhost`).
//! - Writes a `0600` bootstrap HTML file that calls `location.replace("http://127.0.0.1:<port>/boot#<K>")`.
//! - `/boot` returns `200 OK` (never `303`) and deletes the bootstrap file on first claim.
//! - Every HTTP request must carry exact `Host: 127.0.0.1:<port>`.
//! - `/ws` upgrade must carry exact `Origin: http://127.0.0.1:<port>`.
//! - Single authenticated WebSocket session per launch generation (second/replay returns `403`).
//! - Two-step mutual HMAC-SHA256 handshake: server proves `(port, server_nonce)` first;
//!   client proves `K` second.
//! - Strict zero-`'unsafe-inline'` CSP with `media-src 'self' blob:`.

use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HOST, ORIGIN, REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use url::Url;

use crate::apple_music_desktop::developer_token::write_private_atomic;
use crate::apple_music_desktop::hmac_auth::{
    client_proof_hex, hex_encode, random_key_256, server_proof_hex, verify_hex_proof,
};

const HOST_HTML: &str = include_str!("assets/host.html");
const HOST_CSS: &str = include_str!("assets/host.css");
const MUSICKIT_HOST_JS: &str = include_str!("assets/musickit-host.js");

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Builds the strict zero-`'unsafe-inline'` Content-Security-Policy for `port`.
pub(crate) fn build_csp(port: u16) -> String {
    [
        "default-src 'self'".to_owned(),
        "script-src 'self' https://js-cdn.music.apple.com".to_owned(),
        "style-src 'self'".to_owned(),
        format!(
            "connect-src 'self' ws://127.0.0.1:{port} https://*.apple.com https://*.itunes.apple.com https://*.mzstatic.com"
        ),
        "media-src 'self' blob: https://*.apple.com https://*.mzstatic.com".to_owned(),
        "img-src 'self' data: blob: https://*.mzstatic.com https://*.apple.com".to_owned(),
        "frame-src https://*.apple.com".to_owned(),
        "worker-src 'self' blob:".to_owned(),
        "object-src 'none'".to_owned(),
        "base-uri 'self'".to_owned(),
    ]
    .join("; ")
}

/// Shared state for one loopback generation.
struct LoopbackState {
    port: u16,
    expected_host: String,
    expected_origin: String,
    csp: HeaderValue,
    secret_key: [u8; 32],
    server_nonce: String,
    bootstrap_path: PathBuf,
    bootstrap_deleted: AtomicBool,
    ws_authenticated: AtomicBool,
    ws_in_flight: AtomicBool,
    inbound_tx: mpsc::UnboundedSender<Value>,
    outbound_rx: tokio::sync::Mutex<Option<mpsc::UnboundedReceiver<Value>>>,
}

impl LoopbackState {
    fn delete_bootstrap_once(&self) {
        if !self.bootstrap_deleted.swap(true, Ordering::SeqCst) {
            let _ = fs::remove_file(&self.bootstrap_path);
        }
    }
}

/// Running loopback HTTP + WebSocket server bound exclusively to `127.0.0.1:<port>`.
pub(crate) struct LoopbackServer {
    port: u16,
    bootstrap_path: PathBuf,
    bootstrap_file_url: String,
    #[cfg(test)]
    secret_hex: String,
    #[cfg(test)]
    state: Arc<LoopbackState>,
    outbound_tx: mpsc::UnboundedSender<Value>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl LoopbackServer {
    /// Starts a new loopback generation bound exclusively to `127.0.0.1:preferred_port`
    /// (use `0` for an ephemeral port). Writes the `0600` bootstrap HTML into `runtime_dir`.
    pub(crate) async fn start(
        runtime_dir: &Path,
        preferred_port: u16,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Value>)> {
        fs::create_dir_all(runtime_dir).context("create loopback runtime directory")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(runtime_dir, fs::Permissions::from_mode(0o700));
        }

        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), preferred_port);
        let listener = TcpListener::bind(bind_addr)
            .await
            .with_context(|| format!("bind loopback listener on {bind_addr}"))?;
        let port = listener
            .local_addr()
            .context("read bound loopback port")?
            .port();

        let secret_key = random_key_256();
        let secret_hex = hex_encode(&secret_key);
        let server_nonce = hex_encode(&random_key_256());
        let boot_id = hex_encode(&random_key_256()[..8]);
        let bootstrap_path = runtime_dir.join(format!("boot-{boot_id}.html"));
        let bootstrap_html = format!(
            "<!doctype html><html><head><meta charset=\"utf-8\">\
             <title>Rune</title>\
             <script>location.replace(\"http://127.0.0.1:{port}/boot#{secret_hex}\");</script>\
             </head><body></body></html>"
        );
        write_private_atomic(&bootstrap_path, bootstrap_html.as_bytes())
            .context("write private bootstrap html")?;
        let bootstrap_file_url = Url::from_file_path(&bootstrap_path)
            .map_err(|()| anyhow::anyhow!("bootstrap path cannot form a file:// URL"))?
            .to_string();

        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel();
        let (outbound_tx, outbound_rx) = mpsc::unbounded_channel();
        let expected_host = format!("127.0.0.1:{port}");
        let expected_origin = format!("http://127.0.0.1:{port}");
        let csp = HeaderValue::from_str(&build_csp(port)).context("build CSP header value")?;

        let state = Arc::new(LoopbackState {
            port,
            expected_host,
            expected_origin,
            csp,
            secret_key,
            server_nonce,
            bootstrap_path: bootstrap_path.clone(),
            bootstrap_deleted: AtomicBool::new(false),
            ws_authenticated: AtomicBool::new(false),
            ws_in_flight: AtomicBool::new(false),
            inbound_tx,
            outbound_rx: tokio::sync::Mutex::new(Some(outbound_rx)),
        });

        let app = Router::new()
            .route("/boot", get(serve_boot))
            .route("/host", get(serve_host))
            .route("/host.css", get(serve_css))
            .route("/musickit-host.js", get(serve_js))
            .route("/ws", get(ws_upgrade))
            .layer(middleware::from_fn_with_state(
                Arc::clone(&state),
                enforce_host_and_security_headers,
            ))
            .with_state(Arc::clone(&state));

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        Ok((
            Self {
                port,
                bootstrap_path,
                bootstrap_file_url,
                #[cfg(test)]
                secret_hex,
                #[cfg(test)]
                state,
                outbound_tx,
                shutdown_tx: Some(shutdown_tx),
                task: Some(task),
            },
            inbound_rx,
        ))
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn bootstrap_file_url(&self) -> &str {
        &self.bootstrap_file_url
    }

    /// Returns a clonable sender for delivering JSON commands to the authenticated browser session.
    pub(crate) fn outbound_sender(&self) -> mpsc::UnboundedSender<Value> {
        self.outbound_tx.clone()
    }

    #[cfg(test)]
    pub(crate) fn secret_hex_for_test(&self) -> String {
        self.secret_hex.clone()
    }

    /// Sends a JSON message to the authenticated browser session (if connected).
    pub(crate) fn send(&self, message: Value) -> bool {
        self.outbound_tx.send(message).is_ok()
    }

    /// Stops the loopback listener and deletes any unclaimed bootstrap file.
    pub(crate) async fn shutdown(mut self) {
        let _ = fs::remove_file(&self.bootstrap_path);
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.bootstrap_path);
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn enforce_host_and_security_headers(
    State(state): State<Arc<LoopbackState>>,
    request: Request,
    next: Next,
) -> Response {
    let host_ok = request
        .headers()
        .get(HOST)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|host| host == state.expected_host);
    if !host_ok {
        return (StatusCode::FORBIDDEN, "forbidden host").into_response();
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(CONTENT_SECURITY_POLICY, state.csp.clone());
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        REFERRER_POLICY,
        HeaderValue::from_static("origin-when-cross-origin"),
    );
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

fn static_asset(content_type: &'static str, body: &'static str) -> Response {
    let mut response = (StatusCode::OK, body).into_response();
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

async fn serve_boot(State(state): State<Arc<LoopbackState>>) -> Response {
    state.delete_bootstrap_once();
    static_asset("text/html; charset=utf-8", HOST_HTML)
}

async fn serve_host() -> Response {
    static_asset("text/html; charset=utf-8", HOST_HTML)
}

async fn serve_css() -> Response {
    static_asset("text/css; charset=utf-8", HOST_CSS)
}

async fn serve_js() -> Response {
    static_asset("application/javascript; charset=utf-8", MUSICKIT_HOST_JS)
}

async fn ws_upgrade(
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    State(state): State<Arc<LoopbackState>>,
) -> Response {
    let origin_ok = headers
        .get(ORIGIN)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|origin| origin == state.expected_origin);
    if !origin_ok {
        return (StatusCode::FORBIDDEN, "forbidden origin").into_response();
    }
    if state.ws_authenticated.load(Ordering::SeqCst)
        || state.ws_in_flight.swap(true, Ordering::SeqCst)
    {
        return (StatusCode::FORBIDDEN, "session already claimed").into_response();
    }
    let in_flight = InFlightGuard {
        state: Arc::clone(&state),
    };
    ws.on_upgrade(move |socket| handle_ws_session(socket, state, in_flight))
}

struct InFlightGuard {
    state: Arc<LoopbackState>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.state.ws_in_flight.store(false, Ordering::SeqCst);
    }
}

async fn handle_ws_session(
    socket: WebSocket,
    state: Arc<LoopbackState>,
    _in_flight: InFlightGuard,
) {
    let (mut sender, mut receiver) = socket.split();

    // Step 1: Server proves knowledge of K bound to (port, server_nonce) FIRST.
    let server_proof = server_proof_hex(&state.secret_key, state.port, &state.server_nonce);
    let challenge = json!({
        "type": "challenge",
        "serverNonce": state.server_nonce,
        "serverProof": server_proof,
    });
    if sender
        .send(WsMessage::Text(challenge.to_string().into()))
        .await
        .is_err()
    {
        return;
    }

    // Step 2: Require matching client proof within handshake timeout.
    let expected_client = client_proof_hex(&state.secret_key, state.port, &state.server_nonce);
    let proof_ok = match tokio::time::timeout(HANDSHAKE_TIMEOUT, receiver.next()).await {
        Ok(Some(Ok(WsMessage::Text(text)))) => serde_json::from_str::<Value>(&text)
            .ok()
            .filter(|val| val.get("type").and_then(Value::as_str) == Some("clientProof"))
            .and_then(|val| val.get("proof").and_then(Value::as_str).map(str::to_owned))
            .is_some_and(|proof| verify_hex_proof(&expected_client, &proof)),
        _ => false,
    };
    if !proof_ok {
        let _ = sender.send(WsMessage::Close(None)).await;
        return;
    }

    // Permanently claim the generation only after HMAC verification succeeds.
    state.ws_authenticated.store(true, Ordering::SeqCst);

    let Some(mut outbound_rx) = state.outbound_rx.lock().await.take() else {
        let _ = state.inbound_tx.send(json!({ "type": "wsClosed" }));
        return;
    };

    loop {
        tokio::select! {
            outbound = outbound_rx.recv() => {
                let Some(msg) = outbound else {
                    let _ = sender.send(WsMessage::Close(None)).await;
                    break;
                };
                if sender
                    .send(WsMessage::Text(msg.to_string().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            inbound = receiver.next() => {
                match inbound {
                    Some(Ok(WsMessage::Text(text))) => {
                        if let Ok(value) = serde_json::from_str::<Value>(&text) {
                            let _ = state.inbound_tx.send(value);
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
    let _ = state.inbound_tx.send(json!({ "type": "wsClosed" }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple_music_desktop::hmac_auth::hex_decode;
    use tempfile::TempDir;
    use tokio_tungstenite::tungstenite::Message as ClientMsg;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    #[tokio::test]
    async fn loopback_enforces_host_origin_csp_bootstrap_deletion_and_single_ws() {
        let dir = TempDir::new().unwrap();
        let (server, mut inbound_rx) = LoopbackServer::start(dir.path(), 0).await.unwrap();
        let port = server.port();

        // Bootstrap file exists with 0600 mode and redirects to /boot#<K>.
        assert!(server.bootstrap_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&server.bootstrap_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        let boot_file_text = fs::read_to_string(&server.bootstrap_path).unwrap();
        assert!(boot_file_text.contains(&format!("http://127.0.0.1:{port}/boot#")));

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        // Negative: bad Host header rejected with 403.
        let bad_host = client
            .get(format!("http://127.0.0.1:{port}/host"))
            .header("Host", "evil.example:80")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);

        // Positive: /boot returns 200 OK (not 303), strict CSP (no unsafe-inline), deletes file.
        let boot_resp = client
            .get(format!("http://127.0.0.1:{port}/boot"))
            .send()
            .await
            .unwrap();
        assert_eq!(boot_resp.status(), StatusCode::OK);
        let csp = boot_resp
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(!csp.contains("unsafe-inline"));
        assert!(csp.contains("media-src 'self' blob:"));
        assert!(csp.contains("https://js-cdn.music.apple.com"));
        assert_eq!(
            boot_resp.headers().get("cache-control").unwrap(),
            "no-store"
        );
        assert_eq!(
            boot_resp.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        assert!(!server.bootstrap_path.exists());
        assert!(server.state.bootstrap_deleted.load(Ordering::SeqCst));

        // Negative: WS with bad Origin rejected with 403.
        let mut bad_req = format!("ws://127.0.0.1:{port}/ws")
            .into_client_request()
            .unwrap();
        bad_req
            .headers_mut()
            .insert("Origin", "http://evil.example".parse().unwrap());
        let bad_ws = tokio_tungstenite::connect_async(bad_req).await;
        assert!(bad_ws.is_err());

        // Negative: invalid HMAC proof must NOT permanently hijack the session slot.
        let mut rogue_req = format!("ws://127.0.0.1:{port}/ws")
            .into_client_request()
            .unwrap();
        rogue_req.headers_mut().insert(
            "Origin",
            format!("http://127.0.0.1:{port}").parse().unwrap(),
        );
        let (mut rogue_ws, _) = tokio_tungstenite::connect_async(rogue_req).await.unwrap();
        let _ = rogue_ws.next().await.unwrap().unwrap();
        rogue_ws
            .send(ClientMsg::Text(
                json!({ "type": "clientProof", "proof": "00".repeat(32) })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let _ = rogue_ws.next().await;
        // Wait briefly for server-side InFlightGuard drop.
        tokio::time::sleep(Duration::from_millis(50)).await;

        // Positive: legitimate WS with exact Origin completes 2-step mutual HMAC handshake.
        let mut good_req = format!("ws://127.0.0.1:{port}/ws")
            .into_client_request()
            .unwrap();
        good_req.headers_mut().insert(
            "Origin",
            format!("http://127.0.0.1:{port}").parse().unwrap(),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(good_req).await.unwrap();
        let challenge_raw = match ws.next().await.unwrap().unwrap() {
            ClientMsg::Text(t) => t,
            other => panic!("unexpected challenge frame: {other:?}"),
        };
        let challenge: Value = serde_json::from_str(&challenge_raw).unwrap();
        let nonce = challenge["serverNonce"].as_str().unwrap();
        let server_proof = challenge["serverProof"].as_str().unwrap();
        let secret = hex_decode(&server.secret_hex).unwrap();
        assert_eq!(server_proof, server_proof_hex(&secret, port, nonce));

        let client_proof = client_proof_hex(&secret, port, nonce);
        ws.send(ClientMsg::Text(
            json!({ "type": "clientProof", "proof": client_proof })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();

        // Negative: second WS session for the same generation is rejected with 403.
        let mut dup_req = format!("ws://127.0.0.1:{port}/ws")
            .into_client_request()
            .unwrap();
        dup_req.headers_mut().insert(
            "Origin",
            format!("http://127.0.0.1:{port}").parse().unwrap(),
        );
        assert!(tokio_tungstenite::connect_async(dup_req).await.is_err());

        // Bidirectional message flow works after auth.
        ws.send(ClientMsg::Text(
            json!({ "type": "ready", "authorized": true })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let received = inbound_rx.recv().await.unwrap();
        assert_eq!(received["type"], "ready");

        assert!(server.send(json!({ "type": "shutdown" })));
        let _ = ws.close(None).await;
        let closed = inbound_rx.recv().await.unwrap();
        assert_eq!(closed["type"], "wsClosed");
        server.shutdown().await;
    }
}
