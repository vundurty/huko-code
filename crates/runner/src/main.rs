//! The workspace runner: the only part of Code that talks to Docker.
//!
//! Docker access is as good as root on the server, so the API (which faces
//! the internet) doesn't get it. It asks this small service instead, over a
//! private network, with a shared token. The runner can only do a handful of
//! fixed things: start, stop or delete workspace number N for project P,
//! list workspaces, stop idle ones, run the image's own `send.sh` in
//! workspace N to collect its work for review, run a review's checks in
//! a throwaway container, and run previews. It builds every container the same
//! way, from one image with fixed limits and mounts, so even a broken-into
//! API can't ask for a privileged container or a host folder.
//!
//! Each workspace gets:
//! - its own internal network (no internet) that only Caddy, the model proxy
//!   and the package proxy join, so workspaces can't reach each other;
//! - two volumes, `/home/node` (settings, extensions) and `/workspace` (the
//!   checkout), that outlive the container;
//! - the project's bare repo from the API's volume, read-only, to clone from.
//!
//! The container itself is thrown away on stop and made fresh on start, so a
//! new image reaches everyone at their next start.
//!
//! Settings (environment):
//! - `RUNNER_TOKEN` (required): what the API sends as `Authorization: Bearer`.
//! - `COMPOSE_PROJECT`: the compose project of Caddy and the proxies.
//! - `CODE_DATA_VOLUME`: the API's data volume, holding `repos/<id>.git`.
//! - `WORKSPACE_IMAGE`, `WORKSPACE_MEMORY_MB`, `WORKSPACE_CPUS`.
//! - `MAX_WORKSPACES`: how many may run at once (the server's memory decides).
//! - `IDLE_MINUTES`: stop a workspace nobody has used for this long.
//! - `WORKSPACE_ENV`: `KEY=value` items, separated by spaces, added to every
//!   workspace (model proxy address and token, model names). Never provider
//!   keys.
//! - `MAX_PREVIEWS`, `PREVIEW_MEMORY_MB`: previews running at once, and each
//!   one's memory.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bollard::Docker;
use bollard::models::{
    ContainerCreateBody, EndpointSettings, HostConfig, Mount, MountType, MountVolumeOptions,
    NetworkConnectRequest, NetworkCreateRequest, NetworkDisconnectRequest, NetworkingConfig,
    RestartPolicy, RestartPolicyNameEnum, VolumeCreateRequest,
};
use bollard::query_parameters::{
    CreateContainerOptions, ListContainersOptions, RemoveContainerOptions, StatsOptions,
    StopContainerOptions,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

mod share;

struct Runner {
    docker: Docker,
    token: String,
    compose: String,
    data_volume: String,
    image: String,
    memory: i64,
    cpus: f64,
    max: usize,
    idle: i64,
    extra_env: Vec<String>,
    /// One review check at a time: each is as big as a workspace.
    checks: tokio::sync::Mutex<()>,
    max_previews: usize,
    preview_memory: i64,
    /// One start at a time, so Code's share is checked against what's really there.
    admit: tokio::sync::Mutex<()>,
    /// Code's disk use and when it was read (share.rs).
    disk_cache: tokio::sync::Mutex<Option<(std::time::Instant, i64)>>,
}

type Shared = Arc<Runner>;

fn env(k: &str, d: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| d.to_string())
}

/// Names for workspace N. The network alias is what Caddy dials.
fn container(id: i64) -> String {
    format!("huko-ws-{id}")
}
fn network(id: i64) -> String {
    format!("huko-ws-{id}")
}
pub fn alias(id: i64) -> String {
    format!("ws-{id}")
}
fn volume(id: i64, what: &str) -> String {
    format!("huko-ws-{id}-{what}")
}

const HEARTBEAT: &str = "/home/node/.local/share/code-server/heartbeat";

#[derive(Deserialize)]
struct Start {
    project_id: i64,
    /// Shown in commits and the editor.
    name: String,
    username: String,
    /// The project's main branch, checked out on first start.
    branch: String,
    /// The console's address, for the {c}ode extension's links.
    console: String,
    /// Whether the role may download and upload files in the editor.
    files: bool,
    /// The agents' AI token (new each start) and the models this person can
    /// use. Never a provider key: the model proxy swaps the token for one.
    #[serde(default)]
    ai: Option<Ai>,
    /// Folder rules: the person whose view repo the workspace gets instead of
    /// the real one (`views/<project>-<person>.git` in the data volume).
    #[serde(default)]
    view_of: Option<i64>,
    /// With a view: VS Code globs for read-only files, `{include, exclude}`.
    #[serde(default)]
    readonly: Option<Readonly>,
    /// Chat-only: no editor at all. code-server doesn't start; only the
    /// image's own scripts (chat turns, sends) run inside.
    #[serde(default)]
    chat_only: bool,
    /// Code's share of the server (share.rs); 0s = none.
    #[serde(default)]
    share: share::Share,
}

#[derive(Deserialize, Serialize)]
struct Readonly {
    include: Vec<String>,
    exclude: Vec<String>,
}

impl Readonly {
    fn ok(&self) -> bool {
        let all = || self.include.iter().chain(self.exclude.iter());
        self.include.len() + self.exclude.len() <= 5_000
            && all().map(|g| g.len()).sum::<usize>() <= 200_000
            && all().all(|g| !g.is_empty() && g.len() <= 1_000 && !g.chars().any(char::is_control))
    }
}

impl Start {
    /// Where in the data volume the workspace's origin repo is.
    fn origin(&self) -> String {
        match self.view_of {
            Some(u) => format!("views/{}-{u}.git", self.project_id),
            None => format!("repos/{}.git", self.project_id),
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Ai {
    token: String,
    model: Option<String>,
    models: Vec<AiModel>,
}

#[derive(Deserialize, Serialize)]
struct AiModel {
    name: String,
    /// Which API formats reach it: anthropic, chat, responses.
    formats: Vec<String>,
    context: i64,
}

/// A model name as agents use it, e.g. `deepseek/deepseek-flash`.
fn model_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:/@".contains(c))
}

impl Ai {
    fn ok(&self) -> bool {
        self.token.len() == 64
            && self.token.bytes().all(|b| b.is_ascii_hexdigit())
            && self.model.as_deref().is_none_or(model_name)
            && self.models.len() <= 200
            && self.models.iter().all(|m| {
                model_name(&m.name)
                    && (1_000..=100_000_000).contains(&m.context)
                    && m.formats.len() <= 3
                    && m.formats
                        .iter()
                        .all(|f| ["anthropic", "chat", "responses"].contains(&f.as_str()))
            })
    }
}

#[derive(Serialize)]
struct Status {
    id: i64,
    project_id: i64,
    /// False when only its volumes are left (stopped, files kept).
    container: bool,
    running: bool,
    ready: bool,
    /// Unix time it started.
    started: i64,
    memory_mb: Option<i64>,
}

fn deny(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

fn authorised(r: &Runner, h: &HeaderMap) -> bool {
    let want = format!("Bearer {}", r.token);
    h.get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.len() == want.len()
                && v.bytes()
                    .zip(want.bytes())
                    .fold(0u8, |d, (a, b)| d | (a ^ b))
                    == 0
        })
}

/// Whether a username or name can go into an environment variable as is.
fn plain(s: &str, max: usize) -> bool {
    !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

/// The compose service containers a workspace network needs: Caddy (the
/// `preview` service), the model proxy and the package proxy.
async fn helpers(r: &Runner) -> Result<Vec<(String, String)>, String> {
    services(r, &["preview", "model-proxy", "pkg-proxy"]).await
}

/// The containers of some compose services, with each one's service name.
async fn services(r: &Runner, names: &[&str]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for &service in names {
        let filters = HashMap::from([(
            "label".to_string(),
            vec![
                format!("com.docker.compose.project={}", r.compose),
                format!("com.docker.compose.service={service}"),
            ],
        )]);
        let found = r
            .docker
            .list_containers(Some(ListContainersOptions {
                filters: Some(filters),
                ..Default::default()
            }))
            .await
            .map_err(|e| e.to_string())?;
        let id = found
            .first()
            .and_then(|c| c.id.clone())
            .ok_or_else(|| format!("{service} isn't running"))?;
        out.push((id, service.to_string()));
    }
    Ok(out)
}

/// Joins Caddy and the two proxies to workspace N's network. Safe to repeat:
/// a redeploy recreates those containers, and the reaper calls this again.
async fn connect_helpers(r: &Runner, id: i64) -> Result<(), String> {
    for (cid, service) in helpers(r).await? {
        let res = r
            .docker
            .connect_network(
                &network(id),
                NetworkConnectRequest {
                    container: cid,
                    endpoint_config: Some(EndpointSettings {
                        aliases: Some(vec![service]),
                        ..Default::default()
                    }),
                },
            )
            .await;
        if let Err(e) = res {
            let msg = e.to_string();
            if !msg.contains("already exists") && !msg.contains("already attached") {
                return Err(msg);
            }
        }
    }
    Ok(())
}

async fn start(
    State(r): State<Shared>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Start>,
) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    if id <= 0
        || b.project_id <= 0
        || !plain(&b.name, 60)
        || !plain(&b.username, 40)
        || !plain(&b.branch, 200)
        || !plain(&b.console, 200)
        || b.ai.as_ref().is_some_and(|a| !a.ok())
        || b.view_of.is_some_and(|u| u <= 0)
        || b.readonly.as_ref().is_some_and(|r| !r.ok())
    {
        return deny(StatusCode::BAD_REQUEST, "bad request");
    }
    match start_one(&r, id, &b).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err((code, msg)) => deny(code, &msg),
    }
}

async fn start_one(r: &Runner, id: i64, b: &Start) -> Result<(), (StatusCode, String)> {
    let fail = |e: String| (StatusCode::INTERNAL_SERVER_ERROR, e);
    let _admit = r.admit.lock().await;
    let running = list(r).await.map_err(fail)?;
    if running.iter().any(|s| s.id == id && s.running) {
        return Ok(());
    }
    // With a memory share, the share decides how many fit; without, MAX_WORKSPACES.
    if b.share != share::Share::default() {
        let u = share::usage(r).await.map_err(fail)?;
        share::fits(b.share, &u, r.memory, "workspace").map_err(|m| (StatusCode::CONFLICT, m))?;
    }
    if b.share.memory_mb == 0 && running.iter().filter(|s| s.running).count() >= r.max {
        return Err((
            StatusCode::CONFLICT,
            format!(
                "The server is running its limit of {} workspaces. Stop one on the Workspaces page, or wait for one to stop on its own.",
                r.max
            ),
        ));
    }
    // A stopped container from before: remove it and make a fresh one.
    let _ = r
        .docker
        .remove_container(
            &container(id),
            Some(RemoveContainerOptions {
                force: true,
                ..Default::default()
            }),
        )
        .await;

    // Its own network, with no way out, joined by the three helpers.
    let net = network(id);
    if r.docker.inspect_network(&net, None).await.is_err() {
        r.docker
            .create_network(NetworkCreateRequest {
                name: net.clone(),
                driver: Some("bridge".into()),
                internal: Some(true),
                labels: Some(HashMap::from([("huko.workspace".into(), id.to_string())])),
                ..Default::default()
            })
            .await
            .map_err(|e| fail(e.to_string()))?;
    }
    connect_helpers(r, id).await.map_err(fail)?;

    for what in ["home", "work"] {
        r.docker
            .create_volume(VolumeCreateRequest {
                name: Some(volume(id, what)),
                labels: Some(HashMap::from([
                    ("huko.workspace".into(), id.to_string()),
                    ("huko.project".into(), b.project_id.to_string()),
                ])),
                ..Default::default()
            })
            .await
            .map_err(|e| fail(e.to_string()))?;
    }

    let mut env = vec![
        format!("HUKO_NAME={}", b.name),
        format!("HUKO_USERNAME={}", b.username),
        format!("HUKO_BRANCH={}", b.branch),
        format!("HUKO_CONSOLE={}", b.console),
        format!("HUKO_FILES={}", if b.files { 1 } else { 0 }),
        format!("HUKO_PROJECT={}", b.project_id),
        format!("HUKO_WORKSPACE={id}"),
    ];
    if let Some(ro) = &b.readonly {
        env.push(format!(
            "HUKO_READONLY={}",
            serde_json::to_string(ro).unwrap_or_default()
        ));
    }
    if b.chat_only {
        env.push("HUKO_CHAT_ONLY=1".into());
    }
    env.extend(r.extra_env.iter().cloned());
    // After WORKSPACE_ENV, so these win. Both agent families present the token.
    if let Some(ai) = &b.ai {
        env.push(format!("ANTHROPIC_API_KEY={}", ai.token));
        env.push(format!("OPENAI_API_KEY={}", ai.token));
        env.push(format!("HUKO_MODEL={}", ai.model.as_deref().unwrap_or("")));
        env.push(format!(
            "HUKO_MODELS={}",
            serde_json::to_string(&ai.models).unwrap_or_else(|_| "[]".into())
        ));
    }
    let vol = |source: String, target: &str, read_only: bool, subpath: Option<String>| Mount {
        typ: Some(MountType::VOLUME),
        source: Some(source),
        target: Some(target.into()),
        read_only: Some(read_only),
        volume_options: subpath.map(|s| MountVolumeOptions {
            subpath: Some(s),
            no_copy: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    // Chat-only workspaces have no code-server to ask: ready once set up.
    let healthcheck = b.chat_only.then(|| bollard::models::HealthConfig {
        test: Some(vec!["CMD-SHELL".into(), "test -f /tmp/huko-ready".into()]),
        interval: Some(2_000_000_000),
        timeout: Some(2_000_000_000),
        retries: Some(3),
        start_period: Some(0),
        start_interval: None,
    });
    let body = ContainerCreateBody {
        image: Some(r.image.clone()),
        env: Some(env),
        healthcheck,
        labels: Some(HashMap::from([
            ("huko.workspace".into(), id.to_string()),
            ("huko.project".into(), b.project_id.to_string()),
        ])),
        host_config: Some(HostConfig {
            mounts: Some(vec![
                vol(volume(id, "home"), "/home/node", false, None),
                vol(volume(id, "work"), "/workspace", false, None),
                vol(
                    r.data_volume.clone(),
                    "/srv/origin.git",
                    true,
                    Some(b.origin()),
                ),
            ]),
            tmpfs: Some(HashMap::from([(
                "/tmp".into(),
                "size=512m,mode=1777".into(),
            )])),
            readonly_rootfs: Some(true),
            cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges:true".into()]),
            memory: Some(r.memory),
            memory_swap: Some(r.memory + r.memory / 2),
            nano_cpus: Some((r.cpus * 1e9) as i64),
            pids_limit: Some(512),
            init: Some(true),
            network_mode: Some(net.clone()),
            // No IPv6: `localhost` would mean ::1 to dev servers (Vite, for
            // one), and VS Code's port forwarding only tries IPv4, so
            // `npm run dev` ran but couldn't be opened.
            sysctls: Some(HashMap::from([
                ("net.ipv6.conf.all.disable_ipv6".into(), "1".into()),
                ("net.ipv6.conf.default.disable_ipv6".into(), "1".into()),
                ("net.ipv6.conf.lo.disable_ipv6".into(), "1".into()),
            ])),
            restart_policy: Some(RestartPolicy {
                name: Some(RestartPolicyNameEnum::NO),
                ..Default::default()
            }),
            ..Default::default()
        }),
        networking_config: Some(NetworkingConfig {
            endpoints_config: Some(HashMap::from([(
                net.clone(),
                EndpointSettings {
                    aliases: Some(vec![alias(id)]),
                    ..Default::default()
                },
            )])),
        }),
        ..Default::default()
    };
    r.docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(container(id)),
                ..Default::default()
            }),
            body,
        )
        .await
        .map_err(|e| fail(e.to_string()))?;
    r.docker
        .start_container(&container(id), None)
        .await
        .map_err(|e| fail(e.to_string()))?;
    Ok(())
}

/// Stops and removes the container and its network. The volumes stay.
async fn stop_one(r: &Runner, id: i64) {
    let _ = r
        .docker
        .stop_container(
            &container(id),
            Some(StopContainerOptions {
                t: Some(10),
                ..Default::default()
            }),
        )
        .await;
    let _ = r
        .docker
        .remove_container(
            &container(id),
            Some(RemoveContainerOptions {
                force: true,
                ..Default::default()
            }),
        )
        .await;
    if let Ok(helpers) = helpers(r).await {
        for (cid, _) in helpers {
            let _ = r
                .docker
                .disconnect_network(
                    &network(id),
                    NetworkDisconnectRequest {
                        container: cid,
                        force: Some(true),
                    },
                )
                .await;
        }
    }
    let _ = r.docker.remove_network(&network(id)).await;
}

async fn stop(State(r): State<Shared>, h: HeaderMap, Path(id): Path<i64>) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    stop_one(&r, id).await;
    Json(json!({ "ok": true })).into_response()
}

/// Stops it and deletes its volumes: for a member removed from a project, or
/// a project removed from the server.
async fn delete(State(r): State<Shared>, h: HeaderMap, Path(id): Path<i64>) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    stop_one(&r, id).await;
    for what in ["home", "work"] {
        let _ = r
            .docker
            .remove_volume(
                &volume(id, what),
                None::<bollard::query_parameters::RemoveVolumeOptions>,
            )
            .await;
    }
    Json(json!({ "ok": true })).into_response()
}

async fn list(r: &Runner) -> Result<Vec<Status>, String> {
    let filters = HashMap::from([("label".to_string(), vec!["huko.workspace".to_string()])]);
    let found = r
        .docker
        .list_containers(Some(ListContainersOptions {
            all: true,
            filters: Some(filters),
            ..Default::default()
        }))
        .await
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for c in found {
        let labels = c.labels.clone().unwrap_or_default();
        let (Some(id), Some(pid)) = (
            labels.get("huko.workspace").and_then(|s| s.parse().ok()),
            labels.get("huko.project").and_then(|s| s.parse().ok()),
        ) else {
            continue;
        };
        let running = c.state.map(|s| s.to_string() == "running").unwrap_or(false);
        let ready = c
            .health
            .and_then(|h| h.status)
            .map(|s| s.to_string() == "healthy")
            .unwrap_or(false);
        out.push(Status {
            id,
            project_id: pid,
            container: true,
            running,
            ready: running && ready,
            started: c.created.unwrap_or(0),
            memory_mb: None,
        });
    }
    // Stopped workspaces have no container, only their volumes.
    let vols = r
        .docker
        .list_volumes(Some(bollard::query_parameters::ListVolumesOptions {
            filters: Some(HashMap::from([(
                "label".to_string(),
                vec!["huko.workspace".to_string()],
            )])),
        }))
        .await
        .map_err(|e| e.to_string())?;
    for v in vols.volumes.unwrap_or_default() {
        let Some(id) = v
            .labels
            .get("huko.workspace")
            .and_then(|s| s.parse::<i64>().ok())
        else {
            continue;
        };
        if !out.iter().any(|s| s.id == id) {
            let pid = v
                .labels
                .get("huko.project")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            out.push(Status {
                id,
                project_id: pid,
                container: false,
                running: false,
                ready: false,
                started: 0,
                memory_mb: None,
            });
        }
    }
    Ok(out)
}

async fn memory_mb(r: &Runner, id: i64) -> Option<i64> {
    let mut s = r.docker.stats(
        &container(id),
        Some(StatsOptions {
            stream: false,
            one_shot: true,
        }),
    );
    let st = s.next().await?.ok()?;
    st.memory_stats?.usage.map(|u| (u / 1_048_576) as i64)
}

async fn status(State(r): State<Shared>, h: HeaderMap) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    match list(&r).await {
        Ok(mut all) => {
            for s in all.iter_mut().filter(|s| s.running) {
                s.memory_mb = memory_mb(&r, s.id).await;
            }
            Json(json!({
                "workspaces": all, "max": r.max, "idle_minutes": r.idle / 60,
                "workspace_memory_mb": r.memory / 1_048_576,
                "max_previews": r.max_previews,
                "preview_memory_mb": r.preview_memory / 1_048_576,
            }))
            .into_response()
        }
        Err(e) => deny(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// Most a workspace may send for review in one go.
const MAX_BUNDLE: usize = 100 * 1024 * 1024;

#[derive(Deserialize)]
struct Send {
    /// The commit message for changes not committed yet.
    #[serde(default)]
    title: String,
    /// A snapshot for a preview: nothing is committed in the workspace, and
    /// "nothing new" is an empty answer (204), not an error.
    #[serde(default)]
    preview: bool,
    /// A chat's work (its own worktree) instead of the editor's checkout.
    #[serde(default)]
    chat: Option<i64>,
}

/// "Send for review": runs the image's own `send.sh` in workspace N (the
/// member can't change it: the image is read-only) and returns the git
/// bundle it prints. What's in the bundle came from the member, so the API
/// checks it; the runner only carries it.
async fn bundle(
    State(r): State<Shared>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<Send>,
) -> Response {
    use bollard::container::LogOutput;
    use bollard::exec::{CreateExecOptions, StartExecResults};
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    if id <= 0
        || !(b.preview || plain(&b.title, 200))
        || b.title.chars().any(char::is_control)
        || b.chat.is_some_and(|c| c <= 0)
    {
        return deny(StatusCode::BAD_REQUEST, "bad request");
    }
    let mut env = vec![format!("HUKO_TITLE={}", b.title)];
    if let Some(c) = b.chat {
        env.push(format!("HUKO_DIR={}", chat_dir(c)));
    }
    if b.preview {
        env.push("HUKO_PREVIEW=1".into());
    }
    let made = r
        .docker
        .create_exec(
            &container(id),
            CreateExecOptions {
                cmd: Some(vec!["/bin/sh".to_string(), "/opt/huko/send.sh".to_string()]),
                env: Some(env),
                attach_stdout: Some(true),
                attach_stderr: Some(true),
                ..Default::default()
            },
        )
        .await;
    let Ok(exec) = made else {
        return deny(
            StatusCode::CONFLICT,
            "Start the workspace first: its work is sent from inside it.",
        );
    };
    let Ok(StartExecResults::Attached { mut output, .. }) =
        r.docker.start_exec(&exec.id, None).await
    else {
        return deny(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Couldn't run the send step in the workspace.",
        );
    };
    let (mut out, mut err) = (Vec::new(), String::new());
    let work = async {
        while let Some(chunk) = output.next().await {
            match chunk {
                Ok(LogOutput::StdOut { message }) => {
                    if out.len() + message.len() > MAX_BUNDLE {
                        return false;
                    }
                    out.extend_from_slice(&message);
                }
                Ok(LogOutput::StdErr { message }) if err.len() < 4000 => {
                    err.push_str(&String::from_utf8_lossy(&message));
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        true
    };
    match tokio::time::timeout(Duration::from_secs(120), work).await {
        Ok(true) => {}
        Ok(false) => {
            return deny(
                StatusCode::PAYLOAD_TOO_LARGE,
                "The work is over 100 MB. Check that .gitignore leaves out folders like node_modules and build output.",
            );
        }
        Err(_) => {
            return deny(
                StatusCode::GATEWAY_TIMEOUT,
                "Sending took over two minutes.",
            );
        }
    }
    let code = r
        .docker
        .inspect_exec(&exec.id)
        .await
        .ok()
        .and_then(|i| i.exit_code)
        .unwrap_or(-1);
    match code {
        0 => (
            StatusCode::OK,
            [("content-type", "application/octet-stream")],
            out,
        )
            .into_response(),
        3 if b.preview => StatusCode::NO_CONTENT.into_response(),
        3 => deny(
            StatusCode::CONFLICT,
            "Nothing to send: there are no changes since main.",
        ),
        _ => {
            let last = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            let last: String = last.chars().take(300).collect();
            deny(
                StatusCode::UNPROCESSABLE_ENTITY,
                &if last.is_empty() {
                    "The send step failed in the workspace.".to_string()
                } else {
                    format!("The send step failed: {last}")
                },
            )
        }
    }
}

/// Where chat N's work lives in its workspace: a git worktree of the
/// project, on its own branch.
fn chat_dir(chat: i64) -> String {
    format!("/workspace/chats/{chat}")
}

/// Longest a chat turn may take, in seconds (chat.sh's own cut-off).
const CHAT_SECS: u64 = 15 * 60;

#[derive(Deserialize)]
struct ChatTurn {
    chat: i64,
    /// `claude` or `opencode`.
    agent: String,
    message: String,
    model: String,
    /// The agent's own session, to continue the conversation.
    #[serde(default)]
    session: String,
    /// Added to the agent's system prompt (chat-only members).
    #[serde(default)]
    rule: String,
    /// The branch a new chat starts from.
    branch: String,
    /// When the chat was made: its worktree is marked with it, so one left
    /// by an older chat with the same number (after a restore) is replaced.
    #[serde(default)]
    born: i64,
}

impl ChatTurn {
    fn ok(&self) -> bool {
        // Messages and the rule may have line breaks and tabs, nothing else
        // below a space.
        let text = |s: &str, max: usize| {
            s.len() <= max && !s.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
        };
        self.chat > 0
            && ["claude", "opencode"].contains(&self.agent.as_str())
            && !self.message.trim().is_empty()
            && text(&self.message, 20_000)
            && model_name(&self.model)
            && self.session.len() <= 120
            && self
                .session
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
            && text(&self.rule, 10_000)
            && plain(&self.branch, 200)
            && self.born >= 0
    }
}

/// One chat turn: runs the image's `chat.sh` in workspace N and streams what
/// the agent prints (one JSON object a line) as it comes. A last line,
/// `{"type":"huko_exit",...}`, carries the exit code and the end of its
/// error output. The message and rule go in as environment values, never
/// into a script.
async fn chat_turn(
    State(r): State<Shared>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(b): Json<ChatTurn>,
) -> Response {
    use bollard::container::LogOutput;
    use bollard::exec::{CreateExecOptions, StartExecResults};
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    if id <= 0 || !b.ok() {
        return deny(StatusCode::BAD_REQUEST, "bad request");
    }
    let env = vec![
        format!("HUKO_CHAT={}", b.chat),
        format!("HUKO_AGENT={}", b.agent),
        format!("HUKO_BRANCH={}", b.branch),
        format!("HUKO_CHAT_BORN={}", b.born),
        format!("HUKO_CHAT_SECS={CHAT_SECS}"),
        format!("MSG={}", b.message),
        format!("MODEL={}", b.model),
        format!("SID={}", b.session),
        format!("RULE={}", b.rule),
    ];
    let made = r
        .docker
        .create_exec(
            &container(id),
            CreateExecOptions {
                cmd: Some(vec!["/bin/sh".to_string(), "/opt/huko/chat.sh".to_string()]),
                env: Some(env),
                attach_stdout: Some(true),
                attach_stderr: Some(true),
                ..Default::default()
            },
        )
        .await;
    let Ok(exec) = made else {
        return deny(StatusCode::CONFLICT, "The workspace isn't running.");
    };
    let Ok(StartExecResults::Attached { mut output, .. }) =
        r.docker.start_exec(&exec.id, None).await
    else {
        return deny(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Couldn't start the agent in the workspace.",
        );
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    let docker = r.docker.clone();
    tokio::spawn(async move {
        let mut err = String::new();
        while let Some(chunk) = output.next().await {
            match chunk {
                Ok(LogOutput::StdOut { message }) => {
                    // The API may have gone; the agent still finishes.
                    let _ = tx.send(message.to_vec()).await;
                }
                Ok(LogOutput::StdErr { message }) => {
                    err.push_str(&String::from_utf8_lossy(&message));
                    if err.len() > 8000 {
                        err.drain(..err.len() - 4000);
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let code = docker
            .inspect_exec(&exec.id)
            .await
            .ok()
            .and_then(|i| i.exit_code)
            .unwrap_or(-1);
        let tail: String = err
            .chars()
            .rev()
            .take(2000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let last = json!({ "type": "huko_exit", "code": code, "stderr": tail });
        let _ = tx.send(format!("\n{last}\n").into_bytes()).await;
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|b| (Ok::<_, std::io::Error>(b), rx))
    });
    (
        StatusCode::OK,
        [("content-type", "application/x-ndjson")],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

/// Stops chat N's running turn in workspace W.
async fn chat_stop(
    State(r): State<Shared>,
    h: HeaderMap,
    Path((id, chat)): Path<(i64, i64)>,
) -> Response {
    use bollard::exec::{CreateExecOptions, StartExecResults};
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    if id <= 0 || chat <= 0 {
        return deny(StatusCode::BAD_REQUEST, "bad request");
    }
    let cmd =
        "p=$(cat /tmp/huko-chat-$HUKO_CHAT.pid 2>/dev/null) && kill -TERM \"$p\" 2>/dev/null; true";
    if let Ok(exec) = r
        .docker
        .create_exec(
            &container(id),
            CreateExecOptions {
                cmd: Some(vec!["sh".to_string(), "-c".to_string(), cmd.to_string()]),
                env: Some(vec![format!("HUKO_CHAT={chat}")]),
                attach_stdout: Some(true),
                ..Default::default()
            },
        )
        .await
        && let Ok(StartExecResults::Attached { mut output, .. }) =
            r.docker.start_exec(&exec.id, None).await
    {
        while output.next().await.is_some() {}
    }
    Json(json!({ "ok": true })).into_response()
}

/// Longest a check may take, and most of its log kept.
const MAX_CHECK_MINUTES: u64 = 30;
const MAX_LOG: usize = 200_000;
/// The network checks run on: no internet, only the package proxy.
const CHECK_NET: &str = "huko-checks";

#[derive(Deserialize)]
struct Check {
    project_id: i64,
    review: i64,
    commit: String,
    command: String,
    minutes: u64,
    #[serde(default)]
    share: share::Share,
}

/// Checks for a review: the image's `check.sh` in a throwaway container,
/// built like a workspace (read-only root, no capabilities, the same limits)
/// but with a fresh copy of the review's commit, the project's check
/// command, and only the package proxy to talk to. Its log and exit code go
/// back to the API; the container and its files are deleted.
async fn check(State(r): State<Shared>, h: HeaderMap, Json(b): Json<Check>) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    if b.project_id <= 0
        || b.review <= 0
        || b.commit.len() != 40
        || !b.commit.bytes().all(|c| c.is_ascii_hexdigit())
        || b.command.trim().is_empty()
        || b.command.len() > 2000
        || b.command.contains('\0')
        || !(1..=MAX_CHECK_MINUTES).contains(&b.minutes)
    {
        return deny(StatusCode::BAD_REQUEST, "bad request");
    }
    let _one = r.checks.lock().await;
    match run_check(&r, &b).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => deny(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn run_check(r: &Runner, b: &Check) -> Result<serde_json::Value, String> {
    use bollard::query_parameters::{LogsOptions, RemoveVolumeOptions, WaitContainerOptions};
    let name = format!("huko-check-{}", b.review);
    let work = format!("huko-check-{}-work", b.review);
    let admit = r.admit.lock().await;
    if b.share != share::Share::default() {
        let u = share::usage(r).await?;
        if let Err(m) = share::fits(b.share, &u, r.memory, "check") {
            return Ok(json!({ "busy": true, "why": m }));
        }
    }
    let busy = list(r).await?.iter().filter(|s| s.running).count();
    if b.share.memory_mb == 0 && busy >= r.max {
        return Ok(json!({ "busy": true }));
    }
    let _ = r
        .docker
        .remove_container(
            &name,
            Some(RemoveContainerOptions {
                force: true,
                ..Default::default()
            }),
        )
        .await;
    let _ = r
        .docker
        .remove_volume(&work, None::<RemoveVolumeOptions>)
        .await;

    if r.docker.inspect_network(CHECK_NET, None).await.is_err() {
        r.docker
            .create_network(NetworkCreateRequest {
                name: CHECK_NET.into(),
                driver: Some("bridge".into()),
                internal: Some(true),
                ..Default::default()
            })
            .await
            .map_err(|e| e.to_string())?;
    }
    for (cid, service) in services(r, &["pkg-proxy"]).await? {
        let res = r
            .docker
            .connect_network(
                CHECK_NET,
                NetworkConnectRequest {
                    container: cid,
                    endpoint_config: Some(EndpointSettings {
                        aliases: Some(vec![service]),
                        ..Default::default()
                    }),
                },
            )
            .await;
        if let Err(e) = res {
            let msg = e.to_string();
            if !msg.contains("already exists") && !msg.contains("already attached") {
                return Err(msg);
            }
        }
    }
    r.docker
        .create_volume(VolumeCreateRequest {
            name: Some(work.clone()),
            labels: Some(HashMap::from([("huko.check".into(), b.review.to_string())])),
            ..Default::default()
        })
        .await
        .map_err(|e| e.to_string())?;

    let mut env = vec![
        format!("HUKO_REVIEW={}", b.review),
        format!("HUKO_COMMIT={}", b.commit),
        format!("HUKO_CHECK={}", b.command),
        "HOME=/work/home".to_string(),
        "CI=true".to_string(),
    ];
    // The package proxy's address and the like; never a key (AI calls have
    // no route from here anyway).
    env.extend(
        r.extra_env
            .iter()
            .filter(|e| !e.contains("_BASE_URL="))
            .cloned(),
    );
    let mount = |source: String, target: &str, read_only: bool, subpath: Option<String>| Mount {
        typ: Some(MountType::VOLUME),
        source: Some(source),
        target: Some(target.into()),
        read_only: Some(read_only),
        volume_options: subpath.map(|s| MountVolumeOptions {
            subpath: Some(s),
            no_copy: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    let body = ContainerCreateBody {
        image: Some(r.image.clone()),
        entrypoint: Some(vec!["/bin/sh".into()]),
        cmd: Some(vec!["/opt/huko/check.sh".into()]),
        env: Some(env),
        labels: Some(HashMap::from([
            ("huko.check".into(), b.review.to_string()),
            ("huko.project".into(), b.project_id.to_string()),
        ])),
        host_config: Some(HostConfig {
            mounts: Some(vec![
                mount(work.clone(), "/work", false, None),
                mount(
                    r.data_volume.clone(),
                    "/srv/origin.git",
                    true,
                    Some(format!("repos/{}.git", b.project_id)),
                ),
            ]),
            tmpfs: Some(HashMap::from([(
                "/tmp".into(),
                "size=512m,mode=1777".into(),
            )])),
            readonly_rootfs: Some(true),
            cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges:true".into()]),
            memory: Some(r.memory),
            memory_swap: Some(r.memory + r.memory / 2),
            nano_cpus: Some((r.cpus * 1e9) as i64),
            pids_limit: Some(512),
            init: Some(true),
            network_mode: Some(CHECK_NET.into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    r.docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(name.clone()),
                ..Default::default()
            }),
            body,
        )
        .await
        .map_err(|e| e.to_string())?;
    drop(admit);
    let started = std::time::Instant::now();
    r.docker
        .start_container(&name, None)
        .await
        .map_err(|e| e.to_string())?;

    let mut waiting = r.docker.wait_container(&name, None::<WaitContainerOptions>);
    let limit = Duration::from_secs(b.minutes * 60);
    let (code, timed_out) = match tokio::time::timeout(limit, waiting.next()).await {
        Ok(Some(Ok(w))) => (w.status_code, false),
        // A non-zero exit comes back as an error carrying the code.
        Ok(Some(Err(bollard::errors::Error::DockerContainerWaitError { code, .. }))) => {
            (code, false)
        }
        Ok(_) => (-1, false),
        Err(_) => {
            let _ = r
                .docker
                .stop_container(
                    &name,
                    Some(StopContainerOptions {
                        t: Some(5),
                        ..Default::default()
                    }),
                )
                .await;
            (-1, true)
        }
    };
    let seconds = started.elapsed().as_secs();
    let mut logs = r.docker.logs(
        &name,
        Some(LogsOptions {
            stdout: true,
            stderr: true,
            tail: "4000".into(),
            ..Default::default()
        }),
    );
    let mut log = Vec::new();
    while let Some(Ok(chunk)) = logs.next().await {
        log.extend_from_slice(&chunk.into_bytes());
    }
    if log.len() > MAX_LOG {
        log.drain(..log.len() - MAX_LOG);
    }
    let _ = r
        .docker
        .remove_container(
            &name,
            Some(RemoveContainerOptions {
                force: true,
                ..Default::default()
            }),
        )
        .await;
    let _ = r
        .docker
        .remove_volume(&work, None::<RemoveVolumeOptions>)
        .await;
    Ok(json!({
        "exit_code": code, "timed_out": timed_out, "seconds": seconds,
        "log": String::from_utf8_lossy(&log),
    }))
}

// ---- Previews -------------------------------------------------------------
//
// A preview runs the project's preview command on one commit, in a container
// built like a check (read-only root, no capabilities, no keys), on its own
// internal network that only Caddy and the package proxy join. Its key says
// whose it is: `w<workspace>` (someone's work) or `r<review>`. Its `/work`
// volume outlives the container, so packages installed last time are kept.

fn preview_key(k: &str) -> bool {
    let mut c = k.chars();
    matches!(c.next(), Some('w' | 'r' | 'c'))
        && (2..=13).contains(&k.len())
        && c.clone().all(|c| c.is_ascii_digit())
        && !k[1..].starts_with('0')
}
fn pv_container(key: &str) -> String {
    format!("huko-pv-{key}")
}
fn pv_network(key: &str) -> String {
    format!("huko-pv-{key}")
}
/// What Caddy dials on the preview's network.
fn pv_alias(key: &str) -> String {
    format!("pv-{key}")
}
fn pv_volume(key: &str) -> String {
    format!("huko-pv-{key}-work")
}

/// The refs a preview may show: someone's snapshot, a review, or a branch.
fn preview_ref(r: &str) -> bool {
    let ok_chars = r.len() <= 250
        && !r.contains("..")
        && !r.contains("//")
        && !r.ends_with('/')
        && r.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._/".contains(c));
    let digits = |s: &str| !s.is_empty() && s.len() <= 12 && s.chars().all(|c| c.is_ascii_digit());
    ok_chars
        && (r.strip_prefix("refs/previews/w").is_some_and(digits)
            || r.strip_prefix("refs/previews/c").is_some_and(digits)
            || r.strip_prefix("refs/reviews/").is_some_and(digits)
            || r.strip_prefix("refs/heads/").is_some_and(|b| !b.is_empty()))
}

#[derive(Deserialize)]
struct PreviewStart {
    key: String,
    project_id: i64,
    /// Where the commit is in the project's bare repo.
    git_ref: String,
    commit: String,
    command: String,
    port: u16,
    #[serde(default)]
    share: share::Share,
}

impl PreviewStart {
    fn ok(&self) -> bool {
        preview_key(&self.key)
            && self.project_id > 0
            && preview_ref(&self.git_ref)
            && self.commit.len() == 40
            && self.commit.bytes().all(|c| c.is_ascii_hexdigit())
            && !self.command.trim().is_empty()
            && self.command.len() <= 2000
            && !self.command.contains('\0')
            && self.port >= 1024
    }
}

#[derive(Serialize, Default, Clone)]
struct PreviewStatus {
    key: String,
    project_id: i64,
    /// False when only its files are left (stopped).
    container: bool,
    running: bool,
    /// Its port answers.
    ready: bool,
    started: i64,
    /// Set once it has stopped by itself (the command ended or crashed).
    exit_code: Option<i64>,
    /// The commit it shows.
    commit: String,
}

/// Joins compose services to a network under their service names. Safe to
/// repeat.
async fn join(r: &Runner, net: &str, names: &[&str]) -> Result<(), String> {
    for (cid, service) in services(r, names).await? {
        let res = r
            .docker
            .connect_network(
                net,
                NetworkConnectRequest {
                    container: cid,
                    endpoint_config: Some(EndpointSettings {
                        aliases: Some(vec![service]),
                        ..Default::default()
                    }),
                },
            )
            .await;
        if let Err(e) = res {
            let msg = e.to_string();
            if !msg.contains("already exists") && !msg.contains("already attached") {
                return Err(msg);
            }
        }
    }
    Ok(())
}

async fn preview_list(r: &Runner) -> Result<Vec<PreviewStatus>, String> {
    let filters = HashMap::from([("label".to_string(), vec!["huko.preview".to_string()])]);
    let found = r
        .docker
        .list_containers(Some(ListContainersOptions {
            all: true,
            filters: Some(filters),
            ..Default::default()
        }))
        .await
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for c in found {
        let labels = c.labels.clone().unwrap_or_default();
        let Some(key) = labels
            .get("huko.preview")
            .filter(|k| preview_key(k))
            .cloned()
        else {
            continue;
        };
        let project_id = labels
            .get("huko.project")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let commit = labels.get("huko.commit").cloned().unwrap_or_default();
        let running = c.state.as_ref().is_some_and(|s| s.to_string() == "running");
        let ready = running
            && c.health
                .as_ref()
                .and_then(|h| h.status.as_ref())
                .is_some_and(|s| s.to_string() == "healthy");
        let exit_code = if running {
            None
        } else {
            r.docker
                .inspect_container(&pv_container(&key), None)
                .await
                .ok()
                .and_then(|i| i.state)
                .and_then(|s| s.exit_code)
        };
        out.push(PreviewStatus {
            key,
            project_id,
            container: true,
            running,
            ready,
            started: c.created.unwrap_or(0),
            exit_code,
            commit,
        });
    }
    // Stopped previews leave their files: listed too, so the API can delete
    // them once their workspace or review is gone.
    let vols = r
        .docker
        .list_volumes(Some(bollard::query_parameters::ListVolumesOptions {
            filters: Some(HashMap::from([(
                "label".to_string(),
                vec!["huko.preview".to_string()],
            )])),
        }))
        .await
        .map_err(|e| e.to_string())?;
    for v in vols.volumes.unwrap_or_default() {
        let Some(key) = v
            .labels
            .get("huko.preview")
            .filter(|k| preview_key(k))
            .cloned()
        else {
            continue;
        };
        if !out.iter().any(|p| p.key == key) {
            let project_id = v
                .labels
                .get("huko.project")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            out.push(PreviewStatus {
                key,
                project_id,
                ..Default::default()
            });
        }
    }
    Ok(out)
}

/// What Code holds now (share.rs), for the Server card.
async fn usage(State(r): State<Shared>, h: HeaderMap) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    match share::usage(&r).await {
        Ok(u) => Json(json!({
            "core_mb": u.core / 1_048_576, "committed_mb": u.committed / 1_048_576,
            "actual_mb": u.actual / 1_048_576, "disk_mb": u.disk / 1_048_576,
            "workspaces_running": u.workspaces_running,
            "workspace_memory_mb": r.memory / 1_048_576,
        }))
        .into_response(),
        Err(e) => deny(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn previews(State(r): State<Shared>, h: HeaderMap) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    match preview_list(&r).await {
        Ok(all) => Json(json!({ "previews": all, "max": r.max_previews })).into_response(),
        Err(e) => deny(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn preview_start(
    State(r): State<Shared>,
    h: HeaderMap,
    Json(b): Json<PreviewStart>,
) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    if !b.ok() {
        return deny(StatusCode::BAD_REQUEST, "bad request");
    }
    match start_preview(&r, &b).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err((code, msg)) => deny(code, &msg),
    }
}

async fn start_preview(r: &Runner, b: &PreviewStart) -> Result<(), (StatusCode, String)> {
    let fail = |e: String| (StatusCode::INTERNAL_SERVER_ERROR, e);
    let _admit = r.admit.lock().await;
    let others = preview_list(r)
        .await
        .map_err(fail)?
        .into_iter()
        .filter(|p| p.running && p.key != b.key)
        .count();
    if others >= r.max_previews {
        return Err((
            StatusCode::CONFLICT,
            format!(
                "The server is running its limit of {} previews.",
                r.max_previews
            ),
        ));
    }
    if b.share != share::Share::default() {
        let u = share::usage(r).await.map_err(fail)?;
        // A preview being started again replaces its own container: don't count it twice.
        let own = preview_list(r)
            .await
            .map_err(fail)?
            .iter()
            .any(|p| p.running && p.key == b.key);
        let need = if own { 0 } else { r.preview_memory };
        share::fits(b.share, &u, need, "preview").map_err(|m| (StatusCode::CONFLICT, m))?;
    }
    let name = pv_container(&b.key);
    let _ = r
        .docker
        .remove_container(
            &name,
            Some(RemoveContainerOptions {
                force: true,
                ..Default::default()
            }),
        )
        .await;
    let net = pv_network(&b.key);
    if r.docker.inspect_network(&net, None).await.is_err() {
        r.docker
            .create_network(NetworkCreateRequest {
                name: net.clone(),
                driver: Some("bridge".into()),
                internal: Some(true),
                labels: Some(HashMap::from([("huko.preview".into(), b.key.clone())])),
                ..Default::default()
            })
            .await
            .map_err(|e| fail(e.to_string()))?;
    }
    join(r, &net, &["preview", "pkg-proxy"])
        .await
        .map_err(fail)?;
    r.docker
        .create_volume(VolumeCreateRequest {
            name: Some(pv_volume(&b.key)),
            labels: Some(HashMap::from([
                ("huko.preview".into(), b.key.clone()),
                ("huko.project".into(), b.project_id.to_string()),
            ])),
            ..Default::default()
        })
        .await
        .map_err(|e| fail(e.to_string()))?;

    let mut env = vec![
        format!("HUKO_REF={}", b.git_ref),
        format!("HUKO_COMMIT={}", b.commit),
        format!("HUKO_RUN={}", b.command),
        format!("PORT={}", b.port),
        "HOST=0.0.0.0".to_string(),
        "HOME=/work/home".to_string(),
    ];
    // The package proxy's address; no AI address or token (no route either).
    env.extend(
        r.extra_env
            .iter()
            .filter(|e| {
                !e.contains("_BASE_URL=") && !e.contains("_API_KEY=") && !e.contains("TOKEN=")
            })
            .cloned(),
    );
    let mount = |source: String, target: &str, read_only: bool, subpath: Option<String>| Mount {
        typ: Some(MountType::VOLUME),
        source: Some(source),
        target: Some(target.into()),
        read_only: Some(read_only),
        volume_options: subpath.map(|s| MountVolumeOptions {
            subpath: Some(s),
            no_copy: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    let secs = |n: i64| n * 1_000_000_000;
    let body = ContainerCreateBody {
        image: Some(r.image.clone()),
        entrypoint: Some(vec!["/bin/sh".into()]),
        cmd: Some(vec!["/opt/huko/preview.sh".into()]),
        env: Some(env),
        labels: Some(HashMap::from([
            ("huko.preview".into(), b.key.clone()),
            ("huko.project".into(), b.project_id.to_string()),
            ("huko.commit".into(), b.commit.clone()),
        ])),
        // Ready once anything answers on the port, whatever the status code.
        healthcheck: Some(bollard::models::HealthConfig {
            test: Some(vec![
                "CMD-SHELL".into(),
                format!(
                    "curl -s -o /dev/null --max-time 2 http://127.0.0.1:{}/",
                    b.port
                ),
            ]),
            interval: Some(secs(3)),
            timeout: Some(secs(3)),
            retries: Some(2),
            start_period: Some(0),
            start_interval: None,
        }),
        host_config: Some(HostConfig {
            mounts: Some(vec![
                mount(pv_volume(&b.key), "/work", false, None),
                mount(
                    r.data_volume.clone(),
                    "/srv/origin.git",
                    true,
                    Some(format!("repos/{}.git", b.project_id)),
                ),
            ]),
            tmpfs: Some(HashMap::from([(
                "/tmp".into(),
                "size=512m,mode=1777".into(),
            )])),
            readonly_rootfs: Some(true),
            cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges:true".into()]),
            memory: Some(r.preview_memory),
            memory_swap: Some(r.preview_memory + r.preview_memory / 2),
            nano_cpus: Some((r.cpus * 1e9) as i64),
            pids_limit: Some(512),
            init: Some(true),
            network_mode: Some(net.clone()),
            restart_policy: Some(RestartPolicy {
                name: Some(RestartPolicyNameEnum::NO),
                ..Default::default()
            }),
            ..Default::default()
        }),
        networking_config: Some(NetworkingConfig {
            endpoints_config: Some(HashMap::from([(
                net.clone(),
                EndpointSettings {
                    aliases: Some(vec![pv_alias(&b.key)]),
                    ..Default::default()
                },
            )])),
        }),
        ..Default::default()
    };
    r.docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(name.clone()),
                ..Default::default()
            }),
            body,
        )
        .await
        .map_err(|e| fail(e.to_string()))?;
    r.docker
        .start_container(&name, None)
        .await
        .map_err(|e| fail(e.to_string()))?;
    Ok(())
}

/// Stops and removes a preview's container and network; its volume stays.
async fn stop_preview(r: &Runner, key: &str) {
    let _ = r
        .docker
        .remove_container(
            &pv_container(key),
            Some(RemoveContainerOptions {
                force: true,
                ..Default::default()
            }),
        )
        .await;
    if let Ok(found) = services(r, &["preview", "pkg-proxy"]).await {
        for (cid, _) in found {
            let _ = r
                .docker
                .disconnect_network(
                    &pv_network(key),
                    NetworkDisconnectRequest {
                        container: cid,
                        force: Some(true),
                    },
                )
                .await;
        }
    }
    let _ = r.docker.remove_network(&pv_network(key)).await;
}

async fn preview_stop(State(r): State<Shared>, h: HeaderMap, Path(key): Path<String>) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    if !preview_key(&key) {
        return deny(StatusCode::BAD_REQUEST, "bad request");
    }
    stop_preview(&r, &key).await;
    Json(json!({ "ok": true })).into_response()
}

async fn preview_delete(
    State(r): State<Shared>,
    h: HeaderMap,
    Path(key): Path<String>,
) -> Response {
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    if !preview_key(&key) {
        return deny(StatusCode::BAD_REQUEST, "bad request");
    }
    stop_preview(&r, &key).await;
    let _ = r
        .docker
        .remove_volume(
            &pv_volume(&key),
            None::<bollard::query_parameters::RemoveVolumeOptions>,
        )
        .await;
    Json(json!({ "ok": true })).into_response()
}

/// The end of what the preview printed: install output, the dev server's
/// messages, and why it stopped.
async fn preview_log(State(r): State<Shared>, h: HeaderMap, Path(key): Path<String>) -> Response {
    use bollard::query_parameters::LogsOptions;
    if !authorised(&r, &h) {
        return deny(StatusCode::UNAUTHORIZED, "no");
    }
    if !preview_key(&key) {
        return deny(StatusCode::BAD_REQUEST, "bad request");
    }
    let mut logs = r.docker.logs(
        &pv_container(&key),
        Some(LogsOptions {
            stdout: true,
            stderr: true,
            tail: "300".into(),
            ..Default::default()
        }),
    );
    let mut log = Vec::new();
    while let Some(Ok(chunk)) = logs.next().await {
        log.extend_from_slice(&chunk.into_bytes());
        if log.len() > MAX_LOG {
            break;
        }
    }
    Json(json!({ "log": String::from_utf8_lossy(&log) })).into_response()
}

/// Seconds since code-server last saw someone (it touches a heartbeat file
/// while a browser is connected), from inside the container.
async fn idle_for(r: &Runner, id: i64) -> Option<i64> {
    use bollard::exec::{CreateExecOptions, StartExecResults};
    let cmd = format!(
        "now=$(date +%s); t=$(stat -c %Y {HEARTBEAT} 2>/dev/null || echo 0); echo $((now - t))"
    );
    let exec = r
        .docker
        .create_exec(
            &container(id),
            CreateExecOptions {
                cmd: Some(vec!["sh".to_string(), "-c".to_string(), cmd]),
                attach_stdout: Some(true),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    let StartExecResults::Attached { mut output, .. } =
        r.docker.start_exec(&exec.id, None).await.ok()?
    else {
        return None;
    };
    let mut text = String::new();
    while let Some(Ok(chunk)) = output.next().await {
        text.push_str(&chunk.to_string());
    }
    text.trim().parse().ok()
}

/// Every minute: stop workspaces that have been idle too long (one that
/// never had a visitor counts from when it started), and rejoin Caddy and the
/// proxies to the running ones in case a redeploy recreated them.
async fn reaper(r: Shared) {
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    loop {
        tick.tick().await;
        for p in preview_list(&r)
            .await
            .unwrap_or_default()
            .iter()
            .filter(|p| p.running)
        {
            let _ = join(&r, &pv_network(&p.key), &["preview", "pkg-proxy"]).await;
        }
        let Ok(all) = list(&r).await else { continue };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        for s in all {
            if !s.running {
                if s.container {
                    // Stopped some other way (out of memory, a crash): tidy up.
                    stop_one(&r, s.id).await;
                }
                continue;
            }
            let _ = connect_helpers(&r, s.id).await;
            let since_start = now - s.started;
            let idle = idle_for(&r, s.id).await.unwrap_or(0).min(since_start);
            if idle > r.idle {
                eprintln!("stopping workspace {} (idle {} min)", s.id, idle / 60);
                stop_one(&r, s.id).await;
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let token = env("RUNNER_TOKEN", "");
    assert!(
        token.len() >= 24,
        "RUNNER_TOKEN must be set (24+ characters)"
    );
    let r = Arc::new(Runner {
        docker: Docker::connect_with_socket_defaults().expect("the Docker socket"),
        token,
        compose: env("COMPOSE_PROJECT", "huko-code-phase0"),
        data_volume: env("CODE_DATA_VOLUME", "huko-code-phase0_code-data"),
        image: env("WORKSPACE_IMAGE", "huko-code/workspace"),
        memory: env("WORKSPACE_MEMORY_MB", "1536")
            .parse::<i64>()
            .unwrap_or(1536)
            * 1_048_576,
        cpus: env("WORKSPACE_CPUS", "1.5").parse().unwrap_or(1.5),
        max: env("MAX_WORKSPACES", "3").parse().unwrap_or(3),
        idle: env("IDLE_MINUTES", "45").parse::<i64>().unwrap_or(45) * 60,
        extra_env: env("WORKSPACE_ENV", "")
            .split_whitespace()
            .filter(|l| l.contains('='))
            .map(String::from)
            .collect(),
        checks: tokio::sync::Mutex::new(()),
        max_previews: env("MAX_PREVIEWS", "2").parse().unwrap_or(2),
        preview_memory: env("PREVIEW_MEMORY_MB", "1024")
            .parse::<i64>()
            .unwrap_or(1024)
            * 1_048_576,
        admit: tokio::sync::Mutex::new(()),
        disk_cache: tokio::sync::Mutex::new(None),
    });
    tokio::spawn(reaper(r.clone()));
    let app = Router::new()
        .route("/workspaces", get(status))
        .route("/workspaces/{id}/start", post(start))
        .route("/workspaces/{id}/stop", post(stop))
        .route("/workspaces/{id}/delete", post(delete))
        .route("/workspaces/{id}/bundle", post(bundle))
        .route("/workspaces/{id}/chat", post(chat_turn))
        .route("/workspaces/{id}/chat/{chat}/stop", post(chat_stop))
        .route("/checks", post(check))
        .route("/previews", get(previews))
        .route("/usage", get(usage))
        .route("/previews/start", post(preview_start))
        .route("/previews/{key}/stop", post(preview_stop))
        .route("/previews/{key}/delete", post(preview_delete))
        .route("/previews/{key}/log", get(preview_log))
        .with_state(r);
    let addr = env("LISTEN", "0.0.0.0:8070");
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    eprintln!("runner listening on {addr}");
    axum::serve(listener, app).await.expect("serve");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_checks() {
        assert_eq!(container(7), "huko-ws-7");
        assert_eq!(alias(7), "ws-7");
        assert_eq!(volume(7, "home"), "huko-ws-7-home");
        assert!(plain("Asha K", 60));
        let ai = |token: &str, name: &str, f: &str| Ai {
            token: token.into(),
            model: Some(name.into()),
            models: vec![AiModel {
                name: name.into(),
                formats: vec![f.into()],
                context: 128_000,
            }],
        };
        let t = "a".repeat(64);
        assert!(ai(&t, "deepseek/deepseek-flash", "anthropic").ok());
        assert!(ai(&t, "local/qwen3:14b", "responses").ok());
        assert!(!ai("short", "x", "chat").ok());
        assert!(!ai(&t, "x y", "chat").ok(), "no spaces in model names");
        assert!(!ai(&t, "x\nEVIL=1", "chat").ok());
        assert!(!ai(&t, "x", "smtp").ok());
        assert!(!plain("a\nb", 60));
        let turn = |msg: &str, agent: &str, sid: &str| ChatTurn {
            chat: 3,
            agent: agent.into(),
            message: msg.into(),
            model: "deepseek/deepseek-flash".into(),
            session: sid.into(),
            rule: "Rule\nline two".into(),
            branch: "main".into(),
            born: 1_798_000_000,
        };
        assert!(turn("Make the button\nbigger", "claude", "").ok());
        assert!(turn("hi", "opencode", "ses_9aZ-1").ok());
        assert!(!turn("hi", "bash", "").ok());
        assert!(!turn("   ", "claude", "").ok());
        assert!(!turn("hi\u{1b}[2J", "claude", "").ok());
        assert!(!turn("hi", "claude", "x; rm -rf /").ok());
        assert_eq!(chat_dir(4), "/workspace/chats/4");
        assert!(preview_key("w12") && preview_key("r1"));
        assert!(
            !preview_key("w")
                && !preview_key("x1")
                && !preview_key("w01")
                && !preview_key("w1a")
                && !preview_key("w-1")
        );
        assert_eq!(pv_alias("r5"), "pv-r5");
        assert!(
            preview_ref("refs/previews/w12")
                && preview_ref("refs/reviews/3")
                && preview_ref("refs/heads/main")
        );
        assert!(preview_ref("refs/heads/feature/x-1"));
        assert!(
            !preview_ref("refs/heads/")
                && !preview_ref("refs/heads/../x")
                && !preview_ref("refs/previews/r1")
        );
        assert!(
            !preview_ref("refs/views/2") && !preview_ref("HEAD") && !preview_ref("refs/heads/a b")
        );
        assert!(!plain("", 60));
    }
}
