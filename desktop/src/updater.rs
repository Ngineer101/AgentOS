//! Desktop app self-updater: checks GitHub Releases for signed updates,
//! downloads and verifies `agenthost-desktop` / `AgentOS.app`, and stages
//! atomic replacement + relaunch independently of any local `agenthostd`.

use agenthost_proto::{UpdatePhase, UpdateProgress};
use agenthost_updater::{
    active_public_key, build_http_client, check_self_update_capability, current_target,
    desktop_asset_name, desktop_install_dir, dev_updates_allowed, download_verified_asset,
    fetch_latest_release, install_desktop_archive, is_newer, launch_desktop_relaunch,
    ReleaseSource,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Build version stamped by `scripts/release.sh` (or `CARGO_PKG_VERSION` for dev builds).
pub const BUILD_VERSION: &str = env!("AGENTHOST_BUILD_VERSION");
/// True when built with `AGENTHOST_RELEASE_VERSION` set.
pub const IS_RELEASE: bool = matches!(env!("AGENTHOST_IS_RELEASE").as_bytes(), b"1");

/// Background check cadence for release builds.
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Wait briefly after startup before the first passive check.
pub const INITIAL_CHECK_DELAY: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopUpdateStatus {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub can_update: bool,
    pub cannot_update_reason: Option<String>,
    pub phase: UpdatePhase,
    pub progress: Option<UpdateProgress>,
    pub error: Option<String>,
}

impl Default for DesktopUpdateStatus {
    fn default() -> Self {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("agenthost-desktop"));
        let install_dir = desktop_install_dir(&exe).unwrap_or_else(|| PathBuf::from("."));
        let (can_update, cannot_update_reason) = match check_self_update_capability(IS_RELEASE, &install_dir) {
            Ok(()) => (true, None),
            Err(reason) => (false, Some(reason)),
        };
        Self {
            current_version: BUILD_VERSION.to_string(),
            latest_version: None,
            update_available: false,
            release_url: None,
            can_update,
            cannot_update_reason,
            phase: UpdatePhase::Idle,
            progress: None,
            error: None,
        }
    }
}

pub fn passive_checks_enabled() -> bool {
    (IS_RELEASE || dev_updates_allowed()) && active_public_key().is_some()
}

/// Check GitHub Releases for a newer signed desktop release.
pub async fn check_now() -> DesktopUpdateStatus {
    let mut st = DesktopUpdateStatus::default();
    let Some(pubkey) = active_public_key() else {
        return st;
    };
    let source = ReleaseSource::default_or_env();
    let client = match build_http_client(&format!("agenthost-desktop/{BUILD_VERSION}")) {
        Ok(c) => c,
        Err(e) => {
            st.phase = UpdatePhase::Failed;
            st.error = Some(format!("{e:#}"));
            return st;
        }
    };
    match fetch_latest_release(&client, &source, &pubkey).await {
        Ok(rel) => {
            st.update_available = is_newer(&rel.version, &st.current_version);
            st.latest_version = Some(rel.version);
            st.release_url = Some(rel.release_url);
            st.phase = UpdatePhase::Idle;
            st.error = None;
        }
        Err(e) => {
            st.phase = UpdatePhase::Failed;
            st.error = Some(format!("{e:#}"));
        }
    }
    st
}

/// Download, verify, install/stage, and spawn relaunch for the latest signed
/// desktop release. Calls `emit` with intermediate status snapshots.
/// Returns `Ok(true)` if a relaunch was spawned and the caller should exit now,
/// or `Ok(false)` if already up to date.
pub async fn apply_now<F>(mut emit: F) -> Result<bool, String>
where
    F: FnMut(DesktopUpdateStatus),
{
    let mut st = DesktopUpdateStatus::default();
    if !st.can_update {
        return Err(format!(
            "this desktop app cannot self-update: {}",
            st.cannot_update_reason
                .as_deref()
                .unwrap_or("unsupported install")
        ));
    }
    let pubkey = active_public_key()
        .ok_or_else(|| "release signing public key is not configured".to_string())?;
    let target = current_target()
        .ok_or_else(|| "no prebuilt desktop release for this OS/architecture".to_string())?;
    let current_exe = std::env::current_exe().map_err(|e| format!("locate executable: {e}"))?;

    st.phase = UpdatePhase::Checking;
    st.error = None;
    st.progress = None;
    emit(st.clone());

    let source = ReleaseSource::default_or_env();
    let client = build_http_client(&format!("agenthost-desktop/{BUILD_VERSION}"))
        .map_err(|e| format!("{e:#}"))?;
    let rel = fetch_latest_release(&client, &source, &pubkey)
        .await
        .map_err(|e| format!("{e:#}"))?;

    st.latest_version = Some(rel.version.clone());
    st.release_url = Some(rel.release_url.clone());
    st.update_available = is_newer(&rel.version, &st.current_version);

    if !st.update_available {
        st.phase = UpdatePhase::Idle;
        emit(st);
        return Ok(false);
    }

    let asset_name = desktop_asset_name(&rel.tag, target);
    if !rel.assets.contains_key(&asset_name) {
        return Err(format!("release {} does not include {asset_name}", rel.tag));
    }

    let staging_root =
        std::env::temp_dir().join(format!("agentos-desktop-update-{}", std::process::id()));
    std::fs::create_dir_all(&staging_root).map_err(|e| format!("create staging dir: {e}"))?;
    let archive_path = staging_root.join(&asset_name);

    st.phase = UpdatePhase::Downloading;
    st.progress = Some(UpdateProgress {
        downloaded_bytes: 0,
        total_bytes: None,
    });
    emit(st.clone());

    let mut last_emit = Instant::now();
    let mut last_bytes: u64 = 0;
    let dl = download_verified_asset(
        &client,
        &source,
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
                st.progress = Some(UpdateProgress {
                    downloaded_bytes: downloaded,
                    total_bytes: total,
                });
                emit(st.clone());
            }
        },
    )
    .await;

    if let Err(e) = dl {
        let _ = std::fs::remove_dir_all(&staging_root);
        return Err(format!("{e:#}"));
    }

    st.phase = UpdatePhase::Installing;
    st.progress = None;
    emit(st.clone());

    let archive_clone = archive_path.clone();
    let exe_clone = current_exe.clone();
    let plan = tokio::task::spawn_blocking(move || install_desktop_archive(&archive_clone, &exe_clone))
        .await
        .map_err(|e| format!("install task failed: {e}"))?
        .map_err(|e| format!("{e:#}"))?;
    let _ = std::fs::remove_dir_all(&staging_root);

    st.phase = UpdatePhase::Restarting;
    emit(st);

    launch_desktop_relaunch(&plan).map_err(|e| format!("{e:#}"))?;
    Ok(true)
}
