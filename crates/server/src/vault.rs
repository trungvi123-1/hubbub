//! The vault: encrypts people's API keys before they reach the database.
//!
//! Every key is sealed with XChaCha20-Poly1305 and tied to its context (which person, which row). Someone who
//! edits the database to give one person's key to another cannot open it.

use std::{fs, path::Path};

use anyhow::{Context, Result, anyhow, bail};
use aws_lc_rs::hkdf;
use base64::prelude::*;
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};

use crate::config::decode_master_key;

/// First byte of everything sealed, so old data stays readable if the algorithm ever changes.
const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;

pub struct Vault {
    cipher: XChaCha20Poly1305,
    /// More keys grow from this one.
    seed: hkdf::Prk,
}

impl Vault {
    pub fn new(key: &[u8; 32]) -> Self {
        Self {
            cipher: XChaCha20Poly1305::new(key.into()),
            seed: hkdf::Salt::new(hkdf::HKDF_SHA256, b"hubbub").extract(key),
        }
    }

    /// Another secret for `purpose`. It is always the same one, on every server with the same master key.
    pub fn derive(&self, purpose: &str) -> [u8; 32] {
        let mut key = [0; 32];
        let info = [purpose.as_bytes()];
        let grown = self.seed.expand(&info, hkdf::HKDF_SHA256).and_then(|okm| okm.fill(&mut key));
        grown.expect("32 bytes are never too many");
        key
    }

    /// Takes the master key from the configuration, or creates one and keeps it in the data folder.
    pub fn open(configured: Option<[u8; 32]>, data_dir: &Path) -> Result<Self> {
        if let Some(key) = configured {
            return Ok(Self::new(&key));
        }
        let path = data_dir.join("master.key");
        let key = match fs::read_to_string(&path) {
            Ok(text) => decode_master_key(&text).with_context(|| format!("{} is damaged", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let key: [u8; 32] = rand::random();
                fs::create_dir_all(data_dir)?;
                write_private(&path, &BASE64_STANDARD.encode(key))?;
                tracing::warn!(
                    path = %path.display(),
                    "HUBBUB_MASTER_KEY is not set, so a new master key was created. Back this file up: \
                     without it, none of the saved AI keys can be opened"
                );
                key
            }
            Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
        };
        Ok(Self::new(&key))
    }

    pub fn seal(&self, secret: &str, context: &str) -> Result<Vec<u8>> {
        let nonce: [u8; NONCE_LEN] = rand::random();
        let payload = Payload { msg: secret.as_bytes(), aad: context.as_bytes() };
        let sealed = self.cipher.encrypt(&XNonce::from(nonce), payload).map_err(|_| anyhow!("cannot encrypt"))?;
        Ok([&[VERSION], nonce.as_slice(), &sealed].concat())
    }

    pub fn unseal(&self, sealed: &[u8], context: &str) -> Result<String> {
        let Some((&VERSION, rest)) = sealed.split_first() else {
            bail!("sealed data has an unknown version");
        };
        let (nonce, body) = rest.split_first_chunk::<NONCE_LEN>().context("sealed data is cut short")?;
        let plain = self
            .cipher
            .decrypt(&XNonce::from(*nonce), Payload { msg: body, aad: context.as_bytes() })
            .map_err(|_| anyhow!("cannot open sealed data (wrong master key?)"))?;
        Ok(String::from_utf8(plain)?)
    }
}

#[cfg(unix)]
fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, text: &str) -> Result<()> {
    fs::write(path, text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_with_the_same_key_and_context() {
        let vault = Vault::new(&[7; 32]);
        let sealed = vault.seal("sk-bi-mat", "user-a").unwrap();
        assert!(!sealed.windows(9).any(|w| w == b"sk-bi-mat"), "the plain text must not show");
        assert_eq!(vault.unseal(&sealed, "user-a").unwrap(), "sk-bi-mat");

        assert!(vault.unseal(&sealed, "user-b").is_err(), "it must not open for someone else");
        assert!(Vault::new(&[8; 32]).unseal(&sealed, "user-a").is_err());

        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(vault.unseal(&tampered, "user-a").is_err());
        assert!(vault.unseal(&sealed[..10], "user-a").is_err());
        assert!(vault.unseal(&[], "user-a").is_err());
    }

    #[test]
    fn same_secret_never_looks_the_same_twice() {
        let vault = Vault::new(&[7; 32]);
        assert_ne!(vault.seal("a", "x").unwrap(), vault.seal("a", "x").unwrap());
    }

    #[test]
    fn generated_key_is_reused_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let sealed = Vault::open(None, dir.path()).unwrap().seal("secret", "x").unwrap();
        assert_eq!(Vault::open(None, dir.path()).unwrap().unseal(&sealed, "x").unwrap(), "secret");
    }
}
