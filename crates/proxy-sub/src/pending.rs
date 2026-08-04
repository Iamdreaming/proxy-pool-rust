//! Pending storage: encrypted proxy nodes awaiting xray relay setup.
//!
//! Stores `SubscriptionProxy` nodes in Redis ZSets keyed by protocol label,
//! scored by Unix timestamp so that newer entries sort higher.

use crate::models::SubscriptionProxy;
use anyhow::Result;
use chrono::Utc;
use redis::AsyncCommands;
use redis::aio::MultiplexedConnection;

/// Redis-backed store for encrypted proxy nodes that cannot directly join the
/// pool and need xray relay configuration first.
pub struct PendingStore {
    conn: MultiplexedConnection,
}

impl PendingStore {
    /// Create a new `PendingStore` backed by the given Redis connection.
    pub fn new(conn: MultiplexedConnection) -> Self {
        Self { conn }
    }

    fn redis_key(protocol_label: &str) -> String {
        format!("pending:encrypted:{protocol_label}")
    }

    /// Store a batch of encrypted proxy nodes into the appropriate ZSets.
    ///
    /// Each node is serialized as JSON and stored in a ZSet keyed by its
    /// protocol label. The ZSet score is the current Unix timestamp.
    pub async fn store_batch(&self, nodes: &[SubscriptionProxy]) -> Result<()> {
        let now = Utc::now().timestamp();
        for node in nodes {
            let key = Self::redis_key(node.protocol_label());
            let member = serde_json::to_string(node)?;
            let mut conn = self.conn.clone();
            let _: () = conn.zadd(&key, &member, now).await?;
        }
        Ok(())
    }

    /// Retrieve pending nodes for a given protocol label, most recent first.
    pub async fn get_pending(
        &self,
        protocol_label: &str,
        limit: usize,
    ) -> Result<Vec<SubscriptionProxy>> {
        let key = Self::redis_key(protocol_label);
        let mut conn = self.conn.clone();
        let members: Vec<String> = conn.zrevrange(&key, 0, limit as isize - 1).await?;
        let mut result = Vec::with_capacity(members.len());
        for m in members {
            match serde_json::from_str::<SubscriptionProxy>(&m) {
                Ok(p) => result.push(p),
                Err(e) => tracing::warn!("failed to parse pending proxy from redis: {e}"),
            }
        }
        Ok(result)
    }

    /// Count the number of pending nodes for a given protocol label.
    pub async fn count_pending(&self, protocol_label: &str) -> Result<usize> {
        let key = Self::redis_key(protocol_label);
        let mut conn = self.conn.clone();
        let c: u64 = conn.zcard(&key).await?;
        Ok(c as usize)
    }

    /// Retrieve all pending nodes for a given protocol label, ascending by score.
    ///
    /// Unlike [`get_pending`](Self::get_pending) this is not capped by a limit —
    /// used by reconcile to see the full roster so stale members can be removed.
    pub async fn all_pending(&self, protocol_label: &str) -> Result<Vec<SubscriptionProxy>> {
        let key = Self::redis_key(protocol_label);
        let mut conn = self.conn.clone();
        let members: Vec<String> = conn.zrange(&key, 0, -1).await?;
        let mut result = Vec::with_capacity(members.len());
        for m in members {
            match serde_json::from_str::<SubscriptionProxy>(&m) {
                Ok(p) => result.push(p),
                Err(e) => tracing::warn!("failed to parse pending proxy from redis: {e}"),
            }
        }
        Ok(result)
    }

    /// Remove a single pending member by its exact JSON string.
    ///
    /// Returns `true` when the member was present and removed. The `member` must
    /// match exactly what [`store_batch`](Self::store_batch) wrote
    /// (`serde_json::to_string(node)`), so callers should pass the raw stored
    /// string rather than re-serializing a parsed node.
    pub async fn remove_member_json(&self, protocol_label: &str, member: &str) -> Result<bool> {
        let key = Self::redis_key(protocol_label);
        let mut conn = self.conn.clone();
        let removed: i64 = conn.zrem(&key, member).await?;
        Ok(removed > 0)
    }

    /// Reconcile the pending roster for a label against the set of dedup keys
    /// that should remain.
    ///
    /// Reads every member of `pending:encrypted:{label}`, and for each member
    /// whose [`dedup_key`](SubscriptionProxy::dedup_key) is NOT in
    /// `keep_dedup_keys`, removes the RAW member string from the ZSet. Members
    /// are matched by dedup key (not string equality) so credential rotation
    /// keeps a logical node alive, while nodes genuinely dropped from the
    /// subscription are reclaimed. Returns the number of members removed.
    pub async fn reconcile(
        &self,
        protocol_label: &str,
        keep_dedup_keys: &std::collections::HashSet<String>,
    ) -> Result<usize> {
        let key = Self::redis_key(protocol_label);
        let mut conn = self.conn.clone();
        let members: Vec<String> = conn.zrange(&key, 0, -1).await?;
        let mut removed = 0usize;
        for m in &members {
            if let Ok(node) = serde_json::from_str::<SubscriptionProxy>(m)
                && !keep_dedup_keys.contains(&node.dedup_key())
            {
                let n: i64 = conn.zrem(&key, m).await?;
                removed += (n > 0) as usize;
            }
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::models::Protocol;
    use std::collections::HashSet;

    /// Open a connection to a dedicated test Redis db so `pending:encrypted:*`
    /// writes stay isolated from any app data in db 0. Skips if Redis is
    /// unavailable.
    async fn test_redis_conn_db(db: u8) -> Option<redis::aio::MultiplexedConnection> {
        let url = format!("redis://127.0.0.1:6379/{db}");
        let Ok(client) = redis::Client::open(url) else {
            return None;
        };
        client.get_multiplexed_async_connection().await.ok()
    }

    fn ss_node(host: &str) -> SubscriptionProxy {
        SubscriptionProxy::Shadowsocks {
            host: host.into(),
            port: 8388,
            method: "aes-256-gcm".into(),
            password: "mypassword".into(),
            plugin: None,
            plugin_opts: None,
        }
    }

    #[tokio::test]
    async fn test_reconcile_removes_non_kept_members() {
        let Some(mut conn) = test_redis_conn_db(9).await else {
            eprintln!("skipping test_reconcile_removes_non_kept_members: no local Redis");
            return;
        };
        let _: () = redis::cmd("FLUSHDB").query_async(&mut conn).await.unwrap();
        let store = PendingStore::new(conn.clone());

        let a = ss_node("a.example.com");
        let b = ss_node("b.example.com");
        let c = ss_node("c.example.com");
        store
            .store_batch(&[a.clone(), b.clone(), c.clone()])
            .await
            .unwrap();
        assert_eq!(store.count_pending("ss").await.unwrap(), 3);

        // Keep only B's logical node; A and C must be reclaimed.
        let keep: HashSet<String> = [b.dedup_key()].into_iter().collect();
        let removed = store.reconcile("ss", &keep).await.unwrap();
        assert_eq!(removed, 2);

        let remaining = store.all_pending("ss").await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].dedup_key(), b.dedup_key());

        let _: () = redis::cmd("FLUSHDB").query_async(&mut conn).await.unwrap();
    }

    #[test]
    fn test_subscription_proxy_serialization_roundtrip() {
        let sub = SubscriptionProxy::Shadowsocks {
            host: "5.6.7.8".into(),
            port: 8388,
            method: "aes-256-gcm".into(),
            password: "mypassword".into(),
            plugin: Some("obfs-local".into()),
            plugin_opts: None,
        };

        let json = serde_json::to_string(&sub).unwrap();
        let decoded: SubscriptionProxy = serde_json::from_str(&json).unwrap();

        // Verify roundtrip via protocol label (easier than matching all fields)
        assert_eq!(decoded.protocol_label(), "ss");
        assert_eq!(decoded.host(), Some("5.6.7.8"));
        assert_eq!(decoded.port(), Some(8388));

        // Also test Basic roundtrip
        let basic = SubscriptionProxy::Basic {
            host: "1.2.3.4".into(),
            port: 1080,
            protocol: Protocol::Socks5,
            username: None,
            password: None,
        };
        let json = serde_json::to_string(&basic).unwrap();
        let decoded: SubscriptionProxy = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.protocol_label(), "basic");
        assert_eq!(decoded.host(), Some("1.2.3.4"));
        assert_eq!(decoded.port(), Some(1080));

        let vless = SubscriptionProxy::Vless {
            host: "vless.example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
            encryption: "none".into(),
            flow: Some("xtls-rprx-vision".into()),
            network: "tcp".into(),
            security: Some("reality".into()),
            sni: Some("www.microsoft.com".into()),
            host_header: None,
            path: None,
            service_name: None,
            fingerprint: Some("chrome".into()),
            public_key: Some("pub-key".into()),
            short_id: Some("abcd".into()),
            spider_x: Some("/".into()),
        };
        let json = serde_json::to_string(&vless).unwrap();
        let decoded: SubscriptionProxy = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.protocol_label(), "vless");
        assert_eq!(decoded.host(), Some("vless.example.com"));
        assert_eq!(decoded.port(), Some(443));
    }
}
