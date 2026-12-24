//! Copies of the backups off this server (M7), in S3-compatible storage the
//! owner picks: Backblaze B2, Cloudflare R2, Hetzner Object Storage, AWS S3,
//! MinIO… Backups are encrypted before they leave (backups.rs), so the
//! storage company can't read them; the recovery key never goes there.
//!
//! - Every minute (`due`): each local backup not copied yet is sent, one at a
//!   time; a copy whose local backup was pruned is deleted there too, so the
//!   storage keeps what the server keeps. If the storage key may not delete
//!   (a good idea: someone who takes over the server then can't wipe the
//!   copies), old copies stay and the storage's own expiry rules can clear
//!   them. After a failure it waits an hour before trying again.
//! - The settings are the owner's, behind their password (and two-step code)
//!   like the recovery key; the storage secret is sealed with the master key
//!   and never sent back.
//! - Requests are signed by hand (AWS Signature Version 4, path-style URLs),
//!   so no cloud SDK is needed.

use crate::auth::Owner;
use crate::backups::{dir, list, stamp};
use crate::db::{audit, now};
use crate::{App, Err, Shared, err};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use hmac::{Hmac, Mac};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Target {
    /// https://… with no path: the storage's S3 address.
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    /// Put in front of each file's name: "huko-code/" by default.
    pub prefix: String,
    pub access_key: String,
    /// Sealed with the master key.
    pub secret: String,
}

fn target(db: &Connection) -> Option<Target> {
    crate::ai::setting(db, "offsite").and_then(|v| serde_json::from_str(&v).ok())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = <Hmac<Sha256>>::new_from_slice(key).expect("any key length");
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// `20261224T031500Z` and `20261224` for a time.
fn amz_date(t: i64) -> (String, String) {
    let s = stamp(t); // 20261224-031500
    let (d, h) = s.split_once('-').unwrap_or((&s, "000000"));
    (format!("{d}T{h}Z"), d.to_string())
}

/// The Authorization header for one request (Signature Version 4). `headers`
/// must be lowercase names; host is among them.
#[allow(clippy::too_many_arguments)] // the spec's own inputs, in its order
fn authorization(
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    payload_hash: &str,
    region: &str,
    access_key: &str,
    secret: &str,
    t: i64,
) -> String {
    let (stamp, day) = amz_date(t);
    let mut hs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.trim())).collect();
    hs.sort_by(|a, b| a.0.cmp(b.0));
    let canonical_headers: String = hs.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed: Vec<&str> = hs.iter().map(|(k, _)| *k).collect();
    let signed = signed.join(";");
    let request = format!("{method}\n{path}\n\n{canonical_headers}\n{signed}\n{payload_hash}");
    let scope = format!("{day}/{region}/s3/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
        hex(&Sha256::digest(request.as_bytes()))
    );
    let mut k = hmac(format!("AWS4{secret}").as_bytes(), &day);
    for part in [region, "s3", "aws4_request"] {
        k = hmac(&k, part);
    }
    let signature = hex(&hmac(&k, &to_sign));
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope},SignedHeaders={signed},Signature={signature}"
    )
}

/// Names that need no escaping in a URL path: what `check` allows.
fn plain(s: &str, slash: bool) -> bool {
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c) || (slash && c == '/'))
}

/// One request to the storage. Returns the status and a short reason.
async fn send(
    t: &Target,
    secret: &str,
    method: reqwest::Method,
    name: &str,
    body: Option<(reqwest::Body, u64, String)>,
) -> Result<(), String> {
    let base = t.endpoint.trim_end_matches('/');
    let host = base
        .split_once("://")
        .map(|(_, h)| h)
        .unwrap_or(base)
        .to_string();
    let path = format!("/{}/{}{}", t.bucket, t.prefix, name);
    let hash = body
        .as_ref()
        .map(|b| b.2.clone())
        .unwrap_or_else(|| hex(&Sha256::digest(b"")));
    let when = now();
    let (stamp, _) = amz_date(when);
    let mut headers = vec![
        ("host", host),
        ("x-amz-content-sha256", hash.clone()),
        ("x-amz-date", stamp.clone()),
    ];
    if let Some((_, len, _)) = &body {
        headers.push(("content-length", len.to_string()));
    }
    let auth = authorization(
        method.as_str(),
        &path,
        &headers,
        &hash,
        &t.region,
        &t.access_key,
        secret,
        when,
    );
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(1800))
        .connect_timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client
        .request(method, format!("{base}{path}"))
        .header("x-amz-content-sha256", &hash)
        .header("x-amz-date", &stamp)
        .header("authorization", auth);
    if let Some((b, len, _)) = body {
        req = req.header("content-length", len).body(b);
    }
    let res = req.send().await.map_err(|e| {
        format!(
            "Couldn't reach the storage: {}",
            e.to_string().chars().take(200).collect::<String>()
        )
    })?;
    if res.status().is_success() {
        return Ok(());
    }
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    // S3 errors are XML: <Code>…</Code><Message>…</Message>.
    let tag = |n: &str| {
        text.split_once(&format!("<{n}>"))
            .and_then(|(_, r)| r.split_once(&format!("</{n}>")))
            .map(|(v, _)| v.chars().take(200).collect::<String>())
    };
    Err(match (tag("Code"), tag("Message")) {
        (Some(c), Some(m)) => format!("The storage said {status}: {c} ({m})"),
        (Some(c), None) => format!("The storage said {status}: {c}"),
        _ => format!("The storage said {status}."),
    })
}

/// Sends one local backup.
async fn put_file(t: &Target, secret: &str, name: &str) -> Result<(), String> {
    use tokio::io::AsyncReadExt;
    let path = dir().join(name);
    // The hash first (signed, so the storage checks it arrived whole).
    let mut f = tokio::fs::File::open(&path)
        .await
        .map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        len += n as u64;
    }
    let hash = hex(&h.finalize());
    let f = tokio::fs::File::open(&path)
        .await
        .map_err(|e| e.to_string())?;
    let body = reqwest::Body::wrap_stream(tokio_util_stream(f));
    send(
        t,
        secret,
        reqwest::Method::PUT,
        name,
        Some((body, len, hash)),
    )
    .await
}

fn tokio_util_stream(
    f: tokio::fs::File,
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> {
    futures_util::stream::unfold(f, |mut f| async move {
        use tokio::io::AsyncReadExt;
        let mut buf = vec![0u8; 256 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(buf), f))
            }
            Err(e) => Some((Err(e), f)),
        }
    })
}

fn copied(db: &Connection) -> Vec<String> {
    db.prepare("SELECT name FROM offsite_copies ORDER BY name")
        .and_then(|mut q| {
            q.query_map([], |r| r.get(0))
                .map(|r| r.filter_map(Result::ok).collect())
        })
        .unwrap_or_default()
}

fn fail(db: &Connection, e: &str) {
    let _ = crate::ai::set_setting(db, "offsite_error", Some(&format!("{} {e}", now())));
}

/// Called every minute: sends what isn't there yet, removes what was pruned.
pub async fn due(app: &App) {
    let _one = match app.offsite_lock.try_lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let (t, secret, done, failed) = {
        let db = app.db();
        let Some(t) = target(&db) else { return };
        let Some(secret) = app.vault.open_secret(&t.secret) else {
            fail(
                &db,
                "The storage secret can't be read on this server. Set the copies up again.",
            );
            return;
        };
        let failed: i64 = crate::ai::setting(&db, "offsite_error")
            .and_then(|v| v.split(' ').next()?.parse().ok())
            .unwrap_or(0);
        (t, secret, copied(&db), failed)
    };
    if now() - failed < 3600 {
        return;
    }
    let local = list();
    // Oldest first, so a long gap fills in order.
    for b in local.iter().rev().filter(|b| !done.contains(&b.name)) {
        match put_file(&t, &secret, &b.name).await {
            Ok(()) => {
                let db = app.db();
                let _ = db.execute(
                    "INSERT OR REPLACE INTO offsite_copies (name, at) VALUES (?1, ?2)",
                    params![b.name, now()],
                );
                let _ = crate::ai::set_setting(&db, "offsite_error", None);
            }
            Err(e) => {
                fail(&app.db(), &format!("Copying {}: {e}", b.name));
                return;
            }
        }
    }
    for gone in done.iter().filter(|n| !local.iter().any(|b| &b.name == *n)) {
        // A key that may not delete leaves the copy: that's allowed.
        let _ = send(&t, &secret, reqwest::Method::DELETE, gone, None).await;
        let _ = app
            .db()
            .execute("DELETE FROM offsite_copies WHERE name = ?1", params![gone]);
    }
}

/// For the Backups page.
pub fn overview(db: &Connection) -> Value {
    let Some(t) = target(db) else {
        return Value::Null;
    };
    let last: Option<(String, i64)> = db
        .query_row(
            "SELECT name, at FROM offsite_copies ORDER BY at DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    let error = crate::ai::setting(db, "offsite_error")
        .map(|v| v.split_once(' ').map(|(_, e)| e.to_string()).unwrap_or(v));
    json!({
        "endpoint": t.endpoint, "bucket": t.bucket, "region": t.region, "prefix": t.prefix,
        "access_key": t.access_key, "copies": copied(db).len(),
        "last": last.map(|(n, at)| json!({ "name": n, "at": at })), "error": error,
    })
}

#[derive(Deserialize)]
pub struct SetBody {
    endpoint: String,
    bucket: String,
    #[serde(default)]
    region: String,
    #[serde(default)]
    prefix: Option<String>,
    access_key: String,
    secret: String,
    password: String,
    #[serde(default)]
    code: String,
}

/// The owner's settings, checked: plain https address, names that need no
/// escaping. `allow_http` is for tests against a local MinIO only.
fn check(b: &SetBody, allow_http: bool) -> Result<Target, String> {
    let endpoint = b.endpoint.trim().trim_end_matches('/').to_string();
    let rest = endpoint
        .strip_prefix("https://")
        .or_else(|| {
            allow_http
                .then(|| endpoint.strip_prefix("http://"))
                .flatten()
        })
        .ok_or("The storage address starts with https://.")?;
    if rest.is_empty()
        || rest.contains(['/', '?', '#', '@', ' '])
        || !rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-.:".contains(c))
    {
        return Err("The storage address is just https:// and a host name, no path.".into());
    }
    let bucket = b.bucket.trim().to_string();
    if !(3..=63).contains(&bucket.len()) || !plain(&bucket, false) {
        return Err("A bucket name is 3 to 63 letters, digits, dots or dashes.".into());
    }
    let region = match b.region.trim() {
        "" => "auto".to_string(),
        r if r.len() <= 40 && plain(r, false) => r.to_string(),
        _ => return Err("That region doesn't look right (like eu-central-1, or auto).".into()),
    };
    let prefix = match b.prefix.as_deref().map(str::trim) {
        None => "huko-code/".to_string(),
        Some("") => String::new(),
        Some(p) if p.len() <= 100 && plain(p, true) && !p.contains("..") && !p.starts_with('/') => {
            if p.ends_with('/') {
                p.to_string()
            } else {
                format!("{p}/")
            }
        }
        _ => return Err("The folder may have letters, digits, dashes, dots and slashes.".into()),
    };
    let access_key = b.access_key.trim().to_string();
    let secret = b.secret.trim();
    if access_key.is_empty() || access_key.len() > 200 || access_key.contains(char::is_whitespace) {
        return Err("Paste the access key ID.".into());
    }
    if secret.is_empty() || secret.len() > 200 || secret.contains(char::is_whitespace) {
        return Err("Paste the secret access key.".into());
    }
    Ok(Target {
        endpoint,
        bucket,
        region,
        prefix,
        access_key,
        secret: String::new(),
    })
}

/// Sets where copies go, after a test upload. Password (and code) asked again:
/// this decides where every backup goes.
pub async fn set(
    State(app): State<Shared>,
    Owner(me): Owner,
    Json(b): Json<SetBody>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Err(r) = crate::account::recheck(&app, &me, &b.password).await {
        return r;
    }
    if me.two_step && !crate::twostep::accept(&app.db(), &app.vault, me.id, &b.code, now()) {
        return err(StatusCode::UNAUTHORIZED, "That sign-in code didn't match.").into_response();
    }
    let allow_http = std::env::var("OFFSITE_ALLOW_HTTP").as_deref() == Ok("1");
    let mut t = match check(&b, allow_http) {
        Ok(t) => t,
        Err(m) => return err(StatusCode::BAD_REQUEST, &m).into_response(),
    };
    let secret = b.secret.trim().to_string();
    // A test file proves the address, bucket and key work before anything
    // depends on them.
    let probe = ".huko-code-test";
    let body = b"huko {c}ode can write here.\n".to_vec();
    let hash = hex(&Sha256::digest(&body));
    let len = body.len() as u64;
    if let Err(e) = send(
        &t,
        &secret,
        reqwest::Method::PUT,
        probe,
        Some((reqwest::Body::from(body), len, hash)),
    )
    .await
    {
        return err(
            StatusCode::BAD_REQUEST,
            &format!("The test upload failed, so nothing was saved. {e}"),
        )
        .into_response();
    }
    let _ = send(&t, &secret, reqwest::Method::DELETE, probe, None).await;
    t.secret = app.vault.seal(&secret);
    let db = app.db();
    let changed = target(&db).is_some_and(|old| {
        old.endpoint != t.endpoint || old.bucket != t.bucket || old.prefix != t.prefix
    });
    // A new place starts with nothing in it.
    if changed {
        let _ = db.execute("DELETE FROM offsite_copies", []);
    }
    let _ = crate::ai::set_setting(
        &db,
        "offsite",
        Some(&serde_json::to_string(&t).unwrap_or_default()),
    );
    let _ = crate::ai::set_setting(&db, "offsite_error", None);
    audit(
        &db,
        Some(&me.name),
        "Set where backup copies go",
        &format!("{}/{}/{}", t.endpoint, t.bucket, t.prefix),
    );
    Json(overview(&db)).into_response()
}

/// Stops copying. What's there stays there.
pub async fn stop(State(app): State<Shared>, Owner(me): Owner) -> Result<Json<Value>, Err> {
    let db = app.db();
    let _ = crate::ai::set_setting(&db, "offsite", None);
    let _ = crate::ai::set_setting(&db, "offsite_error", None);
    let _ = db.execute("DELETE FROM offsite_copies", []);
    audit(&db, Some(&me.name), "Stopped backup copies", "");
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AWS's own example (S3 docs, "Example: GET Object").
    #[test]
    fn signs_like_aws() {
        // 2013-05-24T00:00:00Z
        let t = 1_369_353_600;
        let a = authorization(
            "GET",
            "/test.txt",
            &[
                ("host", "examplebucket.s3.amazonaws.com".into()),
                ("range", "bytes=0-9".into()),
                (
                    "x-amz-content-sha256",
                    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
                ),
                ("x-amz-date", "20130524T000000Z".into()),
            ],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "us-east-1",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            t,
        );
        assert_eq!(
            a,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,\
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date,\
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    fn body(endpoint: &str, bucket: &str, prefix: Option<&str>) -> SetBody {
        SetBody {
            endpoint: endpoint.into(),
            bucket: bucket.into(),
            region: String::new(),
            prefix: prefix.map(Into::into),
            access_key: "AK".into(),
            secret: "SK".into(),
            password: String::new(),
            code: String::new(),
        }
    }

    #[test]
    fn settings_are_checked() {
        let ok = check(
            &body(
                "https://s3.eu-central-003.backblazeb2.com/",
                "my-backups",
                None,
            ),
            false,
        )
        .unwrap();
        assert_eq!(ok.endpoint, "https://s3.eu-central-003.backblazeb2.com");
        assert_eq!(ok.prefix, "huko-code/");
        assert_eq!(ok.region, "auto");
        assert_eq!(
            check(&body("https://x.example", "bkt", Some("a/b")), false)
                .unwrap()
                .prefix,
            "a/b/"
        );
        assert_eq!(
            check(&body("https://x.example", "bkt", Some("")), false)
                .unwrap()
                .prefix,
            ""
        );
        for (e, b, p) in [
            ("http://x.example", "bkt", None),
            ("https://x.example/path", "bkt", None),
            ("https://user@x.example", "bkt", None),
            ("https://x.example", "b", None),
            ("https://x.example", "bad bucket", None),
            ("https://x.example", "bkt", Some("../up")),
            ("https://x.example", "bkt", Some("/abs")),
            ("https://x.example", "bkt", Some("a?b")),
        ] {
            assert!(check(&body(e, b, p), false).is_err(), "{e} {b} {p:?}");
        }
        assert!(check(&body("http://minio:9000", "bkt", None), true).is_ok());
    }
}
