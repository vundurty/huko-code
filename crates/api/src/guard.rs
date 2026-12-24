//! Slows down guessing: passwords, setup codes and sign-in codes.
//!
//! Each wrong try is counted under a few keys (the address, the username, the
//! two together). When a key reaches its limit inside the window, tries under
//! it are refused until the oldest one falls out. Counting the address and the
//! username together, with a low limit, stops one machine hammering one
//! account; the higher per-username limit slows guessing spread over many
//! addresses without letting a stranger lock the owner out from one machine.
//!
//! Counts live in memory: a restart forgets them, which is fine for this.

use axum::http::HeaderMap;
use std::collections::HashMap;
use std::sync::Mutex;

/// Tries are counted over the last 15 minutes.
pub const WINDOW: i64 = 15 * 60;

#[derive(Default)]
pub struct Limiter {
    fails: Mutex<HashMap<String, Vec<i64>>>,
}

impl Limiter {
    /// Seconds until a try is allowed again, if any key is at its limit.
    pub fn wait(&self, keys: &[(&str, usize)], now: i64) -> Option<i64> {
        let mut fails = self.fails.lock().unwrap_or_else(|p| p.into_inner());
        let mut wait = None;
        for (key, max) in keys {
            if let Some(v) = fails.get_mut(*key) {
                v.retain(|t| *t > now - WINDOW);
                if v.len() >= *max {
                    let w = v[v.len() - max] + WINDOW - now;
                    wait = Some(wait.map_or(w, |x: i64| x.max(w)));
                }
            }
        }
        wait
    }

    pub fn fail(&self, keys: &[&str], now: i64) {
        let mut fails = self.fails.lock().unwrap_or_else(|p| p.into_inner());
        if fails.len() > 50_000 {
            fails.retain(|_, v| v.last().is_some_and(|t| *t > now - WINDOW));
        }
        for key in keys {
            fails.entry(key.to_string()).or_default().push(now);
        }
    }

    pub fn clear(&self, key: &str) {
        self.fails
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(key);
    }
}

/// The caller's address. Code runs behind Caddy, which puts the real address
/// last in X-Forwarded-For (anything before it came from the caller and can
/// be made up).
pub fn client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "direct".into())
}

/// "Try again in 4 minutes."
pub fn try_again(wait: i64) -> String {
    let m = (wait + 59) / 60;
    if m <= 1 {
        "Too many tries. Try again in a minute.".into()
    } else {
        format!("Too many tries. Try again in {m} minutes.")
    }
}

/// Whether a request may change things: reads always may; writes only from
/// the console's own page (`https://<host>`), or from no browser at all.
///
/// Workspaces and previews run members' code in a browser on sibling
/// addresses (ws.<domain>, preview.<domain>). Browsers count those as the
/// same *site* as the console, so its SameSite=Strict cookie still goes along
/// with requests they make. Without this, a member's preview opened by the
/// owner could post to the API as the owner (merge a review, invite someone).
/// Browsers always send Origin, and Sec-Fetch-Site, on such requests.
pub fn from_console(method: &axum::http::Method, headers: &HeaderMap, host: &str) -> bool {
    use axum::http::Method;
    if matches!(*method, Method::GET | Method::HEAD) {
        return true;
    }
    let get = |k: &str| headers.get(k).map(|v| v.to_str().unwrap_or("?"));
    if let Some(site) = get("sec-fetch-site")
        && site != "same-origin"
        && site != "none"
    {
        return false;
    }
    match get("origin") {
        None => true,
        Some(o) => {
            let authority = o
                .strip_prefix("https://")
                .or_else(|| o.strip_prefix("http://"));
            authority.is_some_and(|a| {
                a == host || a.strip_prefix(host).is_some_and(|p| p.starts_with(':'))
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_after_the_limit_and_opens_again() {
        let l = Limiter::default();
        let keys = [("a", 3usize), ("b", 10)];
        for i in 0..3 {
            assert_eq!(l.wait(&keys, 100 + i), None);
            l.fail(&["a", "b"], 100 + i);
        }
        assert_eq!(l.wait(&keys, 110), Some(100 + WINDOW - 110));
        assert_eq!(l.wait(&keys, 100 + WINDOW + 1), None);
        l.fail(&["a"], 2000);
        l.clear("a");
        assert_eq!(l.wait(&keys, 2001), None);
    }

    #[test]
    fn writes_only_from_the_console() {
        use axum::http::Method;
        let h = |pairs: &[(&'static str, &'static str)]| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.insert(*k, v.parse().unwrap());
            }
            h
        };
        let host = "code.example.com";
        let post = Method::POST;
        assert!(from_console(
            &post,
            &h(&[
                ("origin", "https://code.example.com"),
                ("sec-fetch-site", "same-origin")
            ]),
            host
        ));
        assert!(
            from_console(&post, &h(&[]), host),
            "curl and scripts send neither"
        );
        assert!(from_console(
            &post,
            &h(&[("origin", "https://code.example.com:8443")]),
            host
        ));
        // A preview or workspace on a sibling address: same site, other origin.
        assert!(!from_console(
            &post,
            &h(&[
                ("origin", "https://preview.example.com"),
                ("sec-fetch-site", "same-site")
            ]),
            host
        ));
        assert!(!from_console(
            &post,
            &h(&[("origin", "https://preview.example.com")]),
            host
        ));
        assert!(!from_console(
            &post,
            &h(&[("sec-fetch-site", "same-site")]),
            host
        ));
        assert!(!from_console(&post, &h(&[("origin", "null")]), host));
        assert!(!from_console(
            &post,
            &h(&[("origin", "https://code.example.com.evil.io")]),
            host
        ));
        assert!(!from_console(
            &Method::DELETE,
            &h(&[("origin", "https://ws.example.com")]),
            host
        ));
        assert!(from_console(
            &Method::GET,
            &h(&[
                ("origin", "https://preview.example.com"),
                ("sec-fetch-site", "same-site")
            ]),
            host
        ));
    }

    #[test]
    fn takes_the_address_caddy_added() {
        let mut h = HeaderMap::new();
        assert_eq!(client_ip(&h), "direct");
        h.insert("x-forwarded-for", "1.2.3.4, 5.6.7.8".parse().unwrap());
        assert_eq!(client_ip(&h), "5.6.7.8");
    }
}
