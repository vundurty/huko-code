//! Projects from GitHub, and who sees which folders in them.

use crate::auth::{Me, Owner};
use crate::db::{Switches, audit, now};
use crate::git::{parse_repo, valid_branch};
use crate::rules::{Level, Rules, valid_path};
use crate::{Err, Shared, err};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

type Res = Result<Json<Value>, Err>;
/// name, repo, branch, last sync, last sync error.
type Project = (String, String, String, Option<i64>, Option<String>);

fn db_err(e: rusqlite::Error) -> Err {
    err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())
}

/// The owner sees every project; everyone else sees theirs, with their role.
pub async fn list(State(app): State<Shared>, me: Me) -> Res {
    let db = app.db();
    let sql = "SELECT p.id, p.name, p.repo, p.branch, p.synced, p.sync_error,
                      (SELECT count(*) FROM members WHERE project_id = p.id),
                      (SELECT r.name FROM members m JOIN roles r ON r.id = m.role_id WHERE m.project_id = p.id AND m.user_id = ?1),
                      coalesce(trim(p.preview_command), '') != ''
               FROM projects p
               WHERE ?2 OR EXISTS (SELECT 1 FROM members WHERE project_id = p.id AND user_id = ?1)
               ORDER BY p.name";
    let mut q = db.prepare(sql).map_err(db_err)?;
    let mut rows: Vec<Value> = q
        .query_map(params![me.id, me.owner], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "repo": r.get::<_, String>(2)?,
                "branch": r.get::<_, String>(3)?, "synced": r.get::<_, Option<i64>>(4)?,
                "sync_error": r.get::<_, Option<String>>(5)?, "members": r.get::<_, i64>(6)?,
                "my_role": r.get::<_, Option<String>>(7)?,
                "has_preview": r.get::<_, bool>(8)?,
            }))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    drop(q);
    // Whether each one opens in VS Code for me, and if not, why.
    for row in rows.iter_mut() {
        let id = row["id"].as_i64().unwrap_or(0);
        let why = crate::workspaces::may_open(&db, me.id, id).err();
        row["can_open"] = json!(why.is_none());
        row["why_not"] = json!(why);
        row["can_chat"] = json!(crate::workspaces::may_have(&db, me.id, id).is_ok());
    }
    Ok(Json(json!({ "projects": rows })))
}

/// Step 2 of adding a project: a new key for the owner to put on GitHub.
pub async fn draft_key(State(app): State<Shared>, _: Owner) -> Res {
    let draft = format!("draft-{}", &crate::auth::random_token()[..12]);
    let key = app
        .git
        .new_key(&draft, &format!("huko-code@{}", app.host))
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
    Ok(Json(json!({ "draft": draft, "public_key": key })))
}

fn valid_draft(d: &str) -> bool {
    d.strip_prefix("draft-")
        .is_some_and(|h| h.len() == 12 && h.chars().all(|c| c.is_ascii_hexdigit()))
}

#[derive(Deserialize)]
pub struct CheckBody {
    draft: String,
    repo: String,
}

pub async fn check(State(app): State<Shared>, _: Owner, Json(b): Json<CheckBody>) -> Res {
    let Some(repo) = parse_repo(&b.repo) else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "That doesn't look like a GitHub repository address.",
        ));
    };
    if !valid_draft(&b.draft) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Start again: the key is missing.",
        ));
    }
    let c = app.git.check(&b.draft, &repo).await;
    Ok(Json(json!({ "repo": repo, "check": c })))
}

#[derive(Deserialize)]
pub struct AddBody {
    draft: String,
    repo: String,
    name: String,
    branch: String,
}

pub async fn add(State(app): State<Shared>, Owner(me): Owner, Json(b): Json<AddBody>) -> Res {
    let Some(repo) = parse_repo(&b.repo) else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "That doesn't look like a GitHub repository address.",
        ));
    };
    let name = b.name.trim();
    if name.is_empty()
        || name.len() > 60
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_. ".contains(c))
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Project names use letters, digits, spaces, dots, dashes or underscores.",
        ));
    }
    if !valid_branch(b.branch.trim()) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "That branch name looks wrong.",
        ));
    }
    if !valid_draft(&b.draft) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Start again: the key is missing.",
        ));
    }
    let id = {
        let db = app.db();
        db.execute(
            "INSERT INTO projects (name, repo, branch, created) VALUES (?1, ?2, ?3, ?4)",
            params![name, repo, b.branch.trim(), now()],
        )
        .map_err(|_| err(StatusCode::CONFLICT, "A project with that name exists."))?;
        db.last_insert_rowid()
    };
    let key = id.to_string();
    let done = async {
        app.git
            .rename_key(&b.draft, &key)
            .await
            .map_err(|e| e.to_string())?;
        app.git.clone(&key, &repo, id).await?;
        let branch = b.branch.trim();
        if app
            .git
            .rev(id, &format!("refs/heads/{branch}"))
            .await
            .is_none()
        {
            let have = app.git.branches(id).await;
            if !have.is_empty() {
                return Err(format!(
                    "GitHub has no branch called {branch}. It has: {}.",
                    have.join(", ")
                ));
            }
            // An empty repository: give it a first commit to work from.
            app.git
                .first_commit(
                    id,
                    branch,
                    name,
                    &me.name,
                    &format!("{}@users.code.local", me.username),
                )
                .await?;
        }
        app.git.tree(id, branch).await.map(|_| ())
    }
    .await;
    if let Err(e) = done {
        let _ = app
            .db()
            .execute("DELETE FROM projects WHERE id = ?1", params![id]);
        // Keep the key under its draft name so "try again" still works.
        let _ = app.git.rename_key(&key, &b.draft).await;
        let _ = tokio::fs::remove_dir_all(app.git.repo(id)).await;
        return Err(err(
            StatusCode::BAD_GATEWAY,
            &format!("Couldn't import it: {e}"),
        ));
    }
    let db = app.db();
    let _ = db.execute(
        "UPDATE projects SET synced = ?1 WHERE id = ?2",
        params![now(), id],
    );
    audit(
        &db,
        Some(&me.name),
        "Added a project",
        &format!("{name} from github.com/{repo}"),
    );
    Ok(Json(json!({ "id": id })))
}

fn project(db: &Connection, id: i64) -> Result<Project, Err> {
    db.query_row(
        "SELECT name, repo, branch, synced, sync_error FROM projects WHERE id = ?1",
        params![id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )
    .optional()
    .map_err(db_err)?
    .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such project."))
}

/// A project with its members, its key, and its folders.
pub async fn get(State(app): State<Shared>, _: Owner, Path(id): Path<i64>) -> Res {
    let (name, repo, branch, synced, sync_error, members) = {
        let db = app.db();
        let (name, repo, branch, synced, sync_error) = project(&db, id)?;
        let mut q = db
            .prepare(
                "SELECT u.id, u.name, u.username, r.id, r.name, r.switches FROM members m
                 JOIN users u ON u.id = m.user_id JOIN roles r ON r.id = m.role_id
                 WHERE m.project_id = ?1 ORDER BY u.name",
            )
            .map_err(db_err)?;
        let members: Vec<Value> = q
            .query_map(params![id], |r| {
                let s: Switches = serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default();
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "username": r.get::<_, String>(2)?,
                    "role_id": r.get::<_, i64>(3)?, "role": r.get::<_, String>(4)?, "see_all": s.see_all, "chat_only": s.chat_only,
                }))
            })
            .map_err(db_err)?
            .filter_map(Result::ok)
            .collect();
        (name, repo, branch, synced, sync_error, members)
    };
    let (folders, files) = app.git.tree(id, &branch).await.unwrap_or_default();
    let key = app
        .git
        .public_key(&id.to_string())
        .await
        .unwrap_or_default();
    Ok(Json(json!({
        "id": id, "name": name, "repo": repo, "branch": branch, "synced": synced, "sync_error": sync_error,
        "public_key": key, "members": members, "folders": folders, "files": files,
        "check_command": app.db().query_row("SELECT check_command FROM projects WHERE id = ?1", params![id], |r| r.get::<_, Option<String>>(0)).ok().flatten(),
        "preview_command": app.db().query_row("SELECT preview_command FROM projects WHERE id = ?1", params![id], |r| r.get::<_, Option<String>>(0)).ok().flatten(),
        "preview_port": app.db().query_row("SELECT preview_port FROM projects WHERE id = ?1", params![id], |r| r.get::<_, i64>(0)).unwrap_or(crate::previews::DEFAULT_PORT),
    })))
}

pub async fn sync(State(app): State<Shared>, _: Owner, Path(id): Path<i64>) -> Res {
    project(&app.db(), id)?;
    sync_one(&app, id).await;
    crate::views::refresh_project(&app, id).await;
    let (_, _, _, synced, sync_error) = project(&app.db(), id)?;
    Ok(Json(json!({ "synced": synced, "sync_error": sync_error })))
}

pub async fn sync_one(app: &crate::App, id: i64) {
    let r = app.git.fetch(&id.to_string(), id).await;
    let db = app.db();
    let _ = match r {
        Ok(()) => db.execute(
            "UPDATE projects SET synced = ?1, sync_error = NULL WHERE id = ?2",
            params![now(), id],
        ),
        Err(e) => db.execute(
            "UPDATE projects SET sync_error = ?1 WHERE id = ?2",
            params![e, id],
        ),
    };
}

pub async fn remove(State(app): State<Shared>, Owner(me): Owner, Path(id): Path<i64>) -> Res {
    let name = project(&app.db(), id)?.0;
    app.db()
        .execute("DELETE FROM projects WHERE id = ?1", params![id])
        .map_err(db_err)?;
    app.git.remove(id).await;
    audit(
        &app.db(),
        Some(&me.name),
        "Removed a project",
        &format!("{name} (GitHub is untouched)"),
    );
    crate::workspaces::reconcile_soon(&app);
    Ok(Json(json!({ "ok": true })))
}

/// `user:<id>` or `role:<id>`.
fn subject(s: &str) -> Option<(&str, i64)> {
    let (kind, id) = s.split_once(':')?;
    matches!(kind, "user" | "role").then_some(())?;
    Some((kind, id.parse().ok()?))
}

fn load(db: &Connection, project: i64, subject: &str) -> Result<HashMap<String, Level>, Err> {
    let mut q = db
        .prepare("SELECT path, level FROM rules WHERE project_id = ?1 AND subject = ?2")
        .map_err(db_err)?;
    let rows = q
        .query_map(params![project, subject], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .filter_map(|(p, l)| Level::parse(&l).map(|l| (p, l)))
        .collect();
    Ok(rows)
}

#[derive(Deserialize)]
pub struct SubjectQuery {
    subject: String,
}

/// Who `subject` is on this project: their role's rules and default, their
/// own rules, and what each folder ends up as.
pub(crate) struct Scope {
    pub(crate) label: String,
    pub(crate) person: HashMap<String, Level>,
    pub(crate) role: HashMap<String, Level>,
    pub(crate) default: Level,
    pub(crate) switches: Switches,
}

pub(crate) fn scope(db: &Connection, project: i64, subj: &str) -> Result<Scope, Err> {
    let Some((kind, sid)) = subject(subj) else {
        return Err(err(StatusCode::BAD_REQUEST, "Pick a person or a role."));
    };
    let role_id: i64 = if kind == "role" {
        sid
    } else {
        db.query_row(
            "SELECT role_id FROM members WHERE project_id = ?1 AND user_id = ?2",
            params![project, sid],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "They aren't on this project."))?
    };
    let (rname, switches, default): (String, String, String) = db
        .query_row(
            "SELECT name, switches, default_level FROM roles WHERE id = ?1",
            params![role_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such role."))?;
    let label = if kind == "user" {
        let n: String = db
            .query_row("SELECT name FROM users WHERE id = ?1", params![sid], |r| {
                r.get(0)
            })
            .map_err(db_err)?;
        format!("{n} ({rname})")
    } else {
        format!("Everyone with the {rname} role")
    };
    Ok(Scope {
        label,
        person: if kind == "user" {
            load(db, project, subj)?
        } else {
            HashMap::new()
        },
        role: load(db, project, &format!("role:{role_id}"))?,
        default: Level::parse(&default).unwrap_or(Level::Hidden),
        switches: serde_json::from_str(&switches).unwrap_or_default(),
    })
}

pub async fn access(
    State(app): State<Shared>,
    _: Owner,
    Path(id): Path<i64>,
    Query(q): Query<SubjectQuery>,
) -> Res {
    let (branch, s) = {
        let db = app.db();
        let branch = project(&db, id)?.2;
        (branch, scope(&db, id, &q.subject)?)
    };
    let (folders, files) = app.git.tree(id, &branch).await.unwrap_or_default();
    let mine = if q.subject.starts_with("user:") {
        &s.person
    } else {
        &s.role
    };
    let rules = Rules {
        person: &s.person,
        role: &s.role,
        default: s.default,
    };
    let resolved: Vec<Value> = std::iter::once("/".to_string())
        .chain(folders)
        .map(|p| {
            let r = rules.resolve(&p);
            json!({ "path": p, "level": r.level, "from": r.from, "at": r.at, "own": mine.contains_key(&p) })
        })
        .collect();
    Ok(Json(json!({
        "subject": q.subject, "label": s.label, "default": s.default, "see_all": s.switches.see_all,
        "chat_only": s.switches.chat_only, "rules": mine,
        "role_rules": if q.subject.starts_with("user:") { s.role.clone() } else { HashMap::new() }, "folders": resolved, "files": files,
    })))
}

#[derive(Deserialize)]
pub struct RulesBody {
    subject: String,
    rules: HashMap<String, String>,
}

/// Replaces a person's or a role's folder rules on this project.
pub async fn set_access(
    State(app): State<Shared>,
    Owner(me): Owner,
    Path(id): Path<i64>,
    Json(b): Json<RulesBody>,
) -> Res {
    let mut parsed = Vec::new();
    for (p, l) in &b.rules {
        let Some(level) = Level::parse(l) else {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Levels are Hidden, Read or Edit.",
            ));
        };
        if !valid_path(p) {
            return Err(err(
                StatusCode::BAD_REQUEST,
                &format!("{p} isn't a folder path."),
            ));
        }
        parsed.push((p.clone(), level));
    }
    let mut db = app.db();
    let name = project(&db, id)?.0;
    let label = scope(&db, id, &b.subject)?.label;
    let tx = db.transaction().map_err(db_err)?;
    tx.execute(
        "DELETE FROM rules WHERE project_id = ?1 AND subject = ?2",
        params![id, b.subject],
    )
    .map_err(db_err)?;
    for (p, l) in &parsed {
        tx.execute(
            "INSERT INTO rules (project_id, subject, path, level) VALUES (?1, ?2, ?3, ?4)",
            params![id, b.subject, p, l.name()],
        )
        .map_err(db_err)?;
    }
    let summary: Vec<String> = parsed
        .iter()
        .map(|(p, l)| format!("{p} {}", l.name()))
        .collect();
    audit(
        &tx,
        Some(&me.name),
        "Changed folder access",
        &format!(
            "{label} on {name}: {}",
            if summary.is_empty() {
                "all follow the default".into()
            } else {
                summary.join(", ")
            }
        ),
    );
    tx.commit().map_err(db_err)?;
    drop(db);
    crate::workspaces::reconcile_soon(&app);
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subjects_and_drafts() {
        assert_eq!(subject("user:3"), Some(("user", 3)));
        assert_eq!(subject("role:12"), Some(("role", 12)));
        assert_eq!(subject("team:1"), None);
        assert_eq!(subject("user:x"), None);
        assert!(valid_draft("draft-0123456789ab"));
        assert!(!valid_draft("draft-../../etc"));
        assert!(!valid_draft("3"));
    }

    #[test]
    fn scope_follows_the_members_role() {
        let db = crate::db::open_memory();
        db.execute_batch(
            "INSERT INTO users (id, username, name, password, created) VALUES (7, 'ravi', 'Ravi', 'x', 0);
             INSERT INTO projects (id, name, repo, branch, created) VALUES (1, 'shop', 'a/b', 'main', 0);
             INSERT INTO members (project_id, user_id, role_id) SELECT 1, 7, id FROM roles WHERE builtin = 'developer';
             INSERT INTO rules (project_id, subject, path, level) SELECT 1, 'role:' || id, 'web/', 'Edit' FROM roles WHERE builtin = 'developer';
             INSERT INTO rules (project_id, subject, path, level) VALUES (1, 'user:7', 'docs/', 'Read');",
        )
        .unwrap();
        let s = scope(&db, 1, "user:7").unwrap();
        assert_eq!(s.label, "Ravi (Developer)");
        assert_eq!(s.default, Level::Hidden);
        let r = Rules {
            person: &s.person,
            role: &s.role,
            default: s.default,
        };
        assert_eq!(r.resolve("web/src/").level, Level::Edit);
        assert_eq!(r.resolve("docs/").level, Level::Read);
        assert_eq!(r.resolve("server/").level, Level::Hidden);
        assert!(scope(&db, 1, "user:99").is_err());
    }
}
