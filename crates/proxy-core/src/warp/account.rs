//! WARP account model and persistence.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A registered WARP device account, persisted to disk and reused across restarts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarpAccount {
    /// Instance id; matches the warp-<id> container.
    pub id: u32,
    /// Local X25519 private key, base64 (32 bytes). SENSITIVE — never log.
    pub private_key: String,
    /// Local X25519 public key, base64 (32 bytes). Sent in the register request `key`.
    pub public_key: String,
    /// Response `id` (account id).
    pub account_id: String,
    /// Response `token`.
    pub token: String,
    /// Response `license`.
    pub license: String,
    /// Response `client_id`, base64-encoded — decodes to the 3 reserved bytes.
    pub client_id: String,
    /// Response `public_key` — the Cloudflare WARP peer public key (NOT our local key).
    pub peer_public_key: String,
    /// Response `v4` — client IPv4 (without /32).
    pub v4: String,
    /// Response `v6` — client IPv6 (without /128).
    pub v6: String,
    /// When this account was registered.
    pub registered_at: DateTime<Utc>,
}

impl WarpAccount {
    /// Persist the account to `<accounts_dir>/<id>.json` via an atomic temp+rename write.
    pub fn save(&self, accounts_dir: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
        std::fs::create_dir_all(accounts_dir)?;
        let path = Self::path_for(accounts_dir, self.id);
        let temp_path = path.with_extension("json.tmp");

        let data = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&temp_path, data)?;

        // Rename over the target. Windows requires removing the destination first.
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        if let Err(err) = std::fs::rename(&temp_path, &path) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(err);
        }
        Ok(path)
    }

    /// Load the account for `id`, returning `Ok(None)` when the file does not exist.
    pub fn load(accounts_dir: &std::path::Path, id: u32) -> std::io::Result<Option<WarpAccount>> {
        let path = Self::path_for(accounts_dir, id);
        let data = match std::fs::read(&path) {
            Ok(data) => data,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let account: WarpAccount = serde_json::from_slice(&data).map_err(std::io::Error::other)?;
        Ok(Some(account))
    }

    /// File path used for the account: `<accounts_dir>/<id>.json`.
    pub fn path_for(accounts_dir: &std::path::Path, id: u32) -> std::path::PathBuf {
        accounts_dir.join(format!("{id}.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_account() -> WarpAccount {
        WarpAccount {
            id: 7,
            private_key: "priv-b64".to_string(),
            public_key: "pub-b64".to_string(),
            account_id: "acct-1".to_string(),
            token: "tok".to_string(),
            license: "lic".to_string(),
            client_id: "AQID".to_string(),
            peer_public_key: "peer".to_string(),
            v4: "1.2.3.4".to_string(),
            v6: "2606:4700::1".to_string(),
            registered_at: Utc::now(),
        }
    }

    fn unique_temp_dir() -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "warp_account_test_{}_{}",
            std::process::id(),
            nanos
        ))
    }

    #[test]
    fn serde_round_trip_preserves_all_fields() {
        let account = sample_account();
        let json = serde_json::to_string(&account).unwrap();
        let decoded: WarpAccount = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.id, account.id);
        assert_eq!(decoded.private_key, account.private_key);
        assert_eq!(decoded.public_key, account.public_key);
        assert_eq!(decoded.account_id, account.account_id);
        assert_eq!(decoded.token, account.token);
        assert_eq!(decoded.license, account.license);
        assert_eq!(decoded.client_id, account.client_id);
        assert_eq!(decoded.peer_public_key, account.peer_public_key);
        assert_eq!(decoded.v4, account.v4);
        assert_eq!(decoded.v6, account.v6);
        assert_eq!(decoded.registered_at, account.registered_at);
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = unique_temp_dir();
        let account = sample_account();

        let path = account.save(&dir).unwrap();
        assert_eq!(path, WarpAccount::path_for(&dir, account.id));

        let loaded = WarpAccount::load(&dir, account.id).unwrap().unwrap();
        assert_eq!(loaded.id, account.id);
        assert_eq!(loaded.private_key, account.private_key);
        assert_eq!(loaded.public_key, account.public_key);
        assert_eq!(loaded.account_id, account.account_id);
        assert_eq!(loaded.token, account.token);
        assert_eq!(loaded.license, account.license);
        assert_eq!(loaded.client_id, account.client_id);
        assert_eq!(loaded.peer_public_key, account.peer_public_key);
        assert_eq!(loaded.v4, account.v4);
        assert_eq!(loaded.v6, account.v6);
        assert_eq!(loaded.registered_at, account.registered_at);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn load_missing_file_returns_none() {
        let dir = unique_temp_dir();
        let loaded = WarpAccount::load(&dir, 999).unwrap();
        assert!(loaded.is_none());
        // The directory was never created by load; ignore cleanup if absent.
        let _ = std::fs::remove_dir_all(&dir);
    }
}
