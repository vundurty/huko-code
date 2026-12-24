//! Your own account: password and two-step sign-in. Anything that weakens it
//! (turning two-step off, new backup codes, a new password) asks for the
//! current password again, so a session left open on someone's laptop isn't
//! enough. Turning two-step on or changing the password logs out every other
//! session.

use crate::auth::{Me, Owner, check_password, cookie_token, hash_password, hash_token};
use crate::{Shared, err, guard, twostep};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

pub async fn get(State(app): State<Shared>, me: Me) -> Response {
    let left = twostep::backup_left(&app.db(), me.id);
    Json(json!({
        "name": me.name, "username": me.username, "owner": me.owner,
        "two_step": me.two_step, "backup_left": left,
    }))
    .into_response()
}

/// Checks the current password, counting wrong ones like logins do.
pub(crate) async fn recheck(app: &Shared, me: &Me, password: &str) -> Result<(), Response> {
    let now = crate::db::now();
    let key = format!("recheck:{}", me.id);
    if let Some(w) = app.limiter.wait(&[(&key, 5)], now) {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, &guard::try_again(w)).into_response());
    }
    let hash: String = app
        .db()
        .query_row(
            "SELECT password FROM users WHERE id = ?1",
            params![me.id],
            |r| r.get(0),
        )
        .unwrap_or_default();
    if check_password(password, &hash) {
        app.limiter.clear(&key);
        Ok(())
    } else {
        app.limiter.fail(&[&key], now);
        tokio::time::sleep(Duration::from_secs(1)).await;
        Err(err(StatusCode::UNAUTHORIZED, "That password is wrong.").into_response())
    }
}

/// Logs out every session of this person except the one making the request.
fn end_other_sessions(app: &Shared, me: &Me, headers: &HeaderMap) {
    let keep = cookie_token(headers)
        .map(|t| hash_token(&t))
        .unwrap_or_default();
    let _ = app.db().execute(
        "DELETE FROM sessions WHERE user_id = ?1 AND token != ?2",
        params![me.id, keep],
    );
}

#[derive(Deserialize)]
pub struct PasswordBody {
    current: String,
    new: String,
}

pub async fn change_password(
    State(app): State<Shared>,
    me: Me,
    headers: HeaderMap,
    Json(b): Json<PasswordBody>,
) -> Response {
    if let Err(r) = recheck(&app, &me, &b.current).await {
        return r;
    }
    if b.new.chars().count() < crate::auth::MIN_PASSWORD {
        return err(
            StatusCode::BAD_REQUEST,
            "Use a password of 12 characters or more.",
        )
        .into_response();
    }
    let _ = app.db().execute(
        "UPDATE users SET password = ?1 WHERE id = ?2",
        params![hash_password(&b.new), me.id],
    );
    end_other_sessions(&app, &me, &headers);
    crate::db::audit(&app.db(), Some(&me.name), "Changed their password", "");
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
pub struct PasswordOnly {
    password: String,
}

/// Step one of turning two-step on: a new secret, shown as a QR code.
pub async fn two_step_start(
    State(app): State<Shared>,
    me: Me,
    Json(b): Json<PasswordOnly>,
) -> Response {
    if me.two_step {
        return err(StatusCode::CONFLICT, "Two-step sign-in is already on.").into_response();
    }
    if let Err(r) = recheck(&app, &me, &b.password).await {
        return r;
    }
    let secret = twostep::new_secret();
    let _ = app.db().execute(
        "UPDATE users SET totp_pending = ?1 WHERE id = ?2",
        params![app.vault.seal(&secret), me.id],
    );
    let uri = twostep::uri(&secret, &me.username, &app.host);
    Json(json!({ "secret": secret, "qr": twostep::qr_svg(&uri) })).into_response()
}

#[derive(Deserialize)]
pub struct CodeOnly {
    code: String,
}

/// Step two: a code from the app proves it's set up; two-step goes on and the
/// backup codes are shown, once.
pub async fn two_step_confirm(
    State(app): State<Shared>,
    me: Me,
    headers: HeaderMap,
    Json(b): Json<CodeOnly>,
) -> Response {
    let now = crate::db::now();
    let key = format!("confirm:{}", me.id);
    if let Some(w) = app.limiter.wait(&[(&key, 10)], now) {
        return err(StatusCode::TOO_MANY_REQUESTS, &guard::try_again(w)).into_response();
    }
    let pending: Option<String> = app
        .db()
        .query_row(
            "SELECT totp_pending FROM users WHERE id = ?1",
            params![me.id],
            |r| r.get(0),
        )
        .unwrap_or(None);
    let Some(secret) = pending.and_then(|p| app.vault.open_secret(&p)) else {
        return err(StatusCode::BAD_REQUEST, "Start again: the setup ended.").into_response();
    };
    let Some(step) = twostep::matches(&secret, &b.code, now, 0) else {
        app.limiter.fail(&[&key], now);
        return err(
            StatusCode::BAD_REQUEST,
            "That code didn't match. Check the phone's clock is right, and type the newest code.",
        )
        .into_response();
    };
    let codes = {
        let db = app.db();
        let _ = db.execute(
            "UPDATE users SET totp = totp_pending, totp_pending = NULL, totp_step = ?1 WHERE id = ?2",
            params![step, me.id],
        );
        crate::db::audit(&db, Some(&me.name), "Turned on two-step sign-in", "");
        twostep::new_backup_codes(&db, me.id)
    };
    end_other_sessions(&app, &me, &headers);
    Json(json!({ "backup_codes": codes })).into_response()
}

pub async fn two_step_off(
    State(app): State<Shared>,
    me: Me,
    Json(b): Json<PasswordOnly>,
) -> Response {
    if let Err(r) = recheck(&app, &me, &b.password).await {
        return r;
    }
    let db = app.db();
    let _ = db.execute(
        "UPDATE users SET totp = NULL, totp_pending = NULL, totp_step = 0 WHERE id = ?1",
        params![me.id],
    );
    let _ = db.execute(
        "DELETE FROM backup_codes WHERE user_id = ?1",
        params![me.id],
    );
    crate::db::audit(&db, Some(&me.name), "Turned off two-step sign-in", "");
    Json(json!({ "ok": true })).into_response()
}

pub async fn new_backup_codes(
    State(app): State<Shared>,
    me: Me,
    Json(b): Json<PasswordOnly>,
) -> Response {
    if !me.two_step {
        return err(StatusCode::BAD_REQUEST, "Turn on two-step sign-in first.").into_response();
    }
    if let Err(r) = recheck(&app, &me, &b.password).await {
        return r;
    }
    let db = app.db();
    let codes = twostep::new_backup_codes(&db, me.id);
    crate::db::audit(&db, Some(&me.name), "Made new backup codes", "");
    Json(json!({ "backup_codes": codes })).into_response()
}

/// For a member who lost their phone and their backup codes. The owner's own
/// two-step can only be reset on the server (`code-api reset-two-step`).
pub async fn reset_member(
    State(app): State<Shared>,
    Owner(me): Owner,
    Path(id): Path<i64>,
) -> Response {
    let db = app.db();
    let who: Option<(String, bool)> = db
        .query_row(
            "SELECT name, owner FROM users WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    match who {
        None => err(StatusCode::NOT_FOUND, "No such person.").into_response(),
        Some((_, true)) => err(
            StatusCode::BAD_REQUEST,
            "Your own two-step sign-in is turned off on your account page.",
        )
        .into_response(),
        Some((name, false)) => {
            let _ = db.execute(
                "UPDATE users SET totp = NULL, totp_pending = NULL, totp_step = 0 WHERE id = ?1",
                params![id],
            );
            let _ = db.execute("DELETE FROM backup_codes WHERE user_id = ?1", params![id]);
            let _ = db.execute("DELETE FROM sessions WHERE user_id = ?1", params![id]);
            crate::db::audit(&db, Some(&me.name), "Reset two-step sign-in", &name);
            Json(json!({ "ok": true })).into_response()
        }
    }
}

/// `code-api reset-two-step <username>`, run on the server, for an owner
/// locked out of their own account.
pub fn reset_from_server(db: &rusqlite::Connection, username: &str) -> Result<String, String> {
    let n = db
        .execute(
            "UPDATE users SET totp = NULL, totp_pending = NULL, totp_step = 0 WHERE username = ?1",
            params![username],
        )
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Err(format!("No account called {username}."));
    }
    let _ = db.execute(
        "DELETE FROM backup_codes WHERE user_id = (SELECT id FROM users WHERE username = ?1)",
        params![username],
    );
    crate::db::audit(db, None, "Reset two-step sign-in on the server", username);
    Ok(format!(
        "Two-step sign-in is off for {username}. Log in with the password and turn it on again."
    ))
}
