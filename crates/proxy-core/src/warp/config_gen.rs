//! sing-box wireguard config generation for WARP instances.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;
use thiserror::Error;

/// Errors that can occur while generating a sing-box config.
#[derive(Debug, Error)]
pub enum WarpConfigError {
    #[error("base64 decode failed: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("reserved bytes from client_id must be 3, got {0}")]
    ReservedLen(usize),
    #[error("account field {0} is empty")]
    EmptyAccount(&'static str),
}

/// Generate a sing-box config for one WARP instance.
///
/// `account` holds the registered credentials; `socks5_port` is the mixed inbound
/// listen port; `cfg` supplies server/mtu/image-related defaults.
pub fn generate_singbox_config(
    account: &super::account::WarpAccount,
    socks5_port: u16,
    cfg: &crate::config::WarpAutoRegisterConfig,
) -> Result<String, WarpConfigError> {
    // Defensive: account fields must be non-empty (register already validates, but
    // config_gen still guards so a bad account never yields a crashing config).
    ensure_non_empty(account.private_key.as_str(), "private_key")?;
    ensure_non_empty(account.peer_public_key.as_str(), "peer_public_key")?;
    ensure_non_empty(account.v4.as_str(), "v4")?;
    ensure_non_empty(account.v6.as_str(), "v6")?;

    // client_id is base64-encoded exactly 3 reserved bytes.
    let client_id_bytes = STANDARD.decode(account.client_id.as_str())?;
    if client_id_bytes.len() != 3 {
        return Err(WarpConfigError::ReservedLen(client_id_bytes.len()));
    }
    let reserved: [u8; 3] = client_id_bytes
        .try_into()
        .expect("client_id decodes to exactly 3 bytes");

    let local_address = json!([format!("{}/32", account.v4), format!("{}/128", account.v6),]);

    let config = json!({
        "log": { "level": "warn", "timestamp": true },
        "outbounds": [
            { "tag": "Proxy", "type": "wireguard",
              "server": cfg.server, "server_port": cfg.server_port,
              "local_address": local_address,
              "private_key": account.private_key, "peer_public_key": account.peer_public_key,
              "reserved": reserved, "mtu": cfg.mtu },
            { "tag": "direct", "type": "direct" },
            { "tag": "dns-out", "type": "dns" },
            { "tag": "block", "type": "block" }
        ],
        // DNS uses the sing-box 1.13 type/server format (not the legacy "address").
        "dns": {
            "servers": [
                { "type": "https", "tag": "dns-remote", "server": "1.1.1.1", "server_port": 443, "path": "/dns-query", "detour": "Proxy", "domain_resolver": "dns-local" },
                { "type": "local", "tag": "dns-local" }
            ],
            "final": "dns-remote"
        },
        "route": {
            "rules": [
                { "protocol": "dns", "outbound": "dns-out" },
                { "ip_is_private": true, "outbound": "direct" }
            ],
            "final": "Proxy"
        },
        "inbounds": [
            { "type": "mixed", "tag": "mixed-in", "listen": "0.0.0.0",
              "listen_port": socks5_port, "sniff": true }
        ]
    });

    Ok(serde_json::to_string_pretty(&config).unwrap_or_default())
}

fn ensure_non_empty(s: &str, name: &'static str) -> Result<(), WarpConfigError> {
    if s.trim().is_empty() {
        return Err(WarpConfigError::EmptyAccount(name));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warp::account::WarpAccount;
    use serde_json::Value;

    fn sample_account() -> WarpAccount {
        WarpAccount {
            id: 1,
            private_key: "priv-key-b64".to_string(),
            public_key: "pub-key-b64".to_string(),
            account_id: "acct-1".to_string(),
            token: "tok".to_string(),
            license: "lic".to_string(),
            client_id: STANDARD.encode([1u8, 2, 3]),
            peer_public_key: "peer-pub-b64".to_string(),
            v4: "104.28.1.1".to_string(),
            v6: "2606:4700:4700::1111".to_string(),
            registered_at: chrono::Utc::now(),
        }
    }

    fn default_cfg() -> crate::config::WarpAutoRegisterConfig {
        crate::config::WarpAutoRegisterConfig::default()
    }

    #[test]
    fn generates_valid_json_with_all_fields() {
        let account = sample_account();
        let cfg = default_cfg();
        let config_str = generate_singbox_config(&account, 9091, &cfg).unwrap();
        let config: Value = serde_json::from_str(&config_str).unwrap();

        let wg = &config["outbounds"][0];
        assert_eq!(wg["type"], "wireguard");
        assert_eq!(wg["server"], cfg.server.as_str());
        assert_eq!(wg["server_port"], 2408);
        assert_eq!(wg["mtu"], 1408);
        assert_eq!(wg["local_address"][0], "104.28.1.1/32");
        assert_eq!(wg["local_address"][1], "2606:4700:4700::1111/128");
        assert_eq!(wg["private_key"], account.private_key.as_str());
        assert_eq!(wg["peer_public_key"], account.peer_public_key.as_str());
        assert_eq!(wg["reserved"], json!([1, 2, 3]));

        assert_eq!(config["inbounds"][0]["listen_port"], 9091);
        assert_eq!(config["route"]["final"], "Proxy");
    }

    #[test]
    fn rejects_empty_v4() {
        let mut account = sample_account();
        account.v4 = String::new();
        let err = generate_singbox_config(&account, 9091, &default_cfg()).unwrap_err();
        assert!(matches!(err, WarpConfigError::EmptyAccount("v4")));
    }

    #[test]
    fn rejects_empty_private_key() {
        let mut account = sample_account();
        account.private_key = "   ".to_string();
        let err = generate_singbox_config(&account, 9091, &default_cfg()).unwrap_err();
        assert!(matches!(err, WarpConfigError::EmptyAccount("private_key")));
    }

    #[test]
    fn rejects_bad_reserved_len() {
        let mut account = sample_account();
        account.client_id = STANDARD.encode([1u8, 2, 3, 4]);
        let err = generate_singbox_config(&account, 9091, &default_cfg()).unwrap_err();
        assert!(matches!(err, WarpConfigError::ReservedLen(4)));
    }

    #[test]
    fn dns_uses_new_type_server_schema() {
        let account = sample_account();
        let config_str = generate_singbox_config(&account, 9091, &default_cfg()).unwrap();
        let config: Value = serde_json::from_str(&config_str).unwrap();

        let server = &config["dns"]["servers"][0];
        assert_eq!(server["type"], "https");
        assert_eq!(server["server"], "1.1.1.1");
        assert_eq!(server["server_port"], 443);
        assert_eq!(server["path"], "/dns-query");
        assert_eq!(server["detour"], "Proxy");
        assert_eq!(server["domain_resolver"], "dns-local");
        assert!(server.get("address").is_none());
    }
}
