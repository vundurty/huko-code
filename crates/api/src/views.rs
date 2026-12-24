//! Views (M4): what a member with folder rules gets instead of the real repo.
//!
//! Git can't hide folders: whoever has the repo has every file and all its
//! history. So a member whose role doesn't see the whole project never gets
//! the real repo. Their workspace mounts a repo of its own,
//! `<data>/views/<project>-<person>.git`, holding only **view commits**: main's
//! files minus every Hidden path. Each view commit says which real commit it
//! shows (a `Huko-Source:` trailer), and follows the person's previous view,
//! so getting the latest is an ordinary merge. The bare repo keeps the same
//! chain at `refs/views/<person>`, so work sent from a view can be read there.
//!
//! A file's level is its folder's (rules.rs); files at the top follow `/`.

use crate::App;
use crate::rules::{Level, Rules};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;

/// A person's folder rules on one project.
pub struct Access {
    person: HashMap<String, Level>,
    role: HashMap<String, Level>,
    default: Level,
}

impl Access {
    /// The level of a file (its folder's), e.g. `web/src/app.ts` → `web/src/`.
    pub fn level(&self, file: &str) -> Level {
        Rules {
            person: &self.person,
            role: &self.role,
            default: self.default,
        }
        .resolve(folder_of(file))
        .level
    }

    /// No folder at all is open to them: their view would be empty.
    pub fn sees_nothing(&self) -> bool {
        self.default == Level::Hidden
            && self
                .person
                .values()
                .chain(self.role.values())
                .all(|l| *l == Level::Hidden)
    }

    /// VS Code globs that make Read files read-only in the editor:
    /// `files.readonlyInclude` and `files.readonlyExclude` (which wins), from
    /// the files the view holds. Only a help: the server refuses changes
    /// outside Edit folders anyway. Folders get `folder/**`; a top-level
    /// file at Read is named itself, since `*` would catch folders too.
    pub fn readonly_globs(&self, files: &[String]) -> (Vec<String>, Vec<String>) {
        let mut folders: Vec<&str> = Vec::new();
        for f in files {
            let mut at = 0;
            while let Some(i) = f[at..].find('/') {
                at += i + 1;
                folders.push(&f[..at]);
            }
        }
        folders.sort_unstable();
        folders.dedup();
        let (mut include, mut exclude) = (Vec::new(), Vec::new());
        for f in files.iter().filter(|f| !f.contains('/')) {
            if self.level(f) == Level::Read {
                include.push(f.clone());
            }
        }
        // Parents sort before children, so each folder knows what the globs
        // so far already do to it: (folder, marked read-only).
        let mut done: Vec<(&str, bool)> = Vec::new();
        for f in folders {
            let r = Rules {
                person: &self.person,
                role: &self.role,
                default: self.default,
            };
            let want = r.resolve(f).level == Level::Read;
            let have = done
                .iter()
                .rev()
                .find(|(d, _)| f.starts_with(d))
                .is_some_and(|(_, ro)| *ro);
            if want && !have {
                include.push(format!("{f}**"));
            } else if !want && have {
                exclude.push(format!("{f}**"));
            }
            done.push((f, want));
        }
        (include, exclude)
    }
}

/// `web/src/app.ts` → `web/src/`; `README.md` → `/`.
pub fn folder_of(file: &str) -> &str {
    match file.rfind('/') {
        Some(i) => &file[..=i],
        None => "/",
    }
}

pub fn access(db: &Connection, user: i64, project: i64) -> Option<Access> {
    let s = crate::projects::scope(db, project, &format!("user:{user}")).ok()?;
    Some(Access {
        person: s.person,
        role: s.role,
        default: s.default,
    })
}

pub fn view_ref(user: i64) -> String {
    format!("refs/views/{user}")
}

/// Brings a person's view up to date with the project's branch and their
/// folder rules, and returns the view commit.
pub async fn refresh(app: &App, project: i64, user: i64) -> Result<String, String> {
    let _one = app.views_lock.lock().await;
    let (branch, access) = {
        let db = app.db();
        let branch: String = db
            .query_row(
                "SELECT branch FROM projects WHERE id = ?1",
                params![project],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or("No such project.")?;
        (
            branch,
            access(&db, user, project).ok_or("They aren't on this project.")?,
        )
    };
    let source = app
        .git
        .rev(project, &format!("refs/heads/{branch}"))
        .await
        .ok_or_else(|| format!("The branch {branch} isn't in the server's copy."))?;
    let parent = app.git.rev(project, &view_ref(user)).await;
    if let Some(p) = &parent
        && source_of(app, project, p).await.as_deref() == Some(source.as_str())
        && !rules_changed(app, project, user, p, &access).await
    {
        return Ok(p.clone());
    }
    let message = format!(
        "{branch} as you see it, at {}\n\nThe folders you can see, from {branch}. Made by huko {{c}}ode.\n\nHuko-Source: {source}\n",
        &source[..7]
    );
    let sha = app
        .git
        .view_commit(
            project,
            &source,
            parent.as_deref(),
            |p| access.level(p) != Level::Hidden,
            &message,
        )
        .await?;
    app.git.set_ref(project, &view_ref(user), &sha).await?;
    app.git
        .push_view(project, &app.git.view_repo(project, user), &sha, &branch)
        .await?;
    Ok(sha)
}

/// Brings every view on a project up to date: after main moves (a GitHub
/// sync, a merge) or someone's folders change. Only people whose workspace
/// is made from a view and may still be used.
pub async fn refresh_project(app: &App, project: i64) {
    let people: Vec<i64> = {
        let db = app.db();
        let ids: Vec<(i64, i64)> = db
            .prepare("SELECT id, user_id FROM workspaces WHERE project_id = ?1 AND view = 1")
            .and_then(|mut s| {
                s.query_map(params![project], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .unwrap_or_default();
        ids.into_iter()
            .filter(|(ws, _)| crate::workspaces::may_use(&db, *ws).is_ok())
            .map(|(_, u)| u)
            .collect()
    };
    for user in people {
        if let Err(e) = refresh(app, project, user).await {
            eprintln!("view {project}-{user}: {e}");
        }
    }
}

/// `refresh_project` for every project, in the background.
pub fn refresh_all_soon(app: &crate::Shared) {
    let app = app.clone();
    tokio::spawn(async move {
        let ids: Vec<i64> = app
            .db()
            .prepare("SELECT DISTINCT project_id FROM workspaces WHERE view = 1")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .unwrap_or_default();
        for id in ids {
            refresh_project(&app, id).await;
        }
    });
}

/// Work sent from a view (`head`, already in the bare repo) as one real
/// commit, made on the real commit the work started from. Only changes in
/// Edit folders go across; anything else is refused, naming the files.
pub async fn take(
    app: &App,
    project: i64,
    me: &crate::auth::Me,
    head: &str,
    title: &str,
) -> Result<String, String> {
    let view = app.git.rev(project, &view_ref(me.id)).await.ok_or(
        "Your view of the project isn't on the server. Open the project again, then send.",
    )?;
    // Where the work left the view chain: a view commit, which says which
    // real commit it shows.
    let base = app
        .git
        .merge_base(project, head, &view)
        .await
        .ok_or("This work doesn't start from your view of the project, so it can't be sent.")?;
    let source = source_of(app, project, &base)
        .await
        .filter(|s| crate::git::valid_sha(s))
        .ok_or("This work doesn't start from your view of the project, so it can't be sent.")?;
    let changes = app.git.raw_changes(project, &base, head).await?;
    if changes.is_empty() {
        return Err("Nothing to send: everything here is already in the project.".into());
    }
    let access = access(&app.db(), me.id, project).ok_or("You aren't on this project.")?;
    let refused = refused(&access, &changes);
    if !refused.is_empty() {
        return Err(refused_message(&refused));
    }
    let subjects = app.git.subjects(project, &base, head).await;
    let message = message(title, &subjects);
    let email = format!("{}@users.code.local", me.username);
    app.git
        .commit_changes(project, &source, &changes, (&me.name, &email), &message)
        .await
}

/// The changes someone may not send: outside Edit folders, or a link or
/// submodule (which could point outside them).
fn refused(access: &Access, changes: &[crate::git::RawChange]) -> Vec<String> {
    changes
        .iter()
        .filter(|c| {
            access.level(&c.path) != Level::Edit
                || (c.status != 'D' && c.mode != "100644" && c.mode != "100755")
        })
        .map(|c| c.path.clone())
        .collect()
}

fn refused_message(files: &[String]) -> String {
    let mut list = files
        .iter()
        .take(10)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > 10 {
        list.push_str(&format!(" and {} more", files.len() - 10));
    }
    format!(
        "You can change files only in folders you can edit, and not links. Undo the changes to these and send again: {list}"
    )
}

/// The commit message: the title, then what each commit said.
fn message(title: &str, subjects: &[String]) -> String {
    let rest: Vec<&String> = subjects.iter().filter(|s| s.as_str() != title).collect();
    if rest.is_empty() {
        return title.to_string();
    }
    let mut m = format!("{title}\n\n");
    for s in rest {
        m.push_str(&format!("- {s}\n"));
    }
    m
}

/// The real commit a view commit shows.
pub async fn source_of(app: &App, project: i64, view: &str) -> Option<String> {
    app.git.trailer(project, view, "Huko-Source").await
}

/// Whether the view would leave out a different set of files now. Cheap
/// enough: it compares the files in the view with what the rules allow.
async fn rules_changed(app: &App, project: i64, _user: i64, view: &str, access: &Access) -> bool {
    let Some(source) = source_of(app, project, view).await else {
        return true;
    };
    let (Ok(all), Ok(shown)) = (
        app.git.paths(project, &source).await,
        app.git.paths(project, view).await,
    ) else {
        return true;
    };
    let want: Vec<&String> = all
        .iter()
        .filter(|p| access.level(p) != Level::Hidden)
        .collect();
    want.len() != shown.len() || want.iter().zip(shown.iter()).any(|(a, b)| *a != b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_follow_their_folder() {
        assert_eq!(folder_of("web/src/app.ts"), "web/src/");
        assert_eq!(folder_of("README.md"), "/");
        let a = Access {
            person: HashMap::new(),
            role: [
                ("web/".to_string(), Level::Edit),
                ("web/admin/".to_string(), Level::Hidden),
                ("/".to_string(), Level::Read),
            ]
            .into_iter()
            .collect(),
            default: Level::Hidden,
        };
        assert_eq!(a.level("web/src/app.ts"), Level::Edit);
        assert_eq!(a.level("web/admin/keys.ts"), Level::Hidden);
        assert_eq!(a.level("package.json"), Level::Read);
        assert_eq!(a.level("server/main.rs"), Level::Hidden);
    }

    #[test]
    fn only_edit_folders_go_across() {
        let a = Access {
            person: HashMap::new(),
            role: [
                ("web/".to_string(), Level::Edit),
                ("docs/".to_string(), Level::Read),
            ]
            .into_iter()
            .collect(),
            default: Level::Hidden,
        };
        let c = |status: char, mode: &str, path: &str| crate::git::RawChange {
            status,
            mode: mode.into(),
            sha: "1".repeat(40),
            path: path.into(),
        };
        let changes = [
            c('M', "100644", "web/app.ts"),
            c('A', "100755", "web/run.sh"),
            c('D', "000000", "web/old.ts"),
            c('A', "120000", "web/link"),
            c('M', "100644", "docs/a.md"),
            c('A', "100644", "secret/x"),
            c('A', "100644", "README.md"),
        ];
        assert_eq!(
            refused(&a, &changes),
            ["web/link", "docs/a.md", "secret/x", "README.md"]
        );
        assert!(
            refused_message(&(0..12).map(|i| i.to_string()).collect::<Vec<_>>())
                .ends_with("9 and 2 more")
        );
        assert_eq!(message("Fix", &["Fix".into()]), "Fix");
        assert_eq!(
            message("Fix", &["a".into(), "b".into()]),
            "Fix\n\n- a\n- b\n"
        );
    }

    #[test]
    fn read_only_in_the_editor() {
        let a = Access {
            person: HashMap::new(),
            role: [
                ("docs/".to_string(), Level::Read),
                ("docs/drafts/".to_string(), Level::Edit),
                ("web/".to_string(), Level::Edit),
                ("web/vendor/".to_string(), Level::Read),
                ("/".to_string(), Level::Read),
            ]
            .into_iter()
            .collect(),
            default: Level::Edit,
        };
        let files: Vec<String> = [
            "README.md",
            "docs/a.md",
            "docs/guide/b.md",
            "docs/drafts/c.md",
            "web/app.ts",
            "web/vendor/lib.js",
            "web/vendor/x/y.js",
            "src/main.rs",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (include, exclude) = a.readonly_globs(&files);
        assert_eq!(include, ["README.md", "docs/**", "web/vendor/**"]);
        assert_eq!(exclude, ["docs/drafts/**"]);
    }
}
