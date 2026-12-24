//! Keys, models, budgets and spend (M3).
//!
//! The API owns every provider key (sealed by vault.rs). Workspaces never
//! hold one: they hold an AI token that's new at each start. Every AI call
//! goes through the model proxy, which asks this module where to send it
//! (`resolve`, on the internal listener only) and reports what it cost
//! afterwards (`usage`). So this is where "may this person use this model,
//! and is their budget used up" is decided.
//!
//! - Team keys belong to the owner; members can also add their own keys for
//!   the well-known providers. Only they can use those, and that spend doesn't
//!   count against their budget. Local servers and custom URLs are owner-only,
//!   so a member can't make the server call addresses inside it.
//! - Own keys don't count on projects where the person is chat-only, unless
//!   the owner allows it for them (`users.own_keys_chat`): an AI provider
//!   can keep every request in logs the key's holder can read (OpenAI does by
//!   default, OpenRouter on request), and a chat-only member's requests carry
//!   code they mustn't see. Team keys are the owner's accounts, so they're
//!   fine. Developers' requests hold only code they can already see.
//! - Model names agents use: Anthropic's and OpenAI's models keep their own
//!   names, so agents' defaults work; others get the provider's slug in front
//!   (`deepseek/deepseek-flash`). When a member's own key and a team key offer
//!   the same name, their own key is used.
//! - Budgets: one monthly limit per person, in US cents (`users.budget_cents`;
//!   NULL = the server's default, -1 = no limit), counted over the calendar
//!   month in UTC from team-key calls only. The owner has none.

use crate::auth::{Me, Owner, hash_token, random_token};
use crate::db::{audit, now};
use crate::{App, Err, Shared, err};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

type Res = Result<Json<Value>, Err>;

fn db_err(e: rusqlite::Error) -> Err {
    err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())
}

/// The budget a person gets unless the owner sets theirs: $20 a month.
const DEFAULT_BUDGET_CENTS: i64 = 2000;

// ---------------------------------------------------------------------------
// Providers

/// A kind of model server, and how to reach it.
#[derive(Debug)]
pub struct Kind {
    pub id: &'static str,
    pub label: &'static str,
    /// Put in front of model names; '' keeps the provider's own names.
    slug: &'static str,
    /// Anthropic format: the request path (`/v1/messages`) goes after this.
    anthropic: Option<&'static str>,
    /// OpenAI format: the path without `/v1` goes after this.
    openai: Option<&'static str>,
    /// OpenAI's Responses API (`/v1/responses`), which Codex needs.
    responses: bool,
    /// The owner gives the address (local servers, custom URLs).
    url: bool,
    /// Needs a key (a local server usually doesn't).
    key: bool,
    /// Where OpenRouter's price list names this provider's models.
    price_vendor: Option<&'static str>,
}

pub const KINDS: &[Kind] = &[
    Kind {
        id: "deepseek",
        label: "DeepSeek",
        slug: "deepseek",
        anthropic: Some("https://api.deepseek.com/anthropic"),
        openai: Some("https://api.deepseek.com/v1"),
        responses: false,
        url: false,
        key: true,
        price_vendor: Some("deepseek"),
    },
    Kind {
        id: "anthropic",
        label: "Anthropic",
        slug: "",
        anthropic: Some("https://api.anthropic.com"),
        openai: None,
        responses: false,
        url: false,
        key: true,
        price_vendor: Some("anthropic"),
    },
    Kind {
        id: "openai",
        label: "OpenAI",
        slug: "",
        anthropic: None,
        openai: Some("https://api.openai.com/v1"),
        responses: true,
        url: false,
        key: true,
        price_vendor: Some("openai"),
    },
    Kind {
        id: "moonshot",
        label: "Moonshot (Kimi)",
        slug: "kimi",
        anthropic: Some("https://api.moonshot.ai/anthropic"),
        openai: Some("https://api.moonshot.ai/v1"),
        responses: false,
        url: false,
        key: true,
        price_vendor: Some("moonshotai"),
    },
    Kind {
        id: "gemini",
        label: "Google Gemini",
        slug: "gemini",
        anthropic: None,
        openai: Some("https://generativelanguage.googleapis.com/v1beta/openai"),
        responses: false,
        url: false,
        key: true,
        price_vendor: Some("google"),
    },
    Kind {
        id: "openrouter",
        label: "OpenRouter",
        slug: "openrouter",
        anthropic: None,
        openai: Some("https://openrouter.ai/api/v1"),
        responses: false,
        url: false,
        key: true,
        price_vendor: None,
    },
    Kind {
        id: "local",
        label: "Local server (Ollama, vLLM, llama.cpp)",
        slug: "local",
        anthropic: None,
        openai: None,
        responses: true,
        url: true,
        key: false,
        price_vendor: None,
    },
    Kind {
        id: "custom-openai",
        label: "Other, OpenAI-compatible",
        slug: "",
        anthropic: None,
        openai: None,
        responses: false,
        url: true,
        key: false,
        price_vendor: None,
    },
    Kind {
        id: "custom-anthropic",
        label: "Other, Anthropic-compatible",
        slug: "",
        anthropic: None,
        openai: None,
        responses: false,
        url: true,
        key: false,
        price_vendor: None,
    },
];

pub fn kind(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == id)
}

/// The API formats a request can come in, known from its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// `/v1/messages`: Claude Code and other Anthropic-format agents.
    Anthropic,
    /// `/v1/chat/completions`: opencode, Aider, most others.
    Chat,
    /// `/v1/responses`: Codex.
    Responses,
}

#[derive(Debug, Clone)]
pub struct Provider {
    pub id: i64,
    pub user_id: Option<i64>,
    pub kind: &'static Kind,
    pub name: String,
    pub slug: String,
    pub base_url: Option<String>,
    key: Option<String>,
    key_last4: Option<String>,
    everyone: bool,
    tested: Option<i64>,
    test_error: Option<String>,
}

impl Provider {
    pub fn anthropic_base(&self) -> Option<String> {
        match self.kind.id {
            "local" | "custom-anthropic" => self.base_url.clone(),
            _ => self.kind.anthropic.map(String::from),
        }
    }
    pub fn openai_base(&self) -> Option<String> {
        match self.kind.id {
            "local" => self.base_url.as_ref().map(|u| format!("{u}/v1")),
            "custom-openai" => self.base_url.clone(),
            _ => self.kind.openai.map(String::from),
        }
    }
    pub fn formats(&self) -> Vec<Format> {
        let mut f = vec![];
        if self.anthropic_base().is_some() {
            f.push(Format::Anthropic);
        }
        if self.openai_base().is_some() {
            f.push(Format::Chat);
            if self.kind.responses {
                f.push(Format::Responses);
            }
        }
        f
    }
    pub fn model_name(&self, upstream: &str) -> String {
        if self.slug.is_empty() {
            upstream.to_string()
        } else {
            format!("{}/{upstream}", self.slug)
        }
    }
}

const PROVIDER_COLS: &str =
    "id, user_id, kind, name, slug, base_url, key, key_last4, everyone, tested, test_error";

fn provider_row(r: &rusqlite::Row) -> rusqlite::Result<Option<Provider>> {
    let k: String = r.get(2)?;
    let Some(kind) = kind(&k) else {
        return Ok(None);
    };
    Ok(Some(Provider {
        id: r.get(0)?,
        user_id: r.get(1)?,
        kind,
        name: r.get(3)?,
        slug: r.get(4)?,
        base_url: r.get(5)?,
        key: r.get(6)?,
        key_last4: r.get(7)?,
        everyone: r.get(8)?,
        tested: r.get(9)?,
        test_error: r.get(10)?,
    }))
}

fn providers_where(
    db: &Connection,
    clause: &str,
    args: impl rusqlite::Params,
) -> rusqlite::Result<Vec<Provider>> {
    let mut q = db.prepare(&format!(
        "SELECT {PROVIDER_COLS} FROM providers WHERE {clause} ORDER BY id"
    ))?;
    let rows = q.query_map(args, provider_row)?;
    Ok(rows.filter_map(Result::ok).flatten().collect())
}

fn provider(db: &Connection, id: i64) -> Result<Provider, Err> {
    providers_where(db, "id = ?1", params![id])
        .map_err(db_err)?
        .pop()
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such key."))
}

/// Team keys this person may use (all of them for the owner), then their own.
fn usable_providers(db: &Connection, user_id: i64, own: bool) -> rusqlite::Result<Vec<Provider>> {
    let owner: bool = db
        .query_row(
            "SELECT owner FROM users WHERE id = ?1",
            params![user_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let mut out = providers_where(
        db,
        "user_id IS NULL AND (?2 OR everyone = 1 OR id IN (SELECT provider_id FROM provider_people WHERE user_id = ?1))",
        params![user_id, owner],
    )?;
    if own {
        out.extend(providers_where(db, "user_id = ?1", params![user_id])?);
    }
    Ok(out)
}

/// Whether someone's own keys count on a project: not where they're
/// chat-only, unless the owner allows it for them (see the top of this file).
pub fn own_keys_ok(db: &Connection, user_id: i64, project_id: i64) -> bool {
    let chat_only = crate::workspaces::may_have(db, user_id, project_id)
        .map(|o| o.chat_only)
        .unwrap_or(true);
    !chat_only
        || db
            .query_row(
                "SELECT own_keys_chat FROM users WHERE id = ?1",
                params![user_id],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
}

/// The models someone may use on one project (own keys as `own_keys_ok`).
pub fn usable_on(db: &Connection, user_id: i64, project_id: i64) -> rusqlite::Result<Vec<Usable>> {
    usable_with(db, user_id, own_keys_ok(db, user_id, project_id))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Prices {
    pub price_in: Option<f64>,
    pub price_out: Option<f64>,
    pub price_cache_read: Option<f64>,
    pub price_cache_write: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Model {
    pub id: i64,
    pub provider_id: i64,
    pub upstream: String,
    pub prices: Prices,
    pub context: Option<i64>,
}

fn models_of(db: &Connection, provider_ids: &[i64]) -> rusqlite::Result<Vec<Model>> {
    if provider_ids.is_empty() {
        return Ok(vec![]);
    }
    let list = provider_ids
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut q = db.prepare(&format!(
        "SELECT id, provider_id, upstream, price_in, price_out, price_cache_read, price_cache_write, context
         FROM models WHERE provider_id IN ({list}) ORDER BY upstream"
    ))?;
    let rows = q.query_map([], |r| {
        Ok(Model {
            id: r.get(0)?,
            provider_id: r.get(1)?,
            upstream: r.get(2)?,
            prices: Prices {
                price_in: r.get(3)?,
                price_out: r.get(4)?,
                price_cache_read: r.get(5)?,
                price_cache_write: r.get(6)?,
            },
            context: r.get(7)?,
        })
    })?;
    rows.collect()
}

/// A model someone can use, by the name their agents call it.
#[derive(Debug, Clone)]
pub struct Usable {
    pub name: String,
    pub model: Model,
    pub provider: Provider,
    /// Their own key, not the team's.
    pub own: bool,
}

/// Every model this person can use, one per name: their own key wins.
/// Every model someone may use somewhere (their own keys included): for
/// listing. What a workspace may call is `usable_on`.
pub fn usable_models(db: &Connection, user_id: i64) -> rusqlite::Result<Vec<Usable>> {
    usable_with(db, user_id, true)
}

fn usable_with(db: &Connection, user_id: i64, own: bool) -> rusqlite::Result<Vec<Usable>> {
    let providers = usable_providers(db, user_id, own)?;
    let ids: Vec<i64> = providers.iter().map(|p| p.id).collect();
    let models = models_of(db, &ids)?;
    let mut by_name: Vec<Usable> = vec![];
    for m in models {
        let Some(p) = providers.iter().find(|p| p.id == m.provider_id) else {
            continue;
        };
        let own = p.user_id == Some(user_id);
        let name = p.model_name(&m.upstream);
        match by_name.iter_mut().find(|u| u.name == name) {
            Some(u) if own && !u.own => {
                *u = Usable {
                    name,
                    model: m,
                    provider: p.clone(),
                    own,
                }
            }
            Some(_) => {}
            None => by_name.push(Usable {
                name,
                model: m,
                provider: p.clone(),
                own,
            }),
        }
    }
    by_name.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(by_name)
}

pub(crate) fn setting(db: &Connection, key: &str) -> Option<String> {
    db.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        params![key],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

pub(crate) fn set_setting(db: &Connection, key: &str, value: Option<&str>) -> rusqlite::Result<()> {
    match value {
        Some(v) => db.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2",
            params![key, v],
        ),
        None => db.execute("DELETE FROM settings WHERE key = ?1", params![key]),
    }
    .map(|_| ())
}

/// The model someone's agents start with: theirs, else the server's, else the
/// first that Claude Code can use, else the first.
pub fn default_model(db: &Connection, user_id: i64, usable: &[Usable]) -> Option<String> {
    let mine: Option<String> = db
        .query_row(
            "SELECT model FROM users WHERE id = ?1",
            params![user_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
        .flatten();
    let has = |n: &str| usable.iter().any(|u| u.name == n);
    mine.filter(|m| has(m))
        .or_else(|| setting(db, "default_model").filter(|m| has(m)))
        .or_else(|| {
            usable
                .iter()
                .find(|u| u.provider.formats().contains(&Format::Anthropic))
                .map(|u| u.name.clone())
        })
        .or_else(|| usable.first().map(|u| u.name.clone()))
}

// ---------------------------------------------------------------------------
// Months and budgets

/// Days since 1970-01-01 to (year, month, day), in the proleptic Gregorian
/// calendar (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

/// (year, month, day) to days since 1970-01-01.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// When the calendar month (UTC) holding `ts` began, and when it ends.
pub fn month_bounds(ts: i64) -> (i64, i64) {
    let (y, m, _) = civil(ts.div_euclid(86_400));
    let start = days_from_civil(y, m, 1) * 86_400;
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    (start, days_from_civil(ny, nm, 1) * 86_400)
}

fn day_label(ts: i64) -> String {
    let (y, m, d) = civil(ts.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// A person's monthly limit in cents, or None for no limit.
pub fn budget_cents(db: &Connection, user_id: i64) -> Option<i64> {
    let (owner, own): (bool, Option<i64>) = db
        .query_row(
            "SELECT owner, budget_cents FROM users WHERE id = ?1",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((false, None));
    if owner {
        return None;
    }
    let cents = own.unwrap_or_else(|| server_budget(db));
    (cents >= 0).then_some(cents)
}

fn server_budget(db: &Connection) -> i64 {
    setting(db, "default_budget_cents")
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_BUDGET_CENTS)
}

/// What someone spent on team keys this month, in millionths of a dollar.
pub fn spent_this_month(db: &Connection, user_id: i64) -> i64 {
    let (start, _) = month_bounds(now());
    db.query_row(
        "SELECT coalesce(sum(cost), 0) FROM usage WHERE user_id = ?1 AND own_key = 0 AND at >= ?2",
        params![user_id, start],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// Millionths of a dollar for this many tokens. Prices are dollars per
/// million tokens, so tokens × price is exactly that. Cache prices fall back
/// to the input price when unknown, which overcounts rather than under.
pub fn cost(p: &Prices, u: &Tokens) -> i64 {
    let input = p.price_in.unwrap_or(0.0);
    let c = u.input as f64 * input
        + u.output as f64 * p.price_out.unwrap_or(0.0)
        + u.cache_read as f64 * p.price_cache_read.unwrap_or(input)
        + u.cache_write as f64 * p.price_cache_write.unwrap_or(input);
    c.round() as i64
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tokens {
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
}

// ---------------------------------------------------------------------------
// Talking to providers: the model list (the key test) and prices

/// The models a provider offers, which also proves the key works.
pub async fn fetch_models(
    http: &reqwest::Client,
    p: &Provider,
    key: Option<&str>,
) -> Result<Vec<String>, String> {
    let (url, anthropic) = match (p.kind.id, p.openai_base(), p.anthropic_base()) {
        ("anthropic" | "custom-anthropic", _, Some(a)) => {
            (format!("{a}/v1/models?limit=1000"), true)
        }
        (_, Some(o), _) => (format!("{o}/models"), false),
        (_, None, Some(a)) => (format!("{a}/v1/models"), true),
        _ => return Err("This provider has no address.".into()),
    };
    let mut req = http.get(&url);
    if let Some(k) = key {
        req = if anthropic {
            req.header("x-api-key", k)
                .header("anthropic-version", "2023-06-01")
        } else {
            req.bearer_auth(k)
        };
    }
    let res = req.send().await.map_err(|e| {
        if e.is_timeout() {
            "The provider didn't answer in time.".to_string()
        } else {
            "Couldn't reach the provider.".to_string()
        }
    })?;
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err("The provider refused this key.".into());
    }
    if !status.is_success() {
        let why = body["error"]["message"]
            .as_str()
            .or(body["error"].as_str())
            .unwrap_or("");
        return Err(format!(
            "The provider answered {}{}",
            status.as_u16(),
            if why.is_empty() {
                String::new()
            } else {
                format!(": {}", clip(why, 160))
            }
        ));
    }
    let list = body["data"]
        .as_array()
        .or(body["models"].as_array())
        .cloned()
        .unwrap_or_default();
    let mut ids: Vec<String> = list
        .iter()
        .filter_map(|m| m["id"].as_str().or(m["name"].as_str()))
        .map(|id| id.strip_prefix("models/").unwrap_or(id).to_string())
        .filter(|id| valid_upstream(id))
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// Model names go into agents' settings files, so keep them plain.
pub fn valid_upstream(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 120
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:/@".contains(c))
}

/// OpenRouter's public price list: model id -> (prices, context). Kept for a day.
pub struct Catalog {
    pub fetched: i64,
    pub models: HashMap<String, (Prices, Option<i64>)>,
}

fn norm(s: &str) -> String {
    s.to_ascii_lowercase().replace('.', "-")
}

async fn catalog(app: &App) -> Option<Arc<Catalog>> {
    if let Some(c) = app
        .catalog
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        && now() - c.fetched < 86_400
    {
        return Some(c);
    }
    let res = app
        .http
        .get("https://openrouter.ai/api/v1/models")
        .send()
        .await
        .ok()?;
    let body: Value = res.json().await.ok()?;
    let per_m = |v: &Value| -> Option<f64> {
        let x: f64 = v.as_str()?.parse().ok()?;
        (x >= 0.0).then_some((x * 1e6 * 1e4).round() / 1e4)
    };
    let mut models = HashMap::new();
    for m in body["data"].as_array()? {
        let Some(id) = m["id"].as_str() else { continue };
        let p = &m["pricing"];
        models.insert(
            norm(id),
            (
                Prices {
                    price_in: per_m(&p["prompt"]),
                    price_out: per_m(&p["completion"]),
                    price_cache_read: per_m(&p["input_cache_read"]),
                    price_cache_write: per_m(&p["input_cache_write"]),
                },
                m["context_length"].as_i64(),
            ),
        );
    }
    let c = Arc::new(Catalog {
        fetched: now(),
        models,
    });
    *app.catalog.lock().unwrap_or_else(|p| p.into_inner()) = Some(c.clone());
    Some(c)
}

/// Prices and context for a model, if OpenRouter's list knows it.
pub fn lookup(c: &Catalog, kind: &Kind, upstream: &str) -> Option<(Prices, Option<i64>)> {
    let up = norm(upstream);
    let mut keys = vec![];
    match kind.price_vendor {
        Some(v) => {
            keys.push(format!("{v}/{up}"));
            // Anthropic's dated ids, e.g. claude-x-20250514.
            if let Some((base, date)) = up.rsplit_once('-')
                && date.len() == 8
                && date.chars().all(|c| c.is_ascii_digit())
            {
                keys.push(format!("{v}/{base}"));
            }
        }
        None if kind.id == "openrouter" => keys.push(up),
        None => return None,
    }
    keys.iter().find_map(|k| c.models.get(k).cloned())
}

// ---------------------------------------------------------------------------
// The console: keys and models

fn provider_json(db: &Connection, p: &Provider, models: &[Model]) -> Value {
    let people: Vec<i64> = db
        .prepare("SELECT user_id FROM provider_people WHERE provider_id = ?1")
        .and_then(|mut s| s.query_map(params![p.id], |r| r.get(0))?.collect())
        .unwrap_or_default();
    json!({
        "id": p.id, "kind": p.kind.id, "kind_label": p.kind.label, "name": p.name, "slug": p.slug,
        "base_url": p.base_url, "key_last4": p.key_last4, "everyone": p.everyone, "people": people,
        "tested": p.tested, "test_error": p.test_error, "own": p.user_id.is_some(),
        "formats": p.formats(),
        "models": models.iter().filter(|m| m.provider_id == p.id).map(|m| json!({
            "id": m.id, "upstream": m.upstream, "name": p.model_name(&m.upstream),
            "price_in": m.prices.price_in, "price_out": m.prices.price_out,
            "price_cache_read": m.prices.price_cache_read, "price_cache_write": m.prices.price_cache_write,
            "context": m.context,
        })).collect::<Vec<_>>(),
    })
}

/// Everything the Keys & models page shows, for whoever asks.
pub async fn overview(State(app): State<Shared>, me: Me) -> Res {
    let db = app.db();
    let team = if me.owner {
        providers_where(&db, "user_id IS NULL", []).map_err(db_err)?
    } else {
        vec![]
    };
    let mine = if me.owner {
        vec![]
    } else {
        providers_where(&db, "user_id = ?1", params![me.id]).map_err(db_err)?
    };
    let ids: Vec<i64> = team.iter().chain(&mine).map(|p| p.id).collect();
    let models = models_of(&db, &ids).map_err(db_err)?;
    let usable = usable_models(&db, me.id).map_err(db_err)?;
    let kinds: Vec<Value> = KINDS
        .iter()
        .map(|k| json!({ "id": k.id, "label": k.label, "url": k.url, "key": k.key, "owner_only": k.url }))
        .collect();
    let people: Vec<Value> = if me.owner {
        db.prepare("SELECT id, name FROM users WHERE owner = 0 ORDER BY name")
            .and_then(|mut s| {
                s.query_map([], |r| {
                    Ok(json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)? }))
                })?
                .collect()
            })
            .map_err(db_err)?
    } else {
        vec![]
    };
    Ok(Json(json!({
        "kinds": kinds,
        "team": team.iter().map(|p| provider_json(&db, p, &models)).collect::<Vec<_>>(),
        "mine": mine.iter().map(|p| provider_json(&db, p, &models)).collect::<Vec<_>>(),
        "models": usable.iter().map(|u| json!({
            "name": u.name, "provider": u.provider.name, "own": u.own, "formats": u.provider.formats(),
            "context": u.model.context, "priced": u.model.prices.price_in.is_some() || u.own,
        })).collect::<Vec<_>>(),
        "model": default_model(&db, me.id, &usable),
        "my_model": db.query_row("SELECT model FROM users WHERE id = ?1", params![me.id], |r| r.get::<_, Option<String>>(0)).ok().flatten(),
        "server_model": setting(&db, "default_model"),
        "budget_cents": budget_cents(&db, me.id),
        "spent": spent_this_month(&db, me.id),
        "default_budget_cents": me.owner.then(|| server_budget(&db)),
        "people": people,
        // Codex is in workspaces only when the owner asked (CODEX=1).
        "codex": std::env::var("CODEX").is_ok_and(|v| v == "1"),
    })))
}

#[derive(Deserialize)]
pub struct AddBody {
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    base_url: String,
}

fn clean_url(u: &str) -> Result<String, Err> {
    let u = u.trim().trim_end_matches('/');
    let ok = (u.starts_with("http://") || u.starts_with("https://"))
        && u.len() <= 300
        && !u.contains(char::is_whitespace)
        && !u.contains(['?', '#', '@']);
    if ok {
        Ok(u.to_string())
    } else {
        Err(err(
            StatusCode::BAD_REQUEST,
            "The address should look like http://192.168.1.10:11434 or https://example.com/v1.",
        ))
    }
}

/// A slug not yet used by this owner's (or this member's) keys.
fn free_slug(
    db: &Connection,
    user_id: Option<i64>,
    base: &str,
    kind: &Kind,
) -> rusqlite::Result<String> {
    let taken: Vec<String> = match user_id {
        None => db
            .prepare("SELECT slug FROM providers WHERE user_id IS NULL")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
        Some(u) => db
            .prepare("SELECT slug FROM providers WHERE user_id = ?1")?
            .query_map(params![u], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
    };
    if !taken.iter().any(|t| t == base) {
        return Ok(base.to_string());
    }
    let stem = if base.is_empty() { kind.id } else { base };
    Ok((2..)
        .map(|n| format!("{stem}-{n}"))
        .find(|s| !taken.contains(s))
        .unwrap_or_default())
}

fn slugify(name: &str) -> String {
    let s: String = name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if s.is_empty() {
        "custom".into()
    } else {
        s.chars().take(24).collect()
    }
}

/// Adds a key: tests it first, so a wrong key is never saved.
pub async fn add_provider(State(app): State<Shared>, me: Me, Json(b): Json<AddBody>) -> Res {
    let kind = kind(&b.kind).ok_or_else(|| err(StatusCode::BAD_REQUEST, "Unknown provider."))?;
    if kind.url && !me.owner {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Only the owner can add local servers and custom addresses.",
        ));
    }
    let key = b.key.trim().to_string();
    if kind.key && key.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Paste the key."));
    }
    if key.len() > 500 || key.contains(char::is_whitespace) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "That doesn't look like a key.",
        ));
    }
    let base_url = if kind.url {
        Some(clean_url(&b.base_url)?)
    } else {
        None
    };
    let name = match b.name.trim() {
        "" => kind
            .label
            .split(" (")
            .next()
            .unwrap_or(kind.label)
            .to_string(),
        n if n.chars().count() <= 60 => n.to_string(),
        _ => {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Keep the name under 60 characters.",
            ));
        }
    };
    let user_id = (!me.owner).then_some(me.id);
    let mut p = Provider {
        id: 0,
        user_id,
        kind,
        name: name.clone(),
        slug: String::new(),
        base_url,
        key: None,
        key_last4: None,
        everyone: true,
        tested: None,
        test_error: None,
    };
    let key_opt = (!key.is_empty()).then_some(key.as_str());
    let available = fetch_models(&app.http, &p, key_opt)
        .await
        .map_err(|m| err(StatusCode::BAD_REQUEST, &m))?;
    let db = app.db();
    let base = if kind.slug.is_empty() && kind.url {
        slugify(&name)
    } else {
        kind.slug.to_string()
    };
    p.slug = free_slug(&db, user_id, &base, kind).map_err(db_err)?;
    let sealed = key_opt.map(|k| app.vault.seal(k));
    let last4 = key_opt.map(|k| {
        k.chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<String>()
    });
    db.execute(
        "INSERT INTO providers (user_id, kind, name, slug, base_url, key, key_last4, everyone, created, tested)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?8)",
        params![user_id, kind.id, name, p.slug, p.base_url, sealed, last4, now()],
    )
    .map_err(db_err)?;
    let id = db.last_insert_rowid();
    audit(
        &db,
        Some(&me.name),
        if me.owner {
            "Added a team key"
        } else {
            "Added their own key"
        },
        &name,
    );
    let p = provider(&db, id)?;
    Ok(Json(
        json!({ "provider": provider_json(&db, &p, &[]), "available": available }),
    ))
}

/// The provider, if this person may change it: the owner for team keys, the
/// member for their own.
fn editable(db: &Connection, me: &Me, id: i64) -> Result<Provider, Err> {
    let p = provider(db, id)?;
    let ok = match p.user_id {
        None => me.owner,
        Some(u) => u == me.id,
    };
    if ok {
        Ok(p)
    } else {
        Err(err(StatusCode::NOT_FOUND, "No such key."))
    }
}

/// Calls the provider again: proves the key still works and lists its models.
pub async fn test_provider(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let p = editable(&app.db(), &me, id)?;
    let key = match &p.key {
        Some(s) => Some(app.vault.open_secret(s).ok_or_else(|| {
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "This key can't be read: was the master key replaced? Add the key again.",
            )
        })?),
        None => None,
    };
    let result = fetch_models(&app.http, &p, key.as_deref()).await;
    let db = app.db();
    let _ = db.execute(
        "UPDATE providers SET tested = ?1, test_error = ?2 WHERE id = ?3",
        params![now(), result.as_ref().err(), id],
    );
    match result {
        Ok(available) => Ok(Json(json!({ "available": available }))),
        Err(m) => Err(err(StatusCode::BAD_GATEWAY, &m)),
    }
}

#[derive(Deserialize)]
pub struct EditBody {
    name: Option<String>,
    key: Option<String>,
    everyone: Option<bool>,
    people: Option<Vec<i64>>,
}

pub async fn edit_provider(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Json(b): Json<EditBody>,
) -> Res {
    let p = editable(&app.db(), &me, id)?;
    if let Some(key) = b.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        if key.len() > 500 || key.contains(char::is_whitespace) {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "That doesn't look like a key.",
            ));
        }
        fetch_models(&app.http, &p, Some(key))
            .await
            .map_err(|m| err(StatusCode::BAD_REQUEST, &m))?;
        let last4: String = key
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        app.db()
            .execute(
                "UPDATE providers SET key = ?1, key_last4 = ?2, tested = ?3, test_error = NULL WHERE id = ?4",
                params![app.vault.seal(key), last4, now(), id],
            )
            .map_err(db_err)?;
    }
    let db = app.db();
    if let Some(n) = b.name.as_deref().map(str::trim) {
        if n.is_empty() || n.chars().count() > 60 {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Give it a name under 60 characters.",
            ));
        }
        db.execute(
            "UPDATE providers SET name = ?1 WHERE id = ?2",
            params![n, id],
        )
        .map_err(db_err)?;
    }
    if p.user_id.is_none() {
        if let Some(e) = b.everyone {
            db.execute(
                "UPDATE providers SET everyone = ?1 WHERE id = ?2",
                params![e, id],
            )
            .map_err(db_err)?;
        }
        if let Some(people) = &b.people {
            db.execute(
                "DELETE FROM provider_people WHERE provider_id = ?1",
                params![id],
            )
            .map_err(db_err)?;
            for u in people {
                db.execute(
                    "INSERT OR IGNORE INTO provider_people (provider_id, user_id) SELECT ?1, id FROM users WHERE id = ?2",
                    params![id, u],
                )
                .map_err(db_err)?;
            }
        }
    }
    audit(&db, Some(&me.name), "Changed a key", &p.name);
    let p = provider(&db, id)?;
    let models = models_of(&db, &[id]).map_err(db_err)?;
    Ok(Json(provider_json(&db, &p, &models)))
}

pub async fn remove_provider(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let db = app.db();
    let p = editable(&db, &me, id)?;
    db.execute("DELETE FROM providers WHERE id = ?1", params![id])
        .map_err(db_err)?;
    audit(&db, Some(&me.name), "Removed a key", &p.name);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct AddModelsBody {
    upstream: Vec<String>,
}

/// Turns on models from the provider's list, with prices filled in where
/// OpenRouter's list knows them.
pub async fn add_models(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Json(b): Json<AddModelsBody>,
) -> Res {
    let p = editable(&app.db(), &me, id)?;
    if b.upstream.is_empty()
        || b.upstream.len() > 100
        || !b.upstream.iter().all(|u| valid_upstream(u))
    {
        return Err(err(StatusCode::BAD_REQUEST, "Pick models from the list."));
    }
    let cat = catalog(&app).await;
    let db = app.db();
    for up in &b.upstream {
        let (prices, context) = cat
            .as_ref()
            .and_then(|c| lookup(c, p.kind, up))
            .unwrap_or_default();
        db.execute(
            "INSERT OR IGNORE INTO models (provider_id, upstream, price_in, price_out, price_cache_read, price_cache_write, context)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, up, prices.price_in, prices.price_out, prices.price_cache_read, prices.price_cache_write, context],
        )
        .map_err(db_err)?;
    }
    audit(
        &db,
        Some(&me.name),
        "Turned on models",
        &format!("{}: {}", p.name, b.upstream.join(", ")),
    );
    let models = models_of(&db, &[id]).map_err(db_err)?;
    Ok(Json(provider_json(&db, &p, &models)))
}

fn editable_model(db: &Connection, me: &Me, id: i64) -> Result<(Provider, String), Err> {
    let (pid, up): (i64, String) = db
        .query_row(
            "SELECT provider_id, upstream FROM models WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such model."))?;
    Ok((editable(db, me, pid)?, up))
}

#[derive(Deserialize)]
pub struct ModelBody {
    #[serde(flatten)]
    prices: Prices,
    context: Option<i64>,
}

pub async fn edit_model(
    State(app): State<Shared>,
    me: Me,
    Path(id): Path<i64>,
    Json(b): Json<ModelBody>,
) -> Res {
    let db = app.db();
    let (p, up) = editable_model(&db, &me, id)?;
    let bad = |x: Option<f64>| x.is_some_and(|v| !v.is_finite() || !(0.0..=10_000.0).contains(&v));
    let pr = &b.prices;
    if bad(pr.price_in)
        || bad(pr.price_out)
        || bad(pr.price_cache_read)
        || bad(pr.price_cache_write)
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Prices are dollars per million tokens, from 0 to 10,000.",
        ));
    }
    if b.context
        .is_some_and(|c| !(1_000..=100_000_000).contains(&c))
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "The context size is in tokens, e.g. 128000.",
        ));
    }
    db.execute(
        "UPDATE models SET price_in = ?1, price_out = ?2, price_cache_read = ?3, price_cache_write = ?4, context = ?5 WHERE id = ?6",
        params![pr.price_in, pr.price_out, pr.price_cache_read, pr.price_cache_write, b.context, id],
    )
    .map_err(db_err)?;
    audit(
        &db,
        Some(&me.name),
        "Changed a model's prices",
        &p.model_name(&up),
    );
    Ok(Json(json!({ "ok": true })))
}

pub async fn remove_model(State(app): State<Shared>, me: Me, Path(id): Path<i64>) -> Res {
    let db = app.db();
    let (p, up) = editable_model(&db, &me, id)?;
    db.execute("DELETE FROM models WHERE id = ?1", params![id])
        .map_err(db_err)?;
    audit(
        &db,
        Some(&me.name),
        "Turned off a model",
        &p.model_name(&up),
    );
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct SettingsBody {
    /// Cents a month; -1 for no limit.
    default_budget_cents: Option<i64>,
    /// "" clears it.
    default_model: Option<String>,
}

pub async fn settings(
    State(app): State<Shared>,
    Owner(me): Owner,
    Json(b): Json<SettingsBody>,
) -> Res {
    let db = app.db();
    if let Some(c) = b.default_budget_cents {
        if !(-1..=10_000_000).contains(&c) {
            return Err(err(StatusCode::BAD_REQUEST, "That budget is out of range."));
        }
        set_setting(&db, "default_budget_cents", Some(&c.to_string())).map_err(db_err)?;
        audit(
            &db,
            Some(&me.name),
            "Changed the default AI budget",
            &budget_text(Some(c)),
        );
    }
    if let Some(m) = b.default_model {
        let m = m.trim();
        if !m.is_empty() && !valid_upstream(m) {
            return Err(err(StatusCode::BAD_REQUEST, "Pick a model from the list."));
        }
        set_setting(&db, "default_model", (!m.is_empty()).then_some(m)).map_err(db_err)?;
        audit(&db, Some(&me.name), "Changed the default model", m);
    }
    Ok(Json(json!({ "ok": true })))
}

fn budget_text(c: Option<i64>) -> String {
    match c {
        None => "server default".into(),
        Some(c) if c < 0 => "no limit".into(),
        Some(c) => format!("${:.2} a month", c as f64 / 100.0),
    }
}

#[derive(Deserialize)]
pub struct MyModelBody {
    model: Option<String>,
}

/// The model my agents start with (from my next workspace start).
pub async fn my_model(State(app): State<Shared>, me: Me, Json(b): Json<MyModelBody>) -> Res {
    let db = app.db();
    let m = b
        .model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    if let Some(m) = &m {
        let usable = usable_models(&db, me.id).map_err(db_err)?;
        if !usable.iter().any(|u| &u.name == m) {
            return Err(err(StatusCode::BAD_REQUEST, "You can't use that model."));
        }
    }
    db.execute(
        "UPDATE users SET model = ?1 WHERE id = ?2",
        params![m, me.id],
    )
    .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct BudgetBody {
    /// None: the server's default. -1: no limit.
    budget_cents: Option<i64>,
}

pub async fn set_budget(
    State(app): State<Shared>,
    Owner(me): Owner,
    Path(id): Path<i64>,
    Json(b): Json<BudgetBody>,
) -> Res {
    if b.budget_cents
        .is_some_and(|c| !(-1..=10_000_000).contains(&c))
    {
        return Err(err(StatusCode::BAD_REQUEST, "That budget is out of range."));
    }
    let db = app.db();
    let name: String = db
        .query_row(
            "SELECT name FROM users WHERE id = ?1 AND owner = 0",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such person."))?;
    db.execute(
        "UPDATE users SET budget_cents = ?1 WHERE id = ?2",
        params![b.budget_cents, id],
    )
    .map_err(db_err)?;
    audit(
        &db,
        Some(&me.name),
        "Changed someone's AI budget",
        &format!("{name}: {}", budget_text(b.budget_cents)),
    );
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct OwnKeysBody {
    allowed: bool,
}

/// Lets someone use their own AI keys on projects where they're chat-only
/// (see the top of this file for why it's off by default).
pub async fn set_own_keys(
    State(app): State<Shared>,
    Owner(me): Owner,
    Path(id): Path<i64>,
    Json(b): Json<OwnKeysBody>,
) -> Res {
    let db = app.db();
    let name: String = db
        .query_row(
            "SELECT name FROM users WHERE id = ?1 AND owner = 0",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "No such person."))?;
    db.execute(
        "UPDATE users SET own_keys_chat = ?1 WHERE id = ?2",
        params![b.allowed, id],
    )
    .map_err(db_err)?;
    audit(
        &db,
        Some(&me.name),
        if b.allowed {
            "Allowed someone's own AI keys in chat-only projects"
        } else {
            "Stopped someone's own AI keys in chat-only projects"
        },
        &name,
    );
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------
// Spend

#[derive(Deserialize)]
pub struct SpendQuery {
    /// Any time inside the month to show; default now.
    at: Option<i64>,
}

/// This month's spend: by person (with budgets), by model and by day. The
/// owner sees everyone; members see their own.
pub async fn spend(State(app): State<Shared>, me: Me, Query(q): Query<SpendQuery>) -> Res {
    let db = app.db();
    let (start, end) = month_bounds(q.at.unwrap_or_else(now));
    let who = if me.owner { None } else { Some(me.id) };
    let filter = "at >= ?1 AND at < ?2 AND (?3 IS NULL OR user_id = ?3)";
    let people: Vec<Value> = db
        .prepare(&format!(
            "SELECT user_id, user_name, sum(CASE WHEN own_key = 0 THEN cost ELSE 0 END), sum(CASE WHEN own_key = 1 THEN cost ELSE 0 END), count(*)
             FROM usage WHERE {filter} GROUP BY user_id, user_name ORDER BY 3 DESC"
        ))
        .and_then(|mut s| {
            s.query_map(params![start, end, who], |r| {
                let uid: Option<i64> = r.get(0)?;
                Ok((uid, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?))
            })?
            .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_err)?
        .into_iter()
        .map(|(uid, name, team, own, calls)| {
            json!({
                "user_id": uid, "name": name, "spent": team, "own_spent": own, "calls": calls,
                "budget_cents": uid.and_then(|u| budget_cents(&db, u)),
            })
        })
        .collect();
    let models: Vec<Value> = db
        .prepare(&format!(
            "SELECT model, sum(cost), count(*), sum(input + cache_read + cache_write), sum(output)
             FROM usage WHERE {filter} GROUP BY model ORDER BY 2 DESC, 3 DESC"
        ))
        .and_then(|mut s| {
            s.query_map(params![start, end, who], |r| {
                Ok(json!({ "model": r.get::<_, String>(0)?, "spent": r.get::<_, i64>(1)?, "calls": r.get::<_, i64>(2)?, "input": r.get::<_, i64>(3)?, "output": r.get::<_, i64>(4)? }))
            })?
            .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_err)?;
    let by_day: HashMap<i64, i64> = db
        .prepare(&format!(
            "SELECT at / 86400, sum(cost) FROM usage WHERE {filter} GROUP BY 1"
        ))
        .and_then(|mut s| {
            s.query_map(params![start, end, who], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()
        })
        .map_err(db_err)?;
    let days: Vec<Value> = (start / 86_400..end / 86_400)
        .map(|d| json!({ "day": day_label(d * 86_400), "spent": by_day.get(&d).copied().unwrap_or(0) }))
        .collect();
    let total: i64 = by_day.values().sum();
    let unpriced: Vec<String> = usable_models(&db, me.id)
        .map_err(db_err)?
        .into_iter()
        .filter(|u| !u.own && u.model.prices.price_in.is_none() && u.provider.kind.id != "local")
        .map(|u| u.name)
        .collect();
    Ok(Json(json!({
        "month": &day_label(start)[..7], "start": start, "end": end, "total": total,
        "people": people, "models": models, "days": days, "unpriced": unpriced,
    })))
}

// ---------------------------------------------------------------------------
// Workspaces: their AI token and model list

/// What a workspace's agents get at start: a new token (only its hash is
/// kept), the models this person can use and the one they start with.
pub fn workspace_ai(db: &Connection, user_id: i64, workspace_id: i64) -> rusqlite::Result<Value> {
    let token = random_token();
    db.execute(
        "DELETE FROM ai_tokens WHERE workspace_id = ?1",
        params![workspace_id],
    )?;
    db.execute(
        "INSERT INTO ai_tokens (token, workspace_id, user_id, created) VALUES (?1, ?2, ?3, ?4)",
        params![hash_token(&token), workspace_id, user_id, now()],
    )?;
    let project_id: i64 = db.query_row(
        "SELECT project_id FROM workspaces WHERE id = ?1",
        params![workspace_id],
        |r| r.get(0),
    )?;
    let usable = usable_on(db, user_id, project_id)?;
    let model = default_model(db, user_id, &usable);
    Ok(json!({
        "token": token,
        "model": model,
        "models": usable.iter().map(|u| json!({
            "name": u.name, "formats": u.provider.formats(), "context": u.model.context.unwrap_or(128_000),
        })).collect::<Vec<_>>(),
    }))
}

/// Ends a workspace's AI token (it stopped, or was deleted).
pub fn end_token(db: &Connection, workspace_id: i64) {
    let _ = db.execute(
        "DELETE FROM ai_tokens WHERE workspace_id = ?1",
        params![workspace_id],
    );
}

// ---------------------------------------------------------------------------
// The internal listener: only the model proxy calls these, on the private
// `keys` network, with PROXY_TOKEN. Caddy never sends anything there.

fn proxy_ok(app: &App, headers: &HeaderMap) -> Result<(), Err> {
    let presented = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    match &app.proxy_token {
        Some(t) if crate::auth::same(t, presented) => Ok(()),
        _ => Err(err(StatusCode::UNAUTHORIZED, "Not the model proxy.")),
    }
}

#[derive(Deserialize)]
pub struct ResolveBody {
    token: String,
    /// None: list the models this token can use.
    model: Option<String>,
    format: Format,
}

/// Where one AI call goes, or why it can't.
pub async fn resolve(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(b): Json<ResolveBody>,
) -> Res {
    proxy_ok(&app, &headers)?;
    let db = app.db();
    let row: Option<(i64, i64, String, bool)> = db
        .query_row(
            "SELECT t.user_id, w.project_id, u.name, u.owner FROM ai_tokens t
             JOIN workspaces w ON w.id = t.workspace_id JOIN users u ON u.id = t.user_id WHERE t.token = ?1",
            params![hash_token(&b.token)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(db_err)?;
    let Some((user_id, project_id, user_name, _owner)) = row else {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "This workspace's AI token has ended. Reopen the workspace from the console.",
        ));
    };
    if let Err(m) = crate::workspaces::may_have(&db, user_id, project_id) {
        return Err(err(StatusCode::FORBIDDEN, &m));
    }
    let usable = usable_on(&db, user_id, project_id).map_err(db_err)?;
    let Some(name) = b.model else {
        return Ok(Json(json!({
            "models": usable.iter().filter(|u| u.provider.formats().contains(&b.format)).map(|u| json!({
                "name": u.name, "context": u.model.context,
            })).collect::<Vec<_>>(),
        })));
    };
    let Some(u) = usable.iter().find(|u| u.name == name) else {
        let have: Vec<&str> = usable.iter().map(|u| u.name.as_str()).take(12).collect();
        let msg = if have.is_empty() {
            "No AI models are set up for you yet. Ask the owner to add a key on the Keys & models page.".to_string()
        } else {
            format!(
                "You can't use the model {name}. Models you can use: {}.",
                have.join(", ")
            )
        };
        return Err(err(StatusCode::NOT_FOUND, &msg));
    };
    if !u.provider.formats().contains(&b.format) {
        let agent = match b.format {
            Format::Anthropic => "Claude Code",
            Format::Chat => "this agent",
            Format::Responses => "Codex",
        };
        return Err(err(
            StatusCode::BAD_REQUEST,
            &format!("{name} doesn't work with {agent}: its provider doesn't speak that API."),
        ));
    }
    if !u.own
        && let Some(limit) = budget_cents(&db, user_id)
    {
        let spent = spent_this_month(&db, user_id);
        if spent >= limit * 10_000 {
            // Forbidden, not "too many requests": agents retry those for minutes.
            return Err(err(
                StatusCode::FORBIDDEN,
                &format!(
                    "Your AI budget for this month (${:.2}) is used up. Ask the owner to raise it.",
                    limit as f64 / 100.0
                ),
            ));
        }
    }
    let base = match b.format {
        Format::Anthropic => u.provider.anthropic_base(),
        Format::Chat | Format::Responses => u.provider.openai_base(),
    }
    .unwrap_or_default();
    let key = match &u.provider.key {
        Some(s) => Some(app.vault.open_secret(s).ok_or_else(|| {
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "A key can't be read on the server. The owner should add it again.",
            )
        })?),
        None => None,
    };
    // Anthropic takes x-api-key; OpenAI-format servers take a Bearer token;
    // other Anthropic-format servers differ, so they get both.
    let auth = match (b.format, u.provider.kind.id) {
        (Format::Anthropic, "anthropic") => "x-api-key",
        (Format::Anthropic, _) => "both",
        _ => "bearer",
    };
    Ok(Json(json!({
        "base": base, "key": key, "auth": auth, "upstream": u.model.upstream,
        "charge": { "user_id": user_id, "user_name": user_name, "provider_id": u.provider.id, "model_id": u.model.id, "model": u.name, "own": u.own },
    })))
}

#[derive(Deserialize)]
pub struct Charge {
    user_id: i64,
    user_name: String,
    provider_id: i64,
    model_id: i64,
    model: String,
    own: bool,
}

#[derive(Deserialize)]
pub struct UsageBody {
    charge: Charge,
    tokens: Tokens,
}

/// What one call used, as the provider reported it.
pub async fn usage(State(app): State<Shared>, headers: HeaderMap, Json(b): Json<UsageBody>) -> Res {
    proxy_ok(&app, &headers)?;
    let t = &b.tokens;
    if [t.input, t.output, t.cache_read, t.cache_write]
        .iter()
        .any(|n| !(0..=100_000_000).contains(n))
    {
        return Err(err(StatusCode::BAD_REQUEST, "Odd token counts."));
    }
    let db = app.db();
    let prices: Prices = db
        .query_row(
            "SELECT price_in, price_out, price_cache_read, price_cache_write FROM models WHERE id = ?1",
            params![b.charge.model_id],
            |r| Ok(Prices { price_in: r.get(0)?, price_out: r.get(1)?, price_cache_read: r.get(2)?, price_cache_write: r.get(3)? }),
        )
        .optional()
        .map_err(db_err)?
        .unwrap_or_default();
    let c = &b.charge;
    db.execute(
        "INSERT INTO usage (at, user_id, user_name, provider_id, model, own_key, input, output, cache_read, cache_write, cost)
         VALUES (?1, (SELECT id FROM users WHERE id = ?2), ?3, (SELECT id FROM providers WHERE id = ?4), ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![now(), c.user_id, c.user_name, c.provider_id, c.model, c.own, t.input, t.output, t.cache_read, t.cache_write, cost(&prices, t)],
    )
    .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_months() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2026, 12, 23), 20_810);
        assert_eq!(civil(20_810), (2026, 12, 23));
        for d in [-1000, 0, 59, 60, 11_016, 20_810, 30_000] {
            let (y, m, dd) = civil(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
        let ts = 20_810 * 86_400 + 3600;
        let (s, e) = month_bounds(ts);
        assert_eq!(day_label(s), "2026-12-01");
        assert_eq!(day_label(e), "2027-01-01");
        assert_eq!(
            day_label(month_bounds(days_from_civil(2028, 2, 29) * 86_400).1),
            "2028-03-01"
        );
    }

    #[test]
    fn costs_in_millionths() {
        let p = Prices {
            price_in: Some(3.0),
            price_out: Some(15.0),
            price_cache_read: Some(0.3),
            price_cache_write: None,
        };
        let t = Tokens {
            input: 1000,
            output: 200,
            cache_read: 10_000,
            cache_write: 100,
        };
        // 1000×3 + 200×15 + 10000×0.3 + 100×3 (write falls back to input)
        assert_eq!(cost(&p, &t), 3000 + 3000 + 3000 + 300);
        assert_eq!(cost(&Prices::default(), &t), 0);
    }

    fn seed(db: &Connection) {
        db.execute_batch(
            "INSERT INTO users (id, username, name, password, owner, created) VALUES
               (1, 'own', 'Own', 'x', 1, 0), (2, 'dev', 'Dev', 'x', 0, 0), (3, 'fl', 'FL', 'x', 0, 0);
             INSERT INTO providers (id, user_id, kind, name, slug, everyone, created) VALUES
               (1, NULL, 'deepseek', 'DeepSeek', 'deepseek', 1, 0),
               (2, NULL, 'anthropic', 'Anthropic', '', 0, 0),
               (3, 3, 'deepseek', 'My DeepSeek', 'deepseek', 1, 0);
             INSERT INTO provider_people VALUES (2, 2);
             INSERT INTO models (id, provider_id, upstream, price_in) VALUES
               (1, 1, 'deepseek-flash', 0.3), (2, 2, 'claude-opus-5-5', 15), (3, 3, 'deepseek-flash', 0.3);",
        )
        .unwrap();
    }

    #[test]
    fn who_can_use_what() {
        let db = crate::db::open_memory();
        seed(&db);
        let names = |u| {
            usable_models(&db, u)
                .unwrap()
                .into_iter()
                .map(|m| (m.name, m.own))
                .collect::<Vec<_>>()
        };
        // The owner gets every team key, picked or not.
        assert_eq!(
            names(1),
            [
                ("claude-opus-5-5".into(), false),
                ("deepseek/deepseek-flash".into(), false)
            ]
        );
        // Picked for the Anthropic key.
        assert_eq!(
            names(2),
            [
                ("claude-opus-5-5".into(), false),
                ("deepseek/deepseek-flash".into(), false)
            ]
        );
        // Not picked; their own DeepSeek key wins over the team's.
        assert_eq!(names(3), [("deepseek/deepseek-flash".into(), true)]);
        let u = usable_models(&db, 2).unwrap();
        assert_eq!(
            default_model(&db, 2, &u).as_deref(),
            Some("claude-opus-5-5")
        );
        db.execute(
            "UPDATE users SET model = 'deepseek/deepseek-flash' WHERE id = 2",
            [],
        )
        .unwrap();
        assert_eq!(
            default_model(&db, 2, &u).as_deref(),
            Some("deepseek/deepseek-flash")
        );
        // A model they can no longer use falls back.
        db.execute("UPDATE users SET model = 'gone' WHERE id = 2", [])
            .unwrap();
        assert_eq!(
            default_model(&db, 2, &u).as_deref(),
            Some("claude-opus-5-5")
        );
    }

    #[test]
    fn own_keys_stay_out_of_chat_only_projects() {
        let db = crate::db::open_memory();
        seed(&db);
        let role = |b: &str| -> i64 {
            db.query_row("SELECT id FROM roles WHERE builtin = ?1", params![b], |r| {
                r.get(0)
            })
            .unwrap()
        };
        db.execute_batch(
            "INSERT INTO projects (id, name, repo, branch, created) VALUES (1, 'web', 'a/b', 'main', 0), (2, 'app', 'a/c', 'main', 0);",
        )
        .unwrap();
        // FL (3) has their own DeepSeek key: a developer on web, chat-only on app.
        db.execute(
            "INSERT INTO members (project_id, user_id, role_id) VALUES (1, 3, ?1), (2, 3, ?2)",
            params![role("developer"), role("chat-only")],
        )
        .unwrap();
        let on = |p| {
            usable_on(&db, 3, p)
                .unwrap()
                .into_iter()
                .map(|m| (m.name, m.own))
                .collect::<Vec<_>>()
        };
        assert_eq!(on(1), [("deepseek/deepseek-flash".into(), true)]);
        // Chat-only: the team's key instead, never their own.
        assert_eq!(on(2), [("deepseek/deepseek-flash".into(), false)]);
        // Not on the project at all: no own keys either.
        assert!(!own_keys_ok(&db, 3, 99));
        // The owner allows it for them.
        db.execute("UPDATE users SET own_keys_chat = 1 WHERE id = 3", [])
            .unwrap();
        assert_eq!(on(2), [("deepseek/deepseek-flash".into(), true)]);
        // With no team key for them, chat-only means no model at all.
        db.execute_batch("UPDATE users SET own_keys_chat = 0 WHERE id = 3; UPDATE providers SET everyone = 0 WHERE id = 1;")
            .unwrap();
        assert!(on(2).is_empty());
        assert_eq!(on(1), [("deepseek/deepseek-flash".into(), true)]);
        // A workspace's token lists only what that project allows.
        db.execute(
            "INSERT INTO workspaces (id, project_id, user_id, created, view) VALUES (5, 2, 3, 0, 1)",
            [],
        )
        .unwrap();
        let ai = workspace_ai(&db, 3, 5).unwrap();
        assert_eq!(ai["models"].as_array().unwrap().len(), 0);
        assert!(ai["model"].is_null());
    }

    #[test]
    fn budgets() {
        let db = crate::db::open_memory();
        seed(&db);
        assert_eq!(budget_cents(&db, 1), None, "the owner has no limit");
        assert_eq!(budget_cents(&db, 2), Some(DEFAULT_BUDGET_CENTS));
        set_setting(&db, "default_budget_cents", Some("500")).unwrap();
        assert_eq!(budget_cents(&db, 2), Some(500));
        db.execute("UPDATE users SET budget_cents = -1 WHERE id = 2", [])
            .unwrap();
        assert_eq!(budget_cents(&db, 2), None);
        db.execute("UPDATE users SET budget_cents = 100 WHERE id = 3", [])
            .unwrap();
        let t = now();
        db.execute(
            "INSERT INTO usage (at, user_id, user_name, model, own_key, input, output, cache_read, cache_write, cost)
             VALUES (?1, 3, 'FL', 'x', 0, 0, 0, 0, 0, 700000), (?1, 3, 'FL', 'x', 1, 0, 0, 0, 0, 5000000), (?2, 3, 'FL', 'x', 0, 0, 0, 0, 0, 9000000)",
            params![t, month_bounds(t).0 - 10],
        )
        .unwrap();
        // Only this month, only team keys.
        assert_eq!(spent_this_month(&db, 3), 700_000);
    }

    #[test]
    fn prices_from_the_catalog() {
        let mut models = HashMap::new();
        let p = Prices {
            price_in: Some(1.0),
            ..Default::default()
        };
        models.insert(
            "anthropic/claude-opus-5-5".to_string(),
            (p.clone(), Some(200_000)),
        );
        models.insert("openai/gpt-5-2".to_string(), (p.clone(), None));
        let c = Catalog { fetched: 0, models };
        assert!(lookup(&c, kind("anthropic").unwrap(), "claude-opus-5-5").is_some());
        assert!(lookup(&c, kind("anthropic").unwrap(), "claude-opus-5-5-20261101").is_some());
        assert!(lookup(&c, kind("openai").unwrap(), "gpt-5.2").is_some());
        assert!(lookup(&c, kind("deepseek").unwrap(), "claude-opus-5-5").is_none());
        assert!(lookup(&c, kind("local").unwrap(), "claude-opus-5-5").is_none());
    }

    #[test]
    fn slugs_stay_unique() {
        let db = crate::db::open_memory();
        seed(&db);
        let ds = kind("deepseek").unwrap();
        assert_eq!(free_slug(&db, None, "deepseek", ds).unwrap(), "deepseek-2");
        assert_eq!(
            free_slug(&db, None, "", kind("anthropic").unwrap()).unwrap(),
            "anthropic-2"
        );
        assert_eq!(free_slug(&db, Some(2), "deepseek", ds).unwrap(), "deepseek");
        assert_eq!(slugify("My GPU box!"), "my-gpu-box");
    }

    #[test]
    fn model_names_are_plain() {
        assert!(valid_upstream("qwen3:14b"));
        assert!(valid_upstream("meta-llama/llama-4-scout"));
        assert!(!valid_upstream("a b"));
        assert!(!valid_upstream("x\"y"));
        assert!(!valid_upstream(""));
    }
}
