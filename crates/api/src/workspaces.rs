//! Workspaces: VS Code in the browser, one per member per project (M2).
//!
//! The API never touches Docker. It asks the runner (crates/runner) to start
//! and stop containers, and decides who may open what.
//!
//! Workspaces live at `https://<WS_HOST>/w/<id>/`, a different site from the
//! console, so nothing running in a workspace page can use the console's
//! login. Opening one works like this:
//! 1. The console asks `POST /api/projects/{id}/workspace`. The API checks the
//!    person may (owner, or a role with the editor and the whole project),
//!    asks the runner to start it, and returns a one-time link with a ticket
//!    that lasts five minutes.
//! 2. Every request to the workspace site goes through Caddy's forward_auth to
//!    `GET /api/ws/auth`. For the link, it swaps the ticket for a cookie on the
//!    workspace site (`hw`, a token whose hash is kept, like sessions). After
//!    that, each request is let through only if the cookie's person owns that
//!    workspace and is still allowed on its project, so removing someone or
//!    changing their role cuts them off at once.
//! 3. Every minute, and right after people or projects change, `reconcile`
//!    deletes workspaces whose person or project is gone and stops those whose
//!    person lost access.

use crate::auth::{Me, hash_token, random_token};
use crate::db::{Switches, audit, now};
use crate::{App, Err, Shared, err};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

const TICKET_SECS: i64 = 300;
const COOKIE_DAYS: i64 = 7;

/// How the API reaches the runner.
pub struct Runner {
    url: String,
    token: String,
    http: reqwest::Client,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Running {
    pub id: i64,
    pub running: bool,
    pub ready: bool,
    pub started: i64,
    pub memory_mb: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct RunnerList {
    pub workspaces: Vec<Running>,
    pub max: usize,
    idle_minutes: i64,
    /// Each workspace's and preview's memory limit (older runners: 0).
    #[serde(default)]
    pub workspace_memory_mb: i64,
    #[serde(default)]
    pub max_previews: usize,
    #[serde(default)]
    pub preview_memory_mb: i64,
}

impl Runner {
    pub fn from_env() -> Option<Runner> {
        let token = std::env::var("RUNNER_TOKEN")
            .ok()
            .filter(|t| t.len() >= 24)?;
        Some(Runner {
            url: std::env::var("RUNNER_URL").unwrap_or_else(|_| "http://runner:8070".into()),
            token,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .ok()?,
        })
    }

    pub(crate) async fn call(&self, path: &str, body: Option<Value>) -> Result<Value, String> {
        let url = format!("{}{path}", self.url);
        let req = match body {
            Some(b) => self.http.post(url).json(&b),
            None => self.http.get(url),
        };
        let res = req
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| "The workspace runner isn't answering.".to_string())?;
        let ok = res.status().is_success();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        if ok {
            Ok(v)
        } else {
            Err(v["error"]
                .as_str()
                .unwrap_or("The workspace runner refused.")
                .to_string())
        }
    }

    /// Runs "send for review" in workspace N and returns the git bundle it
    /// made, or why not in plain words.
    pub async fn bundle(&self, id: i64, title: &str, chat: Option<i64>) -> Result<Vec<u8>, String> {
        self.collect(id, json!({ "title": title, "chat": chat }))
            .await
    }

    /// A snapshot of workspace N (or one of its chats) for a preview,
    /// nothing committed there. Empty when it has nothing the server lacks.
    pub async fn snapshot(&self, id: i64, chat: Option<i64>) -> Result<Vec<u8>, String> {
        self.collect(id, json!({ "preview": true, "chat": chat }))
            .await
    }

    async fn collect(&self, id: i64, body: Value) -> Result<Vec<u8>, String> {
        let res = self
            .http
            .post(format!("{}/workspaces/{id}/bundle", self.url))
            .bearer_auth(&self.token)
            .json(&body)
            .timeout(Duration::from_secs(150))
            .send()
            .await
            .map_err(|_| "The workspace runner isn't answering.".to_string())?;
        if res.status().is_success() {
            return res
                .bytes()
                .await
                .map(|b| b.to_vec())
                .map_err(|e| e.to_string());
        }
        let v: Value = res.json().await.unwrap_or(Value::Null);
        Err(v["error"]
            .as_str()
            .unwrap_or("The workspace runner refused.")
            .to_string())
    }

    /// Starts a chat turn in workspace N and hands back the agent's stream
    /// (one JSON object a line, then the runner's `huko_exit` line).
    pub async fn chat(&self, id: i64, body: Value) -> Result<reqwest::Response, String> {
        let res = self
            .http
            .post(format!("{}/workspaces/{id}/chat", self.url))
            .bearer_auth(&self.token)
            .json(&body)
            .timeout(Duration::from_secs(20 * 60))
            .send()
            .await
            .map_err(|_| "The workspace runner isn't answering.".to_string())?;
        if res.status().is_success() {
            return Ok(res);
        }
        let v: Value = res.json().await.unwrap_or(Value::Null);
        Err(v["error"]
            .as_str()
            .unwrap_or("The workspace runner refused.")
            .to_string())
    }

    /// Runs a review's checks and waits for the result (a check may first
    /// wait for another to finish).
    pub async fn check(&self, body: Value) -> Result<Value, String> {
        let res = self
            .http
            .post(format!("{}/checks", self.url))
            .bearer_auth(&self.token)
            .json(&body)
            .timeout(Duration::from_secs(3600))
            .send()
            .await
            .map_err(|_| "The workspace runner isn't answering.".to_string())?;
        let ok = res.status().is_success();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        if ok {
            Ok(v)
        } else {
            Err(v["error"]
                .as_str()
                .unwrap_or("The workspace runner refused.")
                .to_string())
        }
    }

    pub(crate) async fn list(&self) -> Result<RunnerList, String> {
        let v = self.call("/workspaces", None).await?;
        serde_json::from_value(v).map_err(|e| e.to_string())
    }
}

pub fn runner(app: &App) -> Result<&Runner, Err> {
    app.runner.as_ref().ok_or_else(|| {
        err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Workspaces aren't set up on this server.",
        )
    })
}

fn db_err(e: rusqlite::Error) -> Err {
    err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())
}

/// What kind of workspace someone may have on a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Open {
    /// File downloads and uploads in the editor.
    pub files: bool,
    /// Made from their view repo, not the real one (views.rs).
    pub view: bool,
    /// VS Code. Chat-only members have a workspace with no editor: only
    /// chat turns run in it (chats.rs).
    pub editor: bool,
    pub chat_only: bool,
}

/// Whether someone may have VS Code on a project, and what kind of
/// workspace. `Err` carries the reason, in plain words.
pub fn may_open(db: &Connection, user_id: i64, project_id: i64) -> Result<Open, String> {
    let o = may_have(db, user_id, project_id)?;
    if !o.editor {
        return Err("Your role on this project doesn't include the editor.".into());
    }
    Ok(o)
}

/// Whether someone may have a workspace on a project at all: for VS Code
/// or for chat. `Err` carries the reason, in plain words.
pub fn may_have(db: &Connection, user_id: i64, project_id: i64) -> Result<Open, String> {
    let owner: bool = db
        .query_row(
            "SELECT owner FROM users WHERE id = ?1",
            params![user_id],
            |r| r.get(0),
        )
        .map_err(|_| "No such person.".to_string())?;
    if owner {
        return Ok(Open {
            files: true,
            view: false,
            editor: true,
            chat_only: false,
        });
    }
    let switches: Option<String> = db
        .query_row(
            "SELECT r.switches FROM members m JOIN roles r ON r.id = m.role_id
             WHERE m.project_id = ?1 AND m.user_id = ?2",
            params![project_id, user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(s) = switches else {
        return Err("You aren't on this project.".into());
    };
    let s: Switches = serde_json::from_str(&s).unwrap_or_default();
    // Chat-only agents work on the person's folder view, whatever else the
    // role says (user, 2026-12-23).
    if s.chat_only {
        return Ok(Open {
            files: false,
            view: true,
            editor: false,
            chat_only: true,
        });
    }
    if !s.editor {
        return Err("Your role on this project doesn't include the editor.".into());
    }
    Ok(Open {
        files: s.files,
        view: !s.see_all,
        editor: true,
        chat_only: false,
    })
}

/// Whether a workspace may be used now: its person may open the project, and
/// the workspace was made the way they open it now (from the real repo or
/// their view). `Err` says why not.
pub fn may_use(db: &Connection, ws: i64) -> Result<Open, String> {
    let (uid, pid, view): (i64, i64, bool) = db
        .query_row(
            "SELECT user_id, project_id, view FROM workspaces WHERE id = ?1",
            params![ws],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| "No such workspace.".to_string())?;
    let o = may_have(db, uid, pid)?;
    if o.view != view {
        return Err(CHANGED.into());
    }
    Ok(o)
}

const CHANGED: &str = "The folders you can see on this project changed, so this workspace has to start fresh. Delete it on the Workspaces page and open the project again. Work you haven't sent for review is lost with it.";

/// The workspace row for this person and project, made if needed.
fn ensure(db: &Connection, user_id: i64, project_id: i64, view: bool) -> rusqlite::Result<i64> {
    db.execute(
        "INSERT OR IGNORE INTO workspaces (project_id, user_id, created, view) VALUES (?1, ?2, ?3, ?4)",
        params![project_id, user_id, now(), view],
    )?;
    db.query_row(
        "SELECT id FROM workspaces WHERE project_id = ?1 AND user_id = ?2",
        params![project_id, user_id],
        |r| r.get(0),
    )
}

/// Starts (or wakes) my workspace on a project and returns a one-time link.
pub async fn open(
    State(app): State<Shared>,
    me: Me,
    Path(project_id): Path<i64>,
) -> Result<Json<Value>, Err> {
    let (id, project) = start_for(&app, &me, project_id, false).await?;
    let ticket = random_token();
    {
        let mut t = app.ws_tickets.lock().unwrap_or_else(|p| p.into_inner());
        let n = now();
        t.retain(|_, (_, _, exp)| *exp > n);
        t.insert(hash_token(&ticket), (me.id, id, n + TICKET_SECS));
    }
    let db = app.db();
    let _ = db.execute(
        "UPDATE workspaces SET last_opened = ?1 WHERE id = ?2",
        params![now(), id],
    );
    audit(&db, Some(&me.name), "Opened a workspace", &project);
    Ok(Json(json!({
        "id": id,
        "url": format!("https://{}/_auth?w={id}&t={ticket}", app.ws_host),
    })))
}

/// Makes sure my workspace on a project is running, starting it if needed,
/// and returns its id and the project's name. `chat`: for a chat (chat-only
/// members may), not VS Code (needs the editor).
pub async fn start_for(
    app: &App,
    me: &Me,
    project_id: i64,
    chat: bool,
) -> Result<(i64, String), Err> {
    let runner = runner(app)?;
    let (id, o, project, branch) = {
        let db = app.db();
        let (project, branch): (String, String) = db
            .query_row(
                "SELECT name, branch FROM projects WHERE id = ?1",
                params![project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such project."))?;
        let o = if chat {
            may_have(&db, me.id, project_id)
        } else {
            may_open(&db, me.id, project_id)
        }
        .map_err(|m| err(StatusCode::FORBIDDEN, &m))?;
        let id = ensure(&db, me.id, project_id, o.view).map_err(db_err)?;
        may_use(&db, id).map_err(|m| err(StatusCode::CONFLICT, &m))?;
        (id, o, project, branch)
    };
    // Already running: leave it be. A new AI token now would end the one
    // the running workspace holds.
    if runner
        .list()
        .await
        .is_ok_and(|l| l.workspaces.iter().any(|w| w.id == id && w.running))
    {
        return Ok((id, project));
    }
    // A new AI token each start; the old one ends here.
    let ai = crate::ai::workspace_ai(&app.db(), me.id, id).map_err(db_err)?;
    let files = o.files;
    // From a view: bring it up to date, and tell the editor which files are
    // read-only.
    let (view_of, readonly) = if o.view {
        let sha = crate::views::refresh(app, project_id, me.id)
            .await
            .map_err(|m| err(StatusCode::BAD_GATEWAY, &m))?;
        let paths = app
            .git
            .paths(project_id, &sha)
            .await
            .map_err(|m| err(StatusCode::BAD_GATEWAY, &m))?;
        let access = crate::views::access(&app.db(), me.id, project_id)
            .ok_or_else(|| err(StatusCode::FORBIDDEN, "You aren't on this project."))?;
        let (include, exclude) = access.readonly_globs(&paths);
        (
            Some(me.id),
            json!({ "include": include, "exclude": exclude }),
        )
    } else {
        (None, Value::Null)
    };
    let share = crate::server::share(&app.db());
    runner
        .call(
            &format!("/workspaces/{id}/start"),
            Some(json!({
                "project_id": project_id, "name": me.name, "username": me.username,
                "branch": branch, "console": format!("https://{}", app.host), "files": files,
                "ai": ai, "view_of": view_of, "readonly": readonly, "chat_only": o.chat_only,
                "share": share,
            })),
        )
        .await
        .map_err(|m| err(StatusCode::CONFLICT, &m))?;
    Ok((id, project))
}

/// Workspaces: mine, or every one for the owner, with what the runner says.
pub async fn list(State(app): State<Shared>, me: Me) -> Result<Json<Value>, Err> {
    let rows: Vec<(i64, i64, String, i64, String)> = {
        let db = app.db();
        let mut q = db
            .prepare(
                "SELECT w.id, p.id, p.name, u.id, u.name FROM workspaces w
                 JOIN projects p ON p.id = w.project_id JOIN users u ON u.id = w.user_id
                 WHERE ?1 OR w.user_id = ?2 ORDER BY p.name, u.name",
            )
            .map_err(db_err)?;
        q.query_map(params![me.owner, me.id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect()
    };
    let (live, max, idle): (HashMap<i64, Running>, usize, i64) = match &app.runner {
        Some(r) => match r.list().await {
            Ok(l) => (
                l.workspaces.into_iter().map(|w| (w.id, w)).collect(),
                l.max,
                l.idle_minutes,
            ),
            Err(_) => (HashMap::new(), 0, 0),
        },
        None => (HashMap::new(), 0, 0),
    };
    let out: Vec<Value> = rows
        .into_iter()
        .map(|(id, pid, pname, uid, uname)| {
            let l = live.get(&id);
            json!({
                "id": id, "project_id": pid, "project": pname, "user_id": uid, "user": uname,
                "mine": uid == me.id,
                "running": l.is_some_and(|l| l.running), "ready": l.is_some_and(|l| l.ready),
                "started": l.map(|l| l.started), "memory_mb": l.and_then(|l| l.memory_mb),
            })
        })
        .collect();
    // With a memory share, the share decides how many fit, not MAX_WORKSPACES (0 = no count).
    let shared = crate::server::share(&app.db())["memory_mb"]
        .as_i64()
        .unwrap_or(0)
        > 0;
    let max = if shared { 0 } else { max };
    Ok(Json(json!({
        "workspaces": out, "max": max, "idle_minutes": idle, "available": app.runner.is_some(),
    })))
}

fn owner_of(db: &Connection, id: i64) -> Result<(i64, String), Err> {
    db.query_row(
        "SELECT w.user_id, p.name FROM workspaces w JOIN projects p ON p.id = w.project_id WHERE w.id = ?1",
        params![id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(db_err)?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such workspace."))
}

/// Stops a workspace (its files stay). The owner can stop anyone's.
pub async fn stop(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
) -> Result<Json<Value>, Err> {
    let runner = runner(&app)?;
    let (uid, project) = owner_of(&app.db(), id)?;
    if uid != me.id && !me.owner {
        return Err(err(StatusCode::FORBIDDEN, "That isn't your workspace."));
    }
    runner
        .call(&format!("/workspaces/{id}/stop"), Some(json!({})))
        .await
        .map_err(|m| err(StatusCode::BAD_GATEWAY, &m))?;
    crate::ai::end_token(&app.db(), id);
    audit(&app.db(), Some(&me.name), "Stopped a workspace", &project);
    Ok(Json(json!({ "ok": true })))
}

/// Deletes the workspace and its files: a fresh clone next time.
pub async fn reset(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
) -> Result<Json<Value>, Err> {
    let runner = runner(&app)?;
    let (uid, project) = owner_of(&app.db(), id)?;
    if uid != me.id {
        return Err(err(StatusCode::FORBIDDEN, "That isn't your workspace."));
    }
    runner
        .call(&format!("/workspaces/{id}/delete"), Some(json!({})))
        .await
        .map_err(|m| err(StatusCode::BAD_GATEWAY, &m))?;
    let _ = runner
        .call(&format!("/previews/w{id}/delete"), Some(json!({})))
        .await;
    let pid: Option<i64> = app
        .db()
        .query_row(
            "SELECT project_id FROM workspaces WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .ok();
    if let Some(pid) = pid {
        let _one = app.views_lock.lock().await;
        app.git.remove_view(pid, uid).await;
    }
    let db = app.db();
    let _ = db.execute("DELETE FROM workspaces WHERE id = ?1", params![id]);
    audit(&db, Some(&me.name), "Deleted their workspace", &project);
    Ok(Json(json!({ "ok": true })))
}

/// Whether a workspace's VS Code (and the ports in it) is this person's to
/// open. Only for people with the editor: a chat-only member's workspace has
/// nothing to open, and they mustn't reach it anyway.
pub fn may_open_editor(db: &Connection, user_id: i64, ws: i64) -> bool {
    let owner: Option<i64> = db
        .query_row(
            "SELECT user_id FROM workspaces WHERE id = ?1",
            params![ws],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or(None);
    owner == Some(user_id) && may_use(db, ws).is_ok_and(|o| o.editor)
}

/// Caddy asks this before every request to the workspace site.
pub async fn auth(State(app): State<Shared>, headers: HeaderMap) -> Response {
    let uri = headers
        .get("x-forwarded-uri")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("/")
        .to_string();
    let console = format!("https://{}/", app.host);
    let to_console = || (StatusCode::FOUND, [(header::LOCATION, console.clone())]).into_response();

    // The one-time link from the console: swap the ticket for a cookie.
    if let Some(query) = uri.strip_prefix("/_auth?") {
        let q: HashMap<&str, &str> = query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .collect();
        let (Some(w), Some(t)) = (q.get("w").and_then(|w| w.parse::<i64>().ok()), q.get("t"))
        else {
            return to_console();
        };
        let found = app
            .ws_tickets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&hash_token(t))
            .filter(|(_, ws, exp)| *ws == w && *exp > now());
        let Some((user_id, ws, _)) = found else {
            return to_console();
        };
        let token = random_token();
        let _ = app.db().execute(
            "INSERT INTO ws_sessions (token, user_id, expires) VALUES (?1, ?2, ?3)",
            params![hash_token(&token), user_id, now() + COOKIE_DAYS * 86400],
        );
        let cookie = format!(
            "__Host-hw={token}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age={}",
            COOKIE_DAYS * 86400
        );
        return (
            StatusCode::FOUND,
            [
                (header::SET_COOKIE, cookie),
                (header::LOCATION, format!("/w/{ws}/")),
            ],
        )
            .into_response();
    }

    // Everything else must be under /w/<id>/, by the person it belongs to.
    let Some(rest) = uri.strip_prefix("/w/") else {
        return to_console();
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let Ok(id) = digits.parse::<i64>() else {
        return to_console();
    };
    let after = &rest[digits.len()..];
    let user = ws_user(&app, &headers);
    let allowed = user.is_some_and(|uid| may_open_editor(&app.db(), uid, id));
    if !allowed {
        // A page load goes back to the console; anything else just fails.
        let is_page = headers
            .get("x-forwarded-method")
            .is_some_and(|m| m == "GET")
            && !headers.contains_key(header::UPGRADE);
        return if is_page {
            to_console()
        } else {
            err(
                StatusCode::UNAUTHORIZED,
                "Open the workspace from the console.",
            )
            .into_response()
        };
    }
    if after.is_empty() || after.starts_with('?') {
        return (
            StatusCode::FOUND,
            [(header::LOCATION, format!("/w/{id}/{after}"))],
        )
            .into_response();
    }
    if !after.starts_with('/') {
        return err(StatusCode::NOT_FOUND, "No such page.").into_response();
    }
    // A port opened from VS Code (/proxy/5173/): the app gets the preview site,
    // where it sits at / and dev servers accept the host name. Under this
    // path its files (/src/main.js) and live reload would miss it. Only page
    // loads move; scripts calling a port keep working here.
    if is_page_load(&headers)
        && let Some((port, to)) = forwarded_port(after)
        && let Some(uid) = user
    {
        return (
            StatusCode::FOUND,
            [
                (
                    header::LOCATION,
                    crate::previews::port_link(&app, uid, id, port, &to),
                ),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
        )
            .into_response();
    }
    StatusCode::OK.into_response()
}

/// Whether a browser is opening this as a page (or in a frame).
fn is_page_load(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-method")
        .is_some_and(|m| m == "GET")
        && headers
            .get("sec-fetch-mode")
            .is_some_and(|m| m == "navigate")
}

/// The port and the path in the app, from `/proxy/<port>/<path>`.
fn forwarded_port(after: &str) -> Option<(u16, String)> {
    let rest = after
        .strip_prefix("/proxy/")
        .or_else(|| after.strip_prefix("/absproxy/"))?;
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let port = rest[..end].parse::<u16>().ok().filter(|p| *p > 0)?;
    let to = &rest[end..];
    let slash = if to.starts_with('/') { "" } else { "/" };
    Some((port, format!("{slash}{to}")))
}

fn ws_user(app: &App, headers: &HeaderMap) -> Option<i64> {
    let token = headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|c| c.trim().strip_prefix("__Host-hw="))?
        .to_string();
    app.db()
        .query_row(
            "SELECT user_id FROM ws_sessions WHERE token = ?1 AND expires > ?2",
            params![hash_token(&token), now()],
            |r| r.get(0),
        )
        .optional()
        .ok()?
}

/// Brings running workspaces in line with who's allowed: deletes the ones
/// whose person or project is gone, stops the ones whose person lost access.
pub async fn reconcile(app: &App) {
    let Some(runner) = &app.runner else { return };
    let Ok(l) = runner.list().await else { return };
    // A workspace that isn't running has no use for an AI token. Tokens from
    // the last two minutes are left alone: their workspace may still be starting.
    let running: Vec<String> = l
        .workspaces
        .iter()
        .filter(|w| w.running)
        .map(|w| w.id.to_string())
        .collect();
    let _ = app.db().execute(
        &format!(
            "DELETE FROM ai_tokens WHERE created < ?1 AND workspace_id NOT IN ({})",
            if running.is_empty() {
                "0".into()
            } else {
                running.join(",")
            }
        ),
        params![now() - 120],
    );
    for w in l.workspaces {
        let verdict = {
            let db = app.db();
            let row: Option<(i64, i64)> = db
                .query_row(
                    "SELECT user_id, project_id FROM workspaces WHERE id = ?1",
                    params![w.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .unwrap_or(None);
            match row {
                None => Some("delete"),
                Some(_) if w.running && may_use(&db, w.id).is_err() => Some("stop"),
                _ => None,
            }
        };
        if let Some(what) = verdict {
            let _ = runner
                .call(&format!("/workspaces/{}/{what}", w.id), Some(json!({})))
                .await;
        }
    }
    let _ = app
        .db()
        .execute("DELETE FROM ws_sessions WHERE expires < ?1", params![now()]);
}

/// Runs `reconcile` soon, without holding up the request that changed things.
/// Views follow too: roles, members and folder rules all change what
/// people see.
pub fn reconcile_soon(app: &Shared) {
    let a = app.clone();
    tokio::spawn(async move { reconcile(&a).await });
    crate::views::refresh_all_soon(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_ports() {
        let f = |s: &str| forwarded_port(s).map(|(p, t)| (p, t.to_string()));
        assert_eq!(f("/proxy/5173/"), Some((5173, "/".into())));
        assert_eq!(f("/proxy/5173"), Some((5173, "/".into())));
        assert_eq!(f("/proxy/3000/a/b?c=1"), Some((3000, "/a/b?c=1".into())));
        assert_eq!(f("/absproxy/3000?c=1"), Some((3000, "/?c=1".into())));
        for no in [
            "/",
            "/proxy/",
            "/proxy/x/",
            "/proxy/0/",
            "/proxy/99999/",
            "/static/proxy/1/",
        ] {
            assert_eq!(f(no), None, "{no}");
        }
    }

    #[test]
    fn who_may_open() {
        let db = crate::db::open_memory();
        db.execute_batch(
            "INSERT INTO users (id, username, name, password, owner, created) VALUES
               (1, 'own', 'Own', 'x', 1, 0), (2, 'dev', 'Dev', 'x', 0, 0), (3, 'fl', 'FL', 'x', 0, 0), (4, 'out', 'Out', 'x', 0, 0);
             INSERT INTO projects (id, name, repo, branch, created) VALUES (1, 'web', 'a/b', 'main', 0);",
        )
        .unwrap();
        let role = |b: &str| -> i64 {
            db.query_row("SELECT id FROM roles WHERE builtin = ?1", params![b], |r| {
                r.get(0)
            })
            .unwrap()
        };
        db.execute(
            "INSERT INTO members (project_id, user_id, role_id) VALUES (1, 2, ?1), (1, 3, ?2)",
            params![role("maintainer"), role("developer")],
        )
        .unwrap();
        let full = Open {
            files: true,
            view: false,
            editor: true,
            chat_only: false,
        };
        assert_eq!(may_open(&db, 1, 1), Ok(full));
        assert_eq!(may_open(&db, 2, 1), Ok(full));
        // Developers see only some folders by default: they work from a view.
        assert_eq!(may_open(&db, 3, 1).map(|o| o.view), Ok(true));
        assert!(may_open(&db, 4, 1).is_err());
        // Chat-only: a workspace for chats, from a view, but no editor.
        db.execute(
            "INSERT INTO members (project_id, user_id, role_id) VALUES (1, 4, ?1)",
            params![role("chat-only")],
        )
        .unwrap();
        assert!(may_open(&db, 4, 1).is_err());
        assert_eq!(
            may_have(&db, 4, 1),
            Ok(Open {
                files: false,
                view: true,
                editor: false,
                chat_only: true
            })
        );
        let c = ensure(&db, 4, 1, true).unwrap();
        assert!(may_use(&db, c).is_ok_and(|o| !o.editor));
        assert!(
            !may_open_editor(&db, 4, c),
            "chat-only: no editor, no ports"
        );
        let a = ensure(&db, 2, 1, false).unwrap();
        assert!(may_open_editor(&db, 2, a));
        assert!(!may_open_editor(&db, 1, a), "only its own person");
        assert_eq!(ensure(&db, 2, 1, false).unwrap(), a);
        assert!(may_use(&db, a).is_ok());
        // Made from a view, used as a maintainer: start fresh.
        let d = ensure(&db, 3, 1, true).unwrap();
        assert!(may_use(&db, d).is_ok());
        db.execute(
            "UPDATE members SET role_id = ?1 WHERE user_id = 3",
            params![role("maintainer")],
        )
        .unwrap();
        assert_eq!(may_use(&db, d), Err(CHANGED.to_string()));
    }
}
