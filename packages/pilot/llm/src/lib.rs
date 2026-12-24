// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! sx-llm. See README.md for the public API.
//!
//! Streaming HTTP transport for Pilot's provider adapters. An adapter builds an
//! [`LlmHttpRequest`] without a key; this crate checks the URL against the provider's
//! allowlist, refuses requests that carry their own `authorization` header, reads the key
//! at request time, adds `Authorization: Bearer`, and streams the raw response body back.
//! Keys never reach logs, errors, disk or the webview.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod chatgpt;
pub mod cloud;
mod error;
mod guard;
mod keys;
mod redact;

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use futures::{Stream, StreamExt};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};

pub use cloud::{
    MIMIR_CLOUD_KEYCHAIN_ACCOUNT, MIMIR_CLOUD_KEYCHAIN_SERVICE, MimirCloud, mimir_cloud, set_mimir_cloud,
};
pub use error::{Error, Result};
pub use keys::{
    ANTHROPIC_KEY_ENV, ANTHROPIC_KEYCHAIN_ACCOUNT, ANTHROPIC_KEYCHAIN_SERVICE, KeySource,
    LOCAL_KEYCHAIN_ACCOUNT, LOCAL_KEYCHAIN_SERVICE, OPENAI_KEY_ENV, OPENAI_KEYCHAIN_ACCOUNT,
    OPENAI_KEYCHAIN_SERVICE, SystemKeySource, keychain_service, set_keychain_service,
};

use keys::{ApiKey, Provider};

static APP_NAME: OnceLock<String> = OnceLock::new();

/// Sets the app's name in the pages and messages people read (the ChatGPT sign-in pages and errors): `SlicerX`, or a
/// white-label edition's own. Once, at start.
pub fn set_app_name(name: &str) {
    let _ = APP_NAME.set(name.to_owned());
}

/// The app's name in pages and messages: `SlicerX` unless the app set its own.
pub fn app_name() -> &'static str {
    APP_NAME.get().map_or("SlicerX", String::as_str)
}

/// Largest provider error body read to build [`Error::Http`].
const MAX_ERROR_BODY: usize = 64 * 1024;

/// HTTP method of an [`LlmHttpRequest`]. Provider APIs only take `POST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HttpMethod {
    /// `POST`.
    #[default]
    #[serde(rename = "POST")]
    Post,
}

/// HTTP request built by a provider adapter. It never carries the key; the transport adds
/// it. Mirrors `LlmHttpRequest` in `packages/contracts/src/pilot.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmHttpRequest {
    /// Provider id: `openai` or `openai-compatible`.
    pub provider: String,
    /// Full endpoint URL. Must match the provider's allowlist.
    pub url: String,
    /// Always `POST`.
    pub method: HttpMethod,
    /// Extra headers such as `content-type`. Must not include `authorization`.
    pub headers: BTreeMap<String, String>,
    /// Request body, usually JSON.
    pub body: String,
}

/// True when [`stream`] can authenticate for `provider`: for `openai`, a ChatGPT plan
/// connection or a key in the keychain or the environment; `openai-compatible` needs no key
/// and is always available; `mimir-cloud` when its host was set at startup (the install
/// registers on first use).
/// Unknown providers are not available. Reads the keychain, so it can block briefly.
pub fn available(provider: &str) -> bool {
    if provider == "openai" && chatgpt::openai_auth(&SystemKeySource, chatgpt::Needs::default()).is_some() {
        return true;
    }
    available_with(&SystemKeySource, provider)
}

/// [`available`] over an explicit key source.
pub fn available_with(keys: &dyn KeySource, provider: &str) -> bool {
    match Provider::parse(provider) {
        Some(Provider::OpenAi) => keys::openai_key(keys).is_some(),
        Some(Provider::Anthropic) => keys::anthropic_key(keys).is_some(),
        Some(Provider::OpenAiCompatible) => true,
        Some(Provider::MimirCloud) => cloud::mimir_cloud().is_some(),
        None => false,
    }
}

/// Sends `req` and streams the raw response body (SSE bytes for streaming APIs).
///
/// Checks run before the key is read: the provider must be known, the URL must match its
/// allowlist and no `authorization` header may be present. The key is then read from the
/// keychain on a blocking thread (see [`SystemKeySource`]). A non-2xx reply becomes
/// [`Error::Http`]. Redirects are not followed and no proxy is used. Needs a tokio runtime.
pub async fn stream(req: LlmHttpRequest) -> Result<impl Stream<Item = Result<Bytes>> + Send + 'static> {
    Ok(body_stream(send_any(req).await?.1))
}

/// A model reply from [`stream_reply`]: the model mimir cloud says answered, and the body.
pub struct Reply {
    /// The model named in mimir cloud's `x-sx-model`, when it is a plain model id. Always
    /// `None` for other providers; no other response header is kept.
    pub model: Option<String>,
    /// The response body, as [`stream`] returns it.
    pub body: futures::stream::BoxStream<'static, Result<Bytes>>,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

/// [`stream`], also keeping the model mimir cloud names in its reply (see [`Reply`]).
pub async fn stream_reply(req: LlmHttpRequest) -> Result<Reply> {
    let (provider, response) = send_any(req).await?;
    Ok(reply(provider == Provider::MimirCloud, response))
}

fn reply(cloud: bool, response: reqwest::Response) -> Reply {
    Reply {
        model: if cloud {
            cloud::reply_model(response.headers())
        } else {
            None
        },
        body: body_stream(response).boxed(),
    }
}

/// The checks, the key and the send behind [`stream`], with the provider the request took.
async fn send_any(req: LlmHttpRequest) -> Result<(Provider, reqwest::Response)> {
    let checked = Checked::new(&req)?;
    let provider = checked.provider;
    let key = match checked.provider {
        Provider::OpenAi => {
            let rt = tokio::runtime::Handle::try_current()
                .map_err(|_| Error::Transport("no tokio runtime".to_owned()))?;
            let needs = chatgpt::Needs::of_body(&req.body);
            let auth = rt
                .spawn_blocking(move || chatgpt::openai_auth(&SystemKeySource, needs))
                .await
                .map_err(|_| Error::Transport("key lookup failed".to_owned()))?;
            match auth {
                Some(chatgpt::OpenAiAuth::ChatGptPlan) => {
                    return Ok((
                        provider,
                        send_on_plan(&SystemKeySource, &chatgpt::Endpoints::openai()?, req, needs).await?,
                    ));
                }
                Some(chatgpt::OpenAiAuth::ApiKey) => {
                    let key = rt
                        .spawn_blocking(|| keys::openai_key(&SystemKeySource))
                        .await
                        .map_err(|_| Error::Transport("key lookup failed".to_owned()))?;
                    Some(key.ok_or_else(|| missing_key(&req))?)
                }
                None => return Err(missing_key(&req)),
            }
        }
        Provider::Anthropic => {
            let rt = tokio::runtime::Handle::try_current()
                .map_err(|_| Error::Transport("no tokio runtime".to_owned()))?;
            let key = rt
                .spawn_blocking(|| keys::anthropic_key(&SystemKeySource))
                .await
                .map_err(|_| Error::Transport("key lookup failed".to_owned()))?;
            Some(key.ok_or_else(|| missing_key(&req))?)
        }
        Provider::OpenAiCompatible => {
            let rt = tokio::runtime::Handle::try_current()
                .map_err(|_| Error::Transport("no tokio runtime".to_owned()))?;
            rt.spawn_blocking(|| keys::local_key(&SystemKeySource))
                .await
                .map_err(|_| Error::Transport("key lookup failed".to_owned()))?
        }
        Provider::MimirCloud => return Ok((provider, cloud_send(&SystemKeySource, checked, req).await?)),
    };
    Ok((provider, send_response(checked, req, key).await?))
}

/// [`stream`] over an explicit key source, read on the calling task.
pub async fn stream_with(
    keys: &dyn KeySource,
    req: LlmHttpRequest,
) -> Result<impl Stream<Item = Result<Bytes>> + Send + 'static> {
    let checked = Checked::new(&req)?;
    let key = match checked.provider {
        Provider::OpenAi => Some(keys::openai_key(keys).ok_or_else(|| missing_key(&req))?),
        Provider::Anthropic => Some(keys::anthropic_key(keys).ok_or_else(|| missing_key(&req))?),
        Provider::OpenAiCompatible => keys::local_key(keys),
        // registering writes the keychain, which a plain key source cannot
        Provider::MimirCloud => return Err(missing_key(&req)),
    };
    Ok(body_stream(send_response(checked, req, key).await?))
}

/// [`stream`] over an explicit store that may hold a ChatGPT connection, with explicit
/// endpoints for the token refresh. The request itself still goes to the provider's
/// allowlisted URL.
pub async fn stream_with_store(
    store: &dyn chatgpt::SecretStore,
    endpoints: &chatgpt::Endpoints,
    req: LlmHttpRequest,
) -> Result<impl Stream<Item = Result<Bytes>> + Send + 'static> {
    let checked = Checked::new(&req)?;
    let key = match checked.provider {
        Provider::OpenAi => match chatgpt::openai_auth(store, chatgpt::Needs::of_body(&req.body)) {
            Some(chatgpt::OpenAiAuth::ChatGptPlan) => {
                let needs = chatgpt::Needs::of_body(&req.body);
                return Ok(body_stream(send_on_plan(store, endpoints, req, needs).await?));
            }
            Some(chatgpt::OpenAiAuth::ApiKey) => {
                Some(keys::openai_key(store).ok_or_else(|| missing_key(&req))?)
            }
            None => return Err(missing_key(&req)),
        },
        Provider::Anthropic => Some(keys::anthropic_key(store).ok_or_else(|| missing_key(&req))?),
        Provider::OpenAiCompatible => keys::local_key(store),
        Provider::MimirCloud => return Ok(body_stream(cloud_send(store, checked, req).await?)),
    };
    Ok(body_stream(send_response(checked, req, key).await?))
}

/// Sends a `mimir-cloud` request to an explicit proxy over an explicit store: the install
/// token (registering first when there is none) goes as `x-sx-install`, and a forgotten
/// install registers again and retries once. The URL must be the proxy's model endpoint.
pub async fn stream_mimir_cloud(
    store: &dyn chatgpt::SecretStore,
    cloud: &MimirCloud,
    req: LlmHttpRequest,
) -> Result<impl Stream<Item = Result<Bytes>> + Send + 'static> {
    Ok(body_stream(send_mimir_cloud(store, cloud, req).await?))
}

/// [`stream_mimir_cloud`], also keeping the model the proxy names in its reply (see [`Reply`]).
pub async fn stream_mimir_cloud_reply(
    store: &dyn chatgpt::SecretStore,
    cloud: &MimirCloud,
    req: LlmHttpRequest,
) -> Result<Reply> {
    Ok(reply(true, send_mimir_cloud(store, cloud, req).await?))
}

async fn send_mimir_cloud(
    store: &dyn chatgpt::SecretStore,
    cloud: &MimirCloud,
    req: LlmHttpRequest,
) -> Result<reqwest::Response> {
    let checked = Checked::new_in(&req, Some(cloud))?;
    if checked.provider != Provider::MimirCloud {
        return Err(Error::UnknownProvider {
            provider: req.provider,
        });
    }
    cloud::send_messages(store, cloud, checked.url, checked.headers, req.body).await
}

async fn cloud_send(
    store: &dyn chatgpt::SecretStore,
    checked: Checked,
    req: LlmHttpRequest,
) -> Result<reqwest::Response> {
    // the URL check already needed the host, so it is set
    let cloud = cloud::mimir_cloud().ok_or_else(|| missing_key(&req))?;
    cloud::send_messages(store, cloud, checked.url, checked.headers, req.body).await
}

/// Largest listing [`local_get`] reads.
const MAX_LOCAL_BODY: usize = 1024 * 1024;

/// How long [`local_get`] waits, so a probe for a server that is not running returns at once.
const LOCAL_GET_TIMEOUT: Duration = Duration::from_secs(3);

/// GETs a local model server's listing (Ollama's `/api/tags`, LM Studio's `/v1/models`) as
/// text. Only loopback `http://127.0.0.1` or `http://localhost` URLs pass, even though
/// `openai-compatible` requests may also go to the home network: auto-detect never reaches
/// out. No key is ever read, and the body is capped at 1 MiB. Needs a tokio runtime.
pub async fn local_get(url: &str) -> Result<String> {
    get_text(guard::check_loopback_url(url)?, None).await
}

/// GETs `<base>/models` from an `openai-compatible` server, on this computer or the home
/// network, with the optional local key as a Bearer header. Used by the connect test. The
/// body is capped at 1 MiB. Needs a tokio runtime.
pub async fn local_models(base: &str) -> Result<String> {
    let raw = format!("{}/models", base.trim_end_matches('/'));
    let url = guard::check_url(Provider::OpenAiCompatible, "openai-compatible", &raw)?;
    let rt =
        tokio::runtime::Handle::try_current().map_err(|_| Error::Transport("no tokio runtime".to_owned()))?;
    let key = rt
        .spawn_blocking(|| keys::local_key(&SystemKeySource))
        .await
        .map_err(|_| Error::Transport("key lookup failed".to_owned()))?;
    get_text(url, key).await
}

/// [`local_models`] over an explicit key source, read on the calling task.
pub async fn local_models_with(keys: &dyn KeySource, base: &str) -> Result<String> {
    let raw = format!("{}/models", base.trim_end_matches('/'));
    let url = guard::check_url(Provider::OpenAiCompatible, "openai-compatible", &raw)?;
    get_text(url, keys::local_key(keys)).await
}

/// How long [`provider_models`] waits for the provider's answer.
const PROVIDER_GET_TIMEOUT: Duration = Duration::from_secs(20);

/// GETs `<base>/models` from `openai` or `anthropic` for the connect test: the provider's
/// model list proves the key works and the provider can be reached. `key` is a key typed in
/// and not saved yet; without one the saved key is read (keychain, then the environment).
/// The URL must pass the provider's allowlist before any key is read, the key is sent the
/// way [`stream`] sends it, and the ChatGPT plan is never used here. Other providers are
/// refused (`openai-compatible` has [`local_models`]). A non-2xx reply becomes
/// [`Error::Http`] with the provider's redacted message. The body is capped at 1 MiB.
/// Needs a tokio runtime.
pub async fn provider_models(provider: &str, base: &str, key: Option<String>) -> Result<String> {
    let (p, url) = provider_models_url(provider, base)?;
    let key = if let Some(k) = typed_key(key) {
        k
    } else {
        let rt = tokio::runtime::Handle::try_current()
            .map_err(|_| Error::Transport("no tokio runtime".to_owned()))?;
        rt.spawn_blocking(move || saved_key(&SystemKeySource, p))
            .await
            .map_err(|_| Error::Transport("key lookup failed".to_owned()))?
            .ok_or_else(|| Error::MissingKey {
                provider: provider.to_owned(),
            })?
    };
    provider_get(p, provider, url, &key).await
}

/// [`provider_models`] over an explicit key source, read on the calling task.
pub async fn provider_models_with(
    keys: &dyn KeySource,
    provider: &str,
    base: &str,
    key: Option<String>,
) -> Result<String> {
    let (p, url) = provider_models_url(provider, base)?;
    let key = match typed_key(key) {
        Some(k) => k,
        None => saved_key(keys, p).ok_or_else(|| Error::MissingKey {
            provider: provider.to_owned(),
        })?,
    };
    provider_get(p, provider, url, &key).await
}

/// The checked `<base>/models` URL of a keyed provider.
fn provider_models_url(provider: &str, base: &str) -> Result<(Provider, Url)> {
    let Some(p @ (Provider::OpenAi | Provider::Anthropic)) = Provider::parse(provider) else {
        return Err(Error::UnknownProvider {
            provider: provider.to_owned(),
        });
    };
    let raw = format!("{}/models", base.trim_end_matches('/'));
    Ok((p, guard::check_url(p, provider, &raw)?))
}

/// A typed key, trimmed; blank counts as none.
fn typed_key(key: Option<String>) -> Option<ApiKey> {
    key.map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
        .map(ApiKey::new)
}

fn saved_key(keys: &(impl KeySource + ?Sized), provider: Provider) -> Option<ApiKey> {
    match provider {
        Provider::OpenAi => keys::openai_key(keys),
        Provider::Anthropic => keys::anthropic_key(keys),
        Provider::OpenAiCompatible | Provider::MimirCloud => None,
    }
}

/// GETs `url` with `key` added for `provider`. Takes an already checked URL; tests call it
/// with a loopback one.
async fn provider_get(provider: Provider, provider_id: &str, url: Url, key: &ApiKey) -> Result<String> {
    let send = async {
        let mut headers = HeaderMap::new();
        add_key(&mut headers, provider, key, provider_id)?;
        let mut response = client()?
            .get(url)
            .headers(headers)
            .send()
            .await
            .map_err(Error::transport)?;
        let status = response.status();
        if !status.is_success() {
            let body = read_capped(response).await;
            let mut message = redact::provider_message(&body, Some(key.expose()));
            if message.is_empty() {
                status
                    .canonical_reason()
                    .unwrap_or_default()
                    .clone_into(&mut message);
            }
            return Err(Error::Http {
                status: status.as_u16(),
                message,
                code: None,
            });
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(Error::transport)? {
            if body.len() + chunk.len() > MAX_LOCAL_BODY {
                return Err(Error::Transport("the listing is too large".to_owned()));
            }
            body.extend_from_slice(&chunk);
        }
        String::from_utf8(body).map_err(|_| Error::Transport("the listing is not text".to_owned()))
    };
    tokio::time::timeout(PROVIDER_GET_TIMEOUT, send)
        .await
        .map_err(|_| Error::Transport("timed out".to_owned()))?
}

async fn get_text(url: Url, key: Option<ApiKey>) -> Result<String> {
    let send = async {
        let mut request = client()?.get(url);
        if let Some(key) = &key {
            let mut value = HeaderValue::from_str(&format!("Bearer {}", key.expose())).map_err(|_| {
                Error::InvalidKey {
                    provider: "openai-compatible".to_owned(),
                }
            })?;
            value.set_sensitive(true);
            request = request.header(AUTHORIZATION, value);
        }
        let mut response = request.send().await.map_err(Error::transport)?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Http {
                status: status.as_u16(),
                message: status.canonical_reason().unwrap_or_default().to_owned(),
                code: None,
            });
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(Error::transport)? {
            if body.len() + chunk.len() > MAX_LOCAL_BODY {
                return Err(Error::Transport("the listing is too large".to_owned()));
            }
            body.extend_from_slice(&chunk);
        }
        String::from_utf8(body).map_err(|_| Error::Transport("the listing is not text".to_owned()))
    };
    tokio::time::timeout(LOCAL_GET_TIMEOUT, send)
        .await
        .map_err(|_| Error::Transport("timed out".to_owned()))?
}

/// Sends on the ChatGPT plan. When the plan refuses the request ([`chatgpt::fall_back`]) or
/// the sign-in can no longer be refreshed, and an API key exists, sends it once more with
/// the key, unchanged.
async fn send_on_plan(
    store: &dyn chatgpt::SecretStore,
    endpoints: &chatgpt::Endpoints,
    req: LlmHttpRequest,
    needs: chatgpt::Needs,
) -> Result<reqwest::Response> {
    let token = match chatgpt::plan_token(store, endpoints).await {
        Ok(token) => token,
        // the auth server refused the refresh: the sign-in no longer works
        Err(
            e @ Error::Http {
                status: 400..=499, ..
            },
        ) => {
            return match keys::openai_key(store) {
                Some(key) => send_response(Checked::new(&req)?, req, Some(key)).await,
                None => Err(e),
            };
        }
        Err(e) => return Err(e),
    };
    let first = send_response(Checked::new(&req)?, plan_request(req.clone()), Some(token)).await;
    match first {
        Err(Error::Http {
            status,
            message,
            code,
        }) if chatgpt::fall_back(status, &message) => {
            chatgpt::note_refusal(store, needs, status, &message);
            match keys::openai_key(store) {
                Some(key) => send_response(Checked::new(&req)?, req, Some(key)).await,
                None => Err(Error::Http {
                    status,
                    message,
                    code,
                }),
            }
        }
        other => other,
    }
}

/// The request in the shape the ChatGPT plan route takes ([`chatgpt::plan_body`]).
fn plan_request(req: LlmHttpRequest) -> LlmHttpRequest {
    LlmHttpRequest {
        body: chatgpt::plan_body(&req.body),
        ..req
    }
}

/// A request that passed every check that does not need the key.
struct Checked {
    provider: Provider,
    url: Url,
    headers: HeaderMap,
}

impl Checked {
    fn new(req: &LlmHttpRequest) -> Result<Self> {
        Self::new_in(req, cloud::mimir_cloud())
    }

    fn new_in(req: &LlmHttpRequest, cloud: Option<&MimirCloud>) -> Result<Self> {
        let provider = Provider::parse(&req.provider).ok_or_else(|| Error::UnknownProvider {
            provider: req.provider.clone(),
        })?;
        let url = guard::check_url_in(provider, &req.provider, &req.url, cloud)?;
        let headers = guard::check_headers(&req.headers)?;
        Ok(Self {
            provider,
            url,
            headers,
        })
    }
}

fn missing_key(req: &LlmHttpRequest) -> Error {
    Error::MissingKey {
        provider: req.provider.clone(),
    }
}

/// The response body as a stream of chunks. Every path ends here, so `stream` has one type.
fn body_stream(response: reqwest::Response) -> impl Stream<Item = Result<Bytes>> + Send + 'static {
    response
        .bytes_stream()
        .map(|chunk| chunk.map_err(Error::transport))
}

/// Adds `key` the way `provider` takes it: `x-api-key` with `anthropic-version` for
/// `anthropic`, `Authorization: Bearer` for the others. The value is marked sensitive.
fn add_key(headers: &mut HeaderMap, provider: Provider, key: &ApiKey, provider_id: &str) -> Result<()> {
    let text = if provider == Provider::Anthropic {
        key.expose().to_owned()
    } else {
        format!("Bearer {}", key.expose())
    };
    let mut value = HeaderValue::from_str(&text).map_err(|_| Error::InvalidKey {
        provider: provider_id.to_owned(),
    })?;
    // Keeps the value out of reqwest's and hyper's Debug output.
    value.set_sensitive(true);
    if provider == Provider::Anthropic {
        headers.insert(HeaderName::from_static("x-api-key"), value);
        headers.insert(
            HeaderName::from_static("anthropic-version"),
            HeaderValue::from_static("2023-06-01"),
        );
    } else {
        headers.insert(AUTHORIZATION, value);
    }
    Ok(())
}

async fn send_response(
    checked: Checked,
    req: LlmHttpRequest,
    key: Option<ApiKey>,
) -> Result<reqwest::Response> {
    let Checked {
        provider,
        url,
        mut headers,
    } = checked;
    if let Some(key) = &key {
        add_key(&mut headers, provider, key, &req.provider)?;
    }
    let response = client()?
        .post(url)
        .headers(headers)
        .body(req.body)
        .send()
        .await
        .map_err(Error::transport)?;
    let status = response.status();
    if !status.is_success() {
        let body = read_capped(response).await;
        let mut message = redact::provider_message(&body, key.as_ref().map(ApiKey::expose));
        if message.is_empty() {
            status
                .canonical_reason()
                .unwrap_or_default()
                .clone_into(&mut message);
        }
        return Err(Error::Http {
            status: status.as_u16(),
            message,
            code: None,
        });
    }
    Ok(response)
}

/// Reads at most [`MAX_ERROR_BODY`] bytes; a failed read keeps what arrived.
async fn read_capped(mut response: reqwest::Response) -> Vec<u8> {
    let mut body = Vec::new();
    while body.len() < MAX_ERROR_BODY {
        match response.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Ok(None) | Err(_) => break,
        }
    }
    body.truncate(MAX_ERROR_BODY);
    body
}

/// One client for the process, so connections and the TLS setup are reused. It holds no
/// key; the key is added per request.
fn client() -> Result<Client> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c.clone());
    }
    let built = build_client()?;
    Ok(CLIENT.get_or_init(|| built).clone())
}

fn build_client() -> Result<Client> {
    use rustls_platform_verifier::BuilderVerifierExt as _;
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Transport(format!("TLS setup failed: {e}")))?
        .with_platform_verifier()
        .map_err(|e| Error::Transport(format!("TLS setup failed: {e}")))?
        .with_no_client_auth();
    Client::builder()
        .tls_backend_preconfigured(tls)
        .connect_timeout(Duration::from_secs(15))
        // Reasoning models can pause between events; this bounds a dead connection.
        .read_timeout(Duration::from_secs(300))
        // A redirect could carry the Authorization header to another host.
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(Error::transport)
}

#[cfg(test)]
mod chatgpt_tests;
#[cfg(test)]
mod cloud_tests;
#[cfg(test)]
mod tests;
