//! Previews (M4 slice 6): the project running, to try in a browser.
//!
//! A preview runs the project's preview command (Settings → Preview) on one
//! commit, in a container the runner builds (crates/runner): no keys, no AI,
//! only the package proxy to install from. Two kinds, named by a key:
//! - `w<workspace>`: someone's work. The workspace is snapshotted (saved or
//!   not, nothing committed there), read in like a send (from a view: the
//!   Edit-folder check, then one real commit, views.rs) and kept at
//!   `refs/previews/w<id>`. With nothing new it shows the main branch.
//! - `r<review>`: a review's commit, for anyone who can see the review.
//!
//! **Previews run on the whole project**, hidden folders included (the user's
//! call, 2026-12-23): a member's code in a preview can read hidden files and
//! show them. Folder rules keep hidden files out of their editor, not out of
//! what their code can do here.
//!
//! All previews are served at one address, `https://<PREVIEW_HOST>/`. The
//! console's preview page frames a one-time link (`/_huko/open?k=…&t=…`),
//! which Caddy's forward_auth (`GET /api/pv/auth`) swaps for a cookie (`hp`)
//! naming one person and one preview. Every request after that is checked
//! the same way and told which container to dial (`X-Huko-Upstream`). One
//! preview per browser at a time: opening another moves the cookie on.
//! Previews nobody has looked at for `IDLE_SECS` stop.
//!
//! A port opened from VS Code (a dev server in the member's own workspace)
//! is served here too, with the key `p<workspace>.<port>`: workspaces.rs
//! sends the browser over with a ticket, and Caddy reaches the port through
//! that workspace's code-server. No container of its own, nothing to stop.

use crate::auth::{Me, hash_token, random_token};
use crate::db::{audit, now};
use crate::{App, Err, Shared, err};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

type Res = Result<Json<Value>, Err>;

const TICKET_SECS: i64 = 300;
const COOKIE_DAYS: i64 = 7;
/// A preview nobody has loaded anything from for this long is stopped.
const IDLE_SECS: i64 = 20 * 60;
pub const DEFAULT_PORT: i64 = 3000;

fn db_err(e: rusqlite::Error) -> Err {
    err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())
}

/// What a preview shows, parsed from its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Work(i64),
    Review(i64),
    /// One chat's work (chats.rs): `c<chat>`.
    Chat(i64),
}

impl Kind {
    pub fn parse(key: &str) -> Option<Kind> {
        let (k, n) = key.split_at_checked(1)?;
        if n.is_empty()
            || n.len() > 12
            || n.starts_with('0')
            || !n.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let n: i64 = n.parse().ok()?;
        match k {
            "w" => Some(Kind::Work(n)),
            "r" => Some(Kind::Review(n)),
            "c" => Some(Kind::Chat(n)),
            _ => None,
        }
    }
    pub fn key(self) -> String {
        match self {
            Kind::Work(n) => format!("w{n}"),
            Kind::Review(n) => format!("r{n}"),
            Kind::Chat(n) => format!("c{n}"),
        }
    }
}

/// A workspace's port, from its key `p<workspace>.<port>`.
fn port_key(key: &str) -> Option<(i64, u16)> {
    let (ws, port) = key.strip_prefix('p')?.split_once('.')?;
    let ws = ws.parse().ok()?;
    let port = port.parse().ok()?;
    (key == format!("p{ws}.{port}")).then_some((ws, port))
}

/// Where a one-time link goes on to: a path on this site, never another one.
fn landing(to: Option<&str>) -> String {
    to.filter(|t| t.starts_with('/') && !t.starts_with("//") && !t.contains('\\'))
        .unwrap_or("/")
        .to_string()
}

/// A one-time link to a port in someone's own workspace, at `to` in the app.
/// The caller has checked the workspace is theirs; every request after is
/// checked again (`auth`).
pub fn port_link(app: &App, user_id: i64, ws: i64, port: u16, to: &str) -> String {
    let key = format!("p{ws}.{port}");
    let ticket = new_ticket(app, user_id, &key);
    format!(
        "https://{}/_huko/open?k={key}&t={ticket}&to={to}",
        app.preview_host
    )
}

fn new_ticket(app: &App, user_id: i64, key: &str) -> String {
    let ticket = random_token();
    let mut t = app.pv_tickets.lock().unwrap_or_else(|p| p.into_inner());
    let n = now();
    t.retain(|_, (_, _, exp)| *exp > n);
    t.insert(
        hash_token(&ticket),
        (user_id, key.to_string(), n + TICKET_SECS),
    );
    ticket
}

/// What the console shows about a preview someone may see.
struct Seen {
    project_id: i64,
    project: String,
    /// "Your work" or the review's title.
    title: String,
    command: Option<String>,
    port: i64,
}

fn project_preview(db: &Connection, project_id: i64) -> Option<(String, Option<String>, i64)> {
    db.query_row(
        "SELECT name, preview_command, preview_port FROM projects WHERE id = ?1",
        params![project_id],
        |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?, r.get(2)?)),
    )
    .optional()
    .ok()
    .flatten()
    .map(|(n, c, p)| (n, c.filter(|c: &String| !c.trim().is_empty()), p))
}

/// Whether a person may see a preview, and what it is. `Err` says why not.
/// Your work: only you, while you may still use the workspace. A review:
/// whoever may see the review, while it's open.
fn may_see(db: &Connection, user_id: i64, kind: Kind) -> Result<Seen, String> {
    let (project_id, title) = match kind {
        Kind::Work(ws) => {
            let row: Option<(i64, i64)> = db
                .query_row(
                    "SELECT user_id, project_id FROM workspaces WHERE id = ?1",
                    params![ws],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some((_, pid)) = row.filter(|(uid, _)| *uid == user_id) else {
                return Err("No such preview.".into());
            };
            crate::workspaces::may_use(db, ws)?;
            (pid, "Your work".to_string())
        }
        Kind::Chat(id) => {
            let row: Option<(i64, i64, i64, String)> = db
                .query_row(
                    "SELECT user_id, project_id, workspace_id, title FROM chats WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some((_, pid, ws, title)) = row.filter(|(uid, ..)| *uid == user_id) else {
                return Err("No such preview.".into());
            };
            crate::workspaces::may_use(db, ws)?;
            (pid, title)
        }
        Kind::Review(id) => {
            let row: Option<(i64, Option<i64>, String, String)> = db
                .query_row(
                    "SELECT project_id, author_id, title, state FROM reviews WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some((pid, author, title, state)) = row else {
                return Err("No such preview.".into());
            };
            let owner: bool = db
                .query_row(
                    "SELECT owner FROM users WHERE id = ?1",
                    params![user_id],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            let rights = crate::reviews::rights(db, user_id, owner, pid);
            let author = author == Some(user_id) && crate::reviews::on_project(db, user_id, pid);
            if !rights.view && !author {
                return Err("No such preview.".into());
            }
            if state != "open" {
                return Err(format!("Review #{id} is {state}, so it has no preview."));
            }
            (pid, format!("#{id} {title}"))
        }
    };
    let (project, command, port) = project_preview(db, project_id).ok_or("No such project.")?;
    Ok(Seen {
        project_id,
        project,
        title,
        command,
        port,
    })
}

fn seen(app: &App, me: &Me, kind: Kind) -> Result<Seen, Err> {
    may_see(&app.db(), me.id, kind).map_err(|m| err(StatusCode::NOT_FOUND, &m))
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Status {
    pub key: String,
    #[serde(default)]
    pub container: bool,
    pub running: bool,
    pub ready: bool,
    pub started: i64,
    pub exit_code: Option<i64>,
    #[serde(default)]
    pub commit: String,
}

#[derive(Deserialize)]
struct List {
    previews: Vec<Status>,
    max: usize,
}

async fn list(app: &App) -> Result<List, String> {
    let r = app
        .runner
        .as_ref()
        .ok_or("Previews aren't set up on this server.")?;
    let v = r.call("/previews", None).await?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

fn touch(app: &App, key: &str) {
    app.preview_seen
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key.to_string(), now());
}

fn last_seen(app: &App, key: &str) -> i64 {
    app.preview_seen
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(key)
        .copied()
        .unwrap_or(0)
}

/// Starts a preview of `commit` (at `git_ref`), unless it already shows the
/// same files. Makes room by stopping the preview looked at least recently.
async fn run(app: &App, kind: Kind, seen: &Seen, git_ref: &str, commit: &str) -> Result<bool, Err> {
    let runner = crate::workspaces::runner(app)?;
    let Some(command) = &seen.command else {
        return Err(err(
            StatusCode::CONFLICT,
            "This project has no preview command yet. The owner sets one in the project's Settings.",
        ));
    };
    let key = kind.key();
    let l = list(app)
        .await
        .map_err(|m| err(StatusCode::BAD_GATEWAY, &m))?;
    if let Some(p) = l.previews.iter().find(|p| p.key == key && p.running)
        && crate::git::valid_sha(&p.commit)
        && app.git.tree_of(seen.project_id, &p.commit).await
            == app.git.tree_of(seen.project_id, commit).await
    {
        touch(app, &key);
        return Ok(false);
    }
    let mut others: Vec<&Status> = l
        .previews
        .iter()
        .filter(|p| p.running && p.key != key)
        .collect();
    others.sort_by_key(|p| last_seen(app, &p.key).max(p.started));
    let over = (others.len() + 1).saturating_sub(l.max.max(1));
    for p in others.into_iter().take(over) {
        eprintln!("stopping preview {} to make room", p.key);
        let _ = runner
            .call(&format!("/previews/{}/stop", p.key), Some(json!({})))
            .await;
    }
    let share = crate::server::share(&app.db());
    runner
        .call(
            "/previews/start",
            Some(json!({
                "key": key, "project_id": seen.project_id, "git_ref": git_ref, "commit": commit,
                "command": command, "port": seen.port, "share": share,
            })),
        )
        .await
        .map_err(|m| err(StatusCode::CONFLICT, &m))?;
    touch(app, &key);
    Ok(true)
}

/// Preview my work: a snapshot of my workspace, saved or not.
pub async fn of_workspace(State(app): State<Shared>, me: Me, Path(ws): Path<i64>) -> Res {
    of_work(&app, &me, ws, None).await
}

/// Preview a chat's work: a snapshot of its worktree.
pub async fn of_chat(app: &App, me: &Me, ws: i64, chat: i64) -> Res {
    of_work(app, me, ws, Some(chat)).await
}

async fn of_work(app: &App, me: &Me, ws: i64, chat: Option<i64>) -> Res {
    let kind = chat.map_or(Kind::Work(ws), Kind::Chat);
    let s = seen(app, me, kind)?;
    if s.command.is_none() {
        return Err(err(
            StatusCode::CONFLICT,
            "This project has no preview command yet. The owner sets one in the project's Settings.",
        ));
    }
    let runner = crate::workspaces::runner(app)?;
    let (view, branch) = {
        let db = app.db();
        let view: bool = db
            .query_row(
                "SELECT view FROM workspaces WHERE id = ?1",
                params![ws],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        let branch: String = db
            .query_row(
                "SELECT branch FROM projects WHERE id = ?1",
                params![s.project_id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        (view, branch)
    };
    let bundle = runner
        .snapshot(ws, chat)
        .await
        .map_err(|m| err(StatusCode::CONFLICT, &m))?;
    let (git_ref, commit) = if bundle.is_empty() {
        // Nothing beyond what the server has: the branch as it is.
        let main = format!("refs/heads/{branch}");
        let sha = app.git.rev(s.project_id, &main).await.ok_or_else(|| {
            err(
                StatusCode::CONFLICT,
                "The project has no commits to preview yet.",
            )
        })?;
        (main, sha)
    } else {
        let _lock = app.git_lock.lock().await;
        let head = app
            .git
            .take_bundle_ref(s.project_id, &bundle, "refs/huko/preview")
            .await
            .map_err(|m| err(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
        let head = if view {
            match crate::views::take(app, s.project_id, me, &head, "Preview").await {
                Ok(real) => real,
                // Nothing beyond the view: what it shows is the branch.
                Err(m) if m.starts_with("Nothing to send") => app
                    .git
                    .rev(s.project_id, &format!("refs/heads/{branch}"))
                    .await
                    .ok_or_else(|| {
                        err(
                            StatusCode::CONFLICT,
                            "The project has no commits to preview yet.",
                        )
                    })?,
                Err(m) => {
                    return Err(err(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        &m.replace("sent", "previewed"),
                    ));
                }
            }
        } else {
            head
        };
        let git_ref = format!("refs/previews/{}", kind.key());
        app.git
            .set_ref(s.project_id, &git_ref, &head)
            .await
            .map_err(|m| err(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
        (git_ref, head)
    };
    let started = run(app, kind, &s, &git_ref, &commit).await?;
    if started {
        audit(
            &app.db(),
            Some(&me.name),
            "Started a preview of their work",
            &format!("{}: {}", s.project, s.title),
        );
    }
    Ok(Json(json!({ "key": kind.key(), "restarted": started })))
}

/// Preview a review: its latest commit.
pub async fn of_review(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let kind = Kind::Review(id);
    let s = seen(&app, &me, kind)?;
    let head: String = app
        .db()
        .query_row("SELECT head FROM reviews WHERE id = ?1", params![id], |r| {
            r.get(0)
        })
        .map_err(db_err)?;
    let started = run(&app, kind, &s, &format!("refs/reviews/{id}"), &head).await?;
    if started {
        audit(
            &app.db(),
            Some(&me.name),
            "Started a preview of a review",
            &format!("{}: {}", s.project, s.title),
        );
    }
    Ok(Json(json!({ "key": kind.key(), "restarted": started })))
}

/// A preview's state and the end of its log, for the console's preview page.
pub async fn get(State(app): State<Shared>, me: Me, Path(key): Path<String>) -> Res {
    let kind = Kind::parse(&key).ok_or_else(|| err(StatusCode::NOT_FOUND, "No such preview."))?;
    let s = seen(&app, &me, kind)?;
    let runner = crate::workspaces::runner(&app)?;
    let l = list(&app)
        .await
        .map_err(|m| err(StatusCode::BAD_GATEWAY, &m))?;
    let st = l.previews.into_iter().find(|p| p.key == key);
    let log = match &st {
        Some(_) => runner
            .call(&format!("/previews/{key}/log"), None)
            .await
            .ok()
            .and_then(|v| v["log"].as_str().map(String::from))
            .unwrap_or_default(),
        None => String::new(),
    };
    let st = st.unwrap_or_default();
    Ok(Json(json!({
        "key": key, "project_id": s.project_id, "project": s.project, "title": s.title,
        "review": match kind { Kind::Review(id) => Some(id), _ => None },
        "workspace": match kind { Kind::Work(id) => Some(id), _ => None },
        "chat": match kind { Kind::Chat(id) => Some(id), _ => None },
        "has_command": s.command.is_some(),
        "running": st.running, "ready": st.ready, "started": if st.started > 0 { Some(st.started) } else { None },
        "exit_code": st.exit_code, "commit": st.commit, "log": log,
        "url": format!("https://{}/", app.preview_host),
    })))
}

/// A one-time link that signs this browser in to the preview site for this
/// preview (the console frames it).
pub async fn open(State(app): State<Shared>, me: Me, Path(key): Path<String>) -> Res {
    let kind = Kind::parse(&key).ok_or_else(|| err(StatusCode::NOT_FOUND, "No such preview."))?;
    seen(&app, &me, kind)?;
    let ticket = new_ticket(&app, me.id, &key);
    touch(&app, &key);
    Ok(Json(
        json!({ "url": format!("https://{}/_huko/open?k={key}&t={ticket}", app.preview_host) }),
    ))
}

pub async fn stop(State(app): State<Shared>, me: Me, Path(key): Path<String>) -> Res {
    let kind = Kind::parse(&key).ok_or_else(|| err(StatusCode::NOT_FOUND, "No such preview."))?;
    let s = seen(&app, &me, kind)?;
    let runner = crate::workspaces::runner(&app)?;
    runner
        .call(&format!("/previews/{key}/stop"), Some(json!({})))
        .await
        .map_err(|m| err(StatusCode::BAD_GATEWAY, &m))?;
    audit(
        &app.db(),
        Some(&me.name),
        "Stopped a preview",
        &format!("{}: {}", s.project, s.title),
    );
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct SettingsBody {
    #[serde(default)]
    command: String,
    #[serde(default)]
    port: Option<i64>,
}

/// The project's preview command and port (owner).
pub async fn set_settings(
    State(app): State<Shared>,
    crate::auth::Owner(me): crate::auth::Owner,
    Path(project): Path<i64>,
    Json(b): Json<SettingsBody>,
) -> Res {
    let c = b.command.trim().replace('\r', "");
    if c.len() > 2000 || c.contains('\0') {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Keep the command under 2000 characters.",
        ));
    }
    let port = b.port.unwrap_or(DEFAULT_PORT);
    if !(1024..=65535).contains(&port) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Pick a port from 1024 to 65535.",
        ));
    }
    let db = app.db();
    let n = db
        .execute(
            "UPDATE projects SET preview_command = ?1, preview_port = ?2 WHERE id = ?3",
            params![if c.is_empty() { None } else { Some(&c) }, port, project],
        )
        .map_err(db_err)?;
    if n == 0 {
        return Err(err(StatusCode::NOT_FOUND, "No such project."));
    }
    let name: String = db
        .query_row(
            "SELECT name FROM projects WHERE id = ?1",
            params![project],
            |r| r.get(0),
        )
        .unwrap_or_default();
    audit(
        &db,
        Some(&me.name),
        if c.is_empty() {
            "Turned previews off"
        } else {
            "Set the preview command"
        },
        &name,
    );
    Ok(Json(json!({ "ok": true })))
}

/// A small page for the preview site, in place of the app.
fn page(code: StatusCode, title: &str, text: &str, console: &str) -> Response {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let html = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>{t}</title>\
         <style>body{{font:15px/1.5 system-ui,sans-serif;display:grid;place-items:center;min-height:90vh;margin:0;padding:1rem;color:#111;background:#fafafa}}\
         @media (prefers-color-scheme:dark){{body{{color:#eee;background:#111}}a{{color:#c6f432}}}}main{{max-width:28rem;text-align:center}}</style>\
         <main><h1 style=\"font-size:1.1rem\">{t}</h1><p>{x}</p><p><a href=\"{c}\">Open {{c}}ode</a></p></main>",
        t = esc(title),
        x = esc(text),
        c = esc(console),
    );
    (
        code,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        html,
    )
        .into_response()
}

/// Caddy asks this before every request to the preview site.
pub async fn auth(State(app): State<Shared>, headers: HeaderMap) -> Response {
    let uri = headers
        .get("x-forwarded-uri")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("/")
        .to_string();
    let console = format!("https://{}/", app.host);

    // The one-time link: swap the ticket for a cookie naming this preview.
    if let Some(query) = uri.strip_prefix("/_huko/open?") {
        // `to` comes last and whole: it may have a query of its own.
        let (query, to) = match query.split_once("&to=") {
            Some((q, to)) => (q, Some(to)),
            None => (query, None),
        };
        let q: HashMap<&str, &str> = query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .collect();
        let (Some(k), Some(t)) = (q.get("k"), q.get("t")) else {
            return page(
                StatusCode::BAD_REQUEST,
                "That link isn't complete",
                "Open the preview from Code.",
                &console,
            );
        };
        let found = app
            .pv_tickets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&hash_token(t))
            .filter(|(_, key, exp)| key == k && *exp > now());
        let Some((user_id, key, _)) = found else {
            return page(
                StatusCode::FORBIDDEN,
                "That link has expired",
                "Open the preview again from Code.",
                &console,
            );
        };
        let token = random_token();
        let _ = app.db().execute(
            "INSERT INTO pv_sessions (token, user_id, key, expires) VALUES (?1, ?2, ?3, ?4)",
            params![
                hash_token(&token),
                user_id,
                key,
                now() + COOKIE_DAYS * 86400
            ],
        );
        let cookie = format!(
            "__Host-hp={token}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age={}",
            COOKIE_DAYS * 86400
        );
        return (
            StatusCode::FOUND,
            [
                (header::SET_COOKIE, cookie),
                (header::LOCATION, landing(to)),
            ],
        )
            .into_response();
    }

    let session = pv_session(&app, &headers);
    if let Some((uid, key)) = &session
        && let Some((ws, port)) = port_key(key)
        && crate::workspaces::may_open_editor(&app.db(), *uid, ws)
    {
        return (
            StatusCode::OK,
            [
                ("x-huko-upstream", format!("ws-{ws}:8080")),
                ("x-huko-prefix", format!("/proxy/{port}")),
            ],
        )
            .into_response();
    }
    let verdict = session.as_ref().map(|(uid, key)| match Kind::parse(key) {
        Some(kind) => may_see(&app.db(), *uid, kind).map(|s| (key.clone(), s.port)),
        None => Err("No such preview.".to_string()),
    });
    match verdict {
        Some(Ok((key, port))) => {
            touch(&app, &key);
            let upstream = format!("pv-{key}:{port}");
            (StatusCode::OK, [("x-huko-upstream", upstream)]).into_response()
        }
        other => {
            let why = match other {
                Some(Err(m)) => m,
                _ => "Open a preview from Code first.".to_string(),
            };
            let is_page = headers
                .get("x-forwarded-method")
                .is_some_and(|m| m == "GET")
                && !headers.contains_key(header::UPGRADE);
            if is_page {
                page(StatusCode::FORBIDDEN, "No preview here", &why, &console)
            } else {
                err(StatusCode::UNAUTHORIZED, &why).into_response()
            }
        }
    }
}

fn pv_session(app: &App, headers: &HeaderMap) -> Option<(i64, String)> {
    let token = headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|c| c.trim().strip_prefix("__Host-hp="))?
        .to_string();
    app.db()
        .query_row(
            "SELECT user_id, key FROM pv_sessions WHERE token = ?1 AND expires > ?2",
            params![hash_token(&token), now()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()?
}

/// Every minute: previews whose work is gone (workspace deleted, review
/// merged or closed, project removed) are deleted with their files; ones
/// whose person lost access, idle ones and ones that ended are stopped.
pub async fn reconcile(app: &App) {
    let Some(runner) = &app.runner else { return };
    let Ok(l) = list(app).await else { return };
    let n = now();
    for p in l.previews {
        let Some(kind) = Kind::parse(&p.key) else {
            continue;
        };
        let gone = {
            let db = app.db();
            match kind {
                Kind::Work(ws) => !db
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM workspaces WHERE id = ?1)",
                        params![ws],
                        |r| r.get(0),
                    )
                    .unwrap_or(true),
                Kind::Review(id) => db
                    .query_row(
                        "SELECT state FROM reviews WHERE id = ?1",
                        params![id],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()
                    .unwrap_or(Some("open".into()))
                    .is_none_or(|s| s != "open"),
                Kind::Chat(id) => !db
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM chats WHERE id = ?1)",
                        params![id],
                        |r| r.get(0),
                    )
                    .unwrap_or(true),
            }
        };
        let allowed = || {
            let db = app.db();
            match kind {
                Kind::Work(ws) => crate::workspaces::may_use(&db, ws).is_ok(),
                Kind::Chat(id) => db
                    .query_row(
                        "SELECT workspace_id FROM chats WHERE id = ?1",
                        params![id],
                        |r| r.get::<_, i64>(0),
                    )
                    .is_ok_and(|ws| crate::workspaces::may_use(&db, ws).is_ok()),
                Kind::Review(_) => true,
            }
        };
        let idle = n - last_seen(app, &p.key).max(p.started) > IDLE_SECS;
        let what = if gone {
            Some("delete")
        } else if (p.container && !p.running && n - p.started > IDLE_SECS)
            || (p.running && (idle || !allowed()))
        {
            Some("stop")
        } else {
            None
        };
        if let Some(what) = what {
            eprintln!("preview {}: {what}", p.key);
            let _ = runner
                .call(&format!("/previews/{}/{what}", p.key), Some(json!({})))
                .await;
        }
    }
    let _ = app
        .db()
        .execute("DELETE FROM pv_sessions WHERE expires < ?1", params![n]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(Kind::parse("w12"), Some(Kind::Work(12)));
        assert_eq!(Kind::parse("r3"), Some(Kind::Review(3)));
        assert_eq!(Kind::Review(3).key(), "r3");
        assert_eq!(Kind::parse("c7"), Some(Kind::Chat(7)));
        for bad in [
            "",
            "w",
            "x1",
            "w01",
            "w1a",
            "w-1",
            "r 1",
            "wé",
            "w1234567890123",
        ] {
            assert_eq!(Kind::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn port_keys() {
        assert_eq!(port_key("p1.5173"), Some((1, 5173)));
        for bad in [
            "p1", "p1.", "p.5173", "p1.99999", "p01.80", "p1.+80", "w1.5173",
        ] {
            assert_eq!(port_key(bad), None, "{bad}");
        }
        assert_eq!(landing(Some("/a?b=1&c=2")), "/a?b=1&c=2");
        for away in [
            "//evil.example.com",
            "/\\evil.example.com",
            "https://evil.example.com",
            "",
        ] {
            assert_eq!(landing(Some(away)), "/", "{away}");
        }
    }

    #[test]
    fn who_sees_what() {
        let db = crate::db::open_memory();
        db.execute_batch(
            "INSERT INTO users (id, username, name, password, owner, created) VALUES
               (1, 'own', 'Own', 'x', 1, 0), (2, 'dev', 'Dev', 'x', 0, 0), (3, 'dev2', 'Dev2', 'x', 0, 0), (4, 'fl', 'FL', 'x', 0, 0);
             INSERT INTO projects (id, name, repo, branch, created, preview_command) VALUES (1, 'web', 'a/b', 'main', 0, 'npm run dev');",
        )
        .unwrap();
        let role = |b: &str| -> i64 {
            db.query_row("SELECT id FROM roles WHERE builtin = ?1", params![b], |r| {
                r.get(0)
            })
            .unwrap()
        };
        db.execute(
            "INSERT INTO members (project_id, user_id, role_id) VALUES (1, 2, ?1), (1, 3, ?1), (1, 4, ?2)",
            params![role("developer"), role("chat-only")],
        )
        .unwrap();
        db.execute_batch(
            "INSERT INTO workspaces (id, project_id, user_id, created, view) VALUES (10, 1, 2, 0, 1);
             INSERT INTO reviews (id, project_id, workspace_id, author_id, author, title, body, base, head, created, updated)
               VALUES (5, 1, 10, 2, 'Dev', 'Form', '', 'main', 'abc', 0, 0);",
        )
        .unwrap();
        let ok = |u: i64, k: Kind| may_see(&db, u, k).is_ok();
        // Your work: only you.
        assert!(ok(2, Kind::Work(10)));
        assert!(
            !ok(1, Kind::Work(10)),
            "not even the owner opens someone's work preview"
        );
        assert!(!ok(3, Kind::Work(10)));
        // A review: its author and people who see reviews.
        assert!(ok(2, Kind::Review(5)));
        assert!(ok(1, Kind::Review(5)));
        assert!(
            !ok(3, Kind::Review(5)),
            "another developer with folder rules doesn't see it"
        );
        assert!(!ok(4, Kind::Review(5)));
        assert_eq!(may_see(&db, 1, Kind::Review(5)).unwrap().port, DEFAULT_PORT);
        db.execute("UPDATE reviews SET state = 'merged' WHERE id = 5", [])
            .unwrap();
        assert!(!ok(1, Kind::Review(5)), "merged reviews have no preview");
        // The author leaves the project: their work preview goes with them.
        db.execute("DELETE FROM members WHERE user_id = 2", [])
            .unwrap();
        assert!(!ok(2, Kind::Work(10)));
    }
}
