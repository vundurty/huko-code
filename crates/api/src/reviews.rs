//! Reviews (M5): work sent from a workspace, looked at, and merged by a person.
//!
//! 1. *Send for review* (`POST /api/workspaces/{id}/send`): the runner runs
//!    the image's `send.sh` inside the member's workspace. It saves unsaved
//!    changes as a commit and prints the commits the server doesn't have as
//!    one git bundle. The API takes it into the project's bare repo, checking
//!    every object, and keeps it at `refs/reviews/<id>`. That's outside
//!    `refs/heads/`, so the sync with GitHub (which mirrors and prunes
//!    branches) never touches it, and workspaces don't clone it. Sending again
//!    from the same workspace updates its open review.
//! 2. People who may see the project look at the commits, the files and the
//!    diff, comment, approve or ask for changes.
//! 3. *Merge* (owner, or a role with the merge switch): the API fetches from
//!    GitHub, makes a merge commit in the bare repo (`git merge-tree`, no
//!    working copy), pushes it to GitHub with the project's deploy key, and
//!    only then moves the server's branch. If GitHub moved on in between, it
//!    fetches and tries once more. Always a merge commit, never a squash: the
//!    member's commits become part of main, so their next send carries only
//!    what's new.
//!
//! Nothing reaches main without a person pressing Merge.

use crate::auth::Me;
use crate::db::{Switches, audit, now};
use crate::git::{Merge, MergeCommit, MergeError, valid_sha};
use crate::{Err, Shared, err};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

type Res = Result<Json<Value>, Err>;

/// Most of a diff sent to the console at once.
const MAX_DIFF: usize = 1_500_000;
const MAX_TITLE: usize = 120;
const MAX_TEXT: usize = 5000;

fn db_err(e: rusqlite::Error) -> Err {
    err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())
}

/// What someone may do with a project's reviews.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Rights {
    pub view: bool,
    pub send: bool,
    pub merge: bool,
}

/// The owner may do everything. A member's role decides the rest. Until
/// folder rules (M4), only roles that see the whole project see reviews, and
/// chat-only members never see code.
pub fn rights(db: &Connection, user_id: i64, owner: bool, project_id: i64) -> Rights {
    if owner {
        return Rights {
            view: true,
            send: true,
            merge: true,
        };
    }
    let s: Option<String> = db
        .query_row(
            "SELECT r.switches FROM members m JOIN roles r ON r.id = m.role_id
             WHERE m.project_id = ?1 AND m.user_id = ?2",
            params![project_id, user_id],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or(None);
    let Some(s) = s else { return Rights::default() };
    let s: Switches = serde_json::from_str(&s).unwrap_or_default();
    // People with folder rules send from their view (views.rs) and see only
    // their own reviews; merging takes seeing the whole project.
    let view = s.see_all && !s.chat_only;
    Rights {
        view,
        // Chat-only members send from their chats.
        send: (s.editor || s.chat_only) && s.review,
        merge: view && s.merge,
    }
}

/// Whether someone is still on a project (any role). The person who sent a
/// review keeps seeing it only while they are.
pub(crate) fn on_project(db: &Connection, user_id: i64, project_id: i64) -> bool {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM members WHERE project_id = ?1 AND user_id = ?2)",
        params![project_id, user_id],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

struct Review {
    id: i64,
    project_id: i64,
    project: String,
    repo: String,
    workspace_id: Option<i64>,
    author_id: Option<i64>,
    author: String,
    title: String,
    body: String,
    base: String,
    head: String,
    state: String,
    created: i64,
    updated: i64,
    merged_by: Option<String>,
    merged_at: Option<i64>,
    merge_sha: Option<String>,
}

fn load(db: &Connection, id: i64) -> Result<Review, Err> {
    db.query_row(
        "SELECT r.id, r.project_id, p.name, p.repo, r.workspace_id, r.author_id, r.author, r.title, r.body,
                r.base, r.head, r.state, r.created, r.updated, r.merged_by, r.merged_at, r.merge_sha
         FROM reviews r JOIN projects p ON p.id = r.project_id WHERE r.id = ?1",
        params![id],
        |r| {
            Ok(Review {
                id: r.get(0)?,
                project_id: r.get(1)?,
                project: r.get(2)?,
                repo: r.get(3)?,
                workspace_id: r.get(4)?,
                author_id: r.get(5)?,
                author: r.get(6)?,
                title: r.get(7)?,
                body: r.get(8)?,
                base: r.get(9)?,
                head: r.get(10)?,
                state: r.get(11)?,
                created: r.get(12)?,
                updated: r.get(13)?,
                merged_by: r.get(14)?,
                merged_at: r.get(15)?,
                merge_sha: r.get(16)?,
            })
        },
    )
    .optional()
    .map_err(db_err)?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such review."))
}

/// The review, if I may see it, and what I may do with its project.
fn visible(db: &Connection, me: &Me, id: i64) -> Result<(Review, Rights), Err> {
    let r = load(db, id)?;
    let rights = rights(db, me.id, me.owner, r.project_id);
    // Authors see their own reviews, except chat-only members: a review is
    // code (its diff, its checks' output), and they never see code.
    let author = r.author_id == Some(me.id)
        && on_project(db, me.id, r.project_id)
        && crate::workspaces::may_have(db, me.id, r.project_id).is_ok_and(|o| !o.chat_only);
    if !rights.view && !author {
        return Err(err(StatusCode::NOT_FOUND, "No such review."));
    }
    Ok((r, rights))
}

fn event(db: &Connection, review: i64, me: &Me, kind: &str, text: &str, head: Option<&str>) {
    let _ = db.execute(
        "INSERT INTO review_events (review_id, at, user_id, user_name, kind, text, head) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![review, now(), me.id, me.name, kind, text, head],
    );
    let _ = db.execute(
        "UPDATE reviews SET updated = ?1 WHERE id = ?2",
        params![now(), review],
    );
}

fn clean_title(t: &str) -> Result<String, Err> {
    let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Give it a title: a few words on what it does.",
        ));
    }
    if t.chars().count() > MAX_TITLE {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Keep the title under 120 characters.",
        ));
    }
    Ok(t)
}

fn clean_text(t: &str) -> Result<String, Err> {
    let t = t.trim().replace('\r', "");
    if t.chars().count() > MAX_TEXT {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "That's too long: keep it under 5000 characters.",
        ));
    }
    Ok(t)
}

#[derive(Deserialize)]
pub struct SendBody {
    title: String,
    #[serde(default)]
    body: String,
}

/// Sends the work in my workspace for review, or updates its open review.
pub async fn send(
    State(app): State<Shared>,
    me: Me,
    Path(ws): Path<i64>,
    Json(b): Json<SendBody>,
) -> Res {
    send_work(&app, &me, ws, None, &b.title, &b.body).await
}

/// Sends the work in my workspace (the editor's checkout, or one chat's
/// worktree) for review, or updates the open review it sent before.
pub async fn send_work(
    app: &Shared,
    me: &Me,
    ws: i64,
    chat: Option<i64>,
    title: &str,
    body: &str,
) -> Res {
    let title = clean_title(title)?;
    let body = clean_text(body)?;
    let runner = crate::workspaces::runner(app)?;
    let (project_id, branch, open, from_view) = {
        let db = app.db();
        let (uid, pid, branch): (i64, i64, String) = db
            .query_row(
                "SELECT w.user_id, w.project_id, p.branch FROM workspaces w JOIN projects p ON p.id = w.project_id WHERE w.id = ?1",
                params![ws],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such workspace."))?;
        if uid != me.id {
            return Err(err(StatusCode::FORBIDDEN, "That isn't your workspace."));
        }
        let o = crate::workspaces::may_use(&db, ws).map_err(|m| err(StatusCode::FORBIDDEN, &m))?;
        if !rights(&db, me.id, me.owner, pid).send {
            return Err(err(
                StatusCode::FORBIDDEN,
                "Your role on this project doesn't include sending work for review.",
            ));
        }
        let open: Option<(i64, String)> = db
            .query_row(
                "SELECT id, head FROM reviews WHERE workspace_id = ?1 AND chat_id IS ?2 AND state = 'open' ORDER BY id DESC LIMIT 1",
                params![ws, chat],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        (pid, branch, open, o.view)
    };

    let bundle = runner
        .bundle(ws, &title, chat)
        .await
        .map_err(|m| err(StatusCode::CONFLICT, &m))?;
    let _lock = app.git_lock.lock().await;
    let head = app
        .git
        .take_bundle(project_id, &bundle)
        .await
        .map_err(|m| err(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
    // From a view, the work becomes one real commit (views.rs); a new one
    // each time, so "nothing new" means the same files on the same start.
    let head = if from_view {
        let real = crate::views::take(app, project_id, me, &head, &title)
            .await
            .map_err(|m| err(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
        if let Some((_, old)) = &open
            && same_work(app, project_id, old, &real).await
        {
            return Err(err(
                StatusCode::CONFLICT,
                "Nothing new since you last sent it.",
            ));
        }
        real
    } else {
        head
    };
    if open.as_ref().is_some_and(|(_, h)| *h == head) {
        return Err(err(
            StatusCode::CONFLICT,
            "Nothing new since you last sent it.",
        ));
    }
    if app
        .git
        .contains(project_id, &format!("refs/heads/{branch}"), &head)
        .await
    {
        return Err(err(
            StatusCode::CONFLICT,
            &format!("Everything here is already in {branch}."),
        ));
    }

    let id = {
        let db = app.db();
        match open {
            Some((id, _)) => {
                db.execute(
                "UPDATE reviews SET title = ?1, body = ?2, head = ?3, updated = ?4 WHERE id = ?5",
                params![title, body, head, now(), id],
            )
            .map_err(db_err)?;
                id
            }
            None => {
                db.execute(
                "INSERT INTO reviews (project_id, workspace_id, author_id, author, title, body, base, head, created, updated, chat_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10)",
                params![project_id, ws, me.id, me.name, title, body, branch, head, now(), chat],
            )
            .map_err(db_err)?;
                db.last_insert_rowid()
            }
        }
    };
    app.git
        .set_review_ref(project_id, id, &head)
        .await
        .map_err(|m| err(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    let db = app.db();
    let updated = open.is_some();
    event(
        &db,
        id,
        me,
        if updated { "updated" } else { "sent" },
        "",
        Some(&head),
    );
    let project: String = db
        .query_row(
            "SELECT name FROM projects WHERE id = ?1",
            params![project_id],
            |r| r.get(0),
        )
        .unwrap_or_default();
    audit(
        &db,
        Some(&me.name),
        if updated {
            "Updated work for review"
        } else {
            "Sent work for review"
        },
        &format!("{project}: #{id} {title}"),
    );
    drop(db);
    start_checks(app, id);
    Ok(Json(json!({ "id": id, "updated": updated })))
}

/// Whether two commits hold the same files on the same parent.
async fn same_work(app: &crate::App, project: i64, a: &str, b: &str) -> bool {
    let g = &app.git;
    let (ta, tb) = (g.tree_of(project, a).await, g.tree_of(project, b).await);
    let (pa, pb) = (
        g.rev(project, &format!("{a}^1")).await,
        g.rev(project, &format!("{b}^1")).await,
    );
    ta.is_some() && ta == tb && pa == pb
}

/// The open review my workspace last sent, so the editor can offer to update it.
pub async fn of_workspace(State(app): State<Shared>, me: Me, Path(ws): Path<i64>) -> Res {
    let db = app.db();
    let row: Option<(i64, String, String)> = db
        .query_row(
            "SELECT r.id, r.title, r.body FROM reviews r JOIN workspaces w ON w.id = r.workspace_id
             WHERE r.workspace_id = ?1 AND r.chat_id IS NULL AND w.user_id = ?2 AND r.state = 'open' ORDER BY r.id DESC LIMIT 1",
            params![ws, me.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db_err)?;
    Ok(Json(json!({
        "review": row.map(|(id, title, body)| json!({ "id": id, "title": title, "body": body })),
    })))
}

#[derive(Deserialize)]
pub struct ListQuery {
    state: Option<String>,
}

/// Reviews I may see, newest first, with how many are in each state.
pub async fn list(State(app): State<Shared>, me: Me, Query(q): Query<ListQuery>) -> Res {
    let want = q.state.unwrap_or_else(|| "open".into());
    let db = app.db();
    let mut stmt = db
        .prepare(
            "SELECT r.id, r.project_id, p.name, r.author_id, r.author, r.title, r.state, r.created, r.updated, r.base,
                    (SELECT count(*) FROM review_events e WHERE e.review_id = r.id AND e.kind = 'comment'),
                    (SELECT e.kind FROM review_events e WHERE e.review_id = r.id AND e.kind IN ('approved', 'changes')
                     ORDER BY e.id DESC LIMIT 1)
             FROM reviews r JOIN projects p ON p.id = r.project_id ORDER BY r.updated DESC LIMIT 1000",
        )
        .map_err(db_err)?;
    type Row = (
        i64,
        i64,
        String,
        Option<i64>,
        String,
        String,
        String,
        i64,
        i64,
        String,
        i64,
        Option<String>,
    );
    let rows: Vec<Row> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
                r.get(11)?,
            ))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    let mut seen: HashMap<i64, Rights> = HashMap::new();
    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut out = Vec::new();
    for (
        id,
        pid,
        project,
        author_id,
        author,
        title,
        state,
        created,
        updated,
        base,
        comments,
        verdict,
    ) in rows
    {
        let r = *seen
            .entry(pid)
            .or_insert_with(|| rights(&db, me.id, me.owner, pid));
        let mine = author_id == Some(me.id) && on_project(&db, me.id, pid);
        if !r.view && !mine {
            continue;
        }
        *counts.entry(state.clone()).or_default() += 1;
        if want != "all" && state != want {
            continue;
        }
        out.push(json!({
            "id": id, "project_id": pid, "project": project, "author": author, "mine": author_id == Some(me.id),
            "title": title, "state": state, "created": created, "updated": updated, "base": base,
            "comments": comments, "verdict": verdict,
        }));
    }
    Ok(Json(json!({
        "reviews": out,
        "counts": { "open": counts.get("open").copied().unwrap_or(0), "merged": counts.get("merged").copied().unwrap_or(0), "closed": counts.get("closed").copied().unwrap_or(0) },
    })))
}

/// Where a review's changes start: for a merged one, main just before the
/// merge; otherwise the last commit it shares with main.
async fn start_of(app: &crate::App, r: &Review) -> Option<String> {
    // Merged: where the work left the branch it joined, not the branch's
    // tip then. The tip may be ahead, with other people's changes (and
    // files someone with folder rules can't see) that this work never had.
    if r.state == "merged"
        && let Some(m) = r.merge_sha.as_deref().filter(|m| valid_sha(m))
    {
        return app
            .git
            .merge_base(r.project_id, &format!("{m}^1"), &r.head)
            .await;
    }
    app.git
        .merge_base(r.project_id, &format!("refs/heads/{}", r.base), &r.head)
        .await
}

/// One review: what's in it, what happened, and whether it merges cleanly.
pub async fn get(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let (r, rights) = visible(&app.db(), &me, id)?;
    let events: Vec<Value> = {
        let db = app.db();
        let mut q = db
            .prepare("SELECT id, at, user_name, kind, text, head FROM review_events WHERE review_id = ?1 ORDER BY id")
            .map_err(db_err)?;
        q.query_map(params![id], |e| {
            Ok(json!({
                "id": e.get::<_, i64>(0)?, "at": e.get::<_, i64>(1)?, "user": e.get::<_, String>(2)?,
                "kind": e.get::<_, String>(3)?, "text": e.get::<_, String>(4)?, "head": e.get::<_, Option<String>>(5)?,
            }))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect()
    };
    let from = start_of(&app, &r).await;
    let (commits, files) = match &from {
        Some(f) => (
            app.git
                .commits(r.project_id, f, &r.head)
                .await
                .unwrap_or_default(),
            app.git
                .files(r.project_id, f, &r.head)
                .await
                .unwrap_or_default(),
        ),
        None => (Vec::new(), Vec::new()),
    };
    let merge = if r.state != "open" {
        json!(null)
    } else {
        let base = format!("refs/heads/{}", r.base);
        if app.git.contains(r.project_id, &base, &r.head).await {
            json!({ "state": "already" })
        } else {
            match app.git.try_merge(r.project_id, &base, &r.head).await {
                Ok(Merge::Clean(_)) => json!({ "state": "clean" }),
                Ok(Merge::Conflicts(files)) => json!({ "state": "conflicts", "files": files }),
                Err(e) => json!({ "state": "unknown", "error": e }),
            }
        }
    };
    let mine = r.author_id == Some(me.id);
    let open = r.state == "open";
    let (command, check, has_preview) = {
        let db = app.db();
        (
            check_command(&db, r.project_id),
            latest_check(&db, r.id, &r.head),
            db.query_row(
                "SELECT coalesce(trim(preview_command), '') != '' FROM projects WHERE id = ?1",
                params![r.project_id],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false),
        )
    };
    Ok(Json(json!({
        "id": r.id, "project_id": r.project_id, "project": r.project, "repo": r.repo, "author": r.author, "mine": mine,
        "title": r.title, "body": r.body, "base": r.base, "head": r.head, "state": r.state,
        "created": r.created, "updated": r.updated,
        "merged_by": r.merged_by, "merged_at": r.merged_at, "merge_sha": r.merge_sha,
        "from_workspace": r.workspace_id.is_some(),
        "events": events, "commits": commits, "files": files, "merge": merge,
        "checks": check, "has_checks": command.is_some(),
        "can": {
            "preview": open && has_preview,
            "run_checks": open && command.is_some() && (mine || rights.merge),
            "read_log": rights.view,
            "merge": open && rights.merge,
            "approve": open && rights.merge && !mine,
            "comment": rights.view || mine,
            "close": open && (mine || rights.merge),
            "reopen": r.state == "closed" && (mine || rights.merge),
        },
    })))
}

/// The review's diff as text, cut off at 1.5 MB.
pub async fn diff(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let (r, _) = visible(&app.db(), &me, id)?;
    let from = start_of(&app, &r).await.ok_or_else(|| {
        err(
            StatusCode::CONFLICT,
            "This work no longer shares any history with the branch.",
        )
    })?;
    let (text, cut) = app
        .git
        .diff(r.project_id, &from, &r.head, MAX_DIFF)
        .await
        .map_err(|m| err(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(json!({ "diff": text, "cut": cut })))
}

#[derive(Deserialize)]
pub struct TextBody {
    #[serde(default)]
    text: String,
}

pub async fn comment(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Json(b): Json<TextBody>,
) -> Res {
    let text = clean_text(&b.text)?;
    if text.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Write something first."));
    }
    let db = app.db();
    visible(&db, &me, id)?;
    event(&db, id, &me, "comment", &text, None);
    Ok(Json(json!({ "ok": true })))
}

pub async fn approve(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Json(b): Json<TextBody>,
) -> Res {
    let text = clean_text(&b.text)?;
    let db = app.db();
    let (r, rights) = visible(&db, &me, id)?;
    if r.state != "open" || !rights.merge {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Only people who can merge can approve.",
        ));
    }
    if r.author_id == Some(me.id) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "You can't approve your own work.",
        ));
    }
    event(&db, id, &me, "approved", &text, Some(&r.head));
    Ok(Json(json!({ "ok": true })))
}

pub async fn changes(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Json(b): Json<TextBody>,
) -> Res {
    let text = clean_text(&b.text)?;
    if text.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Say what needs changing."));
    }
    let db = app.db();
    let (r, rights) = visible(&db, &me, id)?;
    if r.state != "open" || !rights.merge {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Only people who can merge can ask for changes.",
        ));
    }
    event(&db, id, &me, "changes", &text, Some(&r.head));
    Ok(Json(json!({ "ok": true })))
}

/// Closes it without merging, or opens it again.
pub async fn close(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    set_open(app, me, id, false)
}

pub async fn reopen(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    set_open(app, me, id, true)
}

fn set_open(app: Shared, me: Me, id: i64, open: bool) -> Res {
    let db = app.db();
    let (r, rights) = visible(&db, &me, id)?;
    if r.author_id != Some(me.id) && !rights.merge {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Only the person who sent it, or someone who can merge, can do that.",
        ));
    }
    let (from, to) = if open {
        ("closed", "open")
    } else {
        ("open", "closed")
    };
    if r.state != from {
        return Err(err(StatusCode::CONFLICT, &format!("It isn't {from}.")));
    }
    if open && let Some(ws) = r.workspace_id {
        // A workspace has one open review at a time.
        let other: bool = db
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM reviews WHERE workspace_id = ?1 AND state = 'open')",
                params![ws],
                |x| x.get(0),
            )
            .map_err(db_err)?;
        if other {
            return Err(err(
                StatusCode::CONFLICT,
                "That workspace has another review open. Close that one first.",
            ));
        }
    }
    db.execute(
        "UPDATE reviews SET state = ?1 WHERE id = ?2",
        params![to, id],
    )
    .map_err(db_err)?;
    event(
        &db,
        id,
        &me,
        if open { "reopened" } else { "closed" },
        "",
        None,
    );
    audit(
        &db,
        Some(&me.name),
        if open {
            "Reopened a review"
        } else {
            "Closed a review"
        },
        &format!("{}: #{id} {}", r.project, r.title),
    );
    Ok(Json(json!({ "ok": true })))
}

/// Merges into the project's branch and pushes to GitHub.
pub async fn merge(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let (r, rights) = visible(&app.db(), &me, id)?;
    if !rights.merge {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Your role on this project doesn't include merging.",
        ));
    }
    if r.state != "open" {
        return Err(err(
            StatusCode::CONFLICT,
            "Only open reviews can be merged.",
        ));
    }
    let _lock = app.git_lock.lock().await;
    let commit = MergeCommit {
        message: merge_message(&r, &me.name),
        name: me.name.clone(),
        email: format!("{}@users.code.local", me.username),
    };
    let mut tries = 0;
    let sha = loop {
        tries += 1;
        // Start from what GitHub has now.
        crate::projects::sync_one(&app, r.project_id).await;
        match app.git.merge(r.project_id, &r.base, &r.head, &commit).await {
            Ok(sha) => break sha,
            Err(MergeError::Moved) if tries < 2 => continue,
            Err(MergeError::Moved) => {
                return Err(err(
                    StatusCode::CONFLICT,
                    &format!(
                        "{} on GitHub keeps changing. Try again in a moment.",
                        r.base
                    ),
                ));
            }
            Err(MergeError::Already) => {
                return Err(err(
                    StatusCode::CONFLICT,
                    &format!(
                        "Everything in it is already in {}. Close the review.",
                        r.base
                    ),
                ));
            }
            Err(MergeError::Conflicts(files)) => {
                let list = files.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                return Err(err(
                    StatusCode::CONFLICT,
                    &format!(
                        "It clashes with changes made to {} since it was sent ({list}). The sender gets the latest from {} in their workspace, fixes the clashes and sends again.",
                        r.base, r.base
                    ),
                ));
            }
            Err(MergeError::Other(m)) => return Err(err(StatusCode::BAD_GATEWAY, &m)),
        }
    };
    let db = app.db();
    db.execute(
        "UPDATE reviews SET state = 'merged', merged_by = ?1, merged_at = ?2, merge_sha = ?3 WHERE id = ?4",
        params![me.name, now(), sha, id],
    )
    .map_err(db_err)?;
    event(&db, id, &me, "merged", "", Some(&sha));
    audit(
        &db,
        Some(&me.name),
        "Merged a review",
        &format!("{}: #{id} {} into {}", r.project, r.title, r.base),
    );
    drop(db);
    drop(_lock);
    let a = app.clone();
    let pid = r.project_id;
    tokio::spawn(async move { crate::views::refresh_project(&a, pid).await });
    Ok(Json(json!({ "ok": true, "sha": sha })))
}

fn merge_message(r: &Review, merger: &str) -> String {
    let mut m = format!("Merge review #{}: {}\n\n", r.id, r.title);
    if !r.body.is_empty() {
        m.push_str(&r.body);
        m.push_str("\n\n");
    }
    m.push_str(&format!(
        "Sent by {}, merged by {merger} in huko {{c}}ode.\n",
        r.author
    ));
    m
}

/// Longest a check may run.
const CHECK_MINUTES: u64 = 15;

fn check_command(db: &Connection, project: i64) -> Option<String> {
    db.query_row(
        "SELECT check_command FROM projects WHERE id = ?1",
        params![project],
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
    .filter(|c| !c.trim().is_empty())
}

/// The last check of a review, and whether it was for an older version.
fn latest_check(db: &Connection, review: i64, head: &str) -> Value {
    db.query_row(
        "SELECT id, head, state, started, finished, seconds, exit_code FROM checks WHERE review_id = ?1 ORDER BY id DESC LIMIT 1",
        params![review],
        |c| {
            let h: String = c.get(1)?;
            Ok(json!({
                "id": c.get::<_, i64>(0)?, "state": c.get::<_, String>(2)?, "started": c.get::<_, i64>(3)?,
                "finished": c.get::<_, Option<i64>>(4)?, "seconds": c.get::<_, Option<i64>>(5)?,
                "exit_code": c.get::<_, Option<i64>>(6)?, "old": h != head,
            }))
        },
    )
    .unwrap_or(Value::Null)
}

/// Runs the project's checks on a review's current commit, in the
/// background. Does nothing if the project has none, or the same commit is
/// already being checked.
pub fn start_checks(app: &Shared, review: i64) {
    if app.runner.is_none() {
        return;
    }
    let row = {
        let db = app.db();
        let found: Option<(i64, String, String)> = db
            .query_row(
                "SELECT project_id, head, state FROM reviews WHERE id = ?1",
                params![review],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .unwrap_or(None);
        let Some((project, head, state)) = found else {
            return;
        };
        let Some(command) = check_command(&db, project) else {
            return;
        };
        let running: bool = db
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM checks WHERE review_id = ?1 AND head = ?2 AND state = 'running')",
                params![review, head],
                |r| r.get(0),
            )
            .unwrap_or(true);
        if state != "open" || running {
            return;
        }
        if db
            .execute(
                "INSERT INTO checks (review_id, head, state, started) VALUES (?1, ?2, 'running', ?3)",
                params![review, head, now()],
            )
            .is_err()
        {
            return;
        }
        (db.last_insert_rowid(), project, head, command)
    };
    let (id, project, head, command) = row;
    let app = app.clone();
    tokio::spawn(async move {
        let Some(runner) = app.runner.as_ref() else {
            return;
        };
        let share = crate::server::share(&app.db());
        let res = runner
            .check(json!({
                "project_id": project, "review": review, "commit": head, "command": command, "minutes": CHECK_MINUTES,
                "share": share,
            }))
            .await;
        let (state, code, seconds, log) = match res {
            Err(e) => ("error", None, None, e),
            Ok(v) if v["busy"].as_bool() == Some(true) => (
                "error",
                None,
                None,
                v["why"].as_str().map(|w| format!("{w} Run the checks again then.")).unwrap_or_else(|| {
                    "The server was busy: all its workspace places are in use. Run the checks again when one is free.".to_string()
                }),
            ),
            Ok(v) => {
                let code = v["exit_code"].as_i64();
                let mut log = v["log"].as_str().unwrap_or("").to_string();
                let state = if v["timed_out"].as_bool() == Some(true) {
                    log.push_str(&format!("\n\nStopped: checks may take at most {CHECK_MINUTES} minutes."));
                    "failed"
                } else if code == Some(0) {
                    "passed"
                } else if code == Some(75) {
                    "error"
                } else {
                    "failed"
                };
                (state, code, v["seconds"].as_i64(), log)
            }
        };
        let _ = app.db().execute(
            "UPDATE checks SET state = ?1, exit_code = ?2, seconds = ?3, log = ?4, finished = ?5 WHERE id = ?6",
            params![state, code, seconds, log, now(), id],
        );
    });
}

/// Checks that were running when the server stopped won't finish.
pub fn interrupted_checks(db: &Connection) {
    let _ = db.execute(
        "UPDATE checks SET state = 'error', finished = ?1, log = 'Stopped: the server restarted while it ran. Run the checks again.' WHERE state = 'running'",
        params![now()],
    );
}

/// Runs the checks again on the review's current commit.
pub async fn run_checks(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    {
        let db = app.db();
        let (r, rights) = visible(&db, &me, id)?;
        if r.state != "open" || (r.author_id != Some(me.id) && !rights.merge) {
            return Err(err(
                StatusCode::FORBIDDEN,
                "Only the sender, or someone who can merge, can run the checks.",
            ));
        }
        if check_command(&db, r.project_id).is_none() {
            return Err(err(
                StatusCode::CONFLICT,
                "This project has no checks set up.",
            ));
        }
    }
    start_checks(&app, id);
    Ok(Json(json!({ "ok": true })))
}

/// What the last check printed.
pub async fn check_log(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let db = app.db();
    let (_, rights) = visible(&db, &me, id)?;
    // Checks run on the whole project, so what they print can show files
    // someone with folder rules can't see. They get the result, not the log.
    if !rights.view {
        return Err(err(
            StatusCode::FORBIDDEN,
            "The check log can show files outside your folders, so only people who see the whole project can read it.",
        ));
    }
    let log: Option<(String, String)> = db
        .query_row(
            "SELECT state, log FROM checks WHERE review_id = ?1 ORDER BY id DESC LIMIT 1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    let (state, log) = log.ok_or_else(|| err(StatusCode::NOT_FOUND, "No checks have run yet."))?;
    Ok(Json(json!({ "state": state, "log": log })))
}

#[derive(Deserialize)]
pub struct ChecksBody {
    #[serde(default)]
    command: String,
}

/// The owner sets a project's check command ("" for none).
pub async fn set_checks(
    State(app): State<Shared>,
    crate::auth::Owner(me): crate::auth::Owner,
    Path(project): Path<i64>,
    Json(b): Json<ChecksBody>,
) -> Res {
    let c = b.command.trim().replace('\r', "");
    if c.len() > 2000 || c.contains('\0') {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Keep the command under 2000 characters.",
        ));
    }
    let db = app.db();
    let n = db
        .execute(
            "UPDATE projects SET check_command = ?1 WHERE id = ?2",
            params![if c.is_empty() { None } else { Some(&c) }, project],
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
            "Turned checks off"
        } else {
            "Set the checks"
        },
        &name,
    );
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_does_what() {
        let db = crate::db::open_memory();
        db.execute_batch(
            "INSERT INTO users (id, username, name, password, owner, created) VALUES
               (1, 'own', 'Own', 'x', 1, 0), (2, 'mt', 'Mt', 'x', 0, 0), (3, 'dev', 'Dev', 'x', 0, 0),
               (4, 'chat', 'Chat', 'x', 0, 0), (5, 'out', 'Out', 'x', 0, 0);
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
            "INSERT INTO members (project_id, user_id, role_id) VALUES (1, 2, ?1), (1, 3, ?2), (1, 4, ?3)",
            params![role("maintainer"), role("developer"), role("chat-only")],
        )
        .unwrap();
        let all = Rights {
            view: true,
            send: true,
            merge: true,
        };
        assert_eq!(rights(&db, 1, true, 1), all);
        assert_eq!(rights(&db, 2, false, 1), all);
        // Developers see only some folders by default: they send from their
        // view and see their own reviews, nobody else's.
        assert_eq!(
            rights(&db, 3, false, 1),
            Rights {
                view: false,
                send: true,
                merge: false
            }
        );
        assert_eq!(
            rights(&db, 4, false, 1),
            Rights {
                view: false,
                send: true,
                merge: false
            }
        );
        assert_eq!(rights(&db, 5, false, 1), Rights::default());
        assert!(on_project(&db, 3, 1));
        assert!(!on_project(&db, 5, 1));
        // Authors open their own reviews; chat-only authors don't (a review is code).
        db.execute_batch(
            "INSERT INTO reviews (id, project_id, author_id, author, title, base, head, created, updated) VALUES
               (1, 1, 3, 'Dev', 'a', 'x', 'y', 0, 0), (2, 1, 4, 'Chat', 'b', 'x', 'y', 0, 0);",
        )
        .unwrap();
        let me = |id: i64| crate::auth::Me {
            id,
            name: String::new(),
            username: String::new(),
            owner: false,
            two_step: false,
        };
        assert!(visible(&db, &me(3), 1).is_ok());
        assert!(visible(&db, &me(3), 2).is_err());
        assert!(visible(&db, &me(4), 2).is_err());
    }

    #[test]
    fn titles() {
        assert_eq!(
            clean_title("  Add   a\nsign-up form ").unwrap(),
            "Add a sign-up form"
        );
        assert!(clean_title("   ").is_err());
        assert!(clean_title(&"x".repeat(121)).is_err());
        assert!(clean_text(&"x".repeat(5001)).is_err());
        assert_eq!(clean_text(" a\r\nb ").unwrap(), "a\nb");
    }
}
