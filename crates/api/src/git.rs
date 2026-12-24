//! Projects from GitHub, over SSH with a deploy key per repository.
//!
//! The server makes the key; the owner adds its public half to the repo on
//! GitHub (Settings → Deploy keys). It works for that one repo only, and the
//! private half never leaves the server's data volume. GitHub's host keys are
//! pinned (from api.github.com/meta), so a fake server can't pose as GitHub.
//!
//! Each project is a bare clone at `<data>/repos/<id>.git` whose branches
//! mirror GitHub's.

use std::path::PathBuf;
use std::process::Stdio;
use tokio::process::Command;

const GITHUB_HOST_KEYS: &str = "\
github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl
github.com ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBEmKSENjQEezOmxkZMy7opKgwFB9nkt5YRrYMjNuG5N87uRgg6CLrbo5wAdT/y6v0mKV0U2w0WZ2YB/++Tpockg=
";

/// Most folders listed for one project; deeper trees are cut off.
const MAX_FOLDERS: usize = 5000;

pub struct Git {
    pub data: PathBuf,
    /// Deploy keys (`<keys>/<name>/id_ed25519`): on the keys volume with the
    /// master key, not next to the database, so a copy of the data volume
    /// can't push to anyone's GitHub. Backups carry them sealed.
    pub keys: PathBuf,
}

/// `owner/name` from what people paste: `github.com/o/r`,
/// `https://github.com/o/r.git`, `git@github.com:o/r.git` or `o/r`.
pub fn parse_repo(input: &str) -> Option<String> {
    let s = input.trim();
    let s = s
        .strip_prefix("git@github.com:")
        .or_else(|| s.strip_prefix("ssh://git@github.com/"))
        .or_else(|| s.strip_prefix("https://"))
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let s = s.strip_prefix("www.").unwrap_or(s);
    let s = s.strip_prefix("github.com/").unwrap_or(s);
    let s = s.trim_end_matches('/');
    let s = s.strip_suffix(".git").unwrap_or(s);
    let mut parts = s.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let ok = |p: &str| {
        !p.is_empty()
            && p.len() <= 100
            && !p.starts_with('.')
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (parts.next().is_none() && ok(owner) && ok(name)).then(|| format!("{owner}/{name}"))
}

/// A branch name we're willing to pass to git.
pub fn valid_branch(b: &str) -> bool {
    !b.is_empty()
        && b.len() <= 200
        && !b.starts_with('-')
        && !b.contains("..")
        && b.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
}

#[derive(Debug, Default, serde::Serialize)]
pub struct Check {
    pub read: bool,
    pub write: bool,
    pub default_branch: Option<String>,
    /// No commits yet: importing it makes the first one.
    pub empty: bool,
    pub problem: Option<String>,
}

impl Git {
    pub fn keys(&self, name: &str) -> PathBuf {
        self.keys.join(name)
    }
    pub fn repo(&self, id: i64) -> PathBuf {
        self.data.join("repos").join(format!("{id}.git"))
    }

    pub async fn prepare(&self) -> std::io::Result<()> {
        tokio::fs::create_dir_all(&self.keys).await?;
        // Keys from before they moved off the data volume.
        let old = self.data.join("keys");
        if old != self.keys
            && let Ok(mut dir) = tokio::fs::read_dir(&old).await
        {
            while let Some(e) = dir.next_entry().await? {
                let to = self.keys.join(e.file_name());
                if !tokio::fs::try_exists(&to).await.unwrap_or(false) {
                    tokio::fs::create_dir_all(&to).await?;
                    let mut files = tokio::fs::read_dir(e.path()).await?;
                    while let Some(f) = files.next_entry().await? {
                        tokio::fs::copy(f.path(), to.join(f.file_name())).await?;
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let mode = if f.file_name().to_string_lossy().ends_with(".pub") {
                                0o644
                            } else {
                                0o600
                            };
                            tokio::fs::set_permissions(
                                to.join(f.file_name()),
                                std::fs::Permissions::from_mode(mode),
                            )
                            .await?;
                        }
                    }
                }
            }
            tokio::fs::remove_dir_all(&old).await?;
        }
        tokio::fs::create_dir_all(self.data.join("repos")).await?;
        tokio::fs::write(self.data.join("github_known_hosts"), GITHUB_HOST_KEYS).await
    }

    /// Makes a new key in `keys/<name>` and returns its public half.
    pub async fn new_key(&self, name: &str, comment: &str) -> Result<String, String> {
        let dir = self.keys(name);
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| e.to_string())?;
        let key = dir.join("id_ed25519");
        let _ = tokio::fs::remove_file(&key).await;
        let _ = tokio::fs::remove_file(dir.join("id_ed25519.pub")).await;
        let out = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", comment, "-f"])
            .arg(&key)
            .output()
            .await
            .map_err(|e| format!("ssh-keygen: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        self.public_key(name).await
    }

    pub async fn public_key(&self, name: &str) -> Result<String, String> {
        tokio::fs::read_to_string(self.keys(name).join("id_ed25519.pub"))
            .await
            .map(|s| s.trim().to_string())
            .map_err(|e| e.to_string())
    }

    fn ssh(&self, key: &str) -> String {
        format!(
            "ssh -i {} -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile={} -o ConnectTimeout=15",
            self.keys(key).join("id_ed25519").display(),
            self.data.join("github_known_hosts").display()
        )
    }

    fn git(&self, key: &str) -> Command {
        let mut c = Command::new("git");
        c.env("GIT_SSH_COMMAND", self.ssh(key))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("HOME", &self.data)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        c
    }

    /// Can the key read the repo, and push to it?
    pub async fn check(&self, key: &str, repo: &str) -> Check {
        let url = format!("git@github.com:{repo}.git");
        let mut c = Check::default();
        let out = self
            .git(key)
            .args(["ls-remote", "--symref", &url, "HEAD"])
            .output()
            .await;
        match out {
            Ok(o) if o.status.success() => {
                c.read = true;
                let text = String::from_utf8_lossy(&o.stdout);
                c.default_branch = text.lines().find_map(|l| {
                    l.strip_prefix("ref: refs/heads/")
                        .and_then(|r| r.split('\t').next())
                        .map(str::to_string)
                });
                if c.default_branch.is_none() {
                    let heads = self
                        .git(key)
                        .args(["ls-remote", "--heads", &url])
                        .output()
                        .await;
                    c.empty = heads.is_ok_and(|h| h.status.success() && h.stdout.is_empty());
                }
            }
            Ok(o) => {
                c.problem = Some(explain(&String::from_utf8_lossy(&o.stderr)));
                return c;
            }
            Err(e) => {
                c.problem = Some(format!("git: {e}"));
                return c;
            }
        }
        // GitHub only starts receive-pack for keys with write access. It lists
        // the branches and waits; closing stdin ends it without pushing.
        let out = Command::new("sh")
            .arg("-c")
            .arg(format!(
                "{} git@github.com \"git-receive-pack '{repo}.git'\"",
                self.ssh(key)
            ))
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await;
        if let Ok(o) = out {
            let err = String::from_utf8_lossy(&o.stderr).to_lowercase();
            c.write = !o.stdout.is_empty() && !err.contains("read only") && !err.contains("denied");
            if !c.write {
                c.problem = Some("The key can read but not push. On GitHub, tick \"Allow write access\" on the deploy key.".into());
            }
        }
        c
    }

    pub async fn clone(&self, key: &str, repo: &str, id: i64) -> Result<(), String> {
        let dest = self.repo(id);
        let _ = tokio::fs::remove_dir_all(&dest).await;
        let url = format!("git@github.com:{repo}.git");
        run(self
            .git(key)
            .args(["clone", "--bare", "--quiet", &url])
            .arg(&dest))
        .await
    }

    pub async fn fetch(&self, key: &str, id: i64) -> Result<(), String> {
        run(self.git(key).arg("-C").arg(self.repo(id)).args([
            "fetch",
            "--quiet",
            "--prune",
            "origin",
            "+refs/heads/*:refs/heads/*",
        ]))
        .await
    }

    /// The project's folders on a branch (`web/`, `web/src/`, …) and the
    /// names of the files at the top.
    pub async fn tree(&self, id: i64, branch: &str) -> Result<(Vec<String>, Vec<String>), String> {
        let repo = self.repo(id);
        let dirs = output(Command::new("git").arg("-C").arg(&repo).args([
            "ls-tree",
            "-r",
            "-d",
            "-z",
            "--name-only",
            "--",
            branch,
        ]))
        .await?;
        let top = output(
            Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["ls-tree", "-z", "--", branch]),
        )
        .await?;
        let folders = dirs
            .split('\0')
            .filter(|s| !s.is_empty())
            .take(MAX_FOLDERS)
            .map(|s| format!("{s}/"))
            .collect();
        // Lines look like "<mode> <type> <hash>\t<name>".
        let files = top
            .split('\0')
            .filter_map(|l| l.split_once('\t'))
            .filter(|(meta, _)| meta.split(' ').nth(1) == Some("blob"))
            .map(|(_, name)| name.to_string())
            .collect();
        Ok((folders, files))
    }

    pub async fn remove(&self, id: i64) {
        let _ = tokio::fs::remove_dir_all(self.repo(id)).await;
        let _ = tokio::fs::remove_dir_all(self.keys(&id.to_string())).await;
        if let Ok(mut d) = tokio::fs::read_dir(self.data.join("views")).await {
            let prefix = format!("{id}-");
            while let Ok(Some(e)) = d.next_entry().await {
                if e.file_name().to_string_lossy().starts_with(&prefix) {
                    let _ = tokio::fs::remove_dir_all(e.path()).await;
                }
            }
        }
    }

    /// Drops a person's view of a project: their view repo, and the view
    /// chain kept in the bare repo. The next workspace starts a new one.
    pub async fn remove_view(&self, project: i64, user: i64) {
        let _ = tokio::fs::remove_dir_all(self.view_repo(project, user)).await;
        let _ =
            output(
                self.local(project)
                    .args(["update-ref", "-d", &format!("refs/views/{user}")]),
            )
            .await;
    }

    pub async fn rename_key(&self, from: &str, to: &str) -> std::io::Result<()> {
        let dest = self.keys(to);
        let _ = tokio::fs::remove_dir_all(&dest).await;
        tokio::fs::rename(self.keys(from), dest).await
    }

    /// Where a person's view of a project lives (M4): a repo of its own that
    /// holds only view commits, the one thing their workspace mounts.
    pub fn view_repo(&self, project: i64, user: i64) -> PathBuf {
        self.data
            .join("views")
            .join(format!("{project}-{user}.git"))
    }

    /// A view commit: `source`'s files, keeping only the paths `keep` allows,
    /// with `parent` (the person's previous view) before it.
    pub async fn view_commit(
        &self,
        id: i64,
        source: &str,
        parent: Option<&str>,
        keep: impl Fn(&str) -> bool,
        message: &str,
    ) -> Result<String, String> {
        let listing = output(
            self.local(id)
                .args(["ls-tree", "-r", "-z", "--full-tree", source]),
        )
        .await?;
        // Entries are "<mode> <type> <sha>\t<path>"; update-index wants "<mode> <sha>\t<path>".
        let mut input = String::new();
        for e in listing.split('\0').filter(|e| !e.is_empty()) {
            let Some((meta, path)) = e.split_once('\t') else {
                continue;
            };
            let mut m = meta.split(' ');
            let (Some(mode), Some(_), Some(sha)) = (m.next(), m.next(), m.next()) else {
                continue;
            };
            if keep(path) {
                input.push_str(&format!("{mode} {sha}\t{path}\0"));
            }
        }
        let tmp = self.data.join("tmp");
        tokio::fs::create_dir_all(&tmp)
            .await
            .map_err(|e| e.to_string())?;
        let index = tmp.join(format!("{}.index", &crate::auth::random_token()[..16]));
        let r = async {
            let mut c = self.local(id);
            c.env("GIT_INDEX_FILE", &index)
                .args(["update-index", "-z", "--index-info"]);
            output_with(&mut c, input.as_bytes()).await?;
            let tree = output(
                self.local(id)
                    .env("GIT_INDEX_FILE", &index)
                    .arg("write-tree"),
            )
            .await?
            .trim()
            .to_string();
            let mut c = self.local(id);
            c.args(["commit-tree", &tree, "-m", message])
                .env("GIT_AUTHOR_NAME", "huko {c}ode")
                .env("GIT_AUTHOR_EMAIL", "code@users.code.local")
                .env("GIT_COMMITTER_NAME", "huko {c}ode")
                .env("GIT_COMMITTER_EMAIL", "code@users.code.local");
            if let Some(p) = parent {
                c.args(["-p", p]);
            }
            let sha = output(&mut c).await?.trim().to_string();
            if valid_sha(&sha) {
                Ok(sha)
            } else {
                Err("git didn't make the view.".to_string())
            }
        }
        .await;
        let _ = tokio::fs::remove_file(&index).await;
        r
    }

    /// Puts a view commit into the person's view repo as `branch` (making the
    /// repo the first time). Only the objects that commit needs go across.
    pub async fn push_view(
        &self,
        id: i64,
        view: &std::path::Path,
        sha: &str,
        branch: &str,
    ) -> Result<(), String> {
        if !view.join("HEAD").exists() {
            tokio::fs::create_dir_all(view)
                .await
                .map_err(|e| e.to_string())?;
            output(
                Command::new("git")
                    .args(["init", "--quiet", "--bare", "-b", branch])
                    .arg(view)
                    .env("HOME", &self.data)
                    .stdin(Stdio::null()),
            )
            .await?;
        }
        output(
            self.local(id)
                .args(["push", "--quiet", "--force"])
                .arg(view)
                .arg(format!("{sha}:refs/heads/{branch}")),
        )
        .await
        .map(|_| ())
    }

    pub async fn set_ref(&self, id: i64, name: &str, sha: &str) -> Result<(), String> {
        output(self.local(id).args(["update-ref", name, sha]))
            .await
            .map(|_| ())
    }

    /// What changed from one commit to another, file by file, renames as a
    /// delete and an add.
    pub async fn raw_changes(
        &self,
        id: i64,
        from: &str,
        to: &str,
    ) -> Result<Vec<RawChange>, String> {
        let out = output(self.local(id).args([
            "diff",
            "--raw",
            "-z",
            "--no-renames",
            "--no-abbrev",
            "--no-ext-diff",
            from,
            to,
        ]))
        .await?;
        Ok(parse_raw(&out))
    }

    /// One commit on `base` with `changes` (blobs already in the repo), made
    /// through a throwaway index: work sent from a view becomes a real commit.
    pub async fn commit_changes(
        &self,
        id: i64,
        base: &str,
        changes: &[RawChange],
        who: (&str, &str),
        message: &str,
    ) -> Result<String, String> {
        let mut input = String::new();
        for c in changes {
            if c.status == 'D' {
                input.push_str(&format!("0 {}\t{}\0", "0".repeat(40), c.path));
            } else {
                input.push_str(&format!("{} {}\t{}\0", c.mode, c.sha, c.path));
            }
        }
        let tmp = self.data.join("tmp");
        tokio::fs::create_dir_all(&tmp)
            .await
            .map_err(|e| e.to_string())?;
        let index = tmp.join(format!("{}.index", &crate::auth::random_token()[..16]));
        let r = async {
            output(
                self.local(id)
                    .env("GIT_INDEX_FILE", &index)
                    .args(["read-tree", base]),
            )
            .await?;
            let mut c = self.local(id);
            c.env("GIT_INDEX_FILE", &index)
                .args(["update-index", "-z", "--index-info"]);
            output_with(&mut c, input.as_bytes()).await?;
            let tree = output(
                self.local(id)
                    .env("GIT_INDEX_FILE", &index)
                    .arg("write-tree"),
            )
            .await?
            .trim()
            .to_string();
            let sha = output(
                self.local(id)
                    .args(["commit-tree", &tree, "-p", base, "-m", message])
                    .env("GIT_AUTHOR_NAME", who.0)
                    .env("GIT_AUTHOR_EMAIL", who.1)
                    .env("GIT_COMMITTER_NAME", who.0)
                    .env("GIT_COMMITTER_EMAIL", who.1),
            )
            .await?
            .trim()
            .to_string();
            if valid_sha(&sha) {
                Ok(sha)
            } else {
                Err("git didn't make the commit.".to_string())
            }
        }
        .await;
        let _ = tokio::fs::remove_file(&index).await;
        r
    }

    /// The subjects of the commits in `from..to`, oldest first, merges left out.
    pub async fn subjects(&self, id: i64, from: &str, to: &str) -> Vec<String> {
        output(self.local(id).args([
            "log",
            "--no-merges",
            "--reverse",
            "--max-count=50",
            "--format=%s",
            &format!("{from}..{to}"),
        ]))
        .await
        .map(|o| {
            o.lines()
                .filter(|l| !l.trim().is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
    }

    /// A commit id kept in a commit message trailer (`Key: <sha>`).
    pub async fn trailer(&self, id: i64, sha: &str, key: &str) -> Option<String> {
        let out = output(self.local(id).args([
            "log",
            "-1",
            &format!("--format=%(trailers:key={key},valueonly,separator=%x2C)"),
            sha,
            "--",
        ]))
        .await
        .ok()?;
        let v = out.trim().rsplit(',').next()?.trim().to_string();
        valid_sha(&v).then_some(v)
    }

    /// Every file path in a commit, in git's order.
    pub async fn paths(&self, id: i64, rev: &str) -> Result<Vec<String>, String> {
        let out =
            output(
                self.local(id)
                    .args(["ls-tree", "-r", "-z", "--name-only", "--full-tree", rev]),
            )
            .await?;
        Ok(out
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// The text of the files at `rev` that `keep` accepts, each under 1 MB
    /// and all together under `budget` bytes (the rest is left out). For the
    /// reply filter's index.
    pub async fn text_files(
        &self,
        id: i64,
        rev: &str,
        keep: impl Fn(&str) -> bool,
        budget: usize,
    ) -> Result<Vec<(String, String)>, String> {
        let list = output(
            self.local(id)
                .args(["ls-tree", "-r", "-z", "-l", "--full-tree", rev]),
        )
        .await?;
        let mut want: Vec<(String, String)> = Vec::new();
        let mut total = 0usize;
        for entry in list.split('\0').filter(|e| !e.is_empty()) {
            // <mode> SP <type> SP <sha> SP+ <size> TAB <path>
            let Some((meta, path)) = entry.split_once('\t') else {
                continue;
            };
            let f: Vec<&str> = meta.split_whitespace().collect();
            let (Some(&"blob"), Some(sha), Some(size)) = (
                f.get(1),
                f.get(2),
                f.get(3).and_then(|s| s.parse::<usize>().ok()),
            ) else {
                continue;
            };
            if size > 1 << 20 || total + size > budget || !keep(path) {
                continue;
            }
            total += size;
            want.push((sha.to_string(), path.to_string()));
        }
        if want.is_empty() {
            return Ok(vec![]);
        }
        let input: String = want.iter().map(|(sha, _)| format!("{sha}\n")).collect();
        let raw = output_bytes(
            self.local(id).args(["cat-file", "--batch"]),
            input.as_bytes(),
        )
        .await?;
        // <sha> SP blob SP <size> LF <content> LF, in the order asked.
        let mut out = Vec::new();
        let mut at = 0usize;
        for (_, path) in want {
            let Some(nl) = raw[at..].iter().position(|&b| b == b'\n') else {
                break;
            };
            let header = String::from_utf8_lossy(&raw[at..at + nl]).to_string();
            at += nl + 1;
            let Some(size) = header
                .split(' ')
                .nth(2)
                .and_then(|s| s.parse::<usize>().ok())
            else {
                break;
            };
            if at + size > raw.len() {
                break;
            }
            if let Ok(text) = std::str::from_utf8(&raw[at..at + size]) {
                out.push((path, text.to_string()));
            }
            at += size + 1;
        }
        Ok(out)
    }

    /// The branches in the server's copy.
    pub async fn branches(&self, id: i64) -> Vec<String> {
        output(
            self.local(id)
                .args(["for-each-ref", "--format=%(refname:short)", "refs/heads"]),
        )
        .await
        .map(|o| o.lines().map(str::to_string).collect())
        .unwrap_or_default()
    }

    /// For a repository with no commits yet: a first commit holding a short
    /// README, pushed to GitHub as `branch`, so there's something to work on.
    pub async fn first_commit(
        &self,
        id: i64,
        branch: &str,
        title: &str,
        name: &str,
        email: &str,
    ) -> Result<String, String> {
        let tmp = self.data.join("tmp");
        tokio::fs::create_dir_all(&tmp)
            .await
            .map_err(|e| e.to_string())?;
        let stem = crate::auth::random_token()[..16].to_string();
        let (readme, index) = (
            tmp.join(format!("{stem}.md")),
            tmp.join(format!("{stem}.index")),
        );
        tokio::fs::write(&readme, format!("# {title}\n"))
            .await
            .map_err(|e| e.to_string())?;
        let r = async {
            let blob = output(self.local(id).args(["hash-object", "-w"]).arg(&readme)).await?;
            output(self.local(id).env("GIT_INDEX_FILE", &index).args([
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("100644,{},README.md", blob.trim()),
            ]))
            .await?;
            let tree = output(
                self.local(id)
                    .env("GIT_INDEX_FILE", &index)
                    .arg("write-tree"),
            )
            .await?;
            let sha = output(
                self.local(id)
                    .args([
                        "commit-tree",
                        tree.trim(),
                        "-m",
                        "Start the project\n\nMade by huko {c}ode: the repository was empty.",
                    ])
                    .env("GIT_AUTHOR_NAME", name)
                    .env("GIT_AUTHOR_EMAIL", email)
                    .env("GIT_COMMITTER_NAME", name)
                    .env("GIT_COMMITTER_EMAIL", email),
            )
            .await?
            .trim()
            .to_string();
            if !valid_sha(&sha) {
                return Err("git didn't make the first commit.".to_string());
            }
            run(self
                .git(&id.to_string())
                .arg("-C")
                .arg(self.repo(id))
                .args(["push", "--quiet", "origin"])
                .arg(format!("{sha}:refs/heads/{branch}")))
            .await?;
            output(
                self.local(id)
                    .args(["update-ref", &format!("refs/heads/{branch}"), &sha]),
            )
            .await?;
            let _ = output(self.local(id).args([
                "symbolic-ref",
                "HEAD",
                &format!("refs/heads/{branch}"),
            ]))
            .await;
            Ok(sha)
        }
        .await;
        let _ = tokio::fs::remove_file(&readme).await;
        let _ = tokio::fs::remove_file(&index).await;
        r
    }

    /// git in a project's bare repo, with nothing from the network.
    fn local(&self, id: i64) -> Command {
        let mut c = Command::new("git");
        c.arg("-C")
            .arg(self.repo(id))
            .env("HOME", &self.data)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        c
    }

    /// The commit a name points at, if it does.
    pub async fn rev(&self, id: i64, name: &str) -> Option<String> {
        let out = output(self.local(id).args([
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{name}^{{commit}}"),
        ]))
        .await
        .ok()?;
        let sha = out.trim();
        valid_sha(sha).then(|| sha.to_string())
    }

    /// The tree (all the files) of a commit.
    pub async fn tree_of(&self, id: i64, rev: &str) -> Option<String> {
        let out = output(self.local(id).args([
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{rev}^{{tree}}"),
        ]))
        .await
        .ok()?;
        let sha = out.trim();
        valid_sha(sha).then(|| sha.to_string())
    }

    /// Whether commit `a` is already part of `b`'s history.
    pub async fn contains(&self, id: i64, b: &str, a: &str) -> bool {
        self.local(id)
            .args(["merge-base", "--is-ancestor", a, b])
            .status()
            .await
            .is_ok_and(|s| s.success())
    }

    /// Takes in work sent from a workspace: a git bundle, made by
    /// `workspace/send.sh` from what the member wrote, so not trusted. Every
    /// object in it is checked (`fsckObjects`) on the way in. It lands on a
    /// ref of its own; returns the commit it brings.
    pub async fn take_bundle(&self, id: i64, bundle: &[u8]) -> Result<String, String> {
        self.take_bundle_ref(id, bundle, "HEAD").await
    }

    /// Like `take_bundle`, for a bundle whose work is at `head` (a preview
    /// snapshot carries `refs/huko/preview`).
    pub async fn take_bundle_ref(
        &self,
        id: i64,
        bundle: &[u8],
        head: &str,
    ) -> Result<String, String> {
        let tmp = self.data.join("tmp");
        tokio::fs::create_dir_all(&tmp)
            .await
            .map_err(|e| e.to_string())?;
        let name = crate::auth::random_token()[..16].to_string();
        let file = tmp.join(format!("{name}.bundle"));
        tokio::fs::write(&file, bundle)
            .await
            .map_err(|e| e.to_string())?;
        let incoming = format!("refs/incoming/{name}");
        let r = async {
            output(self.local(id).arg("bundle").arg("verify").arg("--quiet").arg(&file))
                .await
                .map_err(|e| {
                    if e.contains("prerequisite") || e.contains("lacks") {
                        "The server's copy doesn't have the commits this work starts from. In your workspace, get the latest from main and send again.".to_string()
                    } else {
                        format!("The work couldn't be read: {e}")
                    }
                })?;
            output(
                self.local(id)
                    .args([
                        "-c",
                        "fetch.fsckObjects=true",
                        "-c",
                        "transfer.fsckObjects=true",
                        "fetch",
                        "--quiet",
                        "--no-tags",
                        "--no-write-fetch-head",
                    ])
                    .arg(&file)
                    .arg(format!("+{head}:{incoming}")),
            )
            .await
            .map_err(|e| format!("The work was refused: {e}"))?;
            self.rev(id, &incoming)
                .await
                .ok_or_else(|| "The work arrived without a commit.".to_string())
        }
        .await;
        let _ = tokio::fs::remove_file(&file).await;
        let _ = self
            .local(id)
            .args(["update-ref", "-d", &incoming])
            .status()
            .await;
        // Its objects stay meanwhile: git keeps unreferenced ones for two
        // weeks, and the caller gives it a review ref straight away.
        r
    }

    /// Points `refs/reviews/<review>` at a commit.
    pub async fn set_review_ref(&self, id: i64, review: i64, sha: &str) -> Result<(), String> {
        output(
            self.local(id)
                .args(["update-ref", &format!("refs/reviews/{review}"), sha]),
        )
        .await
        .map(|_| ())
    }

    /// Where a review's changes start: the last commit it shares with
    /// `base`.
    pub async fn merge_base(&self, id: i64, base: &str, head: &str) -> Option<String> {
        let out = output(self.local(id).args(["merge-base", base, head]))
            .await
            .ok()?;
        let sha = out.trim();
        valid_sha(sha).then(|| sha.to_string())
    }

    /// The commits in `from..to`, newest first (at most 200).
    pub async fn commits(&self, id: i64, from: &str, to: &str) -> Result<Vec<Commit>, String> {
        let out = output(self.local(id).args([
            "log",
            "--no-color",
            "-n",
            "200",
            "--format=%H%x1f%an%x1f%at%x1f%s%x1e",
            &format!("{from}..{to}"),
            "--",
        ]))
        .await?;
        Ok(out
            .split('\x1e')
            .filter_map(|c| {
                let mut f = c.trim_start_matches('\n').split('\x1f');
                Some(Commit {
                    sha: f.next().filter(|s| valid_sha(s))?.to_string(),
                    author: f.next()?.to_string(),
                    at: f.next()?.parse().ok()?,
                    subject: f.next()?.to_string(),
                })
            })
            .collect())
    }

    /// The files changed from `from` to `to`, with lines added and removed
    /// (None for binary files).
    pub async fn files(&self, id: i64, from: &str, to: &str) -> Result<Vec<FileChange>, String> {
        let out = output(self.local(id).args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--numstat",
            "-z",
            "-M",
            from,
            to,
            "--",
        ]))
        .await?;
        Ok(parse_numstat(&out))
    }

    /// The diff from `from` to `to`, cut off at `max` bytes. Says whether it
    /// was cut.
    pub async fn diff(
        &self,
        id: i64,
        from: &str,
        to: &str,
        max: usize,
    ) -> Result<(String, bool), String> {
        use tokio::io::AsyncReadExt;
        let mut child = self
            .local(id)
            .args([
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "-M",
                from,
                to,
                "--",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        let stdout = child.stdout.take().ok_or("git diff")?;
        stdout
            .take(max as u64 + 1)
            .read_to_end(&mut out)
            .await
            .map_err(|e| e.to_string())?;
        let cut = out.len() > max;
        if cut {
            out.truncate(max);
            // Whole lines only.
            if let Some(p) = out.iter().rposition(|b| *b == b'\n') {
                out.truncate(p + 1);
            }
            let _ = child.kill().await;
        } else {
            let _ = child.wait().await;
        }
        Ok((String::from_utf8_lossy(&out).into_owned(), cut))
    }

    /// Would `head` merge into `base` cleanly? Works it out without touching
    /// any branch (`git merge-tree`).
    pub async fn try_merge(&self, id: i64, base: &str, head: &str) -> Result<Merge, String> {
        let o = self
            .local(id)
            .args([
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                base,
                head,
            ])
            .output()
            .await
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&o.stdout);
        let mut lines = text.lines();
        let tree = lines.next().unwrap_or("").trim().to_string();
        match o.status.code() {
            Some(0) if valid_sha(&tree) => Ok(Merge::Clean(tree)),
            Some(1) => Ok(Merge::Conflicts(
                lines
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect(),
            )),
            _ => Err(explain(&String::from_utf8_lossy(&o.stderr))),
        }
    }

    /// Merges `head` into the project's `branch` with a merge commit, pushes
    /// it to GitHub, and only then moves the server's copy of the branch.
    pub async fn merge(
        &self,
        id: i64,
        branch: &str,
        head: &str,
        m: &MergeCommit,
    ) -> Result<String, MergeError> {
        let other = |e: String| MergeError::Other(e);
        let base = self
            .rev(id, &format!("refs/heads/{branch}"))
            .await
            .ok_or_else(|| other(format!("The branch {branch} isn't in the server's copy.")))?;
        if self.contains(id, &base, head).await {
            return Err(MergeError::Already);
        }
        let tree = match self.try_merge(id, &base, head).await.map_err(other)? {
            Merge::Clean(t) => t,
            Merge::Conflicts(files) => return Err(MergeError::Conflicts(files)),
        };
        let mut c = self.local(id);
        c.args([
            "commit-tree",
            &tree,
            "-p",
            &base,
            "-p",
            head,
            "-m",
            &m.message,
        ])
        .env("GIT_AUTHOR_NAME", &m.name)
        .env("GIT_AUTHOR_EMAIL", &m.email)
        .env("GIT_COMMITTER_NAME", &m.name)
        .env("GIT_COMMITTER_EMAIL", &m.email);
        let sha = output(&mut c).await.map_err(other)?.trim().to_string();
        if !valid_sha(&sha) {
            return Err(other("git didn't make the merge commit.".into()));
        }
        let pushed = self
            .git(&id.to_string())
            .arg("-C")
            .arg(self.repo(id))
            .args(["push", "--quiet", "--porcelain", "origin"])
            .arg(format!("{sha}:refs/heads/{branch}"))
            .output()
            .await
            .map_err(|e| other(e.to_string()))?;
        if !pushed.status.success() {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&pushed.stdout),
                String::from_utf8_lossy(&pushed.stderr)
            )
            .to_lowercase();
            return Err(
                if text.contains("non-fast-forward")
                    || text.contains("fetch first")
                    || text.contains("[rejected]")
                {
                    MergeError::Moved
                } else if text.contains("protected branch") || text.contains("gh006") {
                    other(format!(
                        "GitHub refused: {branch} is a protected branch. Allow the deploy key to push to it, or merge on GitHub."
                    ))
                } else {
                    other(explain(&text))
                },
            );
        }
        output(
            self.local(id)
                .args(["update-ref", &format!("refs/heads/{branch}"), &sha, &base]),
        )
        .await
        .map_err(other)?;
        Ok(sha)
    }
}

/// A commit id as git prints it.
/// A file changed between two commits: its status (A, M, D, T), new mode
/// and blob (zeros when deleted), and path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawChange {
    pub status: char,
    pub mode: String,
    pub sha: String,
    pub path: String,
}

/// `diff --raw -z`: `:<old mode> <new mode> <old sha> <new sha> <status>\0<path>\0`.
fn parse_raw(out: &str) -> Vec<RawChange> {
    let mut v = Vec::new();
    let mut parts = out.split('\0');
    while let Some(meta) = parts.next() {
        let Some(meta) = meta.strip_prefix(':') else {
            continue;
        };
        let Some(path) = parts.next() else { break };
        let f: Vec<&str> = meta.split(' ').collect();
        if f.len() < 5 {
            continue;
        }
        v.push(RawChange {
            status: f[4].chars().next().unwrap_or('?'),
            mode: f[1].to_string(),
            sha: f[3].to_string(),
            path: path.to_string(),
        });
    }
    v
}

pub fn valid_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Commit {
    pub sha: String,
    pub author: String,
    pub at: i64,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct FileChange {
    pub path: String,
    /// The old name, when the file was renamed.
    pub from: Option<String>,
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

#[derive(Debug, PartialEq)]
pub enum Merge {
    Clean(String),
    Conflicts(Vec<String>),
}

pub struct MergeCommit {
    pub message: String,
    pub name: String,
    pub email: String,
}

#[derive(Debug, PartialEq)]
pub enum MergeError {
    /// Everything in it is already on the branch.
    Already,
    Conflicts(Vec<String>),
    /// GitHub's branch moved on since our last fetch.
    Moved,
    Other(String),
}

/// `git diff --numstat -z`: "added\tremoved\tpath\0", or for a rename
/// "added\tremoved\t\0old\0new\0". Binary files have "-" for the counts.
fn parse_numstat(out: &str) -> Vec<FileChange> {
    let mut parts = out.split('\0');
    let mut files = Vec::new();
    while let Some(head) = parts.next() {
        let mut f = head.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let (path, from) = if path.is_empty() {
            let (Some(old), Some(new)) = (parts.next(), parts.next()) else {
                break;
            };
            (new.to_string(), Some(old.to_string()))
        } else {
            (path.to_string(), None)
        };
        files.push(FileChange {
            path,
            from,
            added: a.parse().ok(),
            removed: r.parse().ok(),
        });
    }
    files
}

async fn run(cmd: &mut Command) -> Result<(), String> {
    let o = cmd.output().await.map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(explain(&String::from_utf8_lossy(&o.stderr)))
    }
}

/// Like `output`, with `input` on stdin.
async fn output_with(cmd: &mut Command, input: &[u8]) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("stdin")?;
    stdin.write_all(input).await.map_err(|e| e.to_string())?;
    drop(stdin);
    let o = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(explain(&String::from_utf8_lossy(&o.stderr)))
    }
}

/// Like `output_with`, keeping the output as bytes.
async fn output_bytes(cmd: &mut Command, input: &[u8]) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncWriteExt;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("stdin")?;
    let feed = async move {
        let _ = stdin.write_all(input).await;
        drop(stdin);
    };
    let (_, o) = tokio::join!(feed, child.wait_with_output());
    let o = o.map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(o.stdout)
    } else {
        Err(explain(&String::from_utf8_lossy(&o.stderr)))
    }
}

async fn output(cmd: &mut Command) -> Result<String, String> {
    let o = cmd
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(explain(&String::from_utf8_lossy(&o.stderr)))
    }
}

/// git's errors, said plainly where we know them.
fn explain(err: &str) -> String {
    let e = err.to_lowercase();
    if e.contains("read only") || e.contains("write access") {
        "GitHub let the key read but not push. On GitHub, tick \"Allow write access\" on the deploy key.".into()
    } else if e.contains("permission denied") || e.contains("publickey") {
        "GitHub refused the key. Check it's added under the repository's Settings → Deploy keys."
            .into()
    } else if e.contains("repository not found") || e.contains("not found") {
        "GitHub can't find that repository, or the key isn't added to it yet.".into()
    } else if e.contains("host key verification failed") {
        "The server answering wasn't GitHub (its host key didn't match).".into()
    } else if e.contains("could not resolve") || e.contains("timed out") {
        "Couldn't reach GitHub from this server.".into()
    } else {
        err.trim().chars().take(400).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn deploy_keys_move_to_the_keys_volume() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("code-keys-{}", rand::random::<u64>()));
        let data = root.join("data");
        let old = data.join("keys").join("project-1");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("id_ed25519"), "PRIVATE").unwrap();
        std::fs::write(old.join("id_ed25519.pub"), "PUBLIC").unwrap();
        // A key already in the new place is kept as it is.
        let kept = root.join("keys").join("deploy").join("project-2");
        std::fs::create_dir_all(data.join("keys").join("project-2")).unwrap();
        std::fs::write(
            data.join("keys").join("project-2").join("id_ed25519"),
            "OLD",
        )
        .unwrap();
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("id_ed25519"), "NEW").unwrap();

        let g = Git {
            data: data.clone(),
            keys: root.join("keys").join("deploy"),
        };
        g.prepare().await.unwrap();
        let k = g.keys("project-1");
        assert_eq!(
            std::fs::read_to_string(k.join("id_ed25519")).unwrap(),
            "PRIVATE"
        );
        assert_eq!(
            std::fs::read_to_string(k.join("id_ed25519.pub")).unwrap(),
            "PUBLIC"
        );
        assert_eq!(
            std::fs::metadata(k.join("id_ed25519"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read_to_string(g.keys("project-2").join("id_ed25519")).unwrap(),
            "NEW"
        );
        assert!(!data.join("keys").exists(), "the old folder is gone");
        // Again: nothing to move, nothing breaks.
        g.prepare().await.unwrap();
        assert_eq!(
            std::fs::read_to_string(k.join("id_ed25519")).unwrap(),
            "PRIVATE"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn repo_addresses() {
        for s in [
            "github.com/yourteam/shop-web",
            "https://github.com/yourteam/shop-web.git",
            "https://www.github.com/yourteam/shop-web/",
            "git@github.com:yourteam/shop-web.git",
            "yourteam/shop-web",
            "  yourteam/shop-web  ",
        ] {
            assert_eq!(parse_repo(s).as_deref(), Some("yourteam/shop-web"), "{s}");
        }
        for s in [
            "",
            "shop-web",
            "a/b/c",
            "gitlab.com/a/b",
            "a/b;rm",
            "a/'b'",
            "-x/y z",
            "../x/y",
            "x/..",
        ] {
            assert_eq!(parse_repo(s), None, "{s}");
        }
    }

    #[test]
    fn numstat() {
        let out = "3\t1\tsrc/a.rs\0-\t-\tlogo.png\0\x30\t0\t\0old.txt\0new.txt\0";
        let f = parse_numstat(out);
        assert_eq!(f.len(), 3);
        assert_eq!(
            (f[0].path.as_str(), f[0].added, f[0].removed),
            ("src/a.rs", Some(3), Some(1))
        );
        assert_eq!((f[1].path.as_str(), f[1].added), ("logo.png", None));
        assert_eq!(
            (f[2].path.as_str(), f[2].from.as_deref(), f[2].added),
            ("new.txt", Some("old.txt"), Some(0))
        );
    }

    fn sh(dir: &std::path::Path, cmd: &str) -> String {
        let o = std::process::Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{cmd}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    /// The whole review path against real git, with a bare repo standing in
    /// for GitHub: send, look, merge and push, a clash, GitHub moving on.
    #[tokio::test]
    async fn send_look_merge() {
        let root = std::env::temp_dir().join(format!("huko-git-{}", crate::auth::random_token()));
        std::fs::create_dir_all(&root).unwrap();
        let data = root.join("data");
        let git = Git {
            data: data.clone(),
            keys: data.join("keys"),
        };
        git.prepare().await.unwrap();
        // "GitHub", the server's copy of it, and a member's workspace.
        sh(
            &root,
            "git init -q -b main up && cd up && echo one > a.txt && git add . && git commit -qm init",
        );
        sh(&root, "git clone -q --bare up gh.git");
        sh(&root, "git clone -q --bare gh.git data/repos/1.git");
        sh(&root, "git clone -q data/repos/1.git ws");
        let ws = root.join("ws");
        let send = |ws: &std::path::Path| {
            sh(
                ws,
                "git fetch -q origin && git bundle create -q ../b.bundle HEAD --not --remotes=origin",
            );
            std::fs::read(root.join("b.bundle")).unwrap()
        };

        sh(
            &ws,
            "echo two > b.txt && git add . && git commit -qm 'Add b'",
        );
        let head = git.take_bundle(1, &send(&ws)).await.unwrap();
        git.set_review_ref(1, 7, &head).await.unwrap();
        assert_eq!(
            git.rev(1, "refs/reviews/7").await.as_deref(),
            Some(head.as_str())
        );
        assert!(!git.contains(1, "refs/heads/main", &head).await);
        let from = git.merge_base(1, "refs/heads/main", &head).await.unwrap();
        let commits = git.commits(1, &from, &head).await.unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].subject, "Add b");
        let files = git.files(1, &from, &head).await.unwrap();
        assert_eq!(
            files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["b.txt"]
        );
        let (d, cut) = git.diff(1, &from, &head, 100_000).await.unwrap();
        assert!(d.contains("+two") && !cut);
        let (d, cut) = git.diff(1, &from, &head, 20).await.unwrap();
        assert!(cut && d.len() <= 20);
        assert!(matches!(
            git.try_merge(1, "refs/heads/main", &head).await.unwrap(),
            Merge::Clean(_)
        ));

        // Merge: GitHub gets it, then the server's branch.
        let m = MergeCommit {
            message: "Merge review #7: Add b\n".into(),
            name: "Own".into(),
            email: "own@users.code.local".into(),
        };
        let sha = git.merge(1, "main", &head, &m).await.unwrap();
        assert_eq!(sh(&root, "git -C gh.git rev-parse main"), sha);
        assert_eq!(
            git.rev(1, "refs/heads/main").await.as_deref(),
            Some(sha.as_str())
        );
        assert_eq!(
            sh(
                &root,
                &format!("git -C gh.git rev-list --parents -n 1 {sha} | wc -w")
            ),
            "3"
        );
        assert_eq!(
            git.merge(1, "main", &head, &m).await,
            Err(MergeError::Already)
        );
        // The merged review's diff is still there, from main before the merge.
        let before = git.rev(1, &format!("{sha}^1")).await.unwrap();
        assert_eq!(git.files(1, &before, &head).await.unwrap().len(), 1);

        // The next send carries only what's new.
        sh(
            &ws,
            "git pull -q --no-rebase origin main && echo three > c.txt && git add . && git commit -qm 'Add c'",
        );
        let head2 = git.take_bundle(1, &send(&ws)).await.unwrap();
        let from2 = git.merge_base(1, "refs/heads/main", &head2).await.unwrap();
        assert_eq!(git.commits(1, &from2, &head2).await.unwrap().len(), 1);

        // GitHub moves on behind our back: the push is refused, nothing moves.
        sh(
            &root,
            "git clone -q gh.git other && cd other && echo x > x.txt && git add . && git commit -qm x && git push -q origin main",
        );
        let main_before = git.rev(1, "refs/heads/main").await;
        assert_eq!(
            git.merge(1, "main", &head2, &m).await,
            Err(MergeError::Moved)
        );
        assert_eq!(git.rev(1, "refs/heads/main").await, main_before);
        git.fetch("1", 1).await.unwrap();
        git.merge(1, "main", &head2, &m).await.unwrap();

        // A clash: the same line changed on GitHub and in the workspace.
        sh(
            &root,
            "cd other && git pull -q --no-rebase && echo theirs > a.txt && git commit -qam theirs && git push -q origin main",
        );
        git.fetch("1", 1).await.unwrap();
        sh(&ws, "echo mine > a.txt && git commit -qam mine");
        let head3 = git.take_bundle(1, &send(&ws)).await.unwrap();
        assert_eq!(
            git.try_merge(1, "refs/heads/main", &head3).await.unwrap(),
            Merge::Conflicts(vec!["a.txt".into()])
        );
        assert!(matches!(
            git.merge(1, "main", &head3, &m).await,
            Err(MergeError::Conflicts(_))
        ));

        // Junk instead of a bundle.
        assert!(git.take_bundle(1, b"not a bundle").await.is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An empty repository gets a first commit, on GitHub and here.
    #[tokio::test]
    async fn empty_repo() {
        let root = std::env::temp_dir().join(format!("huko-git-{}", crate::auth::random_token()));
        std::fs::create_dir_all(&root).unwrap();
        let git = Git {
            data: root.join("data"),
            keys: root.join("data").join("keys"),
        };
        git.prepare().await.unwrap();
        sh(
            &root,
            "git init -q --bare -b main gh.git && git clone -q --bare gh.git data/repos/3.git 2>/dev/null",
        );
        assert!(git.branches(3).await.is_empty());
        let sha = git
            .first_commit(3, "main", "shop web", "Own", "own@users.code.local")
            .await
            .unwrap();
        assert_eq!(sh(&root, "git -C gh.git rev-parse main"), sha);
        assert_eq!(sh(&root, "git -C gh.git show main:README.md"), "# shop web");
        assert_eq!(git.branches(3).await, ["main"]);
        let (_, files) = git.tree(3, "main").await.unwrap();
        assert_eq!(files, ["README.md"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A view holds only what the person may see, in its history too.
    #[tokio::test]
    async fn views_leave_out_hidden_files() {
        let root = std::env::temp_dir().join(format!("huko-git-{}", crate::auth::random_token()));
        std::fs::create_dir_all(&root).unwrap();
        let git = Git {
            data: root.join("data"),
            keys: root.join("data").join("keys"),
        };
        git.prepare().await.unwrap();
        sh(
            &root,
            "git init -q -b main up && cd up && mkdir -p web server && echo app > web/a.ts && echo TOPSECRET > server/keys.rs && echo hi > README.md && git add . && git commit -qm one",
        );
        sh(&root, "git clone -q --bare up data/repos/4.git");
        let keep = |p: &str| !p.starts_with("server/");
        let msg = |s: &str| format!("main as you see it\n\nHuko-Source: {s}\n");
        let src = git.rev(4, "refs/heads/main").await.unwrap();
        let v1 = git
            .view_commit(4, &src, None, keep, &msg(&src))
            .await
            .unwrap();
        assert_eq!(
            git.trailer(4, &v1, "Huko-Source").await.as_deref(),
            Some(src.as_str())
        );
        assert_eq!(git.paths(4, &v1).await.unwrap(), ["README.md", "web/a.ts"]);
        let view = git.view_repo(4, 9);
        git.push_view(4, &view, &v1, "main").await.unwrap();

        // Main moves, hidden file and all: the next view follows the last one.
        sh(
            &root,
            "cd up && echo TOPSECRET2 >> server/keys.rs && echo more >> web/a.ts && git commit -qam two",
        );
        sh(
            &root,
            "git -C data/repos/4.git fetch -q ../../../up '+refs/heads/*:refs/heads/*'",
        );
        let src2 = git.rev(4, "refs/heads/main").await.unwrap();
        let v2 = git
            .view_commit(4, &src2, Some(&v1), keep, &msg(&src2))
            .await
            .unwrap();
        git.push_view(4, &view, &v2, "main").await.unwrap();
        let vp = view.display().to_string();
        assert_eq!(sh(&root, &format!("git -C {vp} rev-parse main")), v2);
        assert_eq!(
            sh(&root, &format!("git -C {vp} rev-list --count main")),
            "2"
        );
        // No object in the view repo holds the hidden file, in any version.
        let objects = sh(
            &root,
            &format!("git -C {vp} cat-file --batch-all-objects --batch-check='%(objectname)'"),
        );
        for secret in ["TOPSECRET", "TOPSECRET\nTOPSECRET2"] {
            let blob = sh(
                &root,
                &format!("printf '{secret}\\n' | git hash-object --stdin"),
            );
            assert!(!objects.contains(&blob), "hidden blob in the view repo");
            assert!(
                sh(
                    &root,
                    &format!("git -C data/repos/4.git cat-file -t {blob}")
                ) == "blob",
                "the check itself works"
            );
        }
        assert!(!sh(&root, &format!("git -C {vp} log --all -p")).contains("TOPSECRET"));

        // A member works from the view and sends it back: it becomes one
        // real commit on the real main, hidden file untouched.
        git.set_ref(4, "refs/views/9", &v2).await.unwrap();
        sh(
            &root,
            &format!(
                "git clone -q {vp} ws && cd ws && git config user.name Dev && git config user.email d@x && echo edit >> web/a.ts && git commit -qam 'Edit a' && echo new > web/b.ts && git add . && git commit -qm 'Add b' && git rm -q README.md && git commit -qm 'Drop readme' && git bundle create -q ../w.bundle HEAD --not --remotes=origin"
            ),
        );
        let head = git
            .take_bundle(4, &std::fs::read(root.join("w.bundle")).unwrap())
            .await
            .unwrap();
        let base = git.merge_base(4, &head, "refs/views/9").await.unwrap();
        assert_eq!(base, v2);
        let source = git.trailer(4, &base, "Huko-Source").await.unwrap();
        assert_eq!(source, src2);
        let changes = git.raw_changes(4, &base, &head).await.unwrap();
        let summary: Vec<(char, &str)> = changes
            .iter()
            .map(|c| (c.status, c.path.as_str()))
            .collect();
        assert_eq!(
            summary,
            [('D', "README.md"), ('M', "web/a.ts"), ('A', "web/b.ts")]
        );
        let real = git
            .commit_changes(
                4,
                &source,
                &changes,
                ("Dev", "dev@users.code.local"),
                "Work",
            )
            .await
            .unwrap();
        assert_eq!(git.rev(4, &format!("{real}^1")).await.unwrap(), src2);
        assert_eq!(
            git.paths(4, &real).await.unwrap(),
            ["server/keys.rs", "web/a.ts", "web/b.ts"]
        );
        let show = |what: &str| {
            sh(
                &root,
                &format!("git -C data/repos/4.git show {real}:{what}"),
            )
        };
        assert_eq!(show("server/keys.rs"), "TOPSECRET\nTOPSECRET2");
        assert_eq!(show("web/a.ts"), "app\nmore\nedit");
        assert_eq!(
            sh(
                &root,
                &format!("git -C data/repos/4.git log -1 --format=%an/%ae {real}")
            ),
            "Dev/dev@users.code.local"
        );
        // The same work again makes the same tree.
        let again = git
            .commit_changes(
                4,
                &source,
                &changes,
                ("Dev", "dev@users.code.local"),
                "Work",
            )
            .await
            .unwrap();
        assert_eq!(git.tree_of(4, &again).await, git.tree_of(4, &real).await);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn branches() {
        assert!(valid_branch("main"));
        assert!(valid_branch("release/2027"));
        assert!(!valid_branch("-x"));
        assert!(!valid_branch("a..b"));
        assert!(!valid_branch("a b"));
    }
}
