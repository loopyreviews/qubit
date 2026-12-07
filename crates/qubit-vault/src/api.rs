//! Thin HTTP client for the `qubit-server` JSON API.

#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use anyhow::Result;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::proto::{API_PREFIX, ErrorBody, codes};

/// An error response from a Qubit server. Surface `message` to the user; branch on `code` (see
/// [`crate::proto::codes`]), e.g. `totp_required` means "ask for the 2FA code and retry".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ServerError {}

impl ServerError {
    pub fn is(&self, code: &str) -> bool {
        self.code == code
    }
}

/// The server error behind `err`, if any.
pub fn server_error(err: &anyhow::Error) -> Option<&ServerError> {
    err.downcast_ref::<ServerError>()
}

/// True when `err` is a network failure (server unreachable, DNS, TLS, timeout), i.e. the app is
/// offline and local data is still fine to use.
pub fn is_offline(err: &anyhow::Error) -> bool {
    err.chain().any(|e| {
        e.downcast_ref::<reqwest::Error>().is_some_and(is_network_error)
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn is_network_error(r: &reqwest::Error) -> bool {
    r.is_connect() || r.is_timeout() || r.is_request()
}

/// In the browser a failed `fetch` (offline, DNS, TLS, CORS) is a request error; reqwest has no
/// separate connect error there.
#[cfg(target_arch = "wasm32")]
fn is_network_error(r: &reqwest::Error) -> bool {
    r.is_timeout() || r.is_request()
}

pub(crate) fn is_unauthorized(err: &anyhow::Error) -> bool {
    server_error(err).is_some_and(|e| e.status == 401 && e.code == codes::UNAUTHORIZED)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("qubit-vault/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .build()
        .expect("HTTP client")
}

/// The browser's fetch: it sends its own User-Agent (setting one would add a CORS preflight
/// header the server must allow) and has no connect or overall timeout knobs.
#[cfg(target_arch = "wasm32")]
pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder().build().expect("HTTP client")
}

/// Normalize a server URL: trims whitespace and trailing slashes; requires http(s).
pub fn normalize_server_url(url: &str) -> Result<String> {
    let u = url.trim().trim_end_matches('/').to_string();
    if !(u.starts_with("https://") || u.starts_with("http://")) {
        anyhow::bail!("server URL must start with https:// (or http:// for local testing)");
    }
    Ok(u)
}

#[derive(Clone)]
pub(crate) struct Client {
    pub http: reqwest::Client,
    pub base: String,
    pub token: Option<String>,
}

impl Client {
    fn url(&self, path: &str) -> String {
        format!("{}{API_PREFIX}{path}", self.base)
    }

    async fn send<T: DeserializeOwned>(&self, req: reqwest::RequestBuilder) -> Result<T> {
        let req = match &self.token {
            Some(t) => req.bearer_auth(t),
            None => req,
        };
        let res = req.send().await?;
        let status = res.status();
        if status.is_success() {
            return Ok(res.json::<T>().await?);
        }
        let text = res.text().await.unwrap_or_default();
        let (code, message) = match serde_json::from_str::<ErrorBody>(&text) {
            Ok(b) => (b.error, b.message),
            Err(_) => (
                codes::INTERNAL.to_string(),
                format!("server returned {status}: {}", text.chars().take(200).collect::<String>()),
            ),
        };
        Err(ServerError {
            status: status.as_u16(),
            code,
            message,
        }
        .into())
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.send(self.http.get(self.url(path))).await
    }

    pub async fn post<B: Serialize + ?Sized, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        self.send(self.http.post(self.url(path)).json(body)).await
    }

    pub async fn put<B: Serialize + ?Sized, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        self.send(self.http.put(self.url(path)).json(body)).await
    }

    pub async fn delete<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.send(self.http.delete(self.url(path))).await
    }
}
