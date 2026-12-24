//! The server card (owner only): the machine's memory and disk, what's in
//! use, and how much of it Code's workspaces and previews take.
//!
//! Read from inside the API's container: `/proc/meminfo` there is the whole
//! machine's (containers share the kernel), and the disk is the one holding
//! Code's data volume, which is where Docker keeps workspaces too.

use crate::auth::Owner;
use crate::{App, Shared};
use axum::Json;
use axum::extract::State;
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

pub async fn overview(State(app): State<Shared>, _: Owner) -> Json<Value> {
    Json(read(&app).await)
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
    json!({ "ram": ram, "disk": disk, "code": code })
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
