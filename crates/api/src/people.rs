//! People, invites and roles. Owner only for now; maintainers who can manage
//! their own projects' people come later.

use crate::auth::{INVITE_DAYS, Owner, hash_token, random_token, valid_name};
use crate::db::{Switches, audit, now};
use crate::rules::Level;
use crate::{Err, Shared, err};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

type Res = Result<Json<Value>, Err>;

fn db_err(e: rusqlite::Error) -> Err {
    err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())
}

pub async fn list(State(app): State<Shared>, _: Owner) -> Res {
    let db = app.db();
    let mut q = db
        .prepare("SELECT id, name, username, owner, created, last_seen, totp IS NOT NULL, budget_cents, own_keys_chat FROM users ORDER BY owner DESC, name")
        .map_err(db_err)?;
    let mut people: Vec<Value> = q
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "username": r.get::<_, String>(2)?,
                "owner": r.get::<_, bool>(3)?, "created": r.get::<_, i64>(4)?, "last_seen": r.get::<_, Option<i64>>(5)?,
                "two_step": r.get::<_, bool>(6)?, "budget_cents": r.get::<_, Option<i64>>(7)?,
                "own_keys_chat": r.get::<_, bool>(8)?,
            }))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    let mut m = db
        .prepare(
            "SELECT m.user_id, p.id, p.name, r.id, r.name FROM members m
             JOIN projects p ON p.id = m.project_id JOIN roles r ON r.id = m.role_id ORDER BY p.name",
        )
        .map_err(db_err)?;
    let rows: Vec<(i64, Value)> = m
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                json!({ "id": r.get::<_, i64>(1)?, "name": r.get::<_, String>(2)?, "role_id": r.get::<_, i64>(3)?, "role": r.get::<_, String>(4)? }),
            ))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    for p in &mut people {
        let id = p["id"].as_i64().unwrap_or(0);
        p["projects"] = rows
            .iter()
            .filter(|(u, _)| *u == id)
            .map(|(_, v)| v.clone())
            .collect();
    }
    let mut i = db
        .prepare(
            "SELECT i.id, i.name, r.name, i.projects, i.created, i.expires, i.link FROM invites i
             JOIN roles r ON r.id = i.role_id WHERE i.expires > ?1 ORDER BY i.created DESC",
        )
        .map_err(db_err)?;
    let names: Vec<(i64, String)> = db
        .prepare("SELECT id, name FROM projects")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(db_err)?;
    let invites: Vec<Value> = i
        .query_map(params![now()], |r| {
            let ids: Vec<i64> = serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default();
            let projects: Vec<&String> = names.iter().filter(|(id, _)| ids.contains(id)).map(|(_, n)| n).collect();
            // The owner can copy an unused link again (sealed in the database).
            let token = r
                .get::<_, Option<String>>(6)?
                .and_then(|s| app.vault.open_secret(&s));
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "role": r.get::<_, String>(2)?,
                "projects": projects, "created": r.get::<_, i64>(4)?, "expires": r.get::<_, i64>(5)?,
                "token": token,
            }))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    Ok(Json(json!({ "people": people, "invites": invites })))
}

#[derive(Deserialize)]
pub struct InviteBody {
    name: String,
    role_id: i64,
    projects: Vec<i64>,
}

/// Makes a one-time invite link. The owner sends it however they like.
pub async fn create_invite(
    State(app): State<Shared>,
    Owner(me): Owner,
    Json(b): Json<InviteBody>,
) -> Res {
    if !valid_name(&b.name) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Enter their name (up to 60 characters).",
        ));
    }
    let db = app.db();
    let role: Option<String> = db
        .query_row(
            "SELECT name FROM roles WHERE id = ?1",
            params![b.role_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    let Some(role) = role else {
        return Err(err(StatusCode::BAD_REQUEST, "Pick a role."));
    };
    let token = random_token();
    let t = now();
    db.execute(
        "INSERT INTO invites (token, name, role_id, projects, created_by, created, expires, link) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![hash_token(&token), b.name.trim(), b.role_id, serde_json::to_string(&b.projects).unwrap(), me.id, t, t + INVITE_DAYS * 86400, app.vault.seal(&token)],
    )
    .map_err(db_err)?;
    audit(
        &db,
        Some(&me.name),
        "Invited someone",
        &format!("{} as {role}", b.name.trim()),
    );
    Ok(Json(json!({ "token": token, "days": INVITE_DAYS })))
}

/// A fresh link for an invite not used yet: the old one stops working, and
/// the invite gets its full days again. For a link that may have reached the
/// wrong person, and for invites made before links were kept.
pub async fn renew_invite(State(app): State<Shared>, Owner(me): Owner, Path(id): Path<i64>) -> Res {
    let db = app.db();
    let token = random_token();
    let t = now();
    let name: Option<String> = db
        .query_row(
            "UPDATE invites SET token = ?1, expires = ?2, link = ?4 WHERE id = ?3 RETURNING name",
            params![
                hash_token(&token),
                t + INVITE_DAYS * 86400,
                id,
                app.vault.seal(&token)
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    let Some(name) = name else {
        return Err(err(
            StatusCode::NOT_FOUND,
            "That invite is gone (used or cancelled).",
        ));
    };
    audit(&db, Some(&me.name), "Made a new invite link", &name);
    Ok(Json(
        json!({ "token": token, "days": INVITE_DAYS, "name": name }),
    ))
}

pub async fn cancel_invite(
    State(app): State<Shared>,
    Owner(me): Owner,
    Path(id): Path<i64>,
) -> Res {
    let db = app.db();
    let name: Option<String> = db
        .query_row("SELECT name FROM invites WHERE id = ?1", params![id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(db_err)?;
    db.execute("DELETE FROM invites WHERE id = ?1", params![id])
        .map_err(db_err)?;
    if let Some(n) = name {
        audit(&db, Some(&me.name), "Cancelled an invite", &n);
    }
    Ok(Json(json!({ "ok": true })))
}

/// Removes someone: their sessions end at once and their rules go.
pub async fn remove(State(app): State<Shared>, Owner(me): Owner, Path(id): Path<i64>) -> Res {
    let db = app.db();
    let who: Option<(String, bool)> = db
        .query_row(
            "SELECT name, owner FROM users WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    match who {
        None => Err(err(StatusCode::NOT_FOUND, "No such person.")),
        Some((_, true)) => Err(err(StatusCode::BAD_REQUEST, "The owner can't be removed.")),
        Some((name, false)) => {
            db.execute(
                "DELETE FROM rules WHERE subject = ?1",
                params![format!("user:{id}")],
            )
            .map_err(db_err)?;
            db.execute("DELETE FROM users WHERE id = ?1", params![id])
                .map_err(db_err)?;
            audit(&db, Some(&me.name), "Removed someone", &name);
            crate::workspaces::reconcile_soon(&app);
            Ok(Json(json!({ "ok": true })))
        }
    }
}

#[derive(Deserialize)]
pub struct AccessBody {
    project_id: i64,
    /// None takes them off the project.
    role_id: Option<i64>,
}

/// Adds someone to a project with a role, changes their role, or takes them off.
pub async fn set_project(
    State(app): State<Shared>,
    Owner(me): Owner,
    Path(id): Path<i64>,
    Json(b): Json<AccessBody>,
) -> Res {
    let db = app.db();
    let names: Option<(String, String)> = db
        .query_row(
            "SELECT u.name, p.name FROM users u, projects p WHERE u.id = ?1 AND p.id = ?2 AND u.owner = 0",
            params![id, b.project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    let Some((person, project)) = names else {
        return Err(err(StatusCode::NOT_FOUND, "No such person or project."));
    };
    match b.role_id {
        Some(role) => {
            let rname: String = db
                .query_row("SELECT name FROM roles WHERE id = ?1", params![role], |r| {
                    r.get(0)
                })
                .map_err(|_| err(StatusCode::BAD_REQUEST, "No such role."))?;
            db.execute(
                "INSERT INTO members (project_id, user_id, role_id) VALUES (?1, ?2, ?3)
                 ON CONFLICT (project_id, user_id) DO UPDATE SET role_id = excluded.role_id",
                params![b.project_id, id, role],
            )
            .map_err(db_err)?;
            audit(
                &db,
                Some(&me.name),
                "Set a role",
                &format!("{person} is {rname} on {project}"),
            );
        }
        None => {
            db.execute(
                "DELETE FROM members WHERE project_id = ?1 AND user_id = ?2",
                params![b.project_id, id],
            )
            .map_err(db_err)?;
            db.execute(
                "DELETE FROM rules WHERE project_id = ?1 AND subject = ?2",
                params![b.project_id, format!("user:{id}")],
            )
            .map_err(db_err)?;
            audit(
                &db,
                Some(&me.name),
                "Took someone off a project",
                &format!("{person} from {project}"),
            );
        }
    }
    crate::workspaces::reconcile_soon(&app);
    Ok(Json(json!({ "ok": true })))
}

pub async fn roles(State(app): State<Shared>, _: Owner) -> Res {
    let db = app.db();
    let mut q = db
        .prepare(
            "SELECT r.id, r.name, r.builtin, r.copied_from, r.switches, r.default_level,
                    (SELECT count(*) FROM members m WHERE m.role_id = r.id)
             FROM roles r ORDER BY r.builtin IS NULL, r.id",
        )
        .map_err(db_err)?;
    let roles: Vec<Value> = q
        .query_map([], |r| {
            let switches: Switches = serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default();
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "builtin": r.get::<_, Option<String>>(2)?,
                "copied_from": r.get::<_, Option<String>>(3)?, "switches": switches,
                "default_level": r.get::<_, String>(5)?, "members": r.get::<_, i64>(6)?,
            }))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    Ok(Json(json!({ "roles": roles })))
}

#[derive(Deserialize)]
pub struct CopyBody {
    from: i64,
    name: String,
}

pub async fn copy_role(
    State(app): State<Shared>,
    Owner(me): Owner,
    Json(b): Json<CopyBody>,
) -> Res {
    if !valid_name(&b.name) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Give the role a name (up to 60 characters).",
        ));
    }
    let db = app.db();
    let src: Option<(String, String, String)> = db
        .query_row(
            "SELECT name, switches, default_level FROM roles WHERE id = ?1",
            params![b.from],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db_err)?;
    let Some((from, switches, level)) = src else {
        return Err(err(StatusCode::NOT_FOUND, "No such role."));
    };
    db.execute(
        "INSERT INTO roles (name, copied_from, switches, default_level) VALUES (?1, ?2, ?3, ?4)",
        params![b.name.trim(), from, switches, level],
    )
    .map_err(|_| err(StatusCode::CONFLICT, "A role with that name exists."))?;
    let id = db.last_insert_rowid();
    audit(
        &db,
        Some(&me.name),
        "Made a role",
        &format!("{} (copied from {from})", b.name.trim()),
    );
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
pub struct RoleBody {
    name: Option<String>,
    switches: Switches,
    default_level: String,
}

pub async fn update_role(
    State(app): State<Shared>,
    Owner(me): Owner,
    Path(id): Path<i64>,
    Json(b): Json<RoleBody>,
) -> Res {
    let Some(level) = Level::parse(&b.default_level) else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "The default must be Hidden, Read or Edit.",
        ));
    };
    let db = app.db();
    let cur: Option<(String, Option<String>)> = db
        .query_row(
            "SELECT name, builtin FROM roles WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    let Some((name, builtin)) = cur else {
        return Err(err(StatusCode::NOT_FOUND, "No such role."));
    };
    let mut s = b.switches;
    // A chat-only role never opens the editor, and can't see the whole project.
    if s.chat_only {
        s.editor = false;
        s.terminal = false;
        s.files = false;
        s.push = false;
        s.see_all = false;
    }
    let new_name = match (&builtin, b.name.as_deref().map(str::trim)) {
        (None, Some(n)) if valid_name(n) => n.to_string(),
        (None, Some(_)) => {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Give the role a name (up to 60 characters).",
            ));
        }
        _ => name.clone(),
    };
    db.execute(
        "UPDATE roles SET name = ?1, switches = ?2, default_level = ?3 WHERE id = ?4",
        params![
            new_name,
            serde_json::to_string(&s).unwrap(),
            level.name(),
            id
        ],
    )
    .map_err(|_| err(StatusCode::CONFLICT, "A role with that name exists."))?;
    audit(&db, Some(&me.name), "Changed a role", &new_name);
    crate::workspaces::reconcile_soon(&app);
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_role(State(app): State<Shared>, Owner(me): Owner, Path(id): Path<i64>) -> Res {
    let db = app.db();
    let cur: Option<(String, Option<String>, i64)> = db
        .query_row(
            "SELECT name, builtin, (SELECT count(*) FROM members WHERE role_id = ?1) + (SELECT count(*) FROM invites WHERE role_id = ?1)
             FROM roles WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db_err)?;
    match cur {
        None => Err(err(StatusCode::NOT_FOUND, "No such role.")),
        Some((_, Some(_), _)) => Err(err(
            StatusCode::BAD_REQUEST,
            "Ready-made roles can't be deleted.",
        )),
        Some((_, None, n)) if n > 0 => Err(err(
            StatusCode::BAD_REQUEST,
            "People or invites still use this role. Give them another role first.",
        )),
        Some((name, None, _)) => {
            db.execute(
                "DELETE FROM rules WHERE subject = ?1",
                params![format!("role:{id}")],
            )
            .map_err(db_err)?;
            db.execute("DELETE FROM roles WHERE id = ?1", params![id])
                .map_err(db_err)?;
            audit(&db, Some(&me.name), "Deleted a role", &name);
            Ok(Json(json!({ "ok": true })))
        }
    }
}

pub async fn audit_log(State(app): State<Shared>, _: Owner) -> Res {
    let db = app.db();
    let mut q = db
        .prepare("SELECT id, at, actor, action, detail FROM audit ORDER BY id DESC LIMIT 300")
        .map_err(db_err)?;
    let rows: Vec<Value> = q
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "at": r.get::<_, i64>(1)?, "actor": r.get::<_, Option<String>>(2)?,
                "action": r.get::<_, String>(3)?, "detail": r.get::<_, String>(4)?,
            }))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    Ok(Json(json!({ "entries": rows })))
}
