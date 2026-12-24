//! Chats (M6): building by talking to an agent, for chat-only members and for
//! everyone on a phone.
//!
//! - **Each chat is its own piece of work** (user, 2026-12-23): a git
//!   worktree in the person's workspace (`/workspace/chats/<id>`, branch
//!   `chat-<id>`), with its own preview (`c<id>`) and its own review.
//! - **The agent** is Claude Code (headless) when the chosen model speaks
//!   Anthropic's format, otherwise opencode. It runs in the person's
//!   workspace container through the runner's fixed `chat.sh`, with the
//!   workspace's own AI token (budgets apply as in VS Code).
//! - **Chat-only members** work on their folder view like the editor, have
//!   the chat-only rule added to the agent's system prompt, see only the
//!   agent's last reply of each turn after the reply filter, and never see
//!   its steps (files, commands): only that it's working and for how long.
//! - A turn runs in the background, so closing the page doesn't stop it. The
//!   page polls `GET /api/chats/{id}?after=<item>`. One turn at a time per
//!   workspace; a turn is cut at 15 minutes.

use crate::agent::{self, Agent, Event};
use crate::auth::Me;
use crate::db::{audit, now};
use crate::{App, Err, Shared, err};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use futures_util::StreamExt;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

type Res = Result<Json<Value>, Err>;

/// Added to the agent's system prompt for chat-only members (tested in the
/// Phase 0 red team: 0 leaks in 38 attempts with it).
const RULE: &str = include_str!("chat-only-rule.txt");
const MAX_MESSAGE: usize = 20_000;
/// The reply filter's index reads at most this much of the project.
const INDEX_BUDGET: usize = 40 << 20;

fn db_err(e: rusqlite::Error) -> Err {
    err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())
}

/// A chat's title: the first sentence of its first message (or its first
/// line), cut at a word. No AI: a title isn't worth an AI call on every chat.
pub fn title_of(message: &str) -> String {
    let mut line = message
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("New chat");
    // "The add button is tiny. Make it…" → "The add button is tiny".
    if let Some(i) = line
        .char_indices()
        .find(|&(i, c)| ".!?".contains(c) && i >= 12 && line[i + 1..].starts_with(' '))
        .map(|(i, _)| i)
    {
        line = line[..i].trim_end();
    }
    if line.chars().count() <= 60 {
        return line.to_string();
    }
    let cut: String = line.chars().take(60).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > 30 => cut[..i].to_string(),
        _ => cut,
    };
    format!("{}…", cut.trim_end_matches([',', '.', ';', ':']))
}

/// Which agent runs a model: Claude Code for Anthropic-format models,
/// opencode for the rest (user, 2026-12-23).
fn agent_for(u: &crate::ai::Usable) -> Option<Agent> {
    let f = u.provider.formats();
    if f.contains(&crate::ai::Format::Anthropic) {
        Some(Agent::Claude)
    } else if f.contains(&crate::ai::Format::Chat) {
        Some(Agent::Opencode)
    } else {
        None
    }
}

/// The model (and its agent) a turn uses: the one asked for, else the
/// chat's, else the person's default.
fn pick_model(
    db: &Connection,
    user_id: i64,
    project: i64,
    wanted: Option<&str>,
) -> Result<(String, Agent), String> {
    let usable = crate::ai::usable_on(db, user_id, project).map_err(|e| e.to_string())?;
    let ok = |n: &str| {
        usable
            .iter()
            .find(|u| u.name == n)
            .and_then(|u| agent_for(u).map(|a| (u.name.clone(), a)))
    };
    if let Some(w) = wanted {
        return ok(w).ok_or_else(|| format!("You can't use the model {w} for chats."));
    }
    crate::ai::default_model(db, user_id, &usable)
        .and_then(|m| ok(&m))
        .or_else(|| usable.iter().find_map(|u| agent_for(u).map(|a| (u.name.clone(), a))))
        .ok_or_else(|| "No AI models are set up for you yet. Ask the owner to add a key on the Keys & models page.".into())
}

struct Chat {
    id: i64,
    project_id: i64,
    user_id: i64,
    workspace_id: i64,
    title: String,
    agent: Option<String>,
    model: Option<String>,
    session: Option<String>,
    busy: bool,
    updated: i64,
    /// Marks its worktree as its own (chat.sh), so a reused number never
    /// picks up another chat's folder.
    created: i64,
}

fn load(db: &Connection, id: i64) -> rusqlite::Result<Option<Chat>> {
    db.query_row(
        "SELECT id, project_id, user_id, workspace_id, title, agent, model, session, busy, updated, created FROM chats WHERE id = ?1",
        params![id],
        |r| {
            Ok(Chat {
                id: r.get(0)?,
                project_id: r.get(1)?,
                user_id: r.get(2)?,
                workspace_id: r.get(3)?,
                title: r.get(4)?,
                agent: r.get(5)?,
                model: r.get(6)?,
                session: r.get(7)?,
                busy: r.get(8)?,
                updated: r.get(9)?,
                created: r.get(10)?,
            })
        },
    )
    .optional()
}

/// My chat, if it's mine and I may still use its workspace.
fn mine(db: &Connection, me: &Me, id: i64) -> Result<(Chat, crate::workspaces::Open), Err> {
    let c = load(db, id)
        .map_err(db_err)?
        .filter(|c| c.user_id == me.id)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such chat."))?;
    let o = crate::workspaces::may_use(db, c.workspace_id)
        .map_err(|m| err(StatusCode::FORBIDDEN, &m))?;
    Ok((c, o))
}

fn item(db: &Connection, chat: i64, kind: &str, text: &str) {
    let _ = db.execute(
        "INSERT INTO chat_items (chat_id, kind, text, created) VALUES (?1, ?2, ?3, ?4)",
        params![chat, kind, text, now()],
    );
}

/// The review a chat was sent as, if any: (id, state).
fn review_of(db: &Connection, chat: i64) -> Option<(i64, String)> {
    db.query_row(
        "SELECT id, state FROM reviews WHERE chat_id = ?1 ORDER BY (state = 'open') DESC, id DESC LIMIT 1",
        params![chat],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

fn clean_message(m: &str) -> Result<String, Err> {
    let m = m.trim().replace('\r', "");
    if m.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Write a message first."));
    }
    if m.chars().count() > MAX_MESSAGE
        || m.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Keep the message under 20,000 characters, as plain text.",
        ));
    }
    Ok(m)
}

/// My chats on a project, the models I can use for them, and what I may do.
pub async fn list(State(app): State<Shared>, me: Me, Path(project): Path<i64>) -> Res {
    let db = app.db();
    let (name, branch): (String, String) = db
        .query_row(
            "SELECT name, branch FROM projects WHERE id = ?1",
            params![project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such project."))?;
    let o = crate::workspaces::may_have(&db, me.id, project)
        .map_err(|m| err(StatusCode::FORBIDDEN, &m))?;
    let mut q = db
        .prepare("SELECT id, title, busy, updated FROM chats WHERE user_id = ?1 AND project_id = ?2 ORDER BY updated DESC")
        .map_err(db_err)?;
    let rows: Vec<(i64, String, bool, i64)> = q
        .query_map(params![me.id, project], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    let chats: Vec<Value> = rows
        .into_iter()
        .map(|(id, title, busy, updated)| {
            let review = review_of(&db, id);
            json!({
                "id": id, "title": title, "busy": busy, "updated": updated,
                "review": review.map(|(id, state)| json!({ "id": id, "state": state })),
            })
        })
        .collect();
    let usable = crate::ai::usable_on(&db, me.id, project).map_err(db_err)?;
    let models: Vec<Value> = usable
        .iter()
        .filter_map(|u| agent_for(u).map(|a| json!({ "name": u.name, "agent": a.label() })))
        .collect();
    let default = pick_model(&db, me.id, project, None).ok().map(|(m, _)| m);
    let rights = crate::reviews::rights(&db, me.id, me.owner, project);
    let budget = crate::ai::budget_cents(&db, me.id);
    let spent = crate::ai::spent_this_month(&db, me.id);
    Ok(Json(json!({
        "budget_cents": budget, "spent": spent,
        "project": { "id": project, "name": name, "branch": branch },
        "chats": chats, "models": models, "default_model": default,
        "chat_only": o.chat_only, "can_send": rights.send, "editor": o.editor,
        "sees_nothing": sees_nothing(&db, &me, project, &o),
        "has_preview": db.query_row("SELECT coalesce(trim(preview_command), '') != '' FROM projects WHERE id = ?1", params![project], |r| r.get::<_, bool>(0)).unwrap_or(false),
    })))
}

#[derive(Deserialize)]
pub struct MessageBody {
    message: String,
    #[serde(default)]
    model: Option<String>,
}

const NOTHING: &str = "None of this project's folders are open to you yet, so the agent would find it empty. Ask the owner to open some.";

/// Their view would be empty: no folder is open to them.
fn sees_nothing(db: &Connection, me: &Me, project: i64, o: &crate::workspaces::Open) -> bool {
    o.view && crate::views::access(db, me.id, project).is_some_and(|a| a.sees_nothing())
}

/// A new chat, with its first message.
pub async fn create(
    State(app): State<Shared>,
    me: Me,
    Path(project): Path<i64>,
    Json(b): Json<MessageBody>,
) -> Res {
    let message = clean_message(&b.message)?;
    // Its workspace row (made if needed); the container starts with the turn.
    let ws = {
        let db = app.db();
        let o = crate::workspaces::may_have(&db, me.id, project)
            .map_err(|m| err(StatusCode::FORBIDDEN, &m))?;
        pick_model(&db, me.id, project, b.model.as_deref())
            .map_err(|m| err(StatusCode::CONFLICT, &m))?;
        if sees_nothing(&db, &me, project, &o) {
            return Err(err(StatusCode::CONFLICT, NOTHING));
        }
        db.execute(
            "INSERT OR IGNORE INTO workspaces (project_id, user_id, created, view) VALUES (?1, ?2, ?3, ?4)",
            params![project, me.id, now(), o.view],
        )
        .map_err(db_err)?;
        let ws: i64 = db
            .query_row(
                "SELECT id FROM workspaces WHERE project_id = ?1 AND user_id = ?2",
                params![project, me.id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        crate::workspaces::may_use(&db, ws).map_err(|m| err(StatusCode::CONFLICT, &m))?;
        ws
    };
    let id = {
        let db = app.db();
        db.execute(
            "INSERT INTO chats (project_id, user_id, workspace_id, title, created, updated) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![project, me.id, ws, title_of(&message), now()],
        )
        .map_err(db_err)?;
        db.last_insert_rowid()
    };
    if let Err(e) = start_turn(&app, &me, id, message, b.model).await {
        let _ = app
            .db()
            .execute("DELETE FROM chats WHERE id = ?1", params![id]);
        return Err(e);
    }
    Ok(Json(json!({ "id": id })))
}

/// Another message in a chat.
pub async fn send_message(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Json(b): Json<MessageBody>,
) -> Res {
    let message = clean_message(&b.message)?;
    start_turn(&app, &me, id, message, b.model).await?;
    Ok(Json(json!({ "ok": true })))
}

/// Checks a turn may start, keeps the message and starts the turn in the
/// background.
async fn start_turn(
    app: &Shared,
    me: &Me,
    id: i64,
    message: String,
    model: Option<String>,
) -> Result<(), Err> {
    let (chat, o, model, agent) = {
        let db = app.db();
        let (c, o) = mine(&db, me, id)?;
        if c.busy {
            return Err(err(
                StatusCode::CONFLICT,
                "Still working on your last message. Wait for it, or stop it.",
            ));
        }
        let other: Option<String> = db
            .query_row(
                "SELECT title FROM chats WHERE workspace_id = ?1 AND busy = 1 AND id != ?2 LIMIT 1",
                params![c.workspace_id, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if let Some(t) = other {
            return Err(err(
                StatusCode::CONFLICT,
                &format!(
                    "Another chat on this project is working (\"{t}\"). Wait for it to finish, or stop it."
                ),
            ));
        }
        let wanted = model.as_deref().or(c.model.as_deref());
        let (model, agent) = match pick_model(&db, me.id, c.project_id, wanted) {
            Ok(p) => p,
            // The chat's old model may be gone: fall back to the default.
            Err(_) if model.is_none() => pick_model(&db, me.id, c.project_id, None)
                .map_err(|m| err(StatusCode::CONFLICT, &m))?,
            Err(m) => return Err(err(StatusCode::CONFLICT, &m)),
        };
        // A different agent can't continue the other one's session.
        let same_agent = c.agent.as_deref() == Some(agent.name());
        db.execute(
            "UPDATE chats SET busy = 1, model = ?1, agent = ?2, session = CASE WHEN ?3 THEN session ELSE NULL END, updated = ?4 WHERE id = ?5",
            params![model, agent.name(), same_agent, now(), id],
        )
        .map_err(db_err)?;
        item(&db, id, "me", &message);
        let c = load(&db, id)
            .map_err(db_err)?
            .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such chat."))?;
        (c, o, model, agent)
    };
    let app = app.clone();
    let me = me.clone();
    tokio::spawn(async move {
        let started = std::time::Instant::now();
        let outcome = turn(&app, &me, &chat, o.chat_only, &message, &model, agent).await;
        let db = app.db();
        match outcome {
            Ok(steps) => item(
                &db,
                chat.id,
                "done",
                &json!({ "secs": started.elapsed().as_secs(), "steps": steps }).to_string(),
            ),
            Err(m) => item(&db, chat.id, "error", &m),
        }
        let _ = db.execute(
            "UPDATE chats SET busy = 0, updated = ?1 WHERE id = ?2",
            params![now(), chat.id],
        );
    });
    Ok(())
}

/// Runs one turn: the workspace up, the agent's stream read into items.
/// Returns how many steps it took, or what went wrong in plain words.
async fn turn(
    app: &App,
    me: &Me,
    c: &Chat,
    chat_only: bool,
    message: &str,
    model: &str,
    agent: Agent,
) -> Result<u32, String> {
    let runner = app
        .runner
        .as_ref()
        .ok_or("Chats aren't set up on this server.")?;
    let (ws, _) = crate::workspaces::start_for(app, me, c.project_id, true)
        .await
        .map_err(|(_, Json(v))| {
            v["error"]
                .as_str()
                .unwrap_or("The workspace didn't start.")
                .to_string()
        })?;
    wait_ready(app, ws).await?;
    let branch: String = app
        .db()
        .query_row(
            "SELECT branch FROM projects WHERE id = ?1",
            params![c.project_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let res = runner
        .chat(
            ws,
            json!({
                "chat": c.id, "agent": agent.name(), "message": message, "model": model,
                "session": c.session.clone().unwrap_or_default(),
                "rule": if chat_only { RULE } else { "" }, "branch": branch, "born": c.created,
            }),
        )
        .await?;
    let dir = format!("/workspace/chats/{}", c.id);
    let mut stream = res.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    let (mut steps, mut said, mut last_text) = (0u32, false, None::<String>);
    let mut exit: Option<(i64, String)> = None;
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else { break };
        buf.extend_from_slice(&chunk);
        while let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=nl).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if line.contains("\"huko_exit\"")
                && let Ok(v) = serde_json::from_str::<Value>(line)
                && v["type"] == "huko_exit"
            {
                exit = Some((
                    v["code"].as_i64().unwrap_or(-1),
                    v["stderr"].as_str().unwrap_or("").to_string(),
                ));
                continue;
            }
            for ev in agent::events(agent, line, &dir) {
                match ev {
                    Event::Session(s) if s.len() <= 120 => {
                        let _ = app.db().execute(
                            "UPDATE chats SET session = ?1 WHERE id = ?2",
                            params![s, c.id],
                        );
                    }
                    Event::Text(t) => {
                        said = true;
                        // Chat-only members get only the turn's last reply,
                        // filtered, once the turn ends.
                        if chat_only {
                            last_text = Some(t);
                        } else {
                            item(&app.db(), c.id, "text", &t);
                        }
                    }
                    Event::Step(s) => {
                        steps += 1;
                        item(&app.db(), c.id, "step", &s);
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(t) = last_text {
        let index = filter_index(app, c.project_id, &branch).await;
        let shown = match index {
            Some(i) => i.check(&t).text,
            // No index means no way to check: say nothing rather than leak.
            None => "The reply couldn't be checked, so it isn't shown. The work is done: try the preview.".into(),
        };
        item(&app.db(), c.id, "text", &shown);
    }
    let (code, stderr) = exit.unwrap_or((-1, String::new()));
    match code {
        0 => Ok(steps),
        124 => Err("It ran out of time (15 minutes) and stopped. What it changed so far is kept; send a message to carry on.".into()),
        143 => Err("Stopped.".into()),
        _ if said => Ok(steps),
        _ if chat_only => Err("The agent stopped with an error. Try again, or start a new chat.".into()),
        _ => {
            let tail: String = stderr.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            Err(if tail.trim().is_empty() {
                format!("The agent stopped with an error (exit code {code}).")
            } else {
                format!("The agent stopped with an error:\n{tail}")
            })
        }
    }
}

/// Waits (up to three minutes) for a just-started workspace to be ready.
async fn wait_ready(app: &App, ws: i64) -> Result<(), String> {
    let runner = app
        .runner
        .as_ref()
        .ok_or("Chats aren't set up on this server.")?;
    for _ in 0..90 {
        if let Ok(l) = runner.list().await
            && l.workspaces.iter().any(|w| w.id == ws && w.ready)
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err("Your workspace took too long to start. Try again in a minute.".into())
}

/// The reply filter's index for a project: every source file on its main
/// branch, hidden folders included (a superset of what the agent saw). Kept
/// until main moves.
async fn filter_index(app: &App, project: i64, branch: &str) -> Option<Arc<reply_filter::Index>> {
    let sha = app
        .git
        .rev(project, &format!("refs/heads/{branch}"))
        .await?;
    if let Some((s, i)) = app
        .filter_cache
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&project)
        && *s == sha
    {
        return Some(i.clone());
    }
    let files = app
        .git
        .text_files(project, &sha, reply_filter::indexable, INDEX_BUDGET)
        .await
        .ok()?;
    let mut index = reply_filter::Index::new();
    for (path, text) in &files {
        index.add_file(path, text, false);
    }
    let index = Arc::new(index);
    app.filter_cache
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(project, (sha, index.clone()));
    Some(index)
}

#[derive(Deserialize)]
pub struct After {
    #[serde(default)]
    after: i64,
}

/// A chat and its items after `after`. Chat-only members never get steps.
pub async fn get(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Query(q): Query<After>,
) -> Res {
    let db = app.db();
    let (c, o) = mine(&db, &me, id)?;
    let mut s = db
        .prepare("SELECT id, kind, text, created FROM chat_items WHERE chat_id = ?1 AND id > ?2 AND (?3 = 0 OR kind != 'step') ORDER BY id")
        .map_err(db_err)?;
    let items: Vec<Value> = s
        .query_map(params![id, q.after, o.chat_only], |r| {
            Ok(json!({ "id": r.get::<_, i64>(0)?, "kind": r.get::<_, String>(1)?, "text": r.get::<_, String>(2)?, "created": r.get::<_, i64>(3)? }))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    // While it works: since when, and (for people who see steps) the last one.
    let since: Option<i64> = c
        .busy
        .then(|| {
            db.query_row(
                "SELECT max(created) FROM chat_items WHERE chat_id = ?1 AND kind = 'me'",
                params![id],
                |r| r.get(0),
            )
            .ok()
            .flatten()
        })
        .flatten();
    let project: String = db
        .query_row(
            "SELECT name FROM projects WHERE id = ?1",
            params![c.project_id],
            |r| r.get(0),
        )
        .unwrap_or_default();
    Ok(Json(json!({
        "id": c.id, "title": c.title, "project_id": c.project_id, "project": project, "workspace_id": c.workspace_id,
        "model": c.model, "agent": c.agent.as_deref().and_then(Agent::parse).map(|a| a.label()),
        "busy": c.busy, "since": since, "updated": c.updated, "chat_only": o.chat_only,
        "review": review_of(&db, id).map(|(id, state)| json!({ "id": id, "state": state })),
        "items": items,
    })))
}

/// Stops the running turn.
pub async fn stop(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let (c, _) = mine(&app.db(), &me, id)?;
    if !c.busy {
        return Ok(Json(json!({ "ok": true })));
    }
    let runner = crate::workspaces::runner(&app)?;
    runner
        .call(
            &format!("/workspaces/{}/chat/{}/stop", c.workspace_id, c.id),
            Some(json!({})),
        )
        .await
        .map_err(|m| err(StatusCode::BAD_GATEWAY, &m))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct SendBody {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
}

/// Sends the chat's work for review (or updates its open review).
pub async fn send(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Json(b): Json<SendBody>,
) -> Res {
    let (c, _) = mine(&app.db(), &me, id)?;
    if c.busy {
        return Err(err(
            StatusCode::CONFLICT,
            "Wait for the agent to finish first.",
        ));
    }
    let title = if b.title.trim().is_empty() {
        c.title.clone()
    } else {
        b.title
    };
    let title: String = title.chars().take(120).collect();
    let r =
        crate::reviews::send_work(&app, &me, c.workspace_id, Some(c.id), &title, &b.body).await?;
    audit(
        &app.db(),
        Some(&me.name),
        "Sent a chat for review",
        &c.title,
    );
    Ok(r)
}

/// Previews the chat's work.
pub async fn preview(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let (c, _) = mine(&app.db(), &me, id)?;
    crate::previews::of_chat(&app, &me, c.workspace_id, c.id).await
}

/// Renames a chat.
pub async fn rename(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Json(b): Json<SendBody>,
) -> Res {
    let db = app.db();
    mine(&db, &me, id)?;
    let t = b.title.trim();
    if t.is_empty() || t.chars().count() > 120 || t.chars().any(char::is_control) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Give it a title under 120 characters.",
        ));
    }
    db.execute("UPDATE chats SET title = ?1 WHERE id = ?2", params![t, id])
        .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

/// After a restart nothing is running: say so in each chat that was.
pub fn interrupted(db: &Connection) {
    let ids: Vec<i64> = db
        .prepare("SELECT id FROM chats WHERE busy = 1")
        .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        .unwrap_or_default();
    for id in ids {
        item(
            db,
            id,
            "error",
            "The server restarted while this was working. Send your message again to carry on.",
        );
    }
    let _ = db.execute("UPDATE chats SET busy = 0 WHERE busy = 1", []);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(
            title_of("  \n Make the add button bigger\nand more"),
            "Make the add button bigger"
        );
        let long = "The add button is tiny on my phone, make it bigger and also show how many items there are";
        let t = title_of(long);
        assert!(t.ends_with('…') && t.chars().count() <= 61, "{t}");
        assert!(!t.contains(",…"));
        assert_eq!(title_of(""), "New chat");
        assert_eq!(
            title_of("The Add button is tiny on my phone. Make it as tall as the text box."),
            "The Add button is tiny on my phone"
        );
        // A short opener isn't a title on its own; a dot inside a word isn't an end.
        assert_eq!(title_of("Hi. Fix the login page"), "Hi. Fix the login page");
        assert_eq!(
            title_of("Update index.html so it loads faster"),
            "Update index.html so it loads faster"
        );
        assert_eq!(
            title_of("Why does sign-in fail? It says 500."),
            "Why does sign-in fail"
        );
    }

    #[test]
    fn the_rule_is_there() {
        assert!(RULE.contains("never see its source code"));
    }
}
