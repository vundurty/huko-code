//! Backups (M7). Every day at a set time (00:00 UTC unless the owner picks
//! another), and whenever the owner asks, Code writes one file
//! to its backups folder (`BACKUP_DIR`, default `/backups`, a volume of its
//! own): a copy of the database (made with `VACUUM INTO`, consistent while
//! Code runs), the server's copies of the projects (`repos/`, `views/`) and
//! the GitHub deploy keys (`deploy/`), as a tar.gz, **encrypted** with a key
//! made from the master key.
//!
//! The master key itself is never in a backup. It is the **recovery key**
//! the owner downloads once (password and two-step code asked again) and keeps
//! somewhere safe, away from the server. A backup without it can't be read by
//! anyone, so a backup file that leaks, or a server's disk that's copied,
//! gives nothing away; and with both, Code comes back on any server
//! (`phase0/restore.sh`, which runs `code-api restore`).
//!
//! File format: `HKCB1\n`, a 16-byte random prefix, then chunks: a 4-byte
//! big-endian length and the XChaCha20-Poly1305 ciphertext of up to 1 MiB.
//! Chunk n's nonce is the prefix and n (8 bytes, big-endian); its associated
//! data is one byte, 1 on the last chunk only. A changed, reordered or
//! cut-short file is refused.
//!
//! Kept: the newest 7 daily backups, 5 asked-for ones and 3 made by
//! update.sh before an update.

use crate::auth::Owner;
use crate::db::{audit, now};
use crate::{App, Shared, err};
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path as FsPath, PathBuf};
use tokio::io::AsyncReadExt;

const MAGIC: &[u8] = b"HKCB1\n";
const CHUNK: usize = 1 << 20;
const KEEP_DAILY: usize = 7;
const KEEP_ASKED: usize = 5;
const KEEP_UPDATE: usize = 3;
const LABEL: &str = "backup v1";
const DAILY_TIME: &str = "00:00";

type Err = (StatusCode, Json<Value>);

pub fn dir() -> PathBuf {
    PathBuf::from(std::env::var("BACKUP_DIR").unwrap_or_else(|_| "/backups".into()))
}

/// `code-20261223-031500-daily.hkcb`: only names Code makes are accepted.
fn valid_name(n: &str) -> bool {
    let Some(rest) = n
        .strip_prefix("code-")
        .and_then(|r| r.strip_suffix(".hkcb"))
    else {
        return false;
    };
    let parts: Vec<&str> = rest.split('-').collect();
    parts.len() == 3
        && parts[0].len() == 8
        && parts[1].len() == 6
        && parts[0]
            .bytes()
            .chain(parts[1].bytes())
            .all(|b| b.is_ascii_digit())
        && ["daily", "asked", "update"].contains(&parts[2])
}

/// UTC "20261223-031500" for a unix time.
pub(crate) fn stamp(t: i64) -> String {
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

fn nonce(prefix: &[u8; 16], n: u64) -> XNonce {
    let mut b = [0u8; 24];
    b[..16].copy_from_slice(prefix);
    b[16..].copy_from_slice(&n.to_be_bytes());
    *XNonce::from_slice(&b)
}

/// Encrypts everything `r` gives into `w` (the format above).
pub fn seal_stream(key: &[u8; 32], mut r: impl Read, mut w: impl Write) -> std::io::Result<()> {
    let c = XChaCha20Poly1305::new(key.into());
    let prefix: [u8; 16] = rand::random();
    w.write_all(MAGIC)?;
    w.write_all(&prefix)?;
    let mut buf = vec![0u8; CHUNK];
    let mut next = vec![0u8; CHUNK];
    let mut have = fill(&mut r, &mut buf)?;
    let mut n = 0u64;
    loop {
        // Read ahead one chunk so the last one is known when it's sealed.
        let more = if have == CHUNK {
            fill(&mut r, &mut next)?
        } else {
            0
        };
        let last = more == 0;
        let ct = c
            .encrypt(
                &nonce(&prefix, n),
                Payload {
                    msg: &buf[..have],
                    aad: &[last as u8],
                },
            )
            .map_err(|_| std::io::Error::other("encryption failed"))?;
        w.write_all(&(ct.len() as u32).to_be_bytes())?;
        w.write_all(&ct)?;
        if last {
            break;
        }
        std::mem::swap(&mut buf, &mut next);
        have = more;
        n += 1;
    }
    w.flush()
}

fn fill(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..])? {
            0 => break,
            k => got += k,
        }
    }
    Ok(got)
}

/// Decrypts a backup from `r` into `w`. Fails on a wrong key, any change, or
/// a file cut short: nothing it wrote before failing should be trusted.
pub fn open_stream(key: &[u8; 32], mut r: impl Read, mut w: impl Write) -> Result<(), String> {
    let c = XChaCha20Poly1305::new(key.into());
    let mut head = [0u8; 6 + 16];
    r.read_exact(&mut head)
        .map_err(|_| "That isn't a {c}ode backup.".to_string())?;
    if &head[..6] != MAGIC {
        return Err("That isn't a {c}ode backup.".into());
    }
    let prefix: [u8; 16] = head[6..].try_into().unwrap();
    let mut n = 0u64;
    loop {
        let mut len = [0u8; 4];
        r.read_exact(&mut len)
            .map_err(|_| "The backup is cut short.".to_string())?;
        let len = u32::from_be_bytes(len) as usize;
        if len > CHUNK + 16 {
            return Err("The backup is damaged.".into());
        }
        let mut ct = vec![0u8; len];
        r.read_exact(&mut ct)
            .map_err(|_| "The backup is cut short.".to_string())?;
        let opened = |last: u8| {
            c.decrypt(
                &nonce(&prefix, n),
                Payload {
                    msg: &ct,
                    aad: &[last],
                },
            )
            .ok()
        };
        let (pt, last) =
            match opened(0) {
                Some(p) => (p, false),
                None => match opened(1) {
                    Some(p) => (p, true),
                    None if n == 0 => return Err(
                        "This recovery key doesn't open that backup (or the backup was changed)."
                            .into(),
                    ),
                    None => return Err("The backup is damaged.".into()),
                },
            };
        w.write_all(&pt).map_err(|e| e.to_string())?;
        if last {
            let mut extra = [0u8; 1];
            if r.read(&mut extra).map_err(|e| e.to_string())? != 0 {
                return Err("The backup has something after its end.".into());
            }
            return Ok(());
        }
        n += 1;
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Info {
    pub name: String,
    pub size: u64,
    pub at: i64,
    pub kind: String,
}

pub fn list() -> Vec<Info> {
    let mut out: Vec<Info> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if !valid_name(&name) {
                return None;
            }
            let m = e.metadata().ok()?;
            let at = m
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs() as i64;
            let kind = name
                .rsplit('-')
                .next()
                .unwrap_or("")
                .trim_end_matches(".hkcb")
                .to_string();
            Some(Info {
                name,
                size: m.len(),
                at,
                kind,
            })
        })
        .collect();
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

fn prune() {
    use std::os::unix::fs::PermissionsExt;
    for b in list() {
        let _ =
            std::fs::set_permissions(dir().join(&b.name), std::fs::Permissions::from_mode(0o600));
    }
    for (kind, keep) in [
        ("daily", KEEP_DAILY),
        ("asked", KEEP_ASKED),
        ("update", KEEP_UPDATE),
    ] {
        for old in list().into_iter().filter(|b| b.kind == kind).skip(keep) {
            let _ = std::fs::remove_file(dir().join(old.name));
        }
    }
}

/// Makes one backup now. One at a time.
pub async fn make(app: &App, kind: &str) -> Result<Info, String> {
    let _one = app.backup_lock.lock().await;
    make_from(&app.db, &app.data, &app.git.keys, &app.vault, kind).await
}

/// The backup itself, given Code's parts: the API's (`make`), or opened by
/// `code-api backup` (update.sh, which backs up before every update).
pub async fn make_from(
    db: &std::sync::Mutex<rusqlite::Connection>,
    data: &FsPath,
    keys: &FsPath,
    vault: &crate::vault::Vault,
    kind: &str,
) -> Result<Info, String> {
    let lock = || db.lock().unwrap_or_else(|p| p.into_inner());
    let dir = dir();
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("The backups folder: {e}"))?;
    let t = now();
    let name = format!("code-{}-{kind}.hkcb", stamp(t));
    // The API and update.sh may back up at once: their work files differ.
    let tag: u32 = rand::random();
    let stage = dir.join(format!(".stage-{t}-{tag:08x}"));
    let part = dir.join(format!(".part-{t}-{tag:08x}"));
    let _ = tokio::fs::remove_dir_all(&stage).await;
    tokio::fs::create_dir_all(&stage)
        .await
        .map_err(|e| e.to_string())?;
    let result = async {
        // A consistent copy of the database, while Code keeps running.
        let db_copy = stage.join("code.db");
        lock()
            .execute("VACUUM INTO ?1", params![db_copy.to_string_lossy()])
            .map_err(|e| format!("Copying the database: {e}"))?;
        let mut args: Vec<String> = vec![
            "-czf".into(),
            "-".into(),
            "-C".into(),
            stage.to_string_lossy().into(),
            "code.db".into(),
        ];
        let present: Vec<&str> = ["repos", "views"]
            .into_iter()
            .filter(|d| data.join(d).is_dir())
            .collect();
        if !present.is_empty() {
            args.push("-C".into());
            args.push(data.to_string_lossy().into());
            args.extend(present.iter().map(|s| s.to_string()));
        }
        if keys.is_dir()
            && let (Some(parent), Some(leaf)) = (keys.parent(), keys.file_name())
        {
            args.push("-C".into());
            args.push(parent.to_string_lossy().into());
            args.push(leaf.to_string_lossy().into());
        }
        let key = vault.derive(LABEL);
        let part2 = part.clone();
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let mut child = std::process::Command::new("tar")
                .args(&args)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| format!("tar: {e}"))?;
            let out = {
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&part2)
                    .map_err(|e| e.to_string())?
            };
            let stdout = child.stdout.take().unwrap();
            seal_stream(&key, stdout, std::io::BufWriter::new(out)).map_err(|e| e.to_string())?;
            let res = child.wait_with_output().map_err(|e| e.to_string())?;
            if !res.status.success() {
                return Err(format!(
                    "tar: {}",
                    String::from_utf8_lossy(&res.stderr).trim()
                ));
            }
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())??;
        tokio::fs::rename(&part, dir.join(&name))
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&stage).await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&part).await;
        let db = lock();
        let _ = crate::ai::set_setting(&db, "backup_error", Some(&format!("{t} {e}")));
        audit(&db, None, "A backup failed", &e);
        return Err(e);
    }
    prune();
    let _ = crate::ai::set_setting(&lock(), "backup_error", None);
    list()
        .into_iter()
        .find(|b| b.name == name)
        .ok_or_else(|| "The backup didn't appear.".into())
}

/// `HH:MM` as minutes after midnight, UTC.
fn minutes(s: &str) -> Option<i64> {
    let (h, m) = s.split_once(':')?;
    let two = |p: &str| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit());
    if !two(h) || !two(m) {
        return None;
    }
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// When the daily backup is made, `HH:MM` in UTC.
fn daily_time(db: &rusqlite::Connection) -> String {
    crate::ai::setting(db, "backup_time")
        .filter(|v| minutes(v).is_some())
        .unwrap_or_else(|| DAILY_TIME.into())
}

/// The last time the daily backup's hour came round, at or before `t`.
fn last_slot(t: i64, minutes: i64) -> i64 {
    let at = minutes * 60;
    (t - at).div_euclid(86_400) * 86_400 + at
}

/// Called every minute: a daily backup when none was made since its time last
/// came round. A server that was off at that time makes it once it's back.
pub async fn due(app: &App) {
    let newest = list()
        .into_iter()
        .find(|b| b.kind == "daily")
        .map(|b| b.at)
        .unwrap_or(0);
    // After a failure, wait an hour before trying again.
    let (failed, at) = {
        let db = app.db();
        let failed: i64 = crate::ai::setting(&db, "backup_error")
            .and_then(|v| v.split(' ').next()?.parse().ok())
            .unwrap_or(0);
        (failed, minutes(&daily_time(&db)).unwrap_or(0))
    };
    let t = now();
    if newest < last_slot(t, at) && t - failed >= 3600 {
        let _ = make(app, "daily").await;
    }
}

pub async fn overview(State(app): State<Shared>, _: Owner) -> Json<Value> {
    let db = app.db();
    let saved: Option<i64> =
        crate::ai::setting(&db, "recovery_key_at").and_then(|v| v.parse().ok());
    let error = crate::ai::setting(&db, "backup_error")
        .map(|v| v.split_once(' ').map(|(_, e)| e.to_string()).unwrap_or(v));
    Json(json!({
        "backups": list(),
        "recovery_key_at": saved,
        "error": error,
        "time": daily_time(&db),
        "keep_daily": KEEP_DAILY,
        "keep_asked": KEEP_ASKED,
        "keep_update": KEEP_UPDATE,
        "offsite": crate::offsite::overview(&db),
    }))
}

#[derive(Deserialize)]
pub struct SetTime {
    time: String,
}

/// Sets when the daily backup is made (`HH:MM`, UTC).
pub async fn set_time(
    State(app): State<Shared>,
    Owner(me): Owner,
    Json(b): Json<SetTime>,
) -> Result<Json<Value>, Err> {
    if minutes(&b.time).is_none() {
        return Err(err(StatusCode::BAD_REQUEST, "Give a time like 00:00."));
    }
    let db = app.db();
    crate::ai::set_setting(&db, "backup_time", Some(&b.time)).map_err(|e| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Couldn't save the time: {e}"),
        )
    })?;
    audit(
        &db,
        Some(&me.name),
        "Changed the daily backup time",
        &format!("{} UTC", b.time),
    );
    Ok(Json(json!({ "time": b.time })))
}

pub async fn make_now(State(app): State<Shared>, Owner(me): Owner) -> Result<Json<Value>, Err> {
    let b = make(&app, "asked").await.map_err(|e| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("The backup failed: {e}"),
        )
    })?;
    audit(&app.db(), Some(&me.name), "Made a backup", &b.name);
    Ok(Json(json!(b)))
}

pub async fn download(
    State(app): State<Shared>,
    Owner(me): Owner,
    Path(name): Path<String>,
) -> Result<Response, Err> {
    if !valid_name(&name) {
        return Err(err(StatusCode::NOT_FOUND, "No such backup."));
    }
    let file = tokio::fs::File::open(dir().join(&name))
        .await
        .map_err(|_| err(StatusCode::NOT_FOUND, "No such backup."))?;
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    audit(&app.db(), Some(&me.name), "Downloaded a backup", &name);
    let stream = futures_util::stream::unfold(file, |mut f| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match f.read(&mut buf).await {
            Ok(0) | Err(_) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)), f))
            }
        }
    });
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct RecoveryBody {
    password: String,
    #[serde(default)]
    code: String,
}

/// The recovery key, as a text file. Asks for the password again, and the
/// two-step code when that's on: whoever has it and a backup has everything.
pub async fn recovery_key(
    State(app): State<Shared>,
    Owner(me): Owner,
    Json(b): Json<RecoveryBody>,
) -> Response {
    if let Err(r) = crate::account::recheck(&app, &me, &b.password).await {
        return r;
    }
    if me.two_step && !crate::twostep::accept(&app.db(), &app.vault, me.id, &b.code, now()) {
        return err(StatusCode::UNAUTHORIZED, "That sign-in code didn't match.").into_response();
    }
    let t = now();
    {
        let db = app.db();
        let _ = crate::ai::set_setting(&db, "recovery_key_at", Some(&t.to_string()));
        audit(&db, Some(&me.name), "Downloaded the recovery key", "");
    }
    let text = format!(
        "huko {{c}}ode recovery key for {host}\n\
         Downloaded {when} UTC by {who}.\n\n\
         {key}\n\n\
         Keep this somewhere safe and away from the server (a password manager is good).\n\
         Backups can only be opened with it: without it, nobody can restore them, you included.\n\
         With it and a backup, anyone can read everything Code holds, so never share it.\n\
         To restore: phase0/restore.sh <backup.hkcb> <this file>\n",
        host = app.host,
        when = stamp(t),
        who = me.name,
        key = app.vault.export_hex(),
    );
    (
        [
            (
                header::CONTENT_TYPE,
                "text/plain; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"huko-code-recovery-key.txt\"".to_string(),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        text,
    )
        .into_response()
}

/// `code-api backup`: one backup now (kind "update"), from the server's own
/// shell, while the API runs. Prints the file's name.
pub async fn backup_cli() -> Result<String, String> {
    let data = PathBuf::from(std::env::var("DATA_DIR").unwrap_or_else(|_| "/data".into()));
    let master_file = PathBuf::from(
        std::env::var("MASTER_KEY_FILE").unwrap_or_else(|_| "/keys/master.key".into()),
    );
    let keys = std::env::var("DEPLOY_KEYS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            master_file
                .parent()
                .map(|p| p.join("deploy"))
                .unwrap_or_else(|| data.join("keys"))
        });
    if !master_file.is_file() {
        return Err("No master key: Code hasn't run on this server yet.".into());
    }
    let vault =
        crate::vault::Vault::open(&master_file).map_err(|e| format!("The master key: {e}"))?;
    let db = crate::db::open(&data.join("code.db")).map_err(|e| format!("The database: {e}"))?;
    let db = std::sync::Mutex::new(db);
    let b = make_from(&db, &data, &keys, &vault, "update").await?;
    audit(
        &db.lock().unwrap_or_else(|p| p.into_inner()),
        None,
        "Made a backup before an update",
        &b.name,
    );
    Ok(b.name)
}

/// `code-api restore <backup> <recovery key file>`, run by restore.sh while
/// the API is stopped. Checks the key opens the whole backup before touching
/// anything; then puts the backup's database, projects and deploy keys in
/// place, and the recovery key as the master key. What was there is moved
/// to `before-restore-<time>/` folders, not deleted.
pub fn restore_cli(args: &[String]) -> Result<String, String> {
    let [backup, key_file] = args else {
        return Err("Usage: code-api restore <backup.hkcb> <recovery-key.txt>".into());
    };
    let key_text =
        std::fs::read_to_string(key_file).map_err(|e| format!("The recovery key file: {e}"))?;
    let master = crate::vault::Vault::parse_hex(&key_text)
        .ok_or("No recovery key (64 hex characters) in that file.")?;
    let vault = crate::vault::Vault::from_key(&master);
    let key = vault.derive(LABEL);
    let data = PathBuf::from(std::env::var("DATA_DIR").unwrap_or_else(|_| "/data".into()));
    let master_file = PathBuf::from(
        std::env::var("MASTER_KEY_FILE").unwrap_or_else(|_| "/keys/master.key".into()),
    );
    let keys_dir = master_file
        .parent()
        .map(|p| p.join("deploy"))
        .ok_or("MASTER_KEY_FILE has no folder")?;
    let t = now();
    let stage = data.join(format!(".restore-{t}"));
    std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;

    // 1. Open the whole backup into a folder of its own.
    let opened = (|| -> Result<(), String> {
        let f = std::fs::File::open(backup).map_err(|e| format!("The backup: {e}"))?;
        let mut tar = std::process::Command::new("tar")
            .args(["-xzf", "-", "-C"])
            .arg(&stage)
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("tar: {e}"))?;
        let stdin = tar.stdin.take().unwrap();
        let res = open_stream(&key, std::io::BufReader::new(f), stdin);
        let out = tar.wait_with_output().map_err(|e| e.to_string())?;
        res?;
        if !out.status.success() {
            return Err(format!(
                "tar: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        if !stage.join("code.db").is_file() {
            return Err("The backup has no database in it.".into());
        }
        Ok(())
    })();
    if let Err(e) = opened {
        let _ = std::fs::remove_dir_all(&stage);
        return Err(e);
    }

    // 2. Move what's there aside, then put the backup in place.
    let aside = data.join(format!("before-restore-{}", stamp(t)));
    std::fs::create_dir_all(&aside).map_err(|e| e.to_string())?;
    for name in ["code.db", "code.db-wal", "code.db-shm", "repos", "views"] {
        let from = data.join(name);
        if from.exists() {
            std::fs::rename(&from, aside.join(name))
                .map_err(|e| format!("Moving {name} aside: {e}"))?;
        }
    }
    for name in ["code.db", "repos", "views"] {
        let from = stage.join(name);
        if from.exists() {
            std::fs::rename(&from, data.join(name))
                .map_err(|e| format!("Putting {name} back: {e}"))?;
        }
    }
    let keys_aside = master_file
        .parent()
        .unwrap()
        .join(format!("before-restore-{}", stamp(t)));
    std::fs::create_dir_all(&keys_aside).map_err(|e| e.to_string())?;
    if keys_dir.exists() {
        move_dir(&keys_dir, &keys_aside.join("deploy"))?;
    }
    if stage.join("deploy").exists() {
        move_dir(&stage.join("deploy"), &keys_dir)?;
    }
    if master_file.exists() {
        std::fs::copy(&master_file, keys_aside.join("master.key")).map_err(|e| e.to_string())?;
    }
    std::fs::write(&master_file, vault.export_hex())
        .map_err(|e| format!("Writing the master key: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&master_file, std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::set_permissions(&keys_aside, std::fs::Permissions::from_mode(0o700));
    }
    let _ = std::fs::remove_dir_all(&stage);
    let old_db = aside.join("code.db");
    after_restore(
        &data.join("code.db"),
        old_db.is_file().then_some(old_db.as_path()),
        &stamp(t),
    )?;
    Ok(format!(
        "Restored. Everyone signs in again. What was here before is in {} and {} (delete them once Code works).",
        aside.display(),
        keys_aside.display()
    ))
}

/// `code-api unpack <backup|-> <recovery key file> <out.tar.gz|->`: opens a
/// backup into the plain tar.gz inside it, so the owner can look at what it
/// holds or take their data out without Code. `-` reads the backup from
/// stdin or writes to stdout (unpack.sh uses both). A file it writes is made
/// 0600 under a `.part` name and only takes its real name once the whole
/// backup opened: a wrong key or damaged backup leaves nothing behind. It
/// never overwrites a file.
pub fn unpack_cli(args: &[String]) -> Result<String, String> {
    let [backup, key_file, out] = args else {
        return Err(
            "Usage: code-api unpack <backup.hkcb | -> <recovery-key.txt> <out.tar.gz | ->".into(),
        );
    };
    let key_text =
        std::fs::read_to_string(key_file).map_err(|e| format!("The recovery key file: {e}"))?;
    let master = crate::vault::Vault::parse_hex(&key_text)
        .ok_or("No recovery key (64 hex characters) in that file.")?;
    let key = crate::vault::Vault::from_key(&master).derive(LABEL);
    let input: Box<dyn Read> = if backup == "-" {
        Box::new(std::io::stdin().lock())
    } else {
        Box::new(std::fs::File::open(backup).map_err(|e| format!("The backup: {e}"))?)
    };
    let input = std::io::BufReader::new(input);
    if out == "-" {
        let mut w = std::io::BufWriter::new(std::io::stdout().lock());
        open_stream(&key, input, &mut w)?;
        w.flush().map_err(|e| e.to_string())?;
        return Ok(String::new());
    }
    unpack_to(&key, input, FsPath::new(out))?;
    Ok(format!(
        "Unpacked into {out}. It holds code.db (SQLite; AI keys and two-step secrets in it stay sealed with the recovery key), repos/ and views/ (git), and deploy/ (the GitHub deploy keys, readable: keep this file as safe as the recovery key)."
    ))
}

fn unpack_to(key: &[u8; 32], input: impl Read, out: &FsPath) -> Result<(), String> {
    if out.exists() {
        return Err(format!(
            "{} is already there; give a new name.",
            out.display()
        ));
    }
    let mut part = out.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let f = o
        .open(&part)
        .map_err(|e| format!("Writing {}: {e}", part.display()))?;
    let mut w = std::io::BufWriter::new(f);
    let res = open_stream(key, input, &mut w).and_then(|()| {
        w.flush().map_err(|e| e.to_string())?;
        w.get_ref().sync_all().map_err(|e| e.to_string())
    });
    drop(w);
    match res.and_then(|()| {
        // A hard link fails if `out` appeared meanwhile, where rename would replace it.
        std::fs::hard_link(&part, out).map_err(|e| format!("Writing {}: {e}", out.display()))
    }) {
        Ok(()) => {
            let _ = std::fs::remove_file(&part);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

/// Makes the restored database safe to start on this server:
/// - Numbers carry on from the database it replaces, so no new workspace or
///   chat can take the number (and with it the volume or folder) of one made
///   after the backup.
/// - Every sign-in from the backup's time ends: someone signed out or
///   removed since must not get back in with an old cookie.
pub fn after_restore(db: &FsPath, old: Option<&FsPath>, when: &str) -> Result<(), String> {
    let c = rusqlite::Connection::open(db).map_err(|e| format!("The restored database: {e}"))?;
    let run = || -> rusqlite::Result<()> {
        if let Some(old) = old {
            c.execute("ATTACH DATABASE ?1 AS old", params![old.to_string_lossy()])?;
            let seqs: Vec<(String, i64)> = c
                .prepare("SELECT name, seq FROM old.sqlite_sequence")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (name, seq) in seqs {
                let n = c.execute(
                    "UPDATE main.sqlite_sequence SET seq = max(seq, ?2) WHERE name = ?1",
                    params![name, seq],
                )?;
                if n == 0 {
                    c.execute(
                        "INSERT INTO main.sqlite_sequence (name, seq) VALUES (?1, ?2)",
                        params![name, seq],
                    )?;
                }
            }
            c.execute("DETACH DATABASE old", [])?;
        }
        for t in ["sessions", "ws_sessions", "pv_sessions", "ai_tokens"] {
            let exists: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                params![t],
                |r| r.get(0),
            )?;
            if exists {
                c.execute(&format!("DELETE FROM {t}"), [])?;
            }
        }
        audit(
            &c,
            None,
            "Restored from a backup",
            &format!("at {when} UTC; everyone signs in again"),
        );
        Ok(())
    };
    run().map_err(|e| format!("Preparing the restored database: {e}"))
}

/// Moves a folder, across volumes too.
fn move_dir(from: &FsPath, to: &FsPath) -> Result<(), String> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_dir(from, to)?;
    std::fs::remove_dir_all(from).map_err(|e| e.to_string())
}

fn copy_dir(from: &FsPath, to: &FsPath) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in std::fs::read_dir(from).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        let dest = to.join(e.file_name());
        if e.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_dir(&e.path(), &dest)?;
        } else {
            std::fs::copy(e.path(), &dest).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_times() {
        assert_eq!(minutes("00:00"), Some(0));
        assert_eq!(minutes("23:59"), Some(1439));
        for bad in ["24:00", "12:60", "1:00", "+1:00", "", "noon", "12:00:00"] {
            assert_eq!(minutes(bad), None, "{bad}");
        }
        let day = 86_400 * 20_000;
        // Midnight: from the minute itself until the next one.
        assert_eq!(last_slot(day, 0), day);
        assert_eq!(last_slot(day + 86_399, 0), day);
        // 18:30: before it, yesterday's; after it, today's.
        let at = 18 * 60 + 30;
        assert_eq!(last_slot(day + 3600, at), day - 86_400 + at * 60);
        assert_eq!(last_slot(day + at * 60, at), day + at * 60);
    }

    #[test]
    fn names() {
        assert!(valid_name("code-20261223-031500-daily.hkcb"));
        assert!(valid_name("code-20261223-031500-asked.hkcb"));
        assert!(valid_name("code-20261223-031500-update.hkcb"));
        assert!(!valid_name("code-20261223-031500-daily.hkcb/../x"));
        assert!(!valid_name("../code-20261223-031500-daily.hkcb"));
        assert!(!valid_name("code-2026122-031500-daily.hkcb"));
        assert!(!valid_name("code-20261223-031500-other.hkcb"));
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_798_000_000), "20261223-042640");
        assert_eq!(stamp(951_782_400), "20000229-000000");
    }

    #[test]
    fn restored_numbers_carry_on_and_sign_ins_end() {
        let dir = std::env::temp_dir().join(format!("code-restore-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let (backup, current) = (dir.join("backup.db"), dir.join("current.db"));
        for (p, last) in [(&backup, 3), (&current, 9)] {
            let c = crate::db::open(p).unwrap();
            c.execute_batch(&format!(
                "INSERT INTO users (id, username, name, password, owner, created) VALUES (1, 'own', 'Own', 'x', 1, 0);
                 INSERT INTO projects (id, name, repo, branch, created) VALUES (1, 'web', 'a/b', 'main', 0);
                 INSERT INTO workspaces (id, project_id, user_id, created) VALUES ({last}, 1, 1, 0);
                 INSERT INTO sessions (token, user_id, created, expires) VALUES ('t', 1, 0, 9999999999);"
            ))
            .unwrap();
        }
        after_restore(&backup, Some(&current), "x").unwrap();
        let c = crate::db::open(&backup).unwrap();
        c.execute("DELETE FROM workspaces", []).unwrap();
        c.execute(
            "INSERT INTO workspaces (project_id, user_id, created) VALUES (1, 1, 0)",
            [],
        )
        .unwrap();
        assert_eq!(
            c.last_insert_rowid(),
            10,
            "a new workspace must not reuse 4..9"
        );
        let n: i64 = c
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sealed_streams_open_only_whole_and_with_the_key() {
        let key = [3u8; 32];
        for size in [0usize, 10, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK + 17] {
            let data: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
            let mut sealed = Vec::new();
            seal_stream(&key, &data[..], &mut sealed).unwrap();
            assert!(
                !sealed.windows(16).any(|w| size >= 16 && w == &data[..16]),
                "plaintext visible"
            );
            let mut out = Vec::new();
            open_stream(&key, &sealed[..], &mut out).unwrap();
            assert_eq!(out, data, "size {size}");
            // Wrong key.
            assert!(open_stream(&[4u8; 32], &sealed[..], &mut Vec::new()).is_err());
            // Cut short at any chunk boundary or inside one.
            for cut in [sealed.len() - 1, sealed.len() / 2, 23] {
                if cut < sealed.len() {
                    assert!(
                        open_stream(&key, &sealed[..cut], &mut Vec::new()).is_err(),
                        "cut {cut} of size {size}"
                    );
                }
            }
            // One bit changed.
            let mut bad = sealed.clone();
            let i = bad.len() - 5;
            bad[i] ^= 1;
            assert!(open_stream(&key, &bad[..], &mut Vec::new()).is_err());
            // Extra after the end.
            let mut long = sealed.clone();
            long.push(0);
            assert!(open_stream(&key, &long[..], &mut Vec::new()).is_err());
        }
        // Dropping the last chunk of a many-chunk file is refused (the chunk
        // before it isn't marked last).
        let data = vec![7u8; 2 * CHUNK + 5];
        let mut sealed = Vec::new();
        seal_stream(&key, &data[..], &mut sealed).unwrap();
        let first_two = 6 + 16 + 2 * (4 + CHUNK + 16);
        assert!(open_stream(&key, &sealed[..first_two], &mut Vec::new()).is_err());
    }

    #[test]
    fn unpack_writes_only_a_whole_backup_and_never_over_a_file() {
        let dir = std::env::temp_dir().join(format!("hkcb-unpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = [5u8; 32];
        let data: Vec<u8> = (0..CHUNK + 99).map(|i| (i % 253) as u8).collect();
        let mut sealed = Vec::new();
        seal_stream(&key, &data[..], &mut sealed).unwrap();

        let out = dir.join("out.tar.gz");
        unpack_to(&key, &sealed[..], &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), data);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&out).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(!dir.join("out.tar.gz.part").exists());
        // Never over a file that's there.
        assert!(unpack_to(&key, &sealed[..], &out).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), data);

        // Wrong key, cut short: nothing left behind.
        let bad = dir.join("bad.tar.gz");
        assert!(unpack_to(&[6u8; 32], &sealed[..], &bad).is_err());
        assert!(unpack_to(&key, &sealed[..sealed.len() - 3], &bad).is_err());
        assert!(!bad.exists());
        assert!(!dir.join("bad.tar.gz.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
