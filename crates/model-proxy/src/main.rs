use std::{env, fs, net::SocketAddr, path::Path};

use model_proxy::{ApiDoor, ApiFormat, Config, Route, Session, Upstream, app};

/// Settings (Phase 0; Phase 1 reads these from the database):
/// - `ANTHROPIC_KEY_FILE`: file holding the owner's Anthropic key (default
///   `/run/secrets/anthropic_key`). Optional: without it, only routed models work.
/// - `OPENAI_KEY_FILE`: the owner's OpenAI key (default `/run/secrets/openai_key`).
///   Optional: OpenAI-format requests for unprefixed models go to OpenAI.
/// - `MODEL_ROUTES`: other servers, `prefix[@format]=url[|keyfile],...`, where
///   format is `anthropic` (default) or `openai`, e.g.
///   `ollama/=http://ollama:11434,deepseek/@openai=https://api.deepseek.com|/run/secrets/deepseek_key`.
///   The request path (`/v1/messages`, `/v1/chat/completions`) is added to url.
/// - `SESSION_TOKENS`: `label:token,label:token`, fixed tokens (the Phase 0
///   sandbox), routed by the settings above
/// - `CODE_API`, `PROXY_TOKEN`: Code's API internal address (e.g.
///   `http://api:8091`) and the token it expects. Any other token (workspaces)
///   is asked about there: which key, which model, budget left.
/// - `UPSTREAM`: Anthropic's address, default `https://api.anthropic.com`
/// - `LISTEN`: default `0.0.0.0:8080`
#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "model_proxy=info".into()),
        )
        .init();

    let key_file =
        env::var("ANTHROPIC_KEY_FILE").unwrap_or_else(|_| "/run/secrets/anthropic_key".into());
    let anthropic = if Path::new(&key_file).exists() {
        let base_url = env::var("UPSTREAM")
            .unwrap_or_else(|_| "https://api.anthropic.com".into())
            .trim_end_matches('/')
            .to_owned();
        Some(Upstream {
            name: "anthropic".into(),
            base_url,
            api_key: Some(read_key(&key_file)),
        })
    } else {
        tracing::warn!(%key_file, "no Anthropic key: only routed models will work");
        None
    };

    let openai_key_file =
        env::var("OPENAI_KEY_FILE").unwrap_or_else(|_| "/run/secrets/openai_key".into());
    let openai = Path::new(&openai_key_file).exists().then(|| Upstream {
        name: "openai".into(),
        base_url: env::var("OPENAI_UPSTREAM")
            .unwrap_or_else(|_| "https://api.openai.com".into())
            .trim_end_matches('/')
            .to_owned(),
        api_key: Some(read_key(&openai_key_file)),
    });

    let routes: Vec<Route> = env::var("MODEL_ROUTES")
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .map(|entry| {
            let (target, rest) = entry
                .trim()
                .split_once('=')
                .expect("MODEL_ROUTES entries look like prefix[@format]=url[|keyfile]");
            let (prefix, format) = match target.split_once('@') {
                None => (target, ApiFormat::Anthropic),
                Some((p, "anthropic")) => (p, ApiFormat::Anthropic),
                Some((p, "openai")) => (p, ApiFormat::OpenAi),
                Some((_, other)) => panic!("unknown API format {other} (anthropic or openai)"),
            };
            assert!(
                prefix.ends_with('/') && prefix.len() > 1,
                "route prefix {prefix} must end with /"
            );
            let (url, key) = match rest.split_once('|') {
                Some((url, file)) => (url, Some(read_key(file))),
                None => (rest, None),
            };
            assert!(
                url.starts_with("http://") || url.starts_with("https://"),
                "route url {url}"
            );
            let name = match format {
                ApiFormat::Anthropic => prefix.trim_end_matches('/').to_owned(),
                ApiFormat::OpenAi => format!("{}@openai", prefix.trim_end_matches('/')),
            };
            Route {
                prefix: prefix.into(),
                format,
                upstream: Upstream {
                    name,
                    base_url: url.trim_end_matches('/').into(),
                    api_key: key,
                },
            }
        })
        .collect();
    if anthropic.is_none() && openai.is_none() && routes.is_empty() {
        // The owner hasn't set up any AI yet: start anyway and refuse every call.
        tracing::warn!("no keys and no MODEL_ROUTES: every AI call will be refused");
    }

    let sessions: Vec<Session> = env::var("SESSION_TOKENS")
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .map(|pair| {
            let (label, token) = pair
                .trim()
                .split_once(':')
                .expect("SESSION_TOKENS entries look like label:token");
            assert!(token.len() >= 24, "session token for {label} is too short");
            Session {
                label: label.into(),
                token: token.into(),
            }
        })
        .collect();
    let api = match (env::var("CODE_API"), env::var("PROXY_TOKEN")) {
        (Ok(url), Ok(token)) if !url.is_empty() => {
            assert!(token.len() >= 24, "PROXY_TOKEN is too short");
            Some(ApiDoor {
                url: url.trim_end_matches('/').into(),
                token,
            })
        }
        _ => None,
    };
    assert!(
        !sessions.is_empty() || api.is_some(),
        "set SESSION_TOKENS or CODE_API + PROXY_TOKEN"
    );

    let listen: SocketAddr = env::var("LISTEN")
        .unwrap_or_else(|_| "0.0.0.0:8080".into())
        .parse()
        .expect("LISTEN is host:port");

    let route_names: Vec<&str> = routes.iter().map(|r| r.upstream.name.as_str()).collect();
    tracing::info!(
        %listen,
        anthropic = anthropic.is_some(),
        openai = openai.is_some(),
        routes = ?route_names,
        sessions = sessions.len(),
        code_api = api.is_some(),
        "model proxy starting"
    );
    let listener = tokio::net::TcpListener::bind(listen).await.expect("bind");
    axum::serve(
        listener,
        app(Config {
            anthropic,
            openai,
            routes,
            sessions,
            api,
        }),
    )
    .with_graceful_shutdown(shutdown())
    .await
    .expect("server");
}

fn read_key(file: &str) -> String {
    let key = fs::read_to_string(file)
        .unwrap_or_else(|e| panic!("cannot read key file {file}: {e}"))
        .trim()
        .to_owned();
    assert!(!key.is_empty(), "key file {file} is empty");
    key
}

/// Docker stops containers with SIGTERM; Ctrl-C sends SIGINT.
async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("signal handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
