//! Workspace tokens: the proxy asks Code's API where each call goes, sends it
//! there with the key the API gives, passes the answer through unchanged, and
//! reports the usage it read back to the API.

use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use model_proxy::{ApiDoor, Config, app};
use serde_json::{Value, json};

const PROXY_TOKEN: &str = "proxy-token-0123456789abcdef";
const WS_TOKEN: &str = "workspace-token-0123456789abcdef";
const KEY: &str = "sk-deepseek-team-key";

async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// A provider: checks the key and the renamed model, streams an answer with usage.
async fn provider(seen: Arc<Mutex<Vec<Value>>>) -> String {
    let messages = |State(seen): State<Arc<Mutex<Vec<Value>>>>, req: Request| async move {
        let (parts, body) = req.into_parts();
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(body, 1 << 20).await.unwrap()).unwrap();
        seen.lock().unwrap().push(json!({
            "path": parts.uri.path(), "x-api-key": parts.headers.get("x-api-key").map(|v| v.to_str().unwrap()),
            "auth": parts.headers.get("authorization").map(|v| v.to_str().unwrap()), "body": body,
        }));
        let events = [
            r#"{"type":"message_start","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":100,"output_tokens":1}}}"#,
            r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"hello"}}"#,
            r#"{"type":"message_delta","usage":{"output_tokens":42}}"#,
        ];
        let sse: String = events
            .iter()
            .map(|e| format!("event: x\ndata: {e}\n\n"))
            .collect();
        ([("content-type", "text/event-stream")], sse)
    };
    let chat = |State(seen): State<Arc<Mutex<Vec<Value>>>>, req: Request| async move {
        let (parts, body) = req.into_parts();
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(body, 1 << 20).await.unwrap()).unwrap();
        seen.lock()
            .unwrap()
            .push(json!({ "path": parts.uri.path(), "body": body }));
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":50,\"completion_tokens\":7}}\n\ndata: [DONE]\n\n";
        ([("content-type", "text/event-stream")], sse)
    };
    spawn(
        Router::new()
            .route("/anthropic/v1/messages", post(messages))
            .route("/v1/chat/completions", post(chat))
            .with_state(seen),
    )
    .await
}

/// Code's API: knows one token and one model; records usage.
async fn api(provider: String, usage: Arc<Mutex<Vec<Value>>>) -> String {
    let resolve = move |headers: axum::http::HeaderMap, Json(b): Json<Value>| {
        let provider = provider.clone();
        async move {
            if headers.get("authorization").and_then(|v| v.to_str().ok())
                != Some(&format!("Bearer {PROXY_TOKEN}"))
            {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "not the proxy" })),
                )
                    .into_response();
            }
            if b["token"] != WS_TOKEN {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "This workspace's AI token has ended." })),
                )
                    .into_response();
            }
            if b["model"].is_null() {
                return Json(
                    json!({ "models": [{ "name": "deepseek/deepseek-flash", "context": 128000 }] }),
                )
                .into_response();
            }
            if b["model"] == "too-expensive" {
                return (StatusCode::FORBIDDEN, Json(json!({ "error": "Your AI budget for this month ($20.00) is used up. Ask the owner to raise it." }))).into_response();
            }
            let anthropic = b["format"] == "anthropic";
            Json(json!({
                "base": if anthropic { format!("{provider}/anthropic") } else { format!("{provider}/v1") },
                "key": KEY, "auth": if anthropic { "both" } else { "bearer" }, "upstream": "deepseek-flash",
                "charge": { "user_id": 2, "user_name": "Dev", "provider_id": 1, "model_id": 1, "model": "deepseek/deepseek-flash", "own": false },
            }))
            .into_response()
        }
    };
    let record = |State(usage): State<Arc<Mutex<Vec<Value>>>>, Json(b): Json<Value>| async move {
        usage.lock().unwrap().push(b);
        Json(json!({ "ok": true }))
    };
    spawn(
        Router::new()
            .route("/resolve", post(resolve))
            .route("/usage", post(record))
            .route("/healthz", get(|| async { "ok" }))
            .with_state(usage),
    )
    .await
}

async fn setup() -> (String, Arc<Mutex<Vec<Value>>>, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(vec![]));
    let usage = Arc::new(Mutex::new(vec![]));
    let p = provider(seen.clone()).await;
    let a = api(p, usage.clone()).await;
    let proxy = spawn(app(Config {
        anthropic: None,
        openai: None,
        routes: vec![],
        sessions: vec![],
        api: Some(ApiDoor {
            url: a,
            token: PROXY_TOKEN.into(),
        }),
    }))
    .await;
    (proxy, seen, usage)
}

async fn wait_for(usage: &Arc<Mutex<Vec<Value>>>, n: usize) {
    for _ in 0..100 {
        if usage.lock().unwrap().len() >= n {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn anthropic_call_goes_where_the_api_says_and_counts_usage() {
    let (proxy, seen, usage) = setup().await;
    let r = reqwest::Client::new()
        .post(format!("{proxy}/v1/messages"))
        .header("x-api-key", WS_TOKEN)
        .header("anthropic-version", "2023-06-01")
        .json(&json!({ "model": "deepseek/deepseek-flash", "max_tokens": 5, "stream": true, "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let text = r.text().await.unwrap();
    assert!(text.contains("hello"), "the answer comes back unchanged");

    let s = seen.lock().unwrap()[0].clone();
    assert_eq!(s["path"], "/anthropic/v1/messages");
    assert_eq!(s["x-api-key"], KEY, "the real key, not the workspace token");
    assert_eq!(s["auth"], format!("Bearer {KEY}"));
    assert_eq!(
        s["body"]["model"], "deepseek-flash",
        "renamed to the provider's own name"
    );

    wait_for(&usage, 1).await;
    let u = usage.lock().unwrap()[0].clone();
    assert_eq!(
        u["tokens"],
        json!({ "input": 10, "output": 42, "cache_read": 100, "cache_write": 0 })
    );
    assert_eq!(u["charge"]["user_id"], 2);
}

#[tokio::test]
async fn chat_streams_are_asked_for_usage() {
    let (proxy, seen, usage) = setup().await;
    let r = reqwest::Client::new()
        .post(format!("{proxy}/v1/chat/completions"))
        .bearer_auth(WS_TOKEN)
        .json(&json!({ "model": "deepseek/deepseek-flash", "stream": true, "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let _ = r.text().await.unwrap();
    let s = seen.lock().unwrap()[0].clone();
    assert_eq!(s["path"], "/v1/chat/completions");
    assert_eq!(s["body"]["stream_options"]["include_usage"], true);
    wait_for(&usage, 1).await;
    assert_eq!(usage.lock().unwrap()[0]["tokens"]["output"], 7);
}

#[tokio::test]
async fn refusals_reach_the_agent_in_plain_words() {
    let (proxy, seen, usage) = setup().await;
    let c = reqwest::Client::new();
    let r = c
        .post(format!("{proxy}/v1/messages"))
        .header("x-api-key", WS_TOKEN)
        .json(&json!({ "model": "too-expensive", "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["type"], "permission_error");
    assert!(v["error"]["message"].as_str().unwrap().contains("budget"));

    let r = c
        .post(format!("{proxy}/v1/messages"))
        .header("x-api-key", "some-other-token-0123456789")
        .json(&json!({ "model": "deepseek/deepseek-flash", "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    assert!(
        seen.lock().unwrap().is_empty(),
        "nothing reached the provider"
    );
    assert!(usage.lock().unwrap().is_empty());
}

#[tokio::test]
async fn model_lists_in_each_format() {
    let (proxy, _, _) = setup().await;
    let c = reqwest::Client::new();
    let v: Value = c
        .get(format!("{proxy}/v1/models"))
        .header("x-api-key", WS_TOKEN)
        .header("anthropic-version", "2023-06-01")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["data"][0]["id"], "deepseek/deepseek-flash");
    assert_eq!(v["data"][0]["type"], "model");
    let v: Value = c
        .get(format!("{proxy}/v1/models"))
        .bearer_auth(WS_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["object"], "list");
    assert_eq!(v["data"][0]["object"], "model");
    let r = c
        .get(format!("{proxy}/v1/models/nope"))
        .bearer_auth(WS_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}
