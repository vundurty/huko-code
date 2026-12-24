use std::{env, net::SocketAddr};

use pkg_proxy::{Config, Registry, app};

/// Settings:
/// - `REGISTRIES`: `name=url,...`, default `npm=https://registry.npmjs.org`
/// - `LISTEN`: default `0.0.0.0:8081`
#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "pkg_proxy=info".into()),
        )
        .init();

    let registries: Vec<Registry> = env::var("REGISTRIES")
        .unwrap_or_else(|_| "npm=https://registry.npmjs.org".into())
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .map(|entry| {
            let (name, url) = entry
                .trim()
                .split_once('=')
                .expect("REGISTRIES entries look like name=url");
            assert!(
                !name.is_empty() && !name.contains('/'),
                "registry name {name} must be one path segment"
            );
            assert!(
                url.starts_with("https://"),
                "registry {name} must use https"
            );
            Registry {
                name: name.into(),
                base_url: url.trim_end_matches('/').into(),
            }
        })
        .collect();
    assert!(!registries.is_empty(), "REGISTRIES is empty");

    let listen: SocketAddr = env::var("LISTEN")
        .unwrap_or_else(|_| "0.0.0.0:8081".into())
        .parse()
        .expect("LISTEN is host:port");
    let names: Vec<&str> = registries.iter().map(|r| r.name.as_str()).collect();
    tracing::info!(%listen, registries = ?names, "package proxy starting");

    let listener = tokio::net::TcpListener::bind(listen).await.expect("bind");
    axum::serve(listener, app(Config { registries }))
        .with_graceful_shutdown(shutdown())
        .await
        .expect("server");
}

async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("signal handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
