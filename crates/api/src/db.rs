//! The database: one SQLite file on the server's data volume. Small teams on
//! one server, so no database server to run or back up separately.
//!
//! Schema changes are numbered steps in `STEPS`; `PRAGMA user_version` says
//! how many have run. Never edit a step that has shipped: add a new one.

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

const STEPS: &[&str] = &[
    r#"
CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    username TEXT NOT NULL UNIQUE COLLATE NOCASE,
    name TEXT NOT NULL,
    password TEXT NOT NULL,
    owner INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL,
    last_seen INTEGER
);
-- Only a hash of each session token is kept, so a copy of the database
-- can't be used to log in.
CREATE TABLE sessions (
    token TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL
);
-- builtin: 'maintainer', 'developer' or 'chat-only' for the ready-made roles.
CREATE TABLE roles (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    builtin TEXT,
    copied_from TEXT,
    switches TEXT NOT NULL,
    default_level TEXT NOT NULL
);
CREATE TABLE projects (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    repo TEXT NOT NULL,
    branch TEXT NOT NULL,
    created INTEGER NOT NULL,
    synced INTEGER,
    sync_error TEXT
);
CREATE TABLE members (
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role_id INTEGER NOT NULL REFERENCES roles(id),
    PRIMARY KEY (project_id, user_id)
);
-- projects: a JSON list of project ids. token: a hash, like sessions.
CREATE TABLE invites (
    id INTEGER PRIMARY KEY,
    token TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    role_id INTEGER NOT NULL REFERENCES roles(id),
    projects TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id) ON DELETE SET NULL,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL
);
-- subject: 'user:<id>' or 'role:<id>'. path: a folder like 'web/src/', or
-- '/' for the files at the top of the project.
CREATE TABLE rules (
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    subject TEXT NOT NULL,
    path TEXT NOT NULL,
    level TEXT NOT NULL,
    PRIMARY KEY (project_id, subject, path)
);
CREATE TABLE audit (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    actor TEXT,
    action TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX audit_at ON audit(at);
"#,
    r#"
-- Two-step sign-in (see twostep.rs).
ALTER TABLE users ADD COLUMN totp TEXT;
ALTER TABLE users ADD COLUMN totp_pending TEXT;
ALTER TABLE users ADD COLUMN totp_step INTEGER NOT NULL DEFAULT 0;
CREATE TABLE backup_codes (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code TEXT NOT NULL,
    PRIMARY KEY (user_id, code)
);
"#,
    r#"
-- Workspaces (see workspaces.rs): one per member per project. The container
-- and its volumes belong to the runner; this row says whose it is.
-- AUTOINCREMENT: a number is never reused, so a new workspace can never pick
-- up volumes left behind by a deleted one.
CREATE TABLE workspaces (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created INTEGER NOT NULL,
    last_opened INTEGER,
    UNIQUE (project_id, user_id)
);
-- Logins on the workspace site (a cookie there), hashed like sessions.
CREATE TABLE ws_sessions (
    token TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires INTEGER NOT NULL
);
"#,
    r#"
-- Keys and models (see ai.rs). user_id NULL: a team key (the owner's);
-- otherwise a member's own key, used only by them.
-- slug: what agents put in front of this provider's models ('deepseek' ->
-- 'deepseek/deepseek-flash'); '' for Anthropic and OpenAI, whose models keep
-- their own names. key: sealed by vault.rs; NULL for a local server without one.
CREATE TABLE providers (
    id INTEGER PRIMARY KEY,
    user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    slug TEXT NOT NULL,
    base_url TEXT,
    key TEXT,
    key_last4 TEXT,
    everyone INTEGER NOT NULL DEFAULT 1,
    created INTEGER NOT NULL,
    tested INTEGER,
    test_error TEXT
);
-- For a team key with everyone = 0: who may use it.
CREATE TABLE provider_people (
    provider_id INTEGER NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    PRIMARY KEY (provider_id, user_id)
);
-- upstream: the provider's own model name. Prices: US dollars per million
-- tokens; NULL = not known (counted as free, and the console says so).
CREATE TABLE models (
    id INTEGER PRIMARY KEY,
    provider_id INTEGER NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    upstream TEXT NOT NULL,
    price_in REAL,
    price_out REAL,
    price_cache_read REAL,
    price_cache_write REAL,
    context INTEGER,
    UNIQUE (provider_id, upstream)
);
CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
-- budget_cents: monthly AI budget on team keys; NULL = the server's default.
-- model: the model their agents start with.
ALTER TABLE users ADD COLUMN budget_cents INTEGER;
ALTER TABLE users ADD COLUMN model TEXT;
-- A new AI token for each workspace start, hashed like sessions.
CREATE TABLE ai_tokens (
    token TEXT PRIMARY KEY,
    workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created INTEGER NOT NULL
);
-- One row per AI call. cost: millionths of a US dollar. user_name and model
-- are kept as text so the history survives deletions.
CREATE TABLE usage (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    user_name TEXT NOT NULL,
    provider_id INTEGER REFERENCES providers(id) ON DELETE SET NULL,
    model TEXT NOT NULL,
    own_key INTEGER NOT NULL,
    input INTEGER NOT NULL,
    output INTEGER NOT NULL,
    cache_read INTEGER NOT NULL,
    cache_write INTEGER NOT NULL,
    cost INTEGER NOT NULL
);
CREATE INDEX usage_at ON usage(at);
CREATE INDEX usage_user_at ON usage(user_id, at);
"#,
    r#"
-- Reviews (see reviews.rs): work sent from a workspace, kept in the
-- project's bare repo at refs/reviews/<id>, merged into `base` by a person.
-- state: open, merged or closed. author is kept as text so the history
-- survives deletions.
CREATE TABLE reviews (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    workspace_id INTEGER REFERENCES workspaces(id) ON DELETE SET NULL,
    author_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    author TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    base TEXT NOT NULL,
    head TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'open',
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    merged_by TEXT,
    merged_at INTEGER,
    merge_sha TEXT
);
CREATE INDEX reviews_project ON reviews(project_id, state);
-- What happened on a review: sent, updated, comment, approved, changes
-- (asked for changes), merged, closed, reopened.
CREATE TABLE review_events (
    id INTEGER PRIMARY KEY,
    review_id INTEGER NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    user_name TEXT NOT NULL,
    kind TEXT NOT NULL,
    text TEXT NOT NULL DEFAULT '',
    head TEXT
);
CREATE INDEX review_events_review ON review_events(review_id);
"#,
    r#"
-- Checks (see reviews.rs): the project's check command, run by the runner
-- on a review's commit in a throwaway container. state: running, passed,
-- failed or error (couldn't run). log: the end of what it printed.
ALTER TABLE projects ADD COLUMN check_command TEXT;
CREATE TABLE checks (
    id INTEGER PRIMARY KEY,
    review_id INTEGER NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    head TEXT NOT NULL,
    state TEXT NOT NULL,
    started INTEGER NOT NULL,
    finished INTEGER,
    seconds INTEGER,
    exit_code INTEGER,
    log TEXT NOT NULL DEFAULT ''
);
CREATE INDEX checks_review ON checks(review_id);
"#,
    r#"
-- Folder rules (M4, see views.rs): whether a workspace was made from the
-- person's view repo (1) or the real one (0). A workspace made one way
-- can't be used the other way; it has to start fresh.
ALTER TABLE workspaces ADD COLUMN view INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
-- Previews (M4 slice 6, see previews.rs): each project's preview command and
-- the port it serves on, and the preview site's cookies: one person, one
-- preview (key w<workspace> or r<review>).
ALTER TABLE projects ADD COLUMN preview_command TEXT;
ALTER TABLE projects ADD COLUMN preview_port INTEGER NOT NULL DEFAULT 3000;
CREATE TABLE pv_sessions (
    token TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    expires INTEGER NOT NULL
);
"#,
    r#"
-- Chats (M6, see chats.rs): each is its own piece of work, in a worktree of
-- the person's workspace, sent as its own review. agent: claude or opencode;
-- session: the agent's own, to continue the conversation. busy: a turn is
-- running. Items: me (what the person wrote), text (the agent's reply,
-- filtered for chat-only members), step (a file read or edited, a command:
-- never shown to chat-only members), error, done.
CREATE TABLE chats (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    agent TEXT,
    model TEXT,
    session TEXT,
    busy INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL
);
CREATE INDEX chats_person ON chats(user_id, project_id);
CREATE TABLE chat_items (
    id INTEGER PRIMARY KEY,
    chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    text TEXT NOT NULL,
    created INTEGER NOT NULL
);
CREATE INDEX chat_items_chat ON chat_items(chat_id, id);
ALTER TABLE reviews ADD COLUMN chat_id INTEGER REFERENCES chats(id) ON DELETE SET NULL;
"#,
    r#"
-- 1: the owner lets this person use their own AI keys on projects where
-- they're chat-only too (ai.rs: own keys there could show them the code in
-- their provider's request logs, so it's off unless the owner says so).
ALTER TABLE users ADD COLUMN own_keys_chat INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
-- Backups copied off the server (offsite.rs): the name of each, when.
CREATE TABLE offsite_copies (
    name TEXT PRIMARY KEY,
    at INTEGER NOT NULL
);
"#,
    r#"
-- Unused invite links, sealed with the master key, so the owner can copy
-- one again (token stays a hash for looking it up). NULL for invites made
-- before this step: those need a new link.
ALTER TABLE invites ADD COLUMN link TEXT;
"#,
];

/// What a role allows, beyond which folders its people see.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Switches {
    /// VS Code in the browser, with their AI agent.
    pub editor: bool,
    /// A shell in their own workspace.
    pub terminal: bool,
    /// Send work for review.
    pub review: bool,
    /// Approve and merge to main.
    pub merge: bool,
    /// Push branches to GitHub themselves.
    pub push: bool,
    /// Download and upload files in the editor.
    pub files: bool,
    /// Sees the whole project, whatever the folder rules say.
    pub see_all: bool,
    /// Never sees code: works only through chat, with filtered replies.
    pub chat_only: bool,
    /// Can add and remove people on the projects where they have this role.
    pub manage_people: bool,
}

pub const BUILTIN: &[(&str, &str, Switches, &str)] = &[
    (
        "maintainer",
        "Maintainer",
        Switches {
            editor: true,
            terminal: true,
            review: true,
            merge: true,
            push: true,
            files: true,
            see_all: true,
            chat_only: false,
            manage_people: true,
        },
        "Edit",
    ),
    (
        "developer",
        "Developer",
        Switches {
            editor: true,
            terminal: true,
            review: true,
            merge: false,
            push: false,
            files: false,
            see_all: false,
            chat_only: false,
            manage_people: false,
        },
        "Hidden",
    ),
    (
        "chat-only",
        "Chat-only",
        Switches {
            editor: false,
            terminal: false,
            review: true,
            merge: false,
            push: false,
            files: false,
            see_all: false,
            chat_only: true,
            manage_people: false,
        },
        "Hidden",
    ),
];

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let mut db = Connection::open(path)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    db.pragma_update(None, "foreign_keys", "ON")?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    migrate(&mut db)?;
    Ok(db)
}

#[cfg(test)]
pub fn open_memory() -> Connection {
    let mut db = Connection::open_in_memory().expect("memory db");
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    migrate(&mut db).expect("migrate");
    db
}

fn migrate(db: &mut Connection) -> rusqlite::Result<()> {
    let done: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    for (i, step) in STEPS.iter().enumerate().skip(done as usize) {
        let tx = db.transaction()?;
        tx.execute_batch(step)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    // The ready-made roles always exist; their switches can be changed later.
    for (key, name, switches, level) in BUILTIN {
        db.execute(
            "INSERT INTO roles (name, builtin, switches, default_level)
             SELECT ?1, ?2, ?3, ?4 WHERE NOT EXISTS (SELECT 1 FROM roles WHERE builtin = ?2)",
            params![name, key, serde_json::to_string(switches).unwrap(), level],
        )?;
    }
    Ok(())
}

pub fn audit(db: &Connection, actor: Option<&str>, action: &str, detail: &str) {
    let _ = db.execute(
        "INSERT INTO audit (at, actor, action, detail) VALUES (?1, ?2, ?3, ?4)",
        params![now(), actor, action, detail],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_once_and_seeds_roles() {
        let mut db = open_memory();
        migrate(&mut db).unwrap();
        let n: i64 = db
            .query_row(
                "SELECT count(*) FROM roles WHERE builtin IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 3);
        let v: i64 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v as usize, STEPS.len());
    }
}
