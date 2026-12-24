//! Code's server (M1): the owner's console. Accounts and first-run setup,
//! people and invite links, roles, projects from GitHub, folder rules and the
//! audit log, plus the web app (`app/`, built to static files).
//!
//! Everything lives on the data volume (`DATA_DIR`, default `/data`): the
//! SQLite database, each project's bare clone and its deploy key. On first
//! start, with no owner yet, it prints a setup code and writes it to
//! `<data>/setup_code`; only someone with access to the server can read it.

mod account;
#[allow(dead_code)]
mod agent;
mod ai;
mod auth;
mod backups;
mod chats;
mod db;
mod git;
mod guard;
mod offsite;
mod people;
mod previews;
mod projects;
mod reviews;
mod rules;
mod server;
mod twostep;
mod vault;
mod views;
mod workspaces;

use axum::Json;
use axum::Router;
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tower_http::services::{ServeDir, ServeFile};

pub struct App {
    db: Mutex<Connection>,
    data: PathBuf,
    git: git::Git,
    /// Empty once the owner exists.
    setup_code: Mutex<String>,
    /// Checked against when a username doesn't exist, so timing doesn't tell.
    dummy_hash: String,
    /// Names this server in deploy key comments.
    host: String,
    /// Counts wrong passwords and codes (see guard.rs).
    limiter: guard::Limiter,
    /// Logins waiting for their sign-in code: token hash -> (user id, expires, wrong tries).
    tickets: Mutex<std::collections::HashMap<String, (i64, i64, u32)>>,
    /// Starts and stops workspaces; None when this server has no runner.
    runner: Option<workspaces::Runner>,
    /// Where workspaces are served, e.g. ws.code.example.com.
    ws_host: String,
    /// One-time links into a workspace: token hash -> (user id, workspace id, expires).
    ws_tickets: Mutex<std::collections::HashMap<String, (i64, i64, i64)>>,
    /// Seals provider keys (see vault.rs).
    vault: vault::Vault,
    /// For calls to AI providers (key tests, model lists, prices).
    http: reqwest::Client,
    /// OpenRouter's price list, kept for a day.
    catalog: Mutex<Option<Arc<ai::Catalog>>>,
    /// What the model proxy presents on the internal listener.
    proxy_token: Option<String>,
    /// One send or merge at a time, so two never move the same refs at once.
    git_lock: tokio::sync::Mutex<()>,
    /// One view built at a time (views.rs).
    views_lock: tokio::sync::Mutex<()>,
    /// One backup at a time (backups.rs).
    backup_lock: tokio::sync::Mutex<()>,
    /// One round of off-server copies at a time (offsite.rs).
    offsite_lock: tokio::sync::Mutex<()>,
    /// Where previews are served, e.g. preview.code.example.com.
    preview_host: String,
    /// One-time links into a preview: token hash -> (user id, preview key, expires).
    pv_tickets: Mutex<std::collections::HashMap<String, (i64, String, i64)>>,
    /// When each preview last served something (previews.rs stops idle ones).
    preview_seen: Mutex<std::collections::HashMap<String, i64>>,
    /// The reply filter's index per project, for the main commit it was made from.
    filter_cache: Mutex<std::collections::HashMap<i64, (String, Arc<reply_filter::Index>)>>,
}

impl App {
    pub fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub fn setup_needed(&self) -> bool {
        self.db()
            .query_row(
                "SELECT NOT EXISTS (SELECT 1 FROM users WHERE owner = 1)",
                [],
                |r| r.get(0),
            )
            .unwrap_or(true)
    }
}

pub type Shared = Arc<App>;
pub type Err = (StatusCode, Json<Value>);

pub fn err(code: StatusCode, msg: &str) -> Err {
    (code, Json(json!({ "error": msg })))
}

/// Eight letters and digits that can't be mixed up, like `7KQ4-M2XD`.
fn new_setup_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let b: [u8; 8] = rand::random();
    let s: String = b
        .iter()
        .map(|x| ALPHABET[*x as usize % ALPHABET.len()] as char)
        .collect();
    format!("{}-{}", &s[..4], &s[4..])
}

#[tokio::main]
async fn main() {
    // `code-api unpack <backup> <recovery key> <out>`: needs no server, so it
    // runs before anything touches the data folder (works on a laptop too).
    if std::env::args().nth(1).as_deref() == Some("unpack") {
        let args: Vec<String> = std::env::args().collect();
        match backups::unpack_cli(&args[2..]) {
            Ok(m) if m.is_empty() => {}
            Ok(m) => eprintln!("{m}"),
            Err(m) => {
                eprintln!("{m}");
                std::process::exit(1);
            }
        }
        return;
    }
    let env = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
    let data = PathBuf::from(env("DATA_DIR", "/data"));
    std::fs::create_dir_all(&data).expect("the data folder");
    // `code-api restore <backup> <recovery key>`: run by restore.sh while
    // Code is stopped, before anything opens the database.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("backup") {
        match backups::backup_cli().await {
            Ok(m) => println!("{m}"),
            Err(m) => {
                eprintln!("{m}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.get(1).map(String::as_str) == Some("restore") {
        match backups::restore_cli(&args[2..]) {
            Ok(m) => println!("{m}"),
            Err(m) => {
                eprintln!("{m}");
                std::process::exit(1);
            }
        }
        return;
    }
    let db = db::open(&data.join("code.db")).expect("the database");
    // `code-api reset-two-step <username>`: for an owner locked out of their
    // own account. Run on the server, so only someone with access to it can.
    if args.get(1).map(String::as_str) == Some("reset-two-step") {
        let Some(user) = args.get(2) else {
            eprintln!("Usage: code-api reset-two-step <username>");
            std::process::exit(2);
        };
        match account::reset_from_server(&db, user) {
            Ok(m) => println!("{m}"),
            Err(m) => {
                eprintln!("{m}");
                std::process::exit(1);
            }
        }
        return;
    }
    // Deploy keys sit with the master key, on the keys volume.
    let master_file = std::path::PathBuf::from(env("MASTER_KEY_FILE", "/keys/master.key"));
    let keys_dir = std::env::var("DEPLOY_KEYS_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            master_file
                .parent()
                .map(|p| p.join("deploy"))
                .unwrap_or_else(|| data.join("keys"))
        });
    let git = git::Git {
        data: data.clone(),
        keys: keys_dir,
    };
    git.prepare().await.expect("the data folder");
    let app = Arc::new(App {
        db: Mutex::new(db),
        data: data.clone(),
        git,
        setup_code: Mutex::new(String::new()),
        dummy_hash: auth::hash_password(&auth::random_token()),
        host: env("PUBLIC_HOST", "code"),
        limiter: guard::Limiter::default(),
        tickets: Mutex::new(Default::default()),
        runner: workspaces::Runner::from_env(),
        ws_host: env("WS_HOST", "ws.code.localhost"),
        ws_tickets: Mutex::new(Default::default()),
        vault: vault::Vault::open(std::path::Path::new(&env(
            "MASTER_KEY_FILE",
            "/keys/master.key",
        )))
        .expect("the master key file"),
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .expect("an HTTP client"),
        catalog: Mutex::new(None),
        proxy_token: std::env::var("PROXY_TOKEN").ok().filter(|t| t.len() >= 24),
        git_lock: tokio::sync::Mutex::new(()),
        views_lock: tokio::sync::Mutex::new(()),
        backup_lock: tokio::sync::Mutex::new(()),
        offsite_lock: tokio::sync::Mutex::new(()),
        preview_host: env("PREVIEW_HOST", "preview.code.localhost"),
        pv_tickets: Mutex::new(Default::default()),
        preview_seen: Mutex::new(Default::default()),
        filter_cache: Mutex::new(Default::default()),
    });
    twostep::seal_old(&app.db(), &app.vault);
    reviews::interrupted_checks(&app.db());
    chats::interrupted(&app.db());
    if app.setup_needed() {
        let file = data.join("setup_code");
        let code = std::fs::read_to_string(&file)
            .map(|s| s.trim().to_string())
            .ok()
            .filter(|s| s.len() == 9)
            .unwrap_or_else(|| {
                let c = new_setup_code();
                let _ = std::fs::write(&file, &c);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
                }
                c
            });
        eprintln!("Not set up yet. Setup code: {code}");
        *app.setup_code.lock().unwrap() = code;
    }

    // Pull new commits from GitHub every 10 minutes.
    let bg = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(600));
        loop {
            tick.tick().await;
            let ids: Vec<i64> = bg
                .db()
                .prepare("SELECT id FROM projects")
                .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
                .unwrap_or_default();
            for id in ids {
                projects::sync_one(&bg, id).await;
                views::refresh_project(&bg, id).await;
            }
        }
    });

    // Keep running workspaces in line with who's allowed (see workspaces.rs).
    let ws = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            workspaces::reconcile(&ws).await;
            previews::reconcile(&ws).await;
        }
    });

    // A backup a day at its set time (backups.rs), checked every minute.
    let bk = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            backups::due(&bk).await;
            // Off-server copies in their own task: a slow upload mustn't
            // hold up the next backup.
            let off = bk.clone();
            tokio::spawn(async move { offsite::due(&off).await });
        }
    });

    let dir = PathBuf::from(env("APP_DIR", "/srv/app"));
    let site = ServeDir::new(&dir).fallback(ServeFile::new(dir.join("200.html")));
    let api = Router::new()
        .route("/state", get(auth::state))
        .route("/setup", post(auth::setup))
        .route("/login", post(auth::login))
        .route("/login/code", post(auth::login_code))
        .route("/account", get(account::get))
        .route("/account/password", post(account::change_password))
        .route("/account/two-step/start", post(account::two_step_start))
        .route("/account/two-step/confirm", post(account::two_step_confirm))
        .route("/account/two-step/off", post(account::two_step_off))
        .route("/account/backup-codes", post(account::new_backup_codes))
        .route("/people/{id}/reset-two-step", post(account::reset_member))
        .route("/logout", post(auth::logout))
        .route("/invite/{token}", get(auth::invite))
        .route("/join", post(auth::join))
        .route("/people", get(people::list))
        .route("/people/{id}", delete(people::remove))
        .route("/people/{id}/project", put(people::set_project))
        .route("/invites", post(people::create_invite))
        .route("/invites/{id}", delete(people::cancel_invite))
        .route("/invites/{id}/link", post(people::renew_invite))
        .route("/server", get(server::overview))
        .route("/server/share", post(server::set_share))
        .route("/backups", get(backups::overview).post(backups::make_now))
        .route("/backups/time", put(backups::set_time))
        .route("/backups/recovery-key", post(backups::recovery_key))
        .route("/backups/offsite", put(offsite::set).delete(offsite::stop))
        .route("/backups/{name}", get(backups::download))
        .route("/roles", get(people::roles).post(people::copy_role))
        .route(
            "/roles/{id}",
            put(people::update_role).delete(people::delete_role),
        )
        .route("/audit", get(people::audit_log))
        .route("/projects", get(projects::list).post(projects::add))
        .route("/projects/key", post(projects::draft_key))
        .route("/projects/check", post(projects::check))
        .route(
            "/projects/{id}",
            get(projects::get).delete(projects::remove),
        )
        .route("/projects/{id}/sync", post(projects::sync))
        .route(
            "/projects/{id}/access",
            get(projects::access).put(projects::set_access),
        )
        .route("/projects/{id}/workspace", post(workspaces::open))
        .route("/workspaces", get(workspaces::list))
        .route("/workspaces/{id}/stop", post(workspaces::stop))
        .route("/workspaces/{id}/reset", post(workspaces::reset))
        .route("/workspaces/{id}/send", post(reviews::send))
        .route("/workspaces/{id}/review", get(reviews::of_workspace))
        .route("/reviews", get(reviews::list))
        .route("/reviews/{id}", get(reviews::get))
        .route("/reviews/{id}/diff", get(reviews::diff))
        .route("/reviews/{id}/comment", post(reviews::comment))
        .route("/reviews/{id}/approve", post(reviews::approve))
        .route("/reviews/{id}/changes", post(reviews::changes))
        .route("/reviews/{id}/merge", post(reviews::merge))
        .route("/reviews/{id}/close", post(reviews::close))
        .route("/reviews/{id}/reopen", post(reviews::reopen))
        .route("/reviews/{id}/checks", post(reviews::run_checks))
        .route("/reviews/{id}/checks/log", get(reviews::check_log))
        .route("/projects/{id}/checks", put(reviews::set_checks))
        .route("/ws/auth", get(workspaces::auth))
        .route("/pv/auth", get(previews::auth))
        .route("/workspaces/{id}/preview", post(previews::of_workspace))
        .route("/reviews/{id}/preview", post(previews::of_review))
        .route("/previews/{key}", get(previews::get))
        .route("/previews/{key}/open", post(previews::open))
        .route("/previews/{key}/stop", post(previews::stop))
        .route("/projects/{id}/preview", put(previews::set_settings))
        .route("/projects/{id}/chats", get(chats::list).post(chats::create))
        .route("/chats/{id}", get(chats::get).put(chats::rename))
        .route("/chats/{id}/messages", post(chats::send_message))
        .route("/chats/{id}/stop", post(chats::stop))
        .route("/chats/{id}/send", post(chats::send))
        .route("/chats/{id}/preview", post(chats::preview))
        .route("/ai", get(ai::overview))
        .route("/ai/providers", post(ai::add_provider))
        .route(
            "/ai/providers/{id}",
            put(ai::edit_provider).delete(ai::remove_provider),
        )
        .route("/ai/providers/{id}/test", post(ai::test_provider))
        .route("/ai/providers/{id}/models", post(ai::add_models))
        .route(
            "/ai/models/{id}",
            put(ai::edit_model).delete(ai::remove_model),
        )
        .route("/ai/settings", put(ai::settings))
        .route("/ai/me", put(ai::my_model))
        .route("/people/{id}/budget", put(ai::set_budget))
        .route("/people/{id}/own-keys", put(ai::set_own_keys))
        .route("/spend", get(ai::spend))
        .fallback(|| async { err(StatusCode::NOT_FOUND, "No such API.") })
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            console_only,
        ))
        .with_state(app.clone());

    // The model proxy's own door, on the private `keys` network: never
    // reachable through Caddy, and only with PROXY_TOKEN.
    if app.proxy_token.is_some() {
        let internal = Router::new()
            .route("/resolve", post(ai::resolve))
            .route("/usage", post(ai::usage))
            .with_state(app.clone());
        let addr = env("LISTEN_INTERNAL", "0.0.0.0:8091");
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .expect("bind internal");
        eprintln!("code-api: model proxy door on {addr}");
        tokio::spawn(async move {
            axum::serve(listener, internal)
                .await
                .expect("serve internal");
        });
    }
    let router = Router::new().nest("/api", api).fallback_service(site);
    let addr = env("LISTEN", "0.0.0.0:8090");
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    eprintln!("code-api listening on {addr}");
    axum::serve(listener, router).await.expect("serve");
}

/// Refuses writes that don't come from the console's own page (guard.rs).
async fn console_only(
    axum::extract::State(app): axum::extract::State<Shared>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !guard::from_console(req.method(), req.headers(), &app.host) {
        return err(StatusCode::FORBIDDEN, "Only Code's own pages can do that.").into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn setup_codes() {
        let c = super::new_setup_code();
        assert_eq!(c.len(), 9);
        assert_eq!(&c[4..5], "-");
        assert!(!c.contains(['0', 'O', '1', 'I']));
    }
}
