//! WARP instance orchestration via the Docker API.
//!
//! The orchestrator registers WARP devices (when no persisted account exists),
//! generates a sing-box config per instance, and ensures a `warp-<id>` container
//! is running for each desired instance. Container identity is tracked with
//! labels (`managed-by=proxy-pool`, `warp-instance-id=<id>`), and a periodic
//! reconcile pass removes surplus containers and creates missing ones.
//!
//! Docker availability is gracefully degraded: if the socket is unavailable the
//! orchestrator reports `is_available() == false` and the reconcile loop is
//! skipped, so proxy-pool keeps running without WARP orchestration.

use crate::config::WarpAutoRegisterConfig;
use crate::models::WarpInstance;
use crate::warp::account::WarpAccount;
use crate::warp::{config_gen, register};
use bollard::Docker;
use bollard::container::{
    Config, CreateContainerOptions, ListContainersOptions, RemoveContainerOptions,
    StartContainerOptions,
};
use bollard::models::{ContainerSummary, HostConfig, RestartPolicy, RestartPolicyNameEnum};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use thiserror::Error;
use tokio::sync::RwLock;

// ---------------------------------------------------------------------------
// Pure logic helpers (unit-testable, no Docker dependency)
// ---------------------------------------------------------------------------

/// SOCKS5 listen port for instance `id` (1-based, increments from `socks5_port_start`).
pub fn socks5_port_for(id: u32, start: u16) -> u16 {
    start.saturating_add((id - 1) as u16)
}

/// Container name for instance `id`.
pub fn container_name_for(id: u32) -> String {
    format!("warp-{id}")
}

/// Config file path: `<config_dir>/warp-<id>.json`.
pub fn config_path_for(config_dir: &str, id: u32) -> std::path::PathBuf {
    std::path::Path::new(config_dir).join(format!("warp-{id}.json"))
}

/// Compute the reconcile diff: which managed ids to remove and which desired ids to create.
///
/// `existing` = currently running managed container ids (sorted asc). `desired_count` = desired
/// instance count. Returns `(to_remove, to_create)`.
pub fn reconcile_diff(existing: &[u32], desired_count: u32) -> (Vec<u32>, Vec<u32>) {
    let desired: Vec<u32> = (1..=desired_count).collect();
    let to_create: Vec<u32> = desired
        .iter()
        .filter(|d| !existing.contains(d))
        .copied()
        .collect();
    let to_remove: Vec<u32> = existing
        .iter()
        .filter(|e| !desired.contains(e))
        .copied()
        .collect();
    (to_remove, to_create)
}

/// The management label key/value used to identify proxy-pool-managed WARP containers.
pub const MANAGED_LABEL_KEY: &str = "managed-by";
pub const MANAGED_LABEL_VALUE: &str = "proxy-pool";
pub const WARP_INSTANCE_LABEL_KEY: &str = "warp-instance-id";

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

/// Errors that can occur while orchestrating a WARP instance.
#[derive(Debug, Error)]
pub enum WarpOrchestratorError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("register error: {0}")]
    Register(#[from] super::register::WarpRegisterError),
    #[error("config gen error: {0}")]
    ConfigGen(#[from] super::config_gen::WarpConfigError),
    #[error("docker error: {0}")]
    Docker(String),
}

// ---------------------------------------------------------------------------
// Orchestrator
// ---------------------------------------------------------------------------

/// Drives WARP container lifecycle: register → config → container ensure.
pub struct WarpOrchestrator {
    /// `None` when the Docker socket is unavailable (orchestration disabled).
    docker: Option<Docker>,
    cfg: WarpAutoRegisterConfig,
    http: reqwest::Client,
    instances: Arc<RwLock<Vec<WarpInstance>>>,
    /// Ids with a re-registration already in flight, to dedupe spawns.
    re_register_inflight: Arc<std::sync::Mutex<HashSet<u32>>>,
}

impl WarpOrchestrator {
    /// Try to connect to the Docker socket. On failure returns an orchestrator
    /// with `docker = None` (proxy-pool stays up without WARP orchestration).
    pub async fn new(
        cfg: WarpAutoRegisterConfig,
        http: reqwest::Client,
        instances: Arc<RwLock<Vec<WarpInstance>>>,
    ) -> Self {
        let docker = match Docker::connect_with_defaults() {
            Ok(d) => Some(d),
            Err(e) => {
                tracing::warn!(
                    "WARP orchestrator: docker socket unavailable, orchestration disabled: {e}"
                );
                None
            }
        };
        Self {
            docker,
            cfg,
            http,
            instances,
            re_register_inflight: Arc::new(std::sync::Mutex::new(HashSet::new())),
        }
    }

    /// Whether docker orchestration is available.
    pub fn is_available(&self) -> bool {
        self.docker.is_some()
    }

    /// List ids of currently managed containers (`managed-by=proxy-pool`), sorted ascending.
    /// Returns an empty vec when docker is unavailable or listing fails.
    async fn list_managed_containers(&self) -> Vec<u32> {
        let Some(docker) = &self.docker else {
            return Vec::new();
        };
        let mut filters = HashMap::new();
        filters.insert(
            "label".to_string(),
            vec![format!("{MANAGED_LABEL_KEY}={MANAGED_LABEL_VALUE}")],
        );
        let options = Some(ListContainersOptions {
            all: true,
            limit: None,
            size: false,
            filters,
        });
        let containers: Vec<ContainerSummary> = match docker.list_containers(options).await {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!("WARP orchestrator: list_containers failed: {e}");
                return Vec::new();
            }
        };
        let mut ids: Vec<u32> = containers
            .iter()
            .filter_map(|c| {
                c.labels
                    .as_ref()?
                    .get(WARP_INSTANCE_LABEL_KEY)?
                    .parse()
                    .ok()
            })
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Ensure a WARP instance `id` is registered, configured, and running.
    ///
    /// 1. Load the persisted account; if missing, register a new device and persist it.
    /// 2. Generate the sing-box config and atomically write it to disk.
    /// 3. (Docker available) remove any existing same-name container, then create + start.
    /// 4. Upsert the instance into the shared `instances` list.
    async fn ensure_instance(&self, id: u32) -> Result<(), WarpOrchestratorError> {
        let account = match WarpAccount::load(Path::new(&self.cfg.accounts_dir), id)? {
            Some(a) => a,
            None => {
                let a = register::register(&self.http, id, "").await?;
                a.save(Path::new(&self.cfg.accounts_dir))?;
                a
            }
        };

        let port = socks5_port_for(id, self.cfg.socks5_port_start);
        let config = config_gen::generate_singbox_config(&account, port, &self.cfg)?;
        let cfg_path = config_path_for(&self.cfg.config_dir, id);
        atomic_write(&cfg_path, &config)?;

        if let Some(docker) = &self.docker {
            let name = container_name_for(id);
            // Remove any existing same-name container first (force; not-found ignored).
            // This keeps the ensure path identical to reconcile-driven recreation.
            let _ = docker
                .remove_container(
                    &name,
                    Some(RemoveContainerOptions {
                        force: true,
                        ..Default::default()
                    }),
                )
                .await;

            let options = Some(CreateContainerOptions {
                name: name.clone(),
                platform: None,
            });
            let host_config = HostConfig {
                binds: Some(vec![format!(
                    "{}:/etc/sing-box/config.json:ro",
                    cfg_path.display()
                )]),
                restart_policy: Some(RestartPolicy {
                    name: Some(RestartPolicyNameEnum::UNLESS_STOPPED),
                    maximum_retry_count: None,
                }),
                cap_add: Some(vec!["NET_ADMIN".to_string()]),
                sysctls: Some(HashMap::from([(
                    "net.ipv6.conf.all.disable_ipv6".to_string(),
                    "0".to_string(),
                )])),
                network_mode: if self.cfg.network.is_empty() {
                    None
                } else {
                    Some(self.cfg.network.clone())
                },
                ..Default::default()
            };
            let container_config = Config {
                image: Some(self.cfg.image.clone()),
                cmd: Some(vec![
                    "run".to_string(),
                    "-c".to_string(),
                    "/etc/sing-box/config.json".to_string(),
                ]),
                // Entrypoint left to the image default (["sing-box"]).
                entrypoint: None,
                labels: Some(HashMap::from([
                    (
                        MANAGED_LABEL_KEY.to_string(),
                        MANAGED_LABEL_VALUE.to_string(),
                    ),
                    (WARP_INSTANCE_LABEL_KEY.to_string(), id.to_string()),
                ])),
                host_config: Some(host_config),
                ..Default::default()
            };
            docker
                .create_container(options, container_config)
                .await
                .map_err(|e| WarpOrchestratorError::Docker(e.to_string()))?;
            docker
                .start_container(&name, None::<StartContainerOptions<String>>)
                .await
                .map_err(|e| WarpOrchestratorError::Docker(e.to_string()))?;
        }

        upsert_instance(&self.instances, id, port, Some(account.registered_at)).await;
        Ok(())
    }

    /// One reconcile pass: remove surplus managed containers, create missing instances.
    pub async fn reconcile_once(&self) {
        if !self.is_available() {
            return;
        }
        let existing = self.list_managed_containers().await;
        let (to_remove, to_create) = reconcile_diff(&existing, self.cfg.instances);
        for id in &to_remove {
            if let Some(docker) = &self.docker {
                let _ = docker
                    .remove_container(
                        &container_name_for(*id),
                        Some(RemoveContainerOptions {
                            force: true,
                            ..Default::default()
                        }),
                    )
                    .await;
            }
            remove_instance(&self.instances, *id).await;
        }
        for id in to_create {
            if let Err(e) = self.ensure_instance(id).await {
                tracing::error!("WARP ensure_instance id={id} failed: {e}");
            }
        }
    }

    /// Main reconcile loop. Runs an immediate pass, then repeats on the configured interval
    /// until the shutdown watch channel fires.
    pub async fn run(self: Arc<Self>, mut shutdown_rx: tokio::sync::watch::Receiver<bool>) {
        if !self.is_available() {
            tracing::warn!("WARP orchestrator disabled (no docker); skipping reconcile loop");
            return;
        }
        // First reconcile immediately.
        self.reconcile_once().await;
        let interval = std::time::Duration::from_secs(self.cfg.reconcile_interval_sec);
        loop {
            tokio::select! {
                _ = tokio::time::sleep(interval) => self.reconcile_once().await,
                _ = shutdown_rx.changed() => {
                    tracing::info!("WARP orchestrator shutting down");
                    return;
                }
            }
        }
    }

    /// Drop the persisted account for `id` and recreate the instance (new registration).
    pub async fn re_register(&self, id: u32) -> Result<(), WarpOrchestratorError> {
        let p = WarpAccount::path_for(Path::new(&self.cfg.accounts_dir), id);
        let _ = std::fs::remove_file(&p);
        self.ensure_instance(id).await
    }

    /// Trigger an async re-registration of instance `id` without blocking the caller.
    /// Deduplicates via an in-flight set: if a re-register is already running for this
    /// id, this is a no-op.
    pub fn spawn_re_register(self: &Arc<Self>, id: u32) {
        {
            let mut guard = match self.re_register_inflight.lock() {
                Ok(g) => g,
                Err(_) => {
                    tracing::warn!("warp re_register lock poisoned");
                    return;
                }
            };
            if !guard.insert(id) {
                // already in-flight
                return;
            }
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            tracing::info!(warp_instance_id = id, "re-register triggered");
            match this.re_register(id).await {
                Ok(()) => tracing::info!(warp_instance_id = id, "re-register succeeded"),
                Err(e) => tracing::error!(warp_instance_id = id, "re-register failed: {e}"),
            }
            // 清除 in-flight 标记(无论成败)
            if let Ok(mut g) = this.re_register_inflight.lock() {
                g.remove(&id);
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Shared instances helpers
// ---------------------------------------------------------------------------

/// Upsert `id` into the shared instances list, resetting health/fail_streak.
async fn upsert_instance(
    instances: &Arc<RwLock<Vec<WarpInstance>>>,
    id: u32,
    port: u16,
    registered_at: Option<DateTime<Utc>>,
) {
    let host = container_name_for(id);
    let mut v = instances.write().await;
    if let Some(slot) = v.iter_mut().find(|i| i.id == id) {
        slot.socks5_host = host;
        slot.socks5_port = port;
        slot.healthy = true;
        slot.fail_streak = 0;
        // A re-register rotates the account, so always overwrite with the fresh one.
        slot.registered_at = registered_at;
    } else {
        let mut inst = WarpInstance::new(id, host, port);
        inst.registered_at = registered_at;
        v.push(inst);
    }
}

/// Remove `id` from the shared instances list, if present.
async fn remove_instance(instances: &Arc<RwLock<Vec<WarpInstance>>>, id: u32) {
    let mut v = instances.write().await;
    v.retain(|i| i.id != id);
}

// ---------------------------------------------------------------------------
// Private helpers
// ---------------------------------------------------------------------------

/// Atomically write `content` to `path` (temp + rename). On Windows, rename over an
/// existing file fails, so the destination is removed first.
fn atomic_write(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, content)?;
    let _ = std::fs::remove_file(path);
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socks5_port_for_increments_from_start() {
        assert_eq!(socks5_port_for(1, 9091), 9091);
        assert_eq!(socks5_port_for(3, 9091), 9093);
    }

    #[test]
    fn container_name_matches_id() {
        assert_eq!(container_name_for(2), "warp-2");
    }

    #[test]
    fn config_path_contains_instance_file() {
        let path = config_path_for("deploy/warp/configs", 1);
        assert_eq!(path.file_name().unwrap(), "warp-1.json");
        assert!(path.to_string_lossy().ends_with("warp-1.json"));
    }

    #[test]
    fn reconcile_diff_from_empty() {
        assert_eq!(reconcile_diff(&[], 1), (vec![], vec![1]));
    }

    #[test]
    fn reconcile_diff_removes_surplus() {
        assert_eq!(reconcile_diff(&[1, 2, 3], 2), (vec![3], vec![]));
    }

    #[test]
    fn reconcile_diff_creates_missing_keeps_desired_existing() {
        // id 2 is within the desired range [1..=3], so it is kept, not removed.
        assert_eq!(reconcile_diff(&[2], 3), (vec![], vec![1, 3]));
    }

    #[test]
    fn reconcile_diff_no_change() {
        assert_eq!(reconcile_diff(&[1, 2], 2), (vec![], vec![]));
    }

    #[tokio::test]
    async fn warp_orchestrator_new_without_docker_is_unavailable() {
        // Direct struct construction bypasses the real docker connection, exercising
        // the graceful-degrade path (docker = None).
        let orchestrator = WarpOrchestrator {
            docker: None,
            cfg: WarpAutoRegisterConfig::default(),
            http: reqwest::Client::new(),
            instances: Arc::new(RwLock::new(Vec::new())),
            re_register_inflight: Arc::new(std::sync::Mutex::new(HashSet::new())),
        };
        assert!(!orchestrator.is_available());
        // Must return immediately without panicking.
        orchestrator.reconcile_once().await;
    }

    #[tokio::test]
    async fn upsert_instance_then_remove() {
        let instances: Arc<RwLock<Vec<WarpInstance>>> = Arc::new(RwLock::new(Vec::new()));

        upsert_instance(&instances, 1, 9091, Some(Utc::now())).await;
        {
            let v = instances.read().await;
            assert_eq!(v.len(), 1);
            assert_eq!(v[0].id, 1);
            assert_eq!(v[0].socks5_host, "warp-1");
            assert_eq!(v[0].socks5_port, 9091);
            assert!(v[0].healthy);
            assert_eq!(v[0].fail_streak, 0);
            assert!(v[0].registered_at.is_some());
        }

        // Re-upsert updates the existing slot in place (and overwrites registered_at).
        upsert_instance(&instances, 1, 9092, Some(Utc::now())).await;
        {
            let v = instances.read().await;
            assert_eq!(v.len(), 1);
            assert_eq!(v[0].socks5_port, 9092);
            assert!(v[0].registered_at.is_some());
        }

        remove_instance(&instances, 1).await;
        {
            let v = instances.read().await;
            assert_eq!(v.len(), 0);
        }
    }
}
