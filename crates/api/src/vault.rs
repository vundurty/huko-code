//! Provider keys at rest: encrypted with XChaCha20-Poly1305 under a master key
//! kept in its own file (`MASTER_KEY_FILE`, default `/keys/master.key`), on a
//! different volume from the database. A copy of the database or of its
//! backups then holds no usable key. The server itself can always decrypt
//! them, because the model proxy needs them to make calls: say so plainly in
//! the docs.
//!
//! Stored form: `v1:<base64 of 24-byte nonce + ciphertext>`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use std::path::Path;

pub struct Vault {
    cipher: XChaCha20Poly1305,
    key: [u8; 32],
}

impl Vault {
    /// Reads the master key, or makes one the first time (readable by this
    /// process only).
    pub fn open(file: &Path) -> std::io::Result<Vault> {
        let key = match std::fs::read_to_string(file) {
            Ok(s) => from_hex(s.trim()).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "the master key file is damaged",
                )
            })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let k: [u8; 32] = rand::random();
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(file, hex(&k))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))?;
                }
                k
            }
            Err(e) => return Err(e),
        };
        Ok(Vault::from_key(&key))
    }

    pub fn from_key(key: &[u8; 32]) -> Vault {
        Vault {
            cipher: XChaCha20Poly1305::new(key.into()),
            key: *key,
        }
    }

    /// A key of its own for one use (e.g. "backup v1"), made from the master
    /// key, so one use's ciphertexts can never be opened as another's.
    pub fn derive(&self, label: &str) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"huko {c}ode vault: ");
        h.update(label.as_bytes());
        h.update([0]);
        h.update(self.key);
        h.finalize().into()
    }

    /// The master key as hex: the recovery key the owner keeps.
    pub fn export_hex(&self) -> String {
        hex(&self.key)
    }

    /// A recovery key (hex, maybe inside other text) back into a key.
    pub fn parse_hex(text: &str) -> Option<[u8; 32]> {
        text.split(|c: char| !c.is_ascii_hexdigit())
            .find(|w| w.len() == 64)
            .and_then(from_hex)
    }

    pub fn seal(&self, secret: &str) -> String {
        let nonce: [u8; 24] = rand::random();
        let ct = self
            .cipher
            .encrypt(XNonce::from_slice(&nonce), secret.as_bytes())
            .expect("encryption can't fail for in-memory data");
        let mut out = nonce.to_vec();
        out.extend(ct);
        format!("v1:{}", B64.encode(out))
    }

    /// `None` if it was sealed under another master key or was changed.
    pub fn open_secret(&self, sealed: &str) -> Option<String> {
        let raw = B64.decode(sealed.strip_prefix("v1:")?).ok()?;
        if raw.len() < 24 {
            return None;
        }
        let (nonce, ct) = raw.split_at(24);
        let pt = self.cipher.decrypt(XNonce::from_slice(nonce), ct).ok()?;
        String::from_utf8(pt).ok()
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn from_hex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_and_opens() {
        let v = Vault::from_key(&[7; 32]);
        let s = v.seal("sk-secret-1234");
        assert!(s.starts_with("v1:"));
        assert!(!s.contains("secret"));
        assert_eq!(v.open_secret(&s).as_deref(), Some("sk-secret-1234"));
        // Each seal uses a new nonce.
        assert_ne!(v.seal("sk-secret-1234"), s);
        // Another master key can't open it, and a changed byte is caught.
        assert_eq!(Vault::from_key(&[8; 32]).open_secret(&s), None);
        let mut bad = s.clone().into_bytes();
        let n = bad.len() - 3;
        bad[n] = if bad[n] == b'A' { b'B' } else { b'A' };
        assert_eq!(v.open_secret(&String::from_utf8(bad).unwrap()), None);
    }

    #[test]
    fn makes_a_master_key_once() {
        let dir = std::env::temp_dir().join(format!("vault-test-{}", rand::random::<u32>()));
        let file = dir.join("master.key");
        let a = Vault::open(&file).unwrap().seal("x");
        assert_eq!(
            Vault::open(&file).unwrap().open_secret(&a).as_deref(),
            Some("x")
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
