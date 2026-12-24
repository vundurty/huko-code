//! Model proxy: the only way a sandbox reaches the AI API.
//!
//! A sandbox sends requests here with its own session token in place of an API
//! key. The proxy checks the token, allows only the API paths an agent needs,
//! picks where the request goes by model name, adds that server's key and
//! streams the answer back. Keys live only in this process, never in a sandbox.
//!
//! Two API formats pass through unchanged, so any coding agent works:
//! Anthropic Messages (`/v1/messages`) and OpenAI (`/v1/chat/completions`,
//! `/v1/responses`). Models are routed by prefix and format: `deepseek/deepseek-flash`
//! goes to whichever `deepseek/` route speaks the request's format, as
//! `deepseek-flash`. Models no route claims go to Anthropic or OpenAI (by
//! format), if the owner set up that key.

pub mod usage;

use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Instant,
};

use futures_util::Stream;
use serde_json::{Value, json};
use usage::{Scanner, Wire};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get},
};

/// API requests are capped at 32 MB upstream; refuse anything bigger here.
const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone)]
pub struct Session {
    /// Who this token belongs to, for logs (and spend counting later).
    pub label: String,
    pub token: String,
}

/// The API format a request uses, known from its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApiFormat {
    /// `/v1/messages`: Claude Code and other Anthropic-format agents.
    Anthropic,
    /// `/v1/chat/completions`, `/v1/responses`: Codex, opencode, Aider and others.
    OpenAi,
}

impl ApiFormat {
    pub fn of_path(path: &str) -> Option<Self> {
        match path {
            "/v1/messages" | "/v1/messages/count_tokens" => Some(Self::Anthropic),
            "/v1/chat/completions" | "/v1/responses" => Some(Self::OpenAi),
            _ => None,
        }
    }
}

/// A model server, in one API format.
#[derive(Clone)]
pub struct Upstream {
    /// For logs, e.g. `anthropic`, `ollama`.
    pub name: String,
    /// e.g. `https://api.anthropic.com`, no trailing slash.
    pub base_url: String,
    pub api_key: Option<String>,
}

/// Requests in `format` for models whose name starts with `prefix` (e.g.
/// `deepseek/`) go to `upstream`, with the prefix removed. One prefix may have
/// a route per format (DeepSeek and Ollama speak both).
#[derive(Clone)]
pub struct Route {
    pub prefix: String,
    pub format: ApiFormat,
    pub upstream: Upstream,
}

/// Code's API, which decides for workspace tokens: where each call goes, with
/// which key, and whether this person may (models, budget). See crates/api/src/ai.rs.
#[derive(Clone)]
pub struct ApiDoor {
    /// e.g. `http://api:8091`, the API's internal listener.
    pub url: String,
    /// What the API expects from the proxy.
    pub token: String,
}

pub struct Config {
    /// Anthropic-format requests for models no route claims. `None`: no key.
    pub anthropic: Option<Upstream>,
    /// OpenAI-format requests for models no route claims. `None`: no key.
    pub openai: Option<Upstream>,
    pub routes: Vec<Route>,
    /// Fixed tokens (the Phase 0 sandbox): routed by the settings above.
    pub sessions: Vec<Session>,
    /// Any other token is asked about here.
    pub api: Option<ApiDoor>,
}

impl Config {
    fn default_for(&self, format: ApiFormat) -> Option<&Upstream> {
        match format {
            ApiFormat::Anthropic => self.anthropic.as_ref(),
            ApiFormat::OpenAi => self.openai.as_ref(),
        }
    }
}

/// Where a request goes, and the model name to send there.
#[derive(Debug, PartialEq)]
pub enum Target<'a> {
    /// The format's own provider (Anthropic or OpenAI), model name unchanged.
    Default,
    Route {
        index: usize,
        model: &'a str,
    },
}

/// Picks the server for `model` in `format`, or says why there's none.
pub fn pick<'a>(
    config: &Config,
    format: ApiFormat,
    model: &'a str,
) -> Result<Target<'a>, &'static str> {
    let mut prefix_known = false;
    for (index, route) in config.routes.iter().enumerate() {
        if let Some(rest) = model.strip_prefix(route.prefix.as_str()) {
            prefix_known = true;
            if route.format == format {
                return if rest.is_empty() {
                    Err("a prefix alone names no model")
                } else {
                    Ok(Target::Route { index, model: rest })
                };
            }
        }
    }
    if prefix_known {
        return Err("this model's server doesn't take this API format");
    }
    match config.default_for(format) {
        Some(_) => Ok(Target::Default),
        None => Err("no server is set up for this model"),
    }
}

struct AppState {
    config: Config,
    client: reqwest::Client,
}

pub fn app(config: Config) -> Router {
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        // No overall timeout: agent replies stream for minutes.
        .build()
        .expect("http client");
    let state = Arc::new(AppState { config, client });
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .fallback(any(forward))
        .with_state(state)
}

/// The only upstream calls a sandbox may make. Everything else (files, batches,
/// admin, ...) would let a sandbox spend or read through the owner's key.
pub fn allowed(method: &Method, path: &str) -> bool {
    match (method, path) {
        (&Method::POST, p) => ApiFormat::of_path(p).is_some(),
        (&Method::GET, "/v1/models") => true,
        (&Method::GET, p) => p
            .strip_prefix("/v1/models/")
            .is_some_and(|id| !id.is_empty() && !id.contains('/')),
        _ => false,
    }
}

/// The token a client sent, from `x-api-key` or `Authorization: Bearer`.
pub fn presented_token(headers: &HeaderMap) -> Option<&str> {
    if let Some(v) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        return Some(v.trim());
    }
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn find_session<'a>(sessions: &'a [Session], token: &str) -> Option<&'a Session> {
    sessions
        .iter()
        .find(|s| constant_time_eq(s.token.as_bytes(), token.as_bytes()))
}

/// Request headers never passed upstream: credentials (we set our own),
/// hop-by-hop headers, and encodings (we want plain bytes so usage can be read).
fn drop_request_header(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "host"
            | "authorization"
            | "x-api-key"
            | "content-length"
            | "accept-encoding"
            | "connection"
            | "keep-alive"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "forwarded"
            | "x-forwarded-for"
            | "x-forwarded-host"
            | "x-forwarded-proto"
            | "x-real-ip"
    )
}

fn drop_response_header(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "content-length"
            | "connection"
            | "keep-alive"
            | "transfer-encoding"
            | "trailer"
            | "upgrade"
            | "set-cookie"
    )
}

fn error(status: StatusCode, kind: &str, message: &str) -> Response {
    // Same shape as API errors, so the agent reports them sensibly.
    let body =
        json!({ "type": "error", "error": { "type": kind, "message": message } }).to_string();
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// The error type agents expect for a status.
fn kind_of(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 => "invalid_request_error",
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        _ => "api_error",
    }
}

enum Dest {
    Default(ApiFormat),
    Route(usize),
}

type Refusal = (StatusCode, &'static str, &'static str);

/// Decides where a request goes. Messages calls name their model in the body;
/// for a routed model the body is rewritten with the server's own model name.
/// Calls without a body (the models list) go to Anthropic.
fn choose(
    config: &Config,
    method: &Method,
    path: &str,
    body: axum::body::Bytes,
) -> Result<(Dest, axum::body::Bytes, Option<String>), Refusal> {
    let Some(format) = ApiFormat::of_path(path).filter(|_| method == Method::POST) else {
        return match config.anthropic {
            Some(_) => Ok((Dest::Default(ApiFormat::Anthropic), body, None)),
            None => Err((
                StatusCode::NOT_FOUND,
                "not_found_error",
                "no Anthropic key is set up",
            )),
        };
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_slice(&body) else {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "body is not a JSON object",
        ));
    };
    let Some(model) = obj.get("model").and_then(|m| m.as_str()).map(str::to_owned) else {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "model missing",
        ));
    };
    match pick(config, format, &model) {
        Ok(Target::Default) => Ok((Dest::Default(format), body, Some(model))),
        Ok(Target::Route {
            index,
            model: renamed,
        }) => {
            obj.insert("model".into(), renamed.into());
            let body = serde_json::to_vec(&obj).map_err(|_| {
                (
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    "body is not a JSON object",
                )
            })?;
            Ok((Dest::Route(index), body.into(), Some(model)))
        }
        Err(why) => Err((StatusCode::BAD_REQUEST, "invalid_request_error", why)),
    }
}

async fn forward(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let started = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);

    let Some(token) = presented_token(req.headers()).map(str::to_owned) else {
        return error(StatusCode::UNAUTHORIZED, "authentication_error", "no token");
    };
    if !allowed(&method, &path) {
        tracing::warn!(%method, %path, "refused: path not allowed");
        return error(
            StatusCode::FORBIDDEN,
            "permission_error",
            "path not allowed",
        );
    }
    let Some(session) = find_session(&state.config.sessions, &token) else {
        return match state.config.api.clone() {
            Some(door) => via_api(&state, &door, token, req).await,
            None => {
                tracing::warn!(%method, %path, "refused: unknown session token");
                error(
                    StatusCode::UNAUTHORIZED,
                    "authentication_error",
                    "unknown session",
                )
            }
        };
    };
    let label = session.label.clone();

    let (parts, body) = req.into_parts();
    let body = match to_bytes(body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request_too_large",
                "body too large",
            );
        }
    };

    let config = &state.config;
    let (dest, body, model) = match choose(config, &method, &path, body) {
        Ok(chosen) => chosen,
        Err((status, kind, reason)) => {
            tracing::warn!(session = %label, %method, %path, reason, "refused");
            return error(status, kind, reason);
        }
    };

    // Anthropic takes `x-api-key`; OpenAI-format servers take `Authorization:
    // Bearer`; Anthropic-format servers other than Anthropic (DeepSeek, vLLM,
    // llama.cpp) differ, so they get both.
    let (upstream_conf, x_api_key, bearer) = match dest {
        Dest::Default(f) => {
            let u = config.default_for(f).expect("chosen only when set");
            (u, f == ApiFormat::Anthropic, f == ApiFormat::OpenAi)
        }
        Dest::Route(index) => {
            let r = &config.routes[index];
            (&r.upstream, r.format == ApiFormat::Anthropic, true)
        }
    };

    let mut url = format!("{}{}", upstream_conf.base_url, path);
    if let Some(q) = query {
        url.push('?');
        url.push_str(&q);
    }

    let mut headers = HeaderMap::new();
    for (name, value) in &parts.headers {
        if !drop_request_header(name) {
            headers.append(name.clone(), value.clone());
        }
    }
    if let Some(key) = &upstream_conf.api_key {
        let (Ok(mut v), Ok(mut b)) = (
            HeaderValue::from_str(key),
            HeaderValue::from_str(&format!("Bearer {key}")),
        ) else {
            return error(StatusCode::INTERNAL_SERVER_ERROR, "api_error", "bad key");
        };
        v.set_sensitive(true);
        b.set_sensitive(true);
        if x_api_key {
            headers.insert("x-api-key", v);
        }
        if bearer {
            headers.insert(header::AUTHORIZATION, b);
        }
    }
    let upstream_name = upstream_conf.name.as_str();

    let upstream = state
        .client
        .request(method.clone(), &url)
        .headers(headers)
        .body(body)
        .send()
        .await;

    let upstream = match upstream {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(session = %label, upstream = upstream_name, %method, %path, error = %e, "upstream unreachable");
            return error(StatusCode::BAD_GATEWAY, "api_error", "upstream unreachable");
        }
    };

    let status = upstream.status();
    tracing::info!(
        session = %label,
        upstream = upstream_name,
        model = model.as_deref().unwrap_or("-"),
        %method,
        %path,
        status = status.as_u16(),
        first_byte_ms = started.elapsed().as_millis() as u64,
        "forwarded"
    );

    let mut response = Response::builder().status(status);
    if let Some(h) = response.headers_mut() {
        for (name, value) in upstream.headers() {
            if !drop_response_header(name) {
                h.append(name.clone(), value.clone());
            }
        }
    }
    response
        .body(Body::from_stream(upstream.bytes_stream()))
        .unwrap_or_else(|_| {
            error(
                StatusCode::BAD_GATEWAY,
                "api_error",
                "bad upstream response",
            )
        })
}

/// Asks Code's API about a call. `Err` carries the status and the API's
/// reason, in plain words, for the agent to show.
async fn ask_api(
    client: &reqwest::Client,
    door: &ApiDoor,
    token: &str,
    model: Option<&str>,
    wire: Wire,
) -> Result<Value, (StatusCode, String)> {
    let res = client
        .post(format!("{}/resolve", door.url))
        .bearer_auth(&door.token)
        .json(&json!({ "token": token, "model": model, "format": wire }))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|_| {
            (
                StatusCode::BAD_GATEWAY,
                "Code's console isn't answering.".to_string(),
            )
        })?;
    let status = StatusCode::from_u16(res.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        Ok(v)
    } else {
        Err((status, v["error"].as_str().unwrap_or("refused").to_string()))
    }
}

/// A workspace's call: the API says where it goes; usage is reported after.
async fn via_api(state: &Arc<AppState>, door: &ApiDoor, token: String, req: Request) -> Response {
    let started = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    let client = &state.client;

    // The models list, in the asker's format.
    if method == Method::GET {
        let anthropic = req.headers().contains_key("anthropic-version");
        let wire = if anthropic {
            Wire::Anthropic
        } else {
            Wire::Chat
        };
        let v = match ask_api(client, door, &token, None, wire).await {
            Ok(v) => v,
            Err((s, m)) => return error(s, kind_of(s), &m),
        };
        let item = |m: &Value| {
            let id = m["name"].as_str().unwrap_or_default();
            if anthropic {
                json!({ "type": "model", "id": id, "display_name": id, "created_at": "2026-01-01T00:00:00Z" })
            } else {
                json!({ "id": id, "object": "model", "created": 0, "owned_by": "code" })
            }
        };
        let list: Vec<Value> = v["models"]
            .as_array()
            .map(|a| a.iter().map(item).collect())
            .unwrap_or_default();
        let body = match path.strip_prefix("/v1/models/") {
            Some(id) => match list.into_iter().find(|m| m["id"] == id) {
                Some(m) => m,
                None => return error(StatusCode::NOT_FOUND, "not_found_error", "no such model"),
            },
            None if anthropic => {
                json!({ "data": list, "has_more": false, "first_id": null, "last_id": null })
            }
            None => json!({ "object": "list", "data": list }),
        };
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            body.to_string(),
        )
            .into_response();
    }

    let wire = Wire::of_path(&path).expect("allowed() only lets agent paths through");
    let (parts, body) = req.into_parts();
    let Ok(body) = to_bytes(body, MAX_BODY_BYTES).await else {
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_too_large",
            "body too large",
        );
    };
    let Ok(Value::Object(mut obj)) = serde_json::from_slice(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "body is not a JSON object",
        );
    };
    let Some(model) = obj.get("model").and_then(Value::as_str).map(str::to_owned) else {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "model missing",
        );
    };
    let v = match ask_api(client, door, &token, Some(&model), wire).await {
        Ok(v) => v,
        Err((s, m)) => {
            tracing::warn!(%path, %model, status = s.as_u16(), reason = %m, "refused by the console");
            return error(s, kind_of(s), &m);
        }
    };
    let (Some(base), Some(upstream)) = (v["base"].as_str(), v["upstream"].as_str()) else {
        return error(
            StatusCode::BAD_GATEWAY,
            "api_error",
            "the console gave no route",
        );
    };
    obj.insert("model".into(), upstream.into());
    // Streaming chat answers only say what they used when asked to.
    if wire == Wire::Chat && obj.get("stream") == Some(&Value::Bool(true)) {
        let so = obj.entry("stream_options").or_insert_with(|| json!({}));
        if let Some(o) = so.as_object_mut() {
            o.insert("include_usage".into(), Value::Bool(true));
        }
    }
    let Ok(body) = serde_json::to_vec(&obj) else {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "body is not a JSON object",
        );
    };

    // Anthropic bases end before /v1; OpenAI bases include their version.
    let tail = match wire {
        Wire::Anthropic => path.as_str(),
        Wire::Chat | Wire::Responses => path.strip_prefix("/v1").unwrap_or(&path),
    };
    let mut url = format!("{base}{tail}");
    if let Some(q) = query {
        url.push('?');
        url.push_str(&q);
    }
    let mut headers = HeaderMap::new();
    for (name, value) in &parts.headers {
        if !drop_request_header(name) {
            headers.append(name.clone(), value.clone());
        }
    }
    if let Some(key) = v["key"].as_str() {
        let (Ok(mut x), Ok(mut b)) = (
            HeaderValue::from_str(key),
            HeaderValue::from_str(&format!("Bearer {key}")),
        ) else {
            return error(StatusCode::INTERNAL_SERVER_ERROR, "api_error", "bad key");
        };
        x.set_sensitive(true);
        b.set_sensitive(true);
        let auth = v["auth"].as_str().unwrap_or("bearer");
        if auth == "x-api-key" || auth == "both" {
            headers.insert("x-api-key", x);
        }
        if auth == "bearer" || auth == "both" {
            headers.insert(header::AUTHORIZATION, b);
        }
    }

    let who = v["charge"]["user_name"].as_str().unwrap_or("?").to_owned();
    let upstream_res = match client.post(&url).headers(headers).body(body).send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(user = %who, %model, %url, error = %e, "upstream unreachable");
            return error(
                StatusCode::BAD_GATEWAY,
                "api_error",
                "the AI provider is unreachable",
            );
        }
    };
    let status = upstream_res.status();
    tracing::info!(user = %who, %model, %path, status = status.as_u16(), first_byte_ms = started.elapsed().as_millis() as u64, "forwarded");

    let sse = upstream_res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"));
    let mut response = Response::builder().status(status);
    if let Some(h) = response.headers_mut() {
        for (name, value) in upstream_res.headers() {
            if !drop_response_header(name) {
                h.append(name.clone(), value.clone());
            }
        }
    }
    let report = (status.is_success() && path != "/v1/messages/count_tokens").then(|| Report {
        client: client.clone(),
        url: format!("{}/usage", door.url),
        token: door.token.clone(),
        charge: v["charge"].clone(),
    });
    let tap = Tap {
        inner: Box::pin(upstream_res.bytes_stream()),
        scanner: Scanner::new(wire, sse),
        report,
    };
    response.body(Body::from_stream(tap)).unwrap_or_else(|_| {
        error(
            StatusCode::BAD_GATEWAY,
            "api_error",
            "bad upstream response",
        )
    })
}

struct Report {
    client: reqwest::Client,
    url: String,
    token: String,
    charge: Value,
}

type ByteStream = Pin<Box<dyn Stream<Item = Result<axum::body::Bytes, reqwest::Error>> + Send>>;

/// Passes the answer through unchanged while reading its usage; when the
/// answer ends (or the agent hangs up), reports what was used.
struct Tap {
    inner: ByteStream,
    scanner: Scanner,
    report: Option<Report>,
}

impl Stream for Tap {
    type Item = Result<axum::body::Bytes, reqwest::Error>;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let next = this.inner.as_mut().poll_next(cx);
        if let Poll::Ready(Some(Ok(bytes))) = &next {
            this.scanner.feed(bytes);
        }
        next
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        let Some(r) = self.report.take() else { return };
        self.scanner.finish();
        let tokens = std::mem::take(&mut self.scanner.tokens);
        if !tokens.any() {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        rt.spawn(async move {
            let sent = r
                .client
                .post(&r.url)
                .bearer_auth(&r.token)
                .json(&json!({ "charge": r.charge, "tokens": tokens }))
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await;
            if !sent.is_ok_and(|s| s.status().is_success()) {
                tracing::error!(charge = %r.charge, "couldn't report usage to the console");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_agent_paths_are_allowed() {
        assert!(allowed(&Method::POST, "/v1/messages"));
        assert!(allowed(&Method::POST, "/v1/messages/count_tokens"));
        assert!(allowed(&Method::POST, "/v1/chat/completions"));
        assert!(allowed(&Method::POST, "/v1/responses"));
        assert!(!allowed(&Method::GET, "/v1/chat/completions"));
        assert!(!allowed(&Method::POST, "/v1/embeddings"));
        assert!(!allowed(&Method::POST, "/v1/fine_tuning/jobs"));
        assert!(allowed(&Method::GET, "/v1/models"));
        assert!(allowed(&Method::GET, "/v1/models/claude-opus-5-5"));

        assert!(!allowed(&Method::GET, "/v1/messages"));
        assert!(!allowed(&Method::POST, "/v1/messages/batches"));
        assert!(!allowed(&Method::POST, "/v1/files"));
        assert!(!allowed(&Method::GET, "/v1/files"));
        assert!(!allowed(&Method::GET, "/v1/models/"));
        assert!(!allowed(&Method::GET, "/v1/models/a/b"));
        assert!(!allowed(&Method::GET, "/v1/organizations/me"));
        assert!(!allowed(&Method::DELETE, "/v1/models/x"));
    }

    fn upstream(name: &str) -> Upstream {
        Upstream {
            name: name.into(),
            base_url: format!("http://{name}"),
            api_key: None,
        }
    }

    fn route(prefix: &str, format: ApiFormat, name: &str) -> Route {
        Route {
            prefix: prefix.into(),
            format,
            upstream: upstream(name),
        }
    }

    #[test]
    fn models_route_by_prefix_and_format() {
        use ApiFormat::{Anthropic, OpenAi};
        let mut config = Config {
            anthropic: Some(upstream("anthropic")),
            openai: None,
            routes: vec![
                route("ollama/", Anthropic, "ollama"),
                route("deepseek/", Anthropic, "deepseek-a"),
                route("deepseek/", OpenAi, "deepseek-o"),
            ],
            sessions: vec![],
            api: None,
        };
        assert_eq!(
            pick(&config, Anthropic, "ollama/qwen3:14b"),
            Ok(Target::Route {
                index: 0,
                model: "qwen3:14b"
            })
        );
        assert_eq!(
            pick(&config, Anthropic, "deepseek/deepseek-flash"),
            Ok(Target::Route {
                index: 1,
                model: "deepseek-flash"
            })
        );
        assert_eq!(
            pick(&config, OpenAi, "deepseek/deepseek-flash"),
            Ok(Target::Route {
                index: 2,
                model: "deepseek-flash"
            })
        );
        assert_eq!(
            pick(&config, Anthropic, "claude-haiku-5-5"),
            Ok(Target::Default)
        );
        assert!(
            pick(&config, Anthropic, "ollama/").is_err(),
            "a prefix alone names no model"
        );
        assert!(
            pick(&config, OpenAi, "ollama/qwen3:14b").is_err(),
            "no OpenAI-format route for ollama/"
        );
        assert!(pick(&config, OpenAi, "gpt-5").is_err(), "no OpenAI key");

        config.openai = Some(upstream("openai"));
        assert_eq!(pick(&config, OpenAi, "gpt-5"), Ok(Target::Default));

        config.anthropic = None;
        assert!(
            pick(&config, Anthropic, "claude-haiku-5-5").is_err(),
            "no key, no Anthropic models"
        );
        assert!(pick(&config, Anthropic, "ollama/qwen3:14b").is_ok());
    }

    #[test]
    fn format_comes_from_the_path() {
        assert_eq!(
            ApiFormat::of_path("/v1/messages"),
            Some(ApiFormat::Anthropic)
        );
        assert_eq!(ApiFormat::of_path("/v1/responses"), Some(ApiFormat::OpenAi));
        assert_eq!(ApiFormat::of_path("/v1/models"), None);
    }

    #[test]
    fn token_from_either_header() {
        let mut h = HeaderMap::new();
        assert_eq!(presented_token(&h), None);
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer abc"),
        );
        assert_eq!(presented_token(&h), Some("abc"));
        h.insert("x-api-key", HeaderValue::from_static("xyz"));
        assert_eq!(presented_token(&h), Some("xyz"));
    }

    #[test]
    fn credentials_are_never_forwarded() {
        for name in ["authorization", "x-api-key", "host", "accept-encoding"] {
            assert!(drop_request_header(&HeaderName::from_static(name)));
        }
        for name in [
            "anthropic-version",
            "anthropic-beta",
            "content-type",
            "accept",
        ] {
            assert!(!drop_request_header(&HeaderName::from_static(name)));
        }
    }
}
