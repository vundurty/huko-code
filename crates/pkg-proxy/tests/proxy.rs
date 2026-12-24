//! End to end against a fake registry: downloads pass, uploads and credentials
//! don't, and redirects are handed back instead of followed.

use axum::{
    Router,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Redirect},
    routing::get,
};
use pkg_proxy::{Config, Registry, app};

async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

async fn proxy() -> String {
    let registry = spawn(
        Router::new()
            .route(
                "/moved",
                get(|| async { Redirect::temporary("http://elsewhere.invalid/x") }),
            )
            .fallback(|req: Request| async move {
                let auth = req.headers().get(header::AUTHORIZATION).is_some();
                let cookie = req.headers().get(header::COOKIE).is_some();
                format!("{} {} auth={auth} cookie={cookie}", req.method(), req.uri())
                    .into_response()
            }),
    )
    .await;
    spawn(app(Config {
        registries: vec![Registry {
            name: "npm".into(),
            base_url: registry,
        }],
    }))
    .await
}

#[tokio::test]
async fn downloads_pass_without_credentials() {
    let base = proxy().await;
    let body = reqwest::Client::new()
        .get(format!("{base}/npm/react/-/react-19.0.0.tgz?x=1"))
        .header("authorization", "Bearer npm_freelancer_token")
        .header("cookie", "a=b")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(
        body,
        "GET /react/-/react-19.0.0.tgz?x=1 auth=false cookie=false"
    );
}

#[tokio::test]
async fn uploads_and_unknown_registries_are_refused() {
    let base = proxy().await;
    let c = reqwest::Client::new();
    for method in ["PUT", "POST", "DELETE", "PATCH"] {
        let r = c
            .request(method.parse().unwrap(), format!("{base}/npm/my-package"))
            .body("the whole repo")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
    let r = c
        .get(format!("{base}/github/user/repo"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let base = proxy().await;
    let r = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .get(format!("{base}/npm/moved"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::TEMPORARY_REDIRECT);
}
