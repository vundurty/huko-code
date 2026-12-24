//! The server card (owner only): the machine's memory and disk, what's in
//! use, and how much of it Code's workspaces and previews take.
//!
//! **Code's share:** the owner can let Code use only part of the server
//! (e.g. 8 GB of 32). It's kept in settings (`share_memory_mb`,
//! `share_disk_mb`) and sent with every start; the runner refuses a start
//! that wouldn't fit (runner's share.rs says how each is counted).
//!
//! Read from inside the API's container: `/proc/meminfo` there is the whole
//! machine's (containers share the kernel), and the disk is the one holding
//! Code's data volume, which is where Docker keeps workspaces too.

use crate::auth::Owner;
use crate::db::audit;
use crate::{App, Err, Shared, err};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

/// Memory from a `/proc/meminfo` text, in bytes: (total, available, swap
/// total, swap free). "Available" is what programs can still get, counting
/// the disk cache the kernel hands back on demand, so used = total − available.
pub fn parse_meminfo(text: &str) -> Option<(u64, u64, u64, u64)> {
    let field = |name: &str| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .map(|kb| kb * 1024)
    };
    Some((
        field("MemTotal")?,
        field("MemAvailable")?,
        field("SwapTotal").unwrap_or(0),
        field("SwapFree").unwrap_or(0),
    ))
}

/// (total, free for ordinary programs) of the filesystem holding `dir`, in bytes.
fn disk(dir: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `s` a writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let block = s.f_frsize as u64;
    Some((s.f_blocks as u64 * block, s.f_bavail as u64 * block))
}

/// Code's share as the runner wants it: `{memory_mb, disk_mb}`, 0 = none.
pub fn share(db: &rusqlite::Connection) -> Value {
    let get = |k: &str| {
        crate::ai::setting(db, k)
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0)
    };
    json!({ "memory_mb": get("share_memory_mb"), "disk_mb": get("share_disk_mb") })
}

pub async fn overview(State(app): State<Shared>, _: Owner) -> Json<Value> {
    Json(read(&app).await)
}

#[derive(Deserialize)]
pub struct SetShare {
    /// GB; None = the whole server.
    memory_gb: Option<f64>,
    disk_gb: Option<f64>,
}

/// Smallest memory share: Code's own services and one workspace.
const SERVICES_MB: i64 = 1024;
const MIN_DISK_MB: i64 = 10 * 1024;

pub async fn set_share(
    State(app): State<Shared>,
    Owner(me): Owner,
    Json(b): Json<SetShare>,
) -> Result<Json<Value>, Err> {
    let now = read(&app).await;
    let total = |k: &str| now[k]["total_mb"].as_i64().unwrap_or(0);
    let workspace = now["code"]["workspace_memory_mb"].as_i64().unwrap_or(1536);
    let mb = |gb: Option<f64>| -> Result<Option<i64>, Err> {
        match gb {
            None => Ok(None),
            Some(g) if g.is_finite() && g > 0.0 && g < 1e6 => Ok(Some((g * 1024.0).round() as i64)),
            Some(_) => Err(err(StatusCode::BAD_REQUEST, "Give a number of GB.")),
        }
    };
    let (memory, disk) = (mb(b.memory_gb)?, mb(b.disk_gb)?);
    let gb = |m: i64| format!("{} GB", (m as f64 / 1024.0 * 10.0).round() / 10.0);
    if let Some(m) = memory {
        let least = SERVICES_MB + workspace;
        if m < least {
            return Err(err(
                StatusCode::BAD_REQUEST,
                &format!(
                    "Code needs at least {} of memory: its own services and one workspace.",
                    gb(least)
                ),
            ));
        }
        if total("ram") > 0 && m > total("ram") {
            return Err(err(
                StatusCode::BAD_REQUEST,
                &format!("The server has {} of memory.", gb(total("ram"))),
            ));
        }
    }
    if let Some(d) = disk {
        if d < MIN_DISK_MB {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Code needs at least 10 GB of disk.",
            ));
        }
        if total("disk") > 0 && d > total("disk") {
            return Err(err(
                StatusCode::BAD_REQUEST,
                &format!("The server has {} of disk.", gb(total("disk"))),
            ));
        }
    }
    {
        let db = app.db();
        let set = |k: &str, v: Option<i64>| {
            crate::ai::set_setting(&db, k, v.map(|v| v.to_string()).as_deref())
                .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Couldn't save that."))
        };
        set("share_memory_mb", memory)?;
        set("share_disk_mb", disk)?;
        let say = |v: Option<i64>| v.map(gb).unwrap_or_else(|| "the whole server".into());
        audit(
            &db,
            Some(&me.name),
            "Set Code's share of the server",
            &format!("memory {}, disk {}", say(memory), say(disk)),
        );
    }
    Ok(Json(read(&app).await))
}

async fn read(app: &App) -> Value {
    const MB: u64 = 1_048_576;
    let mem = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|t| parse_meminfo(&t));
    let ram = mem.map(|(total, avail, swap_total, swap_free)| {
        json!({
            "total_mb": total / MB, "used_mb": total.saturating_sub(avail) / MB,
            "swap_total_mb": swap_total / MB, "swap_used_mb": swap_total.saturating_sub(swap_free) / MB,
        })
    });
    let disk = disk(&app.data).map(|(total, free)| {
        json!({ "total_mb": total / MB, "used_mb": total.saturating_sub(free) / MB })
    });
    let code = match &app.runner {
        Some(r) => match r.list().await {
            Ok(l) => {
                let running: Vec<_> = l.workspaces.iter().filter(|w| w.running).collect();
                let previews = r
                    .call("/previews", None)
                    .await
                    .ok()
                    .and_then(|v| {
                        v["previews"]
                            .as_array()
                            .map(|a| a.iter().filter(|p| p["running"] == true).count())
                    })
                    .unwrap_or(0);
                json!({
                    "workspaces_running": running.len(), "workspaces_max": l.max,
                    "workspaces_used_mb": running.iter().filter_map(|w| w.memory_mb).sum::<i64>(),
                    "workspace_memory_mb": l.workspace_memory_mb,
                    "previews_running": previews, "previews_max": l.max_previews,
                    "preview_memory_mb": l.preview_memory_mb,
                })
            }
            Err(_) => Value::Null,
        },
        None => Value::Null,
    };
    let using = match &app.runner {
        Some(r) => r.call("/usage", None).await.ok(),
        None => None,
    };
    let share = share(&app.db());
    json!({ "ram": ram, "disk": disk, "code": code, "share": share, "using": using })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meminfo() {
        let t = "MemTotal:        3880000 kB\nMemFree:          600000 kB\nMemAvailable:    3100000 kB\nBuffers: 1 kB\nSwapTotal:       2097148 kB\nSwapFree:        2096636 kB\n";
        assert_eq!(
            parse_meminfo(t),
            Some((
                3_880_000 * 1024,
                3_100_000 * 1024,
                2_097_148 * 1024,
                2_096_636 * 1024
            ))
        );
        assert_eq!(parse_meminfo("MemTotal: 5 kB\n"), None);
        // "MemTotalX" isn't "MemTotal".
        assert_eq!(parse_meminfo("MemTotalX: 5 kB\nMemAvailable: 1 kB\n"), None);
    }

    #[test]
    fn disk_of_a_real_folder() {
        let (total, free) = disk(Path::new("/")).unwrap();
        assert!(total > 0 && free <= total);
        assert!(disk(Path::new("/no/such/folder/here")).is_none());
    }
}
