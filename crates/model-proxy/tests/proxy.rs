//! End to end against fake upstreams: each server gets its own key, the
//! sandbox's token never goes up, routed models are renamed, and replies stream
//! back unchanged.

use axum::{Router, body::Bytes, extract::Request, http::StatusCode, routing::post};
use model_proxy::{ApiFormat, Config, Route, Session, Upstream, app};

const REAL_KEY: &str = "sk-real-owner-key";
const LOCAL_KEY: &str = "local-server-key";
const OPENAI_KEY: &str = "sk-openai-owner-key";
const DEEPSEEK_KEY: &str = "sk-deepseek-member-key";
const TOKEN: &str = "sandbox-token-0123456789abcdef";

async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// Upstream that echoes back who it is, the credentials it got and the model,
/// on both API formats' paths.
async fn fake_upstream(name: &'static str) -> String {
    let echo = move |req: Request| async move {
        let (parts, body) = req.into_parts();
        let h = &parts.headers;
        let get = |n: &str| {
            h.get(n)
                .map(|v| v.to_str().unwrap().to_owned())
                .unwrap_or_default()
        };
        let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        format!(
            "{name}:key={};auth={};version={};query={};model={}",
            get("x-api-key"),
            get("authorization"),
            get("anthropic-version"),
            parts.uri.query().unwrap_or(""),
            json["model"].as_str().unwrap_or("")
        )
    };
    spawn(
        Router::new()
            .route("/v1/messages", post(echo))
            .route("/v1/chat/completions", post(echo)),
    )
    .await
}

async fn proxy(with_anthropic: bool) -> String {
    let anthropic = fake_upstream("anthropic").await;
    let ollama = fake_upstream("ollama").await;
    let openai = fake_upstream("openai").await;
    let deepseek = fake_upstream("deepseek").await;
    spawn(app(Config {
        anthropic: with_anthropic.then(|| Upstream {
            name: "anthropic".into(),
            base_url: anthropic,
            api_key: Some(REAL_KEY.into()),
        }),
        openai: Some(Upstream {
            name: "openai".into(),
            base_url: openai,
            api_key: Some(OPENAI_KEY.into()),
        }),
        routes: vec![
            Route {
                prefix: "ollama/".into(),
                format: ApiFormat::Anthropic,
                upstream: Upstream {
                    name: "ollama".into(),
                    base_url: ollama,
                    api_key: Some(LOCAL_KEY.into()),
                },
            },
            Route {
                prefix: "deepseek/".into(),
                format: ApiFormat::OpenAi,
                upstream: Upstream {
                    name: "deepseek".into(),
                    base_url: deepseek,
                    api_key: Some(DEEPSEEK_KEY.into()),
                },
            },
        ],
        sessions: vec![Session {
            label: "test".into(),
            token: TOKEN.into(),
        }],
        api: None,
    }))
    .await
}

async fn send(base: &str, model: &str) -> (StatusCode, String) {
    let r = reqwest::Client::new()
        .post(format!("{base}/v1/messages?beta=true"))
        .header("x-api-key", TOKEN)
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("anthropic-version", "2023-06-01")
        .body(Bytes::from(format!(
            r#"{{"model":"{model}","max_tokens":1,"messages":[]}}"#
        )))
        .send()
        .await
        .unwrap();
    (r.status(), r.text().await.unwrap())
}

#[tokio::test]
async fn swaps_token_for_real_key() {
    let base = proxy(true).await;
    let (status, body) = send(&base, "claude-haiku-5-5").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        format!(
            "anthropic:key={REAL_KEY};auth=;version=2023-06-01;query=beta=true;model=claude-haiku-5-5"
        )
    );
}

#[tokio::test]
async fn routes_open_models_with_their_own_key() {
    let base = proxy(true).await;
    let (status, body) = send(&base, "ollama/qwen3:14b").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        format!(
            "ollama:key={LOCAL_KEY};auth=Bearer {LOCAL_KEY};version=2023-06-01;query=beta=true;model=qwen3:14b"
        )
    );
}

#[tokio::test]
async fn without_anthropic_key_only_routed_models_work() {
    let base = proxy(false).await;
    let (status, _) = send(&base, "claude-haiku-5-5").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = send(&base, "ollama/qwen3:14b").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.starts_with("ollama:"), "{body}");

    let models = reqwest::Client::new()
        .get(format!("{base}/v1/models"))
        .header("x-api-key", TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(models.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn refuses_unknown_tokens_paths_and_bad_bodies() {
    let base = proxy(true).await;
    let c = reqwest::Client::new();

    let none = c.post(format!("{base}/v1/messages")).send().await.unwrap();
    assert_eq!(none.status(), StatusCode::UNAUTHORIZED);

    let wrong = c
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", "nope")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    let files = c
        .post(format!("{base}/v1/files"))
        .header("x-api-key", TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(files.status(), StatusCode::FORBIDDEN);

    let not_json = c
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", TOKEN)
        .body("hi")
        .send()
        .await
        .unwrap();
    assert_eq!(not_json.status(), StatusCode::BAD_REQUEST);
}

/// An OpenAI-format call, sent the way Codex or opencode would.
async fn send_openai(base: &str, model: &str) -> (StatusCode, String) {
    let r = reqwest::Client::new()
        .post(format!("{base}/v1/chat/completions"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Bytes::from(format!(
            r#"{{"model":"{model}","messages":[]}}"#
        )))
        .send()
        .await
        .unwrap();
    (r.status(), r.text().await.unwrap())
}

#[tokio::test]
async fn openai_format_goes_to_openai_or_its_route_with_bearer_only() {
    let base = proxy(true).await;
    let (status, body) = send_openai(&base, "gpt-5").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        format!("openai:key=;auth=Bearer {OPENAI_KEY};version=;query=;model=gpt-5")
    );

    let (status, body) = send_openai(&base, "deepseek/deepseek-flash").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        format!("deepseek:key=;auth=Bearer {DEEPSEEK_KEY};version=;query=;model=deepseek-flash")
    );
}

#[tokio::test]
async fn a_route_only_takes_its_own_format() {
    let base = proxy(true).await;
    let (status, body) = send_openai(&base, "ollama/qwen3:14b").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = send(&base, "deepseek/deepseek-flash").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}
