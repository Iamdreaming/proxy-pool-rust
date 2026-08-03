//! WARP device registration via the Cloudflare WARP API.

use crate::warp::account::WarpAccount;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rand_core::OsRng;
use thiserror::Error;
use x25519_dalek::{PublicKey, StaticSecret};

const WARP_REGISTER_URL: &str = "https://api.cloudflareclient.com/v0a2025/reg";

/// Errors that can occur while registering a WARP device.
#[derive(Debug, Error)]
pub enum WarpRegisterError {
    #[error("WARP register HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("WARP register response decode failed: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("WARP register returned non-success status {0}")]
    Status(reqwest::StatusCode),
    #[error("WARP X25519 key generation failed: {0}")]
    KeyGen(String),
    #[error("WARP register response missing or empty field: {0}")]
    EmptyCredentials(&'static str),
}

/// Parse and strictly validate the WARP register API response into a `WarpAccount`.
///
/// `local_private_key_b64`/`local_public_key_b64` are the keys WE generated (private kept locally,
/// public sent as request `key`). The response `public_key` is the Cloudflare PEER key.
pub fn parse_register_response(
    value: serde_json::Value,
    local_private_key_b64: &str,
    local_public_key_b64: &str,
    id: u32,
    registered_at: chrono::DateTime<chrono::Utc>,
) -> Result<WarpAccount, WarpRegisterError> {
    let client_id = required_string(&value, "client_id")?;
    let peer_public_key = required_string(&value, "public_key")?;
    let v4 = required_string(&value, "v4")?;
    let v6 = required_string(&value, "v6")?;

    Ok(WarpAccount {
        id,
        private_key: local_private_key_b64.to_string(),
        public_key: local_public_key_b64.to_string(),
        account_id: optional_string(&value, "id"),
        token: optional_string(&value, "token"),
        license: optional_string(&value, "license"),
        client_id,
        peer_public_key,
        v4,
        v6,
        registered_at,
    })
}

/// Generate an X25519 key pair. Returns `(private_key_b64, public_key_b64)`, each 32 bytes base64.
pub fn generate_keypair() -> Result<(String, String), WarpRegisterError> {
    let secret = StaticSecret::random_from_rng(OsRng);
    let public = PublicKey::from(&secret);

    // Defensive: the all-zero public key is the X25519 identity point and would be rejected
    // by the WARP API; treat it as a key-generation failure rather than registering a bad key.
    if public.as_bytes().iter().all(|&b| b == 0) {
        return Err(WarpRegisterError::KeyGen(
            "generated the X25519 identity public key".to_string(),
        ));
    }

    let private_key_b64 = STANDARD.encode(secret.as_bytes());
    let public_key_b64 = STANDARD.encode(public.as_bytes());
    Ok((private_key_b64, public_key_b64))
}

/// Register a new WARP device. `id` is the instance id; `referrer` is the referral string
/// (empty for MVP).
pub async fn register(
    client: &reqwest::Client,
    id: u32,
    referrer: &str,
) -> Result<WarpAccount, WarpRegisterError> {
    let (private_key_b64, public_key_b64) = generate_keypair()?;

    // UTC timestamp with a literal "-02:00" suffix, matching the reference shell script.
    let tos = format!(
        "{}-02:00",
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3f")
    );

    let body = serde_json::json!({
        "tos": tos,
        "key": public_key_b64,
        "referrer": referrer,
    });

    let response = client
        .post(WARP_REGISTER_URL)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .json(&body)
        .send()
        .await?;

    if !response.status().is_success() {
        return Err(WarpRegisterError::Status(response.status()));
    }

    let bytes = response.bytes().await?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;

    parse_register_response(
        value,
        &private_key_b64,
        &public_key_b64,
        id,
        chrono::Utc::now(),
    )
}

fn required_string(
    value: &serde_json::Value,
    field: &'static str,
) -> Result<String, WarpRegisterError> {
    match value.get(field) {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Ok(s.clone()),
        _ => Err(WarpRegisterError::EmptyCredentials(field)),
    }
}

fn optional_string(value: &serde_json::Value, field: &str) -> String {
    match value.get(field) {
        Some(serde_json::Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_response() -> serde_json::Value {
        serde_json::json!({
            "id": "account-42",
            "token": "tok-abc",
            "license": "lic",
            "client_id": STANDARD.encode([1u8, 2, 3]),
            "public_key": "peer-pub-key",
            "v4": "104.28.1.1",
            "v6": "2606:4700:4700::1111",
        })
    }

    #[test]
    fn generate_keypair_returns_valid_distinct_keys() {
        let (private_b64, public_b64) = generate_keypair().unwrap();
        let private = STANDARD.decode(&private_b64).unwrap();
        let public = STANDARD.decode(&public_b64).unwrap();
        assert_eq!(private.len(), 32);
        assert_eq!(public.len(), 32);
        assert_ne!(private, public);
    }

    #[test]
    fn parse_register_response_happy_path() {
        let now = chrono::Utc::now();
        let account =
            parse_register_response(sample_response(), "priv-b64", "pub-b64", 7, now).unwrap();

        assert_eq!(account.id, 7);
        assert_eq!(account.private_key, "priv-b64");
        assert_eq!(account.public_key, "pub-b64");
        assert_eq!(account.account_id, "account-42");
        assert_eq!(account.token, "tok-abc");
        assert_eq!(account.license, "lic");
        assert_eq!(account.client_id, STANDARD.encode([1u8, 2, 3]));
        assert_eq!(account.peer_public_key, "peer-pub-key");
        assert_eq!(account.v4, "104.28.1.1");
        assert_eq!(account.v6, "2606:4700:4700::1111");
        assert_eq!(account.registered_at, now);
    }

    #[test]
    fn parse_register_response_rejects_empty_client_id() {
        let mut response = sample_response();
        response["client_id"] = serde_json::Value::String(String::new());
        let err = parse_register_response(response, "p", "q", 1, chrono::Utc::now()).unwrap_err();
        assert!(matches!(
            err,
            WarpRegisterError::EmptyCredentials("client_id")
        ));
    }

    #[test]
    fn parse_register_response_rejects_empty_public_key() {
        let mut response = sample_response();
        response["public_key"] = serde_json::Value::String(String::new());
        let err = parse_register_response(response, "p", "q", 1, chrono::Utc::now()).unwrap_err();
        assert!(matches!(
            err,
            WarpRegisterError::EmptyCredentials("public_key")
        ));
    }

    #[test]
    fn parse_register_response_rejects_empty_v4() {
        let mut response = sample_response();
        response["v4"] = serde_json::Value::String(String::new());
        let err = parse_register_response(response, "p", "q", 1, chrono::Utc::now()).unwrap_err();
        assert!(matches!(err, WarpRegisterError::EmptyCredentials("v4")));
    }

    #[test]
    fn parse_register_response_rejects_empty_v6() {
        let mut response = sample_response();
        response["v6"] = serde_json::Value::String(String::new());
        let err = parse_register_response(response, "p", "q", 1, chrono::Utc::now()).unwrap_err();
        assert!(matches!(err, WarpRegisterError::EmptyCredentials("v6")));
    }

    #[test]
    fn parse_register_response_rejects_missing_field() {
        let mut response = sample_response();
        response.as_object_mut().unwrap().remove("v6");
        let err = parse_register_response(response, "p", "q", 1, chrono::Utc::now()).unwrap_err();
        assert!(matches!(err, WarpRegisterError::EmptyCredentials("v6")));
    }
}
