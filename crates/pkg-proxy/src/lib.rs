//! Package proxy: the only way a sandbox reaches a package registry.
//!
//! Sandboxes have no internet. This proxy sits on both networks and forwards
//! `GET`/`HEAD` under `/<registry>/...` to that registry, e.g.
//! `/npm/react` → `https://registry.npmjs.org/react`. Nothing else passes:
//! no `PUT` (publish), no `POST` (login, audit), no credentials. A registry
//! can then only hand packages *in*; it can't carry code *out*.

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get},
};

#[derive(Clone)]
pub struct Registry {
    /// First path segment, e.g. `npm`.
    pub name: String,
    /// e.g. `https://registry.npmjs.org`, no trailing slash.
    pub base_url: String,
}

pub struct Config {
    pub registries: Vec<Registry>,
}

struct AppState {
    config: Config,
    client: reqwest::Client,
}

pub fn app(config: Config) -> Router {
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        // A redirect is passed back, never followed: the proxy only ever talks
        // to the registries it was given.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("http client");
    let state = Arc::new(AppState { config, client });
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .fallback(any(forward))
        .with_state(state)
}

/// Splits `/npm/react/-/react-19.0.0.tgz` into the registry and the rest.
pub fn upstream_url(registries: &[Registry], path: &str, query: Option<&str>) -> Option<String> {
    let path = path.strip_prefix('/')?;
    let (name, rest) = path.split_once('/').unwrap_or((path, ""));
    let registry = registries.iter().find(|r| r.name == name)?;
    let mut url = format!("{}/{}", registry.base_url, rest);
    if let Some(q) = query {
        url.push('?');
        url.push_str(q);
    }
    Some(url)
}

/// Request headers never passed on: credentials, cookies, hop-by-hop.
fn drop_request_header(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "host"
            | "authorization"
            | "proxy-authorization"
            | "cookie"
            | "npm-auth-type"
            | "npm-otp"
            | "content-length"
            | "connection"
            | "keep-alive"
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
        "connection" | "keep-alive" | "transfer-encoding" | "trailer" | "upgrade" | "set-cookie"
    )
}

async fn forward(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();

    if method != Method::GET && method != Method::HEAD {
        tracing::warn!(%method, %path, "refused: only downloads are allowed");
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            "only downloads are allowed\n",
        )
            .into_response();
    }
    let Some(url) = upstream_url(&state.config.registries, &path, req.uri().query()) else {
        tracing::warn!(%method, %path, "refused: unknown registry");
        return (StatusCode::NOT_FOUND, "unknown registry\n").into_response();
    };

    let mut headers = HeaderMap::new();
    for (name, value) in req.headers() {
        if !drop_request_header(name) {
            headers.append(name.clone(), value.clone());
        }
    }

    let upstream = match state
        .client
        .request(method.clone(), &url)
        .headers(headers)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(%method, %path, error = %e, "registry unreachable");
            return (StatusCode::BAD_GATEWAY, "registry unreachable\n").into_response();
        }
    };
    let status = upstream.status();
    tracing::debug!(%method, %path, status = status.as_u16(), "forwarded");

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
        .unwrap_or_else(|_| (StatusCode::BAD_GATEWAY, "bad registry response\n").into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_paths_to_registries() {
        let regs = vec![Registry {
            name: "npm".into(),
            base_url: "https://registry.npmjs.org".into(),
        }];
        assert_eq!(
            upstream_url(&regs, "/npm/react/-/react-19.0.0.tgz", None).as_deref(),
            Some("https://registry.npmjs.org/react/-/react-19.0.0.tgz")
        );
        assert_eq!(
            upstream_url(&regs, "/npm/@types%2fnode", None).as_deref(),
            Some("https://registry.npmjs.org/@types%2fnode")
        );
        assert_eq!(
            upstream_url(&regs, "/npm/-/v1/search", Some("text=vite")).as_deref(),
            Some("https://registry.npmjs.org/-/v1/search?text=vite")
        );
        assert_eq!(
            upstream_url(&regs, "/npm", None).as_deref(),
            Some("https://registry.npmjs.org/")
        );
        assert_eq!(upstream_url(&regs, "/pypi/x", None), None);
        assert_eq!(upstream_url(&regs, "/", None), None);
    }

    #[test]
    fn credentials_are_never_forwarded() {
        for name in ["authorization", "cookie", "npm-otp", "host"] {
            assert!(drop_request_header(&HeaderName::from_static(name)));
        }
        for name in ["accept", "accept-encoding", "user-agent", "npm-command"] {
            assert!(!drop_request_header(&HeaderName::from_static(name)));
        }
    }
}
