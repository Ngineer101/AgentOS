//! Signed host release updater (`host.update_status`, `host.update_check`,
//! `host.update_apply`, and `host.update_changed`).
//!
//! Security boundary:
//! - Clients (including paired remote desktops and phones) never supply a URL,
//!   archive, or downgrade target.
//! - The host always fetches from its compiled-in repository (`ReleaseSource`),
//!   verifies the tag-bound Ed25519 signature over `SHA256SUMS.txt` against
//!   `RELEASE_SIGNING_PUBLIC_KEY`, requires strict semver progress
//!   (`latest > current`), and checks the tarball's SHA-256 before extracting.

use crate::bus::{Bus, BusMsg};
use crate::ctx::Ctx;
use crate::host::Host;
use crate::util::now_ms;
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::{HostUpdateStatus, UpdatePhase, UpdateProgress};
use agenthost_updater::{
    active_public_key, build_http_client, check_self_update_capability, current_target,
    dev_updates_allowed, download_verified_asset, fetch_latest_release, host_asset_name,
    install_host_archive, is_newer, probe_cli_version, ReleaseSource, VerifiedRelease,
};
use anyhow::{anyhow, bail, Result};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// Passive background check cadence for release builds.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Wait briefly after startup before the first background check.
const INITIAL_CHECK_DELAY: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Inner {
    phase: UpdatePhase,
    latest: Option<VerifiedRelease>,
    progress: Option<UpdateProgress>,
    error: Option<String>,
    checked_at: Option<i64>,
    cli_version: Option<String>,
}

pub struct HostUpdater {
    ctx: Arc<Ctx>,
    bus: Bus,
    current_version: String,
    is_release: bool,
    daemon_exe: PathBuf,
    source: ReleaseSource,
    inner: Mutex<Inner>,
    restart_notify: Notify,
}

impl HostUpdater {
    pub fn new(ctx: Arc<Ctx>) -> Arc<Self> {
        let daemon_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("agenthostd"));
        let cli_version = probe_cli_version(&daemon_exe);
        Arc::new(Self {
            bus: ctx.bus.clone(),
            ctx,
            current_version: crate::BUILD_VERSION.to_string(),
            is_release: crate::IS_RELEASE,
            daemon_exe,
            source: ReleaseSource::default_or_env(),
            inner: Mutex::new(Inner {
                cli_version,
                ..Inner::default()
            }),
            restart_notify: Notify::new(),
        })
    }

    /// Spawn a gentle periodic check task on release builds (silent on dev builds).
    pub fn spawn(self: &Arc<Self>, host: Arc<Host>) {
        if (!self.is_release && !dev_updates_allowed()) || active_public_key().is_none() {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(INITIAL_CHECK_DELAY).await;
            loop {
                if me.ctx.is_stopping() {
                    break;
                }
                if let Err(e) = me.check_now(&host).await {
                    tracing::debug!("background release check failed: {e:#}");
                }
                tokio::time::sleep(CHECK_EVERY).await;
            }
        });
    }

    /// Completes once a verified update has been installed and the daemon
    /// should perform graceful shutdown and restart into the new binary.
    pub async fn restart_requested(&self) {
        self.restart_notify.notified().await;
    }

    fn install_dir(&self) -> PathBuf {
        self.daemon_exe
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn can_update_check(&self) -> std::result::Result<(), String> {
        check_self_update_capability(self.is_release, &self.install_dir())
    }

    pub fn status(&self, host: &Host) -> HostUpdateStatus {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let (can_update, cannot_update_reason) = match self.can_update_check() {
            Ok(()) => (true, None),
            Err(reason) => (false, Some(reason)),
        };
        let latest_version = g.latest.as_ref().map(|r| r.version.clone());
        let update_available = latest_version
            .as_deref()
            .is_some_and(|v| is_newer(v, &self.current_version));
        let release_url = g.latest.as_ref().map(|r| r.release_url.clone());

        let active_sessions = host.sessions.live_count() as u32;
        let active_terminals = host.terminals.list().len() as u32;
        let active_browsers = host
            .browsers
            .list()
            .browsers
            .iter()
            .map(|b| b.tabs.len())
            .sum::<usize>() as u32;
        let tools_revision =
            crate::tools_manifest::load_state(&self.ctx.cfg.tools_dir).map(|s| s.revision);

        HostUpdateStatus {
            current_version: self.current_version.clone(),
            latest_version,
            update_available,
            release_url,
            can_update,
            cannot_update_reason,
            phase: g.phase,
            progress: g.progress.clone(),
            error: g.error.clone(),
            checked_at: g.checked_at,
            active_sessions,
            active_terminals,
            active_browsers,
            cli_version: g.cli_version.clone(),
            tools_revision,
        }
    }

    fn publish(&self, host: &Host) {
        self.bus.publish(BusMsg::HostUpdateChanged(self.status(host)));
    }

    /// Fetch and verify the latest signed release right now.
    pub async fn check_now(&self, host: &Host) -> Result<HostUpdateStatus> {
        let Some(pubkey) = active_public_key() else {
            return Ok(self.status(host));
        };
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.phase.is_busy() {
                drop(g);
                return Ok(self.status(host));
            }
            g.phase = UpdatePhase::Checking;
            g.error = None;
            g.progress = None;
        }
        self.publish(host);

        let client = build_http_client(&format!("agenthostd/{}", self.current_version))?;
        let res = fetch_latest_release(&client, &self.source, &pubkey).await;

        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.checked_at = Some(now_ms());
            g.cli_version = probe_cli_version(&self.daemon_exe);
            match res {
                Ok(rel) => {
                    g.latest = Some(rel);
                    g.phase = UpdatePhase::Idle;
                    g.error = None;
                }
                Err(e) => {
                    g.phase = UpdatePhase::Failed;
                    g.error = Some(format!("{e:#}"));
                }
            }
        }
        let st = self.status(host);
        self.bus.publish(BusMsg::HostUpdateChanged(st.clone()));
        Ok(st)
    }

    /// Trigger a signed update of `agenthostd` + `agenthost` and schedule a
    /// graceful restart once installed. Returns immediately with the updated
    /// status; progress streams via `host.update_changed`.
    pub fn apply(self: &Arc<Self>, host: Arc<Host>) -> Result<HostUpdateStatus, RpcError> {
        if let Err(reason) = self.can_update_check() {
            return Err(RpcError::invalid_state(format!(
                "this host cannot self-update: {reason}"
            )));
        }
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(
                g.phase,
                UpdatePhase::Downloading
                    | UpdatePhase::Verifying
                    | UpdatePhase::Installing
                    | UpdatePhase::Restarting
            ) {
                drop(g);
                return Ok(self.status(&host));
            }
            g.phase = UpdatePhase::Checking;
            g.error = None;
            g.progress = None;
        }
        self.publish(&host);

        let me = self.clone();
        let h = host.clone();
        tokio::spawn(async move {
            if let Err(e) = me.run_apply(&h).await {
                tracing::error!("host update failed: {e:#}");
                {
                    let mut g = me.inner.lock().unwrap_or_else(|e| e.into_inner());
                    g.phase = UpdatePhase::Failed;
                    g.progress = None;
                    g.error = Some(format!("{e:#}"));
                }
                me.publish(&h);
            }
        });

        Ok(self.status(&host))
    }

    async fn run_apply(&self, host: &Host) -> Result<()> {
        let pubkey = active_public_key()
            .ok_or_else(|| anyhow!("release signing public key is not configured"))?;
        let target =
            current_target().ok_or_else(|| anyhow!("no prebuilt release for this platform"))?;
        let client = build_http_client(&format!("agenthostd/{}", self.current_version))?;

        let rel = fetch_latest_release(&client, &self.source, &pubkey).await?;
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.checked_at = Some(now_ms());
            g.latest = Some(rel.clone());
        }

        if !is_newer(&rel.version, &self.current_version) {
            {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.phase = UpdatePhase::Idle;
                g.progress = None;
                g.error = None;
            }
            self.publish(host);
            return Ok(());
        }

        let asset_name = host_asset_name(&rel.tag, target);
        if !rel.assets.contains_key(&asset_name) {
            bail!(
                "release {} does not include {asset_name}",
                rel.tag
            );
        }

        let updates_dir = self.ctx.cfg.data_dir.join("updates");
        std::fs::create_dir_all(&updates_dir)?;
        let archive_path = updates_dir.join(&asset_name);

        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.phase = UpdatePhase::Downloading;
            g.progress = Some(UpdateProgress {
                downloaded_bytes: 0,
                total_bytes: None,
            });
        }
        self.publish(host);

        let mut last_emit = Instant::now();
        let mut last_bytes: u64 = 0;
        let dl_res = download_verified_asset(
            &client,
            &self.source,
            &rel,
            &asset_name,
            &archive_path,
            |downloaded, total| {
                let should_emit = downloaded == 0
                    || total.is_some_and(|t| downloaded >= t)
                    || last_emit.elapsed() >= Duration::from_millis(150)
                    || downloaded.saturating_sub(last_bytes) >= 256 * 1024;
                if should_emit {
                    last_emit = Instant::now();
                    last_bytes = downloaded;
                    {
                        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        g.progress = Some(UpdateProgress {
                            downloaded_bytes: downloaded,
                            total_bytes: total,
                        });
                    }
                    self.publish(host);
                }
            },
        )
        .await;

        if let Err(e) = dl_res {
            let _ = std::fs::remove_file(&archive_path);
            return Err(e);
        }

        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.phase = UpdatePhase::Installing;
            g.progress = None;
        }
        self.publish(host);

        let bin_dir = self.install_dir();
        let archive_clone = archive_path.clone();
        let bin_dir_clone = bin_dir.clone();
        let install_res = tokio::task::spawn_blocking(move || {
            install_host_archive(&archive_clone, &bin_dir_clone)
        })
        .await?;
        let _ = std::fs::remove_file(&archive_path);
        install_res?;

        // Best-effort refresh of signed tools.json adapters (non-fatal if offline).
        let new_daemon = bin_dir.join("agenthostd");
        let data_dir = self.ctx.cfg.data_dir.clone();
        let _ = tokio::time::timeout(
            Duration::from_secs(45),
            tokio::process::Command::new(&new_daemon)
                .arg("--data-dir")
                .arg(&data_dir)
                .arg("update-tools")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status(),
        )
        .await;

        self.ctx.audit.log(
            "host.updated",
            serde_json::json!({
                "from": self.current_version,
                "to": rel.version,
            }),
        );

        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.phase = UpdatePhase::Restarting;
            g.progress = None;
            g.error = None;
        }
        self.publish(host);

        // Give connected clients (including remote relay clients) a moment to receive
        // the `restarting` status before the socket/tunnel tears down.
        tokio::time::sleep(Duration::from_millis(450)).await;
        self.restart_notify.notify_waiters();
        Ok(())
    }
}
