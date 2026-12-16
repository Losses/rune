pub mod sync;
pub use reqwest;

use std::{
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

use anyhow::{Context, Result};
pub use http_body_util::{BodyExt, Empty, Full};
pub use hyper::{Method, Request, Response, StatusCode, Uri, body::Bytes};
pub use rustls::ClientConfig;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

type PooledClients = Mutex<Vec<(Weak<ClientConfig>, reqwest::Client)>>;
static CLIENT_POOL: OnceLock<PooledClients> = OnceLock::new();

fn pooled_reqwest_client(config: &Arc<ClientConfig>) -> Result<reqwest::Client> {
    let pool = CLIENT_POOL.get_or_init(|| Mutex::new(Vec::new()));
    {
        let mut guard = pool.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.retain(|(weak, _)| weak.strong_count() > 0);
        if let Some((_, client)) = guard
            .iter()
            .find(|(weak, _)| weak.as_ptr() == Arc::as_ptr(config))
        {
            return Ok(client.clone());
        }
    }

    let client = reqwest::Client::builder()
        .use_preconfigured_tls((**config).clone())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .pool_idle_timeout(POOL_IDLE_TIMEOUT)
        .build()
        .context("Failed to build pooled HTTPS client")?;

    let mut guard = pool.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.retain(|(weak, _)| weak.strong_count() > 0);
    if let Some((_, existing)) = guard
        .iter()
        .find(|(weak, _)| weak.as_ptr() == Arc::as_ptr(config))
    {
        return Ok(existing.clone());
    }
    guard.push((Arc::downgrade(config), client.clone()));
    Ok(client)
}

#[derive(Clone, Debug)]
pub struct HttpsClient {
    client: reqwest::Client,
}

pub async fn create_https_client(
    _host: String,
    _port: u16,
    config: Arc<ClientConfig>,
) -> Result<HttpsClient> {
    let client = pooled_reqwest_client(&config)?;
    Ok(HttpsClient { client })
}

pub async fn send_http_request<B>(
    sender: &mut HttpsClient,
    req: Request<B>,
) -> Result<Response<Full<Bytes>>>
where
    B: http_body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<anyhow::Error>,
{
    let (parts, body) = req.into_parts();
    let url = parts.uri.to_string();
    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())
        .context("Invalid HTTP method")?;
    let body_bytes = body
        .collect()
        .await
        .map_err(|e| e.into())
        .context("Failed to collect request body")?
        .to_bytes();

    let res = sender
        .client
        .request(method, &url)
        .headers(parts.headers)
        .body(body_bytes)
        .send()
        .await
        .context("Failed to send request")?;

    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.bytes().await.context("Failed to read response body")?;

    let mut response = Response::new(Full::new(bytes));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}
