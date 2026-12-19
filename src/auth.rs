//! API-key resolution and private credential storage.
//!
//! Environment variables always take precedence:
//!
//! * `DEEPSEEK_API_KEY`
//! * `OPENCODE_API_KEY`
//!
//! For convenience `aster auth set <provider>` stores a key in
//! `~/.config/aster/auth.toml` with mode `0600`. Credentials are never written
//! to the main config, sessions, logs, or shell environments.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::error::{AsterError, Result};
use crate::provider::ProviderKind;
use crate::util::{atomic_write_private, ensure_private_dir, read_bounded};

const MAX_AUTH_FILE_BYTES: u64 = 16 * 1024;

/// A secret API key that never renders itself in logs or debug output.
#[derive(Clone)]
pub struct ApiKey(String);

impl ApiKey {
    /// Validate and wrap a key. Keys must be a single printable token.
    pub fn new(raw: &str) -> Result<Self> {
        let key = raw.trim();
        if key.is_empty() {
            return Err(AsterError::config("API key is empty"));
        }
        if key.len() > 512 {
            return Err(AsterError::config("API key is too long"));
        }
        if key.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(AsterError::config(
                "API key contains whitespace or control characters",
            ));
        }
        Ok(Self(key.to_owned()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(***)")
    }
}

impl Drop for ApiKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Where a resolved API key came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeySource {
    Env(&'static str),
    File,
}

impl fmt::Display for KeySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Env(name) => write!(f, "environment variable {name}"),
            Self::File => f.write_str("auth.toml"),
        }
    }
}

/// Result of looking up a provider's API key.
#[derive(Clone, Debug)]
pub struct KeyStatus {
    pub key: Option<ApiKey>,
    pub source: Option<KeySource>,
    /// Non-fatal problem encountered while reading the auth file.
    pub problem: Option<String>,
}

impl KeyStatus {
    pub fn is_present(&self) -> bool {
        self.key.is_some()
    }
}

/// Reader/writer for `auth.toml`.
#[derive(Clone, Debug)]
pub struct AuthStore {
    path: PathBuf,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StoredKeys {
    #[serde(skip_serializing_if = "Option::is_none")]
    deepseek: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    opencode: Option<String>,
}

impl StoredKeys {
    fn get(&self, provider: ProviderKind) -> Option<&str> {
        match provider {
            ProviderKind::DeepSeek => self.deepseek.as_deref(),
            ProviderKind::OpenCode => self.opencode.as_deref(),
        }
    }

    fn set(&mut self, provider: ProviderKind, value: Option<String>) {
        match provider {
            ProviderKind::DeepSeek => self.deepseek = value,
            ProviderKind::OpenCode => self.opencode = value,
        }
    }
}

impl AuthStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Resolve the key for `provider`: environment first, then `auth.toml`.
    pub fn resolve(&self, provider: ProviderKind) -> KeyStatus {
        let env_name = provider.env_var();
        if let Ok(value) = std::env::var(env_name) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                match ApiKey::new(trimmed) {
                    Ok(key) => {
                        return KeyStatus {
                            key: Some(key),
                            source: Some(KeySource::Env(env_name)),
                            problem: None,
                        };
                    }
                    Err(error) => {
                        return KeyStatus {
                            key: None,
                            source: None,
                            problem: Some(format!("{env_name} is invalid: {error}")),
                        };
                    }
                }
            }
        }

        match self.load_file() {
            Ok(keys) => match keys.get(provider) {
                Some(raw) if !raw.trim().is_empty() => match ApiKey::new(raw) {
                    Ok(key) => KeyStatus {
                        key: Some(key),
                        source: Some(KeySource::File),
                        problem: None,
                    },
                    Err(error) => KeyStatus {
                        key: None,
                        source: None,
                        problem: Some(format!("{}: {error}", self.path.display())),
                    },
                },
                _ => KeyStatus {
                    key: None,
                    source: None,
                    problem: None,
                },
            },
            Err(error) => KeyStatus {
                key: None,
                source: None,
                problem: Some(error.to_string()),
            },
        }
    }

    /// Store a key for `provider`, tightening file permissions.
    pub fn set(&self, provider: ProviderKind, raw_key: &str) -> Result<()> {
        let key = ApiKey::new(raw_key)?;
        let mut keys = self.load_file().unwrap_or_default();
        keys.set(provider, Some(key.expose().to_owned()));
        self.save(&keys)
    }

    /// Remove a stored key. Returns `true` if one was present.
    pub fn clear(&self, provider: ProviderKind) -> Result<bool> {
        let mut keys = self.load_file().unwrap_or_default();
        let existed = keys.get(provider).is_some();
        keys.set(provider, None);
        if existed {
            self.save(&keys)?;
        }
        Ok(existed)
    }

    fn load_file(&self) -> Result<StoredKeys> {
        let Some(bytes) = read_bounded(&self.path, MAX_AUTH_FILE_BYTES).map_err(|error| {
            AsterError::config(format!("cannot read {}: {error}", self.path.display()))
        })?
        else {
            return Ok(StoredKeys::default());
        };
        self.tighten_permissions();
        let text = String::from_utf8(bytes).map_err(|_| {
            AsterError::config(format!("{} is not valid UTF-8", self.path.display()))
        })?;
        let direct: StoredKeys = toml::from_str(&text).map_err(|error| {
            AsterError::config(format!("cannot parse {}: {error}", self.path.display()))
        })?;
        if direct.deepseek.is_some() || direct.opencode.is_some() {
            return Ok(direct);
        }
        // Also accept a `[keys]` table for forward compatibility.
        #[derive(Deserialize, Default)]
        struct Nested {
            #[serde(default)]
            keys: StoredKeys,
        }
        if let Ok(nested) = toml::from_str::<Nested>(&text) {
            return Ok(nested.keys);
        }
        Ok(direct)
    }

    fn save(&self, keys: &StoredKeys) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            ensure_private_dir(parent).map_err(|error| {
                AsterError::config(format!("cannot create {}: {error}", parent.display()))
            })?;
        }
        let mut text = String::from(
            "# Aster credentials — private, mode 0600. Prefer environment variables in shared setups.\n",
        );
        let body = toml::to_string(keys).map_err(|error| {
            AsterError::config(format!("cannot serialise credentials: {error}"))
        })?;
        text.push_str(&body);
        atomic_write_private(&self.path, text.as_bytes()).map_err(|error| {
            AsterError::config(format!("cannot write {}: {error}", self.path.display()))
        })?;
        self.tighten_permissions();
        Ok(())
    }

    fn tighten_permissions(&self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = fs::metadata(&self.path) {
                let mode = meta.permissions().mode() & 0o777;
                if mode & 0o077 != 0 {
                    let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o600));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_debug_is_redacted_and_validation_works() {
        let key = ApiKey::new("  sk-test-1234567890  ").unwrap();
        assert_eq!(key.expose(), "sk-test-1234567890");
        assert_eq!(format!("{key:?}"), "ApiKey(***)");
        assert!(ApiKey::new("").is_err());
        assert!(ApiKey::new("has space").is_err());
        assert!(ApiKey::new("bad\nkey").is_err());
    }

    #[test]
    fn file_store_roundtrip_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::new(dir.path().join("nested/auth.toml"));
        store
            .set(ProviderKind::DeepSeek, "sk-file-key-123456")
            .unwrap();
        let text = fs::read_to_string(store.path()).unwrap();
        assert!(text.contains("sk-file-key-123456"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let keys = store.load_file().unwrap();
        assert_eq!(keys.get(ProviderKind::DeepSeek), Some("sk-file-key-123456"));
        assert_eq!(keys.get(ProviderKind::OpenCode), None);
        assert!(store.clear(ProviderKind::DeepSeek).unwrap());
        assert!(!store.clear(ProviderKind::DeepSeek).unwrap());
        assert!(store
            .load_file()
            .unwrap()
            .get(ProviderKind::DeepSeek)
            .is_none());
    }
}
