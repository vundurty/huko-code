//! Folder rules: each folder is Hidden, Read or Edit for a person or a role.
//!
//! A folder follows its parent unless it has a rule of its own, so one rule
//! on `server/` covers everything under it. The nearest folder with a rule
//! wins; at the same folder a person's own rule beats their role's. With no
//! rule anywhere up the path, the role's default applies (Hidden for new
//! roles). `/` stands for the files at the top of the project and covers
//! only those files, not the folders.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Level {
    Hidden,
    Read,
    Edit,
}

impl Level {
    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "Hidden" => Some(Level::Hidden),
            "Read" => Some(Level::Read),
            "Edit" => Some(Level::Edit),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Level::Hidden => "Hidden",
            Level::Read => "Read",
            Level::Edit => "Edit",
        }
    }
}

/// `/`, or folder names joined and ended with `/`, like `web/src/`.
pub fn valid_path(p: &str) -> bool {
    if p == "/" {
        return true;
    }
    let Some(inner) = p.strip_suffix('/') else {
        return false;
    };
    !inner.is_empty()
        && !inner.starts_with('/')
        && inner.split('/').all(|s| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && !s.chars().any(|c| c.is_control() || c == '\\')
        })
}

/// The path and the folders above it, nearest first.
fn ancestors(p: &str) -> Vec<&str> {
    if p == "/" {
        return vec!["/"];
    }
    let mut out = vec![p];
    let mut cur = p.trim_end_matches('/');
    while let Some(i) = cur.rfind('/') {
        cur = &cur[..i];
        out.push(&p[..cur.len() + 1]);
    }
    out
}

/// Where a folder's level comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Resolved {
    pub level: Level,
    /// `person`, `role` or `default`.
    pub from: &'static str,
    /// The folder whose rule decided it; empty for the default.
    pub at: String,
}

pub struct Rules<'a> {
    pub person: &'a HashMap<String, Level>,
    pub role: &'a HashMap<String, Level>,
    pub default: Level,
}

impl Rules<'_> {
    pub fn resolve(&self, path: &str) -> Resolved {
        for p in ancestors(path) {
            if let Some(l) = self.person.get(p) {
                return Resolved {
                    level: *l,
                    from: "person",
                    at: p.to_string(),
                };
            }
            if let Some(l) = self.role.get(p) {
                return Resolved {
                    level: *l,
                    from: "role",
                    at: p.to_string(),
                };
            }
        }
        Resolved {
            level: self.default,
            from: "default",
            at: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(xs: &[(&str, Level)]) -> HashMap<String, Level> {
        xs.iter().map(|(p, l)| (p.to_string(), *l)).collect()
    }

    #[test]
    fn paths() {
        for ok in ["/", "web/", "web/src/", ".github/", "a b/"] {
            assert!(valid_path(ok), "{ok}");
        }
        for bad in ["", "web", "/web/", "web//", "../", "web/../", "./", "a\\b/"] {
            assert!(!valid_path(bad), "{bad}");
        }
        assert_eq!(
            ancestors("web/src/pay/"),
            vec!["web/src/pay/", "web/src/", "web/"]
        );
        assert_eq!(ancestors("/"), vec!["/"]);
    }

    #[test]
    fn nearest_rule_wins_and_person_beats_role() {
        use Level::*;
        let role = map(&[("web/", Edit), ("web/src/pay/", Read), ("docs/", Read)]);
        let person = map(&[("docs/", Hidden), ("web/src/", Read)]);
        let r = Rules {
            person: &person,
            role: &role,
            default: Hidden,
        };
        assert_eq!(r.resolve("web/public/").level, Edit);
        assert_eq!(r.resolve("web/public/").at, "web/");
        assert_eq!(r.resolve("web/src/").level, Read);
        assert_eq!(r.resolve("web/src/x/").from, "person");
        // A role rule nearer the folder beats a person's rule further up.
        assert_eq!(r.resolve("web/src/pay/").from, "role");
        assert_eq!(r.resolve("docs/").level, Hidden);
        assert_eq!(r.resolve("server/").level, Hidden);
        assert_eq!(r.resolve("server/").from, "default");
        // The top files rule doesn't reach folders.
        let top = map(&[("/", Edit)]);
        let r = Rules {
            person: &top,
            role: &HashMap::new(),
            default: Hidden,
        };
        assert_eq!(r.resolve("/").level, Edit);
        assert_eq!(r.resolve("web/").level, Hidden);
    }
}
