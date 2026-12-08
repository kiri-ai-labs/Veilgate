use std::io::Write;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE;
use fernet::Fernet;
use sha2::{Digest, Sha256};

use crate::error::{Result, StoreError};

pub const PREFIX: &str = "enc:v1:";

#[derive(Clone)]
pub struct SecretBox {
    fernet: std::sync::Arc<Fernet>,
}

impl std::fmt::Debug for SecretBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretBox(..)")
    }
}

impl SecretBox {
    pub fn new(key: &str) -> Result<Self> {
        let fernet = Fernet::new(key.trim()).ok_or_else(|| {
            StoreError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "secret.key is not a valid Fernet key",
            ))
        })?;
        Ok(Self {
            fernet: std::sync::Arc::new(fernet),
        })
    }

    pub fn for_database(database_path: &str, secret_key: &str) -> Result<Self> {
        if !secret_key.is_empty() {
            let digest = Sha256::digest(secret_key.as_bytes());
            return Self::new(&URL_SAFE.encode(digest));
        }
        if database_path.is_empty() || database_path == ":memory:" {
            return Self::new(&Fernet::generate_key());
        }
        let parent = Path::new(database_path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let key_file = parent.join("secret.key");
        if !key_file.exists() {
            std::fs::create_dir_all(parent)?;
            match create_private(&key_file) {
                Ok(mut handle) => handle.write_all(Fernet::generate_key().as_bytes())?,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Self::new(&std::fs::read_to_string(&key_file)?)
    }

    pub fn seal(&self, value: &str) -> String {
        if value.is_empty() || value.starts_with(PREFIX) {
            return value.to_string();
        }
        format!("{PREFIX}{}", self.fernet.encrypt(value.as_bytes()))
    }

    pub fn open(&self, value: &str) -> String {
        let Some(token) = value.strip_prefix(PREFIX) else {
            return value.to_string();
        };
        match self
            .fernet
            .decrypt(token)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
        {
            Some(text) => text,
            None => {
                tracing::warn!(
                    "A stored API key cannot be decrypted (was secret.key or SECRET_KEY \
                     changed?); enter it again on the Models page"
                );
                String::new()
            }
        }
    }

    pub fn encrypt(&self, data: &[u8]) -> Vec<u8> {
        self.fernet.encrypt(data).into_bytes()
    }

    pub fn decrypt(&self, token: &[u8]) -> Option<Vec<u8>> {
        let token = std::str::from_utf8(token).ok()?;
        self.fernet.decrypt(token).ok()
    }
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}
