//! Code's share of the server: the most memory and disk the owner lets Code
//! use (Server card in the console). The API sends it with every start; 0
//! means no share (the whole server, and `MAX_WORKSPACES` decides).
//!
//! **Memory** is a real limit. Every workspace, preview and check container
//! has a hard memory limit of its own (the kernel enforces it), so Code's
//! most = what its own services use now + the limits of everything running.
//! A start goes ahead only if that, plus the new container's limit, fits the
//! share. Starts are checked one at a time (`Runner::admit`), so two can't
//! both squeeze into the last place.
//!
//! **Disk** is counted, not capped by the kernel (Docker's folders on an
//! ordinary disk have no size limit): Code's volumes and images, read from
//! Docker every minute at most. Once they reach the share, nothing new starts
//! until something is deleted or the share is raised. What's already running
//! keeps going, so it can go a little over.

use crate::Runner;
use bollard::query_parameters::{DataUsageOptions, ListContainersOptions, StatsOptions};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const MB: i64 = 1_048_576;

#[derive(Deserialize, Serialize, Default, Clone, Copy, Debug, PartialEq)]
pub struct Share {
    #[serde(default)]
    pub memory_mb: i64,
    #[serde(default)]
    pub disk_mb: i64,
}

/// What Code holds right now, in bytes.
#[derive(Serialize, Default, Debug)]
pub struct Usage {
    /// Code's own services (API, runner, proxies, Caddy), as used now.
    pub core: i64,
    /// The memory limits of the running workspaces, previews and checks.
    pub committed: i64,
    /// What all of Code's containers use now.
    pub actual: i64,
    /// Code's volumes and images.
    pub disk: i64,
    pub workspaces_running: usize,
}

/// What kind of Code container this is, from its labels: its memory limit
/// if it's a workspace, preview or check; None for Code's own services;
/// skipped (Err) if it isn't Code's at all.
fn kind(r: &Runner, labels: &HashMap<String, String>) -> Result<Option<i64>, ()> {
    if labels.contains_key("huko.workspace") || labels.contains_key("huko.check") {
        Ok(Some(r.memory))
    } else if labels.contains_key("huko.preview") {
        Ok(Some(r.preview_memory))
    } else if labels.get("com.docker.compose.project") == Some(&r.compose) {
        Ok(None)
    } else {
        Err(())
    }
}

async fn used(r: &Runner, name: &str) -> i64 {
    let mut s = r.docker.stats(
        name,
        Some(StatsOptions {
            stream: false,
            one_shot: true,
        }),
    );
    match s.next().await {
        Some(Ok(st)) => st.memory_stats.and_then(|m| m.usage).unwrap_or(0) as i64,
        _ => 0,
    }
}

pub async fn usage(r: &Runner) -> Result<Usage, String> {
    let running = r
        .docker
        .list_containers(Some(ListContainersOptions {
            filters: Some(HashMap::from([(
                "status".to_string(),
                vec!["running".to_string()],
            )])),
            ..Default::default()
        }))
        .await
        .map_err(|e| e.to_string())?;
    let mut u = Usage::default();
    let mut names = Vec::new();
    for c in &running {
        let labels = c.labels.clone().unwrap_or_default();
        let Ok(limit) = kind(r, &labels) else {
            continue;
        };
        let Some(name) = c.names.as_ref().and_then(|n| n.first()) else {
            continue;
        };
        let name = name.trim_start_matches('/').to_string();
        if labels.contains_key("huko.workspace") {
            u.workspaces_running += 1;
        }
        names.push((name, limit));
    }
    let now = futures_util::future::join_all(names.iter().map(|(n, _)| used(r, n))).await;
    for ((_, limit), now) in names.iter().zip(now) {
        u.actual += now;
        match limit {
            Some(l) => u.committed += l,
            None => u.core += now,
        }
    }
    u.disk = disk(r).await?;
    Ok(u)
}

/// Code's volumes and images in bytes, kept for a minute (Docker has to add
/// up every volume to answer).
async fn disk(r: &Runner) -> Result<i64, String> {
    let mut cache = r.disk_cache.lock().await;
    if let Some((at, v)) = *cache
        && at.elapsed() < Duration::from_secs(60)
    {
        return Ok(v);
    }
    let df = r
        .docker
        // All kinds: bollard can't encode the `type` filter list.
        .df(Some(DataUsageOptions {
            _type: None,
            verbose: true,
        }))
        .await
        .map_err(|e| e.to_string())?;
    let items = |v: Option<Vec<serde_json::Value>>| v.unwrap_or_default();
    let vols = items(df.volume_usage.and_then(|v| v.items));
    let imgs = items(df.image_usage.and_then(|v| v.items));
    let v = code_disk(&r.compose, &r.image, &vols, &imgs);
    *cache = Some((Instant::now(), v));
    Ok(v)
}

/// Code's part of Docker's lists: volumes made by Code (`huko-…`, or the
/// compose project's), and Code's images (the workspace image's family).
fn code_disk(
    compose: &str,
    image: &str,
    vols: &[serde_json::Value],
    imgs: &[serde_json::Value],
) -> i64 {
    let project = format!("{compose}_");
    let family = image
        .split_once('/')
        .map(|(f, _)| format!("{f}/"))
        .unwrap_or_else(|| image.to_string());
    let vol: i64 = vols
        .iter()
        .filter(|v| {
            let n = v["Name"].as_str().unwrap_or("");
            n.starts_with("huko-") || n.starts_with(&project)
        })
        .map(|v| v["UsageData"]["Size"].as_i64().unwrap_or(0).max(0))
        .sum();
    let img: i64 = imgs
        .iter()
        .filter(|i| {
            i["RepoTags"].as_array().is_some_and(|t| {
                t.iter()
                    .filter_map(|t| t.as_str())
                    .any(|t| t.starts_with(&family))
            })
        })
        .map(|i| i["Size"].as_i64().unwrap_or(0).max(0))
        .sum();
    vol + img
}

/// May something with memory limit `need` (bytes) start now? Plain words if not.
pub fn fits(share: Share, u: &Usage, need: i64, what: &str) -> Result<(), String> {
    let gb = |b: i64| {
        let g = b as f64 / (1024.0 * MB as f64);
        if g < 10.0 {
            format!("{:.1} GB", g).replace(".0 GB", " GB")
        } else {
            format!("{} GB", g.round())
        }
    };
    if share.disk_mb > 0 && u.disk >= share.disk_mb * MB {
        return Err(format!(
            "Code has used its disk share ({} of {}). Delete workspaces that aren't needed on the Workspaces page, or raise the share on the Server card.",
            gb(u.disk),
            gb(share.disk_mb * MB)
        ));
    }
    if share.memory_mb > 0 && u.core + u.committed + need > share.memory_mb * MB {
        return Err(format!(
            "Not enough room in Code's memory share ({}) for another {what}: {} is taken. Stop a workspace or preview, or raise the share on the Server card.",
            gb(share.memory_mb * MB),
            gb(u.core + u.committed)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(core: i64, committed: i64, disk: i64) -> Usage {
        Usage {
            core: core * MB,
            committed: committed * MB,
            actual: 0,
            disk: disk * MB,
            workspaces_running: 0,
        }
    }

    #[test]
    fn only_codes_volumes_and_images_count() {
        let vols = serde_json::json!([
            {"Name": "huko-ws-1-work", "UsageData": {"Size": 100}},
            {"Name": "huko-code-phase0_code-data", "UsageData": {"Size": 20}},
            {"Name": "someone-elses", "UsageData": {"Size": 5000}},
            {"Name": "huko-pv-w1", "UsageData": {"Size": -1}},
        ]);
        let imgs = serde_json::json!([
            {"RepoTags": ["huko-code/workspace:latest"], "Size": 7},
            {"RepoTags": ["postgres:16"], "Size": 9000},
            {"RepoTags": null, "Size": 3},
        ]);
        let d = code_disk(
            "huko-code-phase0",
            "huko-code/workspace",
            vols.as_array().unwrap(),
            imgs.as_array().unwrap(),
        );
        assert_eq!(d, 127);
    }

    #[test]
    fn no_share_means_no_limit() {
        assert!(
            fits(
                Share::default(),
                &u(500, 90_000, 900_000),
                1536 * MB,
                "workspace"
            )
            .is_ok()
        );
    }

    #[test]
    fn memory_share_counts_services_and_limits() {
        let s = Share {
            memory_mb: 8192,
            disk_mb: 0,
        };
        // 500 MB of services + 4 workspaces of 1.5 GB = 6.5 GB; a 5th fits (7.99 GB).
        assert!(fits(s, &u(500, 4 * 1536, 0), 1536 * MB, "workspace").is_ok());
        // A 6th doesn't.
        let e = fits(s, &u(500, 5 * 1536, 0), 1536 * MB, "workspace").unwrap_err();
        assert!(e.contains("memory share (8 GB)"), "{e}");
        // Exactly full is fine; one byte over isn't.
        assert!(fits(s, &u(0, 8192 - 1536, 0), 1536 * MB, "workspace").is_ok());
        assert!(fits(s, &u(0, 8192 - 1536, 0), 1536 * MB + 1, "workspace").is_err());
    }

    #[test]
    fn disk_share_stops_new_starts_once_reached() {
        let s = Share {
            memory_mb: 0,
            disk_mb: 50 * 1024,
        };
        assert!(fits(s, &u(0, 0, 50 * 1024 - 1), MB, "preview").is_ok());
        let e = fits(s, &u(0, 0, 50 * 1024), MB, "preview").unwrap_err();
        assert!(e.contains("disk share (50 GB of 50 GB)"), "{e}");
    }
}
