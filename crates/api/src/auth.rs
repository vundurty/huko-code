//! Accounts: the owner's first-run setup, logins, invites and sessions.
//!
//! Passwords are stored as Argon2id hashes. Sessions and invite links are
//! random tokens; the database keeps only their SHA-256, so a copy of it
//! can't be used to log in or join. The session cookie is HttpOnly, Secure
//! and SameSite=Strict, which also keeps other sites from posting to the API.
//! Its `__Host-` name means only the console's own address can set it: code
//! on a sibling address (a member's preview) can't slip in a cookie of its
//! own for the console to send instead ("cookie tossing").

use crate::{App, Err, Shared, err, guard};
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::Json;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;

const SESSION_DAYS: i64 = 30;
pub const INVITE_DAYS: i64 = 7;
pub const MIN_PASSWORD: usize = 12;

pub fn random_token() -> String {
    hex(&rand::random::<[u8; 32]>())
}

pub fn hash_token(t: &str) -> String {
    hex(&Sha256::digest(t.as_bytes()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn hash_password(p: &str) -> String {
    let salt = SaltString::encode_b64(&rand::random::<[u8; 16]>()).expect("salt");
    Argon2::default()
        .hash_password(p.as_bytes(), &salt)
        .expect("argon2")
        .to_string()
}

pub fn check_password(p: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| Argon2::default().verify_password(p.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

/// Usernames: letters, digits, `.`, `_` and `-`, 2–40 long.
pub fn valid_username(u: &str) -> bool {
    (2..=40).contains(&u.len())
        && u.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

pub fn valid_name(n: &str) -> bool {
    let n = n.trim();
    !n.is_empty() && n.chars().count() <= 60 && !n.chars().any(char::is_control)
}

/// The logged-in person. Handlers that take it answer 401 to everyone else.
#[derive(Debug, Clone)]
pub struct Me {
    pub id: i64,
    pub name: String,
    pub username: String,
    pub owner: bool,
    /// Signs in with a code from an authenticator app too.
    pub two_step: bool,
}

/// Only the owner gets past this one.
pub struct Owner(pub Me);

pub fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|c| c.trim().strip_prefix("__Host-s=").map(str::to_string))
}

fn me_from(app: &App, headers: &HeaderMap) -> Option<Me> {
    let token = hash_token(&cookie_token(headers)?);
    let db = app.db();
    let me = db
        .query_row(
            "SELECT u.id, u.name, u.username, u.owner, u.totp IS NOT NULL
             FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token = ?1 AND s.expires > ?2",
            params![token, crate::db::now()],
            |r| {
                Ok(Me {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    username: r.get(2)?,
                    owner: r.get(3)?,
                    two_step: r.get(4)?,
                })
            },
        )
        .optional()
        .ok()??;
    let _ = db.execute(
        "UPDATE users SET last_seen = ?1 WHERE id = ?2",
        params![crate::db::now(), me.id],
    );
    Some(me)
}

impl FromRequestParts<Shared> for Me {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self, Self::Rejection> {
        me_from(app, &parts.headers)
            .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "Log in first.").into_response())
    }
}

impl FromRequestParts<Shared> for Owner {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self, Self::Rejection> {
        let me = Me::from_request_parts(parts, app).await?;
        if me.owner {
            Ok(Owner(me))
        } else {
            Err(err(StatusCode::FORBIDDEN, "Only the owner can do that.").into_response())
        }
    }
}

pub fn start_session(app: &App, user_id: i64) -> Response {
    let token = random_token();
    let now = crate::db::now();
    let _ = app.db().execute(
        "INSERT INTO sessions (token, user_id, created, expires) VALUES (?1, ?2, ?3, ?4)",
        params![hash_token(&token), user_id, now, now + SESSION_DAYS * 86400],
    );
    let cookie = format!(
        "__Host-s={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={}",
        SESSION_DAYS * 86400
    );
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

fn me_json(me: &Me) -> Value {
    json!({
        "id": me.id, "name": me.name, "username": me.username,
        "owner": me.owner, "two_step": me.two_step,
    })
}

/// What the app needs before anything else: is setup done, and who's here.
pub async fn state(State(app): State<Shared>, headers: HeaderMap) -> Json<Value> {
    let setup = app.setup_needed();
    let me = me_from(&app, &headers);
    Json(
        json!({ "setup": setup, "me": me.as_ref().map(me_json), "source": source(), "version": env!("CARGO_PKG_VERSION") }),
    )
}

/// Where this version's source is (AGPL section 13 asks a changed version
/// run for others to offer it): `SOURCE_URL`, or this project's own.
fn source() -> String {
    std::env::var("SOURCE_URL")
        .ok()
        .filter(|u| u.starts_with("https://") && !u.contains(['"', '<', '>', ' ']))
        .unwrap_or_else(|| "https://github.com/vundurty/huko-code".into())
}

#[derive(Deserialize)]
pub struct SetupBody {
    code: String,
    name: String,
    username: String,
    password: String,
}

/// First run: whoever has the setup code (printed by the install, readable
/// only on the server) becomes the owner. Works once.
pub async fn setup(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(b): Json<SetupBody>,
) -> Response {
    if !app.setup_needed() {
        return err(StatusCode::CONFLICT, "This server is already set up.").into_response();
    }
    let now = crate::db::now();
    let by_ip = format!("setup:{}", guard::client_ip(&headers));
    if let Some(w) = app.limiter.wait(&[(&by_ip, 10), ("setup", 50)], now) {
        return err(StatusCode::TOO_MANY_REQUESTS, &guard::try_again(w)).into_response();
    }
    let code = app.setup_code.lock().unwrap().clone();
    let given = b.code.trim().to_uppercase().replace(' ', "");
    if code.is_empty() || !same(&given, &code) {
        app.limiter.fail(&[&by_ip, "setup"], now);
        tokio::time::sleep(Duration::from_secs(1)).await;
        return err(StatusCode::UNAUTHORIZED, "That setup code is wrong.").into_response();
    }
    if let Err(e) = check_new_account(&b.name, &b.username, &b.password) {
        return e.into_response();
    }
    let hash = hash_password(&b.password);
    let id = {
        let db = app.db();
        if let Err(e) = db.execute(
            "INSERT INTO users (username, name, password, owner, created) VALUES (?1, ?2, ?3, 1, ?4)",
            params![b.username.trim(), b.name.trim(), hash, crate::db::now()],
        ) {
            return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()).into_response();
        }
        let id = db.last_insert_rowid();
        crate::db::audit(&db, Some(b.name.trim()), "Set up the server", "");
        id
    };
    app.setup_code.lock().unwrap().clear();
    let _ = std::fs::remove_file(app.data.join("setup_code"));
    start_session(&app, id)
}

fn check_new_account(name: &str, username: &str, password: &str) -> Result<(), Err> {
    if !valid_name(name) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Enter a name (up to 60 characters).",
        ));
    }
    if !valid_username(username.trim()) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Usernames are 2–40 letters, digits, dots, dashes or underscores.",
        ));
    }
    if password.chars().count() < MIN_PASSWORD {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Use a password of 12 characters or more.",
        ));
    }
    Ok(())
}

pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

#[derive(Deserialize)]
pub struct LoginBody {
    username: String,
    password: String,
}

/// Wrong tries allowed in 15 minutes: one address on one account, one
/// account from anywhere, one address on any account.
const PER_PAIR: usize = 5;
const PER_USER: usize = 20;
const PER_IP: usize = 30;

pub async fn login(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(b): Json<LoginBody>,
) -> Response {
    let now = crate::db::now();
    let ip = guard::client_ip(&headers);
    let user = b.username.trim().to_lowercase();
    let (pair, by_user, by_ip) = (
        format!("pair:{ip}:{user}"),
        format!("user:{user}"),
        format!("ip:{ip}"),
    );
    let keys = [
        (pair.as_str(), PER_PAIR),
        (by_user.as_str(), PER_USER),
        (by_ip.as_str(), PER_IP),
    ];
    if let Some(w) = app.limiter.wait(&keys, now) {
        return err(StatusCode::TOO_MANY_REQUESTS, &guard::try_again(w)).into_response();
    }
    let found: Option<(i64, String, String, bool)> = app
        .db()
        .query_row(
            "SELECT id, password, name, totp IS NOT NULL FROM users WHERE username = ?1",
            params![b.username.trim()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .unwrap_or(None);
    // Hash either way, so a wrong username takes as long as a wrong password.
    let ok = match &found {
        Some((_, hash, ..)) => check_password(&b.password, hash),
        None => {
            let _ = check_password(&b.password, &app.dummy_hash);
            false
        }
    };
    match found {
        Some((id, _, name, two_step)) if ok => {
            app.limiter.clear(&pair);
            if two_step {
                // The password was right; the session waits for the code.
                let ticket = random_token();
                let mut t = app.tickets.lock().unwrap_or_else(|p| p.into_inner());
                t.retain(|_, (_, exp, _)| *exp > now);
                t.insert(hash_token(&ticket), (id, now + 300, 0));
                return Json(json!({ "code_needed": true, "ticket": ticket })).into_response();
            }
            crate::db::audit(&app.db(), Some(&name), "Logged in", "");
            start_session(&app, id)
        }
        _ => {
            app.limiter.fail(&[&pair, &by_user, &by_ip], now);
            tokio::time::sleep(Duration::from_secs(1)).await;
            err(StatusCode::UNAUTHORIZED, "Wrong username or password.").into_response()
        }
    }
}

#[derive(Deserialize)]
pub struct CodeBody {
    ticket: String,
    code: String,
}

/// The second step: the code from the app, or a backup code.
pub async fn login_code(State(app): State<Shared>, Json(b): Json<CodeBody>) -> Response {
    let now = crate::db::now();
    let key = hash_token(&b.ticket);
    let found = app
        .tickets
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .copied()
        .filter(|(_, exp, _)| *exp > now);
    let Some((id, ..)) = found else {
        return err(
            StatusCode::UNAUTHORIZED,
            "That took too long. Log in again.",
        )
        .into_response();
    };
    let by_user = format!("code:{id}");
    if let Some(w) = app.limiter.wait(&[(&by_user, 10)], now) {
        return err(StatusCode::TOO_MANY_REQUESTS, &guard::try_again(w)).into_response();
    }
    let accepted = crate::twostep::accept(&app.db(), &app.vault, id, &b.code, now);
    if !accepted {
        app.limiter.fail(&[&by_user], now);
        let gone = {
            let mut t = app.tickets.lock().unwrap_or_else(|p| p.into_inner());
            let gone = t.get_mut(&key).is_some_and(|e| {
                e.2 += 1;
                e.2 >= 5
            });
            if gone {
                t.remove(&key);
            }
            gone
        };
        if gone {
            return err(
                StatusCode::UNAUTHORIZED,
                "Too many wrong codes. Log in again.",
            )
            .into_response();
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        return err(
            StatusCode::UNAUTHORIZED,
            "That code didn't work. Check the app and try again.",
        )
        .into_response();
    }
    app.tickets
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&key);
    let name: String = app
        .db()
        .query_row("SELECT name FROM users WHERE id = ?1", params![id], |r| {
            r.get(0)
        })
        .unwrap_or_default();
    crate::db::audit(&app.db(), Some(&name), "Logged in", "with a sign-in code");
    start_session(&app, id)
}

pub async fn logout(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if let Some(t) = cookie_token(&headers) {
        let _ = app.db().execute(
            "DELETE FROM sessions WHERE token = ?1",
            params![hash_token(&t)],
        );
    }
    let cookie = "__Host-s=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0";
    ([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response()
}

/// Who an invite is for, so the join page can greet them.
pub async fn invite(State(app): State<Shared>, Path(token): Path<String>) -> Response {
    let found: Option<(String, String)> = app
        .db()
        .query_row(
            "SELECT i.name, r.name FROM invites i JOIN roles r ON r.id = i.role_id
             WHERE i.token = ?1 AND i.expires > ?2",
            params![hash_token(&token), crate::db::now()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap_or(None);
    match found {
        Some((name, role)) => Json(json!({ "name": name, "role": role })).into_response(),
        None => err(
            StatusCode::NOT_FOUND,
            "This invite link has been used, has ended, or was cancelled.",
        )
        .into_response(),
    }
}

#[derive(Deserialize)]
pub struct JoinBody {
    token: String,
    name: String,
    username: String,
    password: String,
}

/// Turns an invite into an account, with the projects and role it carried.
pub async fn join(State(app): State<Shared>, Json(b): Json<JoinBody>) -> Response {
    if let Err(e) = check_new_account(&b.name, &b.username, &b.password) {
        return e.into_response();
    }
    let hash = hash_password(&b.password);
    let id = {
        let mut db = app.db();
        let tx = match db.transaction() {
            Ok(t) => t,
            Err(e) => {
                return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()).into_response();
            }
        };
        let inv: Option<(i64, i64, String)> = tx
            .query_row(
                "SELECT id, role_id, projects FROM invites WHERE token = ?1 AND expires > ?2",
                params![hash_token(&b.token), crate::db::now()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .unwrap_or(None);
        let Some((invite_id, role_id, projects)) = inv else {
            return err(
                StatusCode::NOT_FOUND,
                "This invite link has been used, has ended, or was cancelled.",
            )
            .into_response();
        };
        let taken: bool = tx
            .query_row(
                "SELECT 1 FROM users WHERE username = ?1",
                params![b.username.trim()],
                |_| Ok(true),
            )
            .optional()
            .unwrap_or(None)
            .unwrap_or(false);
        if taken {
            return err(
                StatusCode::CONFLICT,
                "That username is taken. Pick another.",
            )
            .into_response();
        }
        if tx
            .execute(
                "INSERT INTO users (username, name, password, owner, created) VALUES (?1, ?2, ?3, 0, ?4)",
                params![b.username.trim(), b.name.trim(), hash, crate::db::now()],
            )
            .is_err()
        {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "Couldn't create the account.").into_response();
        }
        let id = tx.last_insert_rowid();
        for pid in serde_json::from_str::<Vec<i64>>(&projects).unwrap_or_default() {
            let _ = tx.execute(
                "INSERT OR IGNORE INTO members (project_id, user_id, role_id)
                 SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM projects WHERE id = ?1)",
                params![pid, id, role_id],
            );
        }
        let _ = tx.execute("DELETE FROM invites WHERE id = ?1", params![invite_id]);
        crate::db::audit(
            &tx,
            Some(b.name.trim()),
            "Joined",
            &format!("as {}", b.username.trim()),
        );
        if tx.commit().is_err() {
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Couldn't create the account.",
            )
            .into_response();
        }
        id
    };
    start_session(&app, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_and_tokens() {
        let h = hash_password("correct horse battery");
        assert!(h.starts_with("$argon2id$"));
        assert!(check_password("correct horse battery", &h));
        assert!(!check_password("wrong horse battery", &h));
        assert!(!check_password("x", "not a hash"));
        let t = random_token();
        assert_eq!(t.len(), 64);
        assert_ne!(hash_token(&t), t);
        assert_eq!(hash_token(&t), hash_token(&t));
    }

    #[test]
    fn names() {
        assert!(valid_username("asha.k"));
        assert!(!valid_username("a"));
        assert!(!valid_username("asha k"));
        assert!(!valid_username("<script>"));
        assert!(valid_name("Asha K"));
        assert!(!valid_name("  "));
        assert!(!valid_name("a\nb"));
    }
}
