//! Two-step sign-in: a 6-digit code from an authenticator app (TOTP,
//! RFC 6238: SHA-1, 30 seconds, the kind every app reads), with ten one-use
//! backup codes for a lost phone.
//!
//! The secret is stored sealed under the master key (vault.rs), like provider
//! keys, so a copy of the database can't make codes; `seal_old` seals any
//! stored before that. It is in `users.totp`. While someone is setting it
//! up it waits in `users.totp_pending` until they type a code from the app, so
//! a half-finished setup never locks them out. `users.totp_step` is the last
//! time step a code was accepted for, so a code can't be used twice.
//! Backup codes are stored as SHA-256 hashes, like sessions.

use hmac::{Hmac, Mac};
use rusqlite::{Connection, OptionalExtension, params};
use sha1::Sha1;

const STEP: i64 = 30;
const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32(b: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0);
    for x in b {
        buf = (buf << 8) | *x as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buf >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn unbase32(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| *c != b'=' && *c != b' ') {
        let v = ALPHABET.iter().position(|a| *a == c.to_ascii_uppercase())? as u32;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

fn code_at(secret: &[u8], step: i64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("any key length");
    mac.update(&(step as u64).to_be_bytes());
    let h = mac.finalize().into_bytes();
    let o = (h[19] & 0xf) as usize;
    u32::from_be_bytes([h[o] & 0x7f, h[o + 1], h[o + 2], h[o + 3]]) % 1_000_000
}

/// The step a typed code matches, allowing one step of clock drift either
/// way, and never a step at or before `after` (the last one used).
pub fn matches(secret_b32: &str, typed: &str, now: i64, after: i64) -> Option<i64> {
    let secret = unbase32(secret_b32)?;
    let typed: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if typed.len() != 6 || !typed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let want: u32 = typed.parse().ok()?;
    let here = now / STEP;
    (here - 1..=here + 1)
        .filter(|s| *s > after)
        .find(|s| code_at(&secret, *s) == want)
}

pub fn new_secret() -> String {
    base32(&rand::random::<[u8; 20]>())
}

/// What the app's QR code holds.
pub fn uri(secret: &str, username: &str, host: &str) -> String {
    let label = format!("{{c}}ode ({host}):{username}");
    format!(
        "otpauth://totp/{}?secret={secret}&issuer={}&algorithm=SHA1&digits=6&period=30",
        enc(&label),
        enc(&format!("{{c}}ode {host}"))
    )
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub fn qr_svg(text: &str) -> String {
    use qrcode::render::svg;
    qrcode::QrCode::new(text.as_bytes())
        .map(|q| {
            q.render::<svg::Color>()
                .min_dimensions(200, 200)
                .dark_color(svg::Color("#0e0f12"))
                .light_color(svg::Color("#ffffff"))
                .build()
        })
        .unwrap_or_default()
}

/// Ten codes like `k7qm-x2pd`, without letters that look alike.
pub fn new_backup_codes(db: &Connection, user_id: i64) -> Vec<String> {
    const A: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let _ = db.execute(
        "DELETE FROM backup_codes WHERE user_id = ?1",
        params![user_id],
    );
    (0..10)
        .map(|_| {
            let b: [u8; 8] = rand::random();
            let s: String = b.iter().map(|x| A[*x as usize % A.len()] as char).collect();
            let code = format!("{}-{}", &s[..4], &s[4..]);
            let _ = db.execute(
                "INSERT OR IGNORE INTO backup_codes (user_id, code) VALUES (?1, ?2)",
                params![user_id, backup_hash(&code)],
            );
            code
        })
        .collect()
}

fn backup_hash(code: &str) -> String {
    let norm: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    crate::auth::hash_token(&format!("backup:{norm}"))
}

pub fn backup_left(db: &Connection, user_id: i64) -> i64 {
    db.query_row(
        "SELECT count(*) FROM backup_codes WHERE user_id = ?1",
        params![user_id],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// Seals two-step secrets stored before they were sealed (once, at start).
pub fn seal_old(db: &Connection, vault: &crate::vault::Vault) {
    let rows: Vec<(i64, Option<String>, Option<String>)> = db
        .prepare("SELECT id, totp, totp_pending FROM users WHERE (totp IS NOT NULL AND totp NOT LIKE 'v1:%') OR (totp_pending IS NOT NULL AND totp_pending NOT LIKE 'v1:%')")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
        .unwrap_or_default();
    for (id, totp, pending) in rows {
        let seal = |v: Option<String>| {
            v.map(|s| {
                if s.starts_with("v1:") {
                    s
                } else {
                    vault.seal(&s)
                }
            })
        };
        let _ = db.execute(
            "UPDATE users SET totp = ?1, totp_pending = ?2 WHERE id = ?3",
            params![seal(totp), seal(pending), id],
        );
    }
}

/// Checks a typed code (from the app, or a backup code) and uses it up.
pub fn accept(
    db: &Connection,
    vault: &crate::vault::Vault,
    user_id: i64,
    typed: &str,
    now: i64,
) -> bool {
    let row: Option<(Option<String>, i64)> = db
        .query_row(
            "SELECT totp, totp_step FROM users WHERE id = ?1",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap_or(None);
    let Some((Some(sealed), last)) = row else {
        return false;
    };
    // Sealed under another master key (or changed): only backup codes work.
    let secret = vault.open_secret(&sealed).unwrap_or_default();
    if !secret.is_empty()
        && let Some(step) = matches(&secret, typed, now, last)
    {
        let _ = db.execute(
            "UPDATE users SET totp_step = ?1 WHERE id = ?2",
            params![step, user_id],
        );
        return true;
    }
    db.execute(
        "DELETE FROM backup_codes WHERE user_id = ?1 AND code = ?2",
        params![user_id, backup_hash(typed)],
    )
    .map(|n| n == 1)
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_vector() {
        // RFC 6238 appendix B, SHA-1 secret "12345678901234567890": at T=59
        // the 8-digit code is 94287082, so the 6-digit one is 287082.
        let secret = base32(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(unbase32(&secret).unwrap(), b"12345678901234567890");
        assert_eq!(matches(&secret, "287082", 59, 0), Some(1));
        assert_eq!(matches(&secret, "287 082", 59, 0), Some(1));
        // Used already: refused.
        assert_eq!(matches(&secret, "287082", 59, 1), None);
        assert_eq!(matches(&secret, "000000", 59, 0), None);
        assert_eq!(matches(&secret, "28708", 59, 0), None);
    }

    #[test]
    fn secrets_are_sealed() {
        let db = crate::db::open_memory();
        let v = crate::vault::Vault::from_key(&[9; 32]);
        let secret = base32(b"12345678901234567890");
        db.execute(
            "INSERT INTO users (id, username, name, password, created, totp, totp_pending) VALUES (1, 'a', 'A', 'x', 0, ?1, 'PENDINGPENDING')",
            params![secret],
        )
        .unwrap();
        seal_old(&db, &v);
        let (t, p): (String, String) = db
            .query_row(
                "SELECT totp, totp_pending FROM users WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(t.starts_with("v1:") && p.starts_with("v1:") && !t.contains(&secret));
        assert_eq!(v.open_secret(&t).as_deref(), Some(secret.as_str()));
        // Sealing twice changes nothing; codes still work.
        seal_old(&db, &v);
        let t2: String = db
            .query_row("SELECT totp FROM users WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(t, t2);
        assert!(accept(&db, &v, 1, "287082", 59));
        // Another server's master key opens nothing.
        let other = crate::vault::Vault::from_key(&[1; 32]);
        db.execute("UPDATE users SET totp_step = 0 WHERE id = 1", [])
            .unwrap();
        assert!(!accept(&db, &other, 1, "287082", 59));
    }

    #[test]
    fn backup_codes_work_once() {
        let db = crate::db::open_memory();
        let v = crate::vault::Vault::from_key(&[7; 32]);
        db.execute(
            "INSERT INTO users (id, username, name, password, created, totp) VALUES (1, 'a', 'A', 'x', 0, ?1)",
            params![v.seal(&new_secret())],
        )
        .unwrap();
        let codes = new_backup_codes(&db, 1);
        assert_eq!(codes.len(), 10);
        assert_eq!(backup_left(&db, 1), 10);
        assert!(accept(&db, &v, 1, &codes[3].to_uppercase(), 0));
        assert!(!accept(&db, &v, 1, &codes[3], 0));
        assert_eq!(backup_left(&db, 1), 9);
        assert!(!accept(&db, &v, 1, "nope-nope", 0));
    }

    #[test]
    fn uri_is_escaped() {
        let u = uri("ABC", "asha.k", "code.example.com");
        assert!(
            u.starts_with("otpauth://totp/%7Bc%7Dode%20%28code.example.com%29%3Aasha.k?secret=ABC")
        );
    }
}
