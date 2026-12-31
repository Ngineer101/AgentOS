//! Signed host update status and progress types (protocol 38).

use serde::{Deserialize, Serialize};

/// Lifecycle phase of the host's signed release updater.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePhase {
    #[default]
    Idle,
    Checking,
    Downloading,
    Verifying,
    Installing,
    Restarting,
    Failed,
}

impl UpdatePhase {
    pub fn is_busy(self) -> bool {
        matches!(
            self,
            Self::Checking
                | Self::Downloading
                | Self::Verifying
                | Self::Installing
                | Self::Restarting
        )
    }
}

/// Byte progress while downloading a release archive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateProgress {
    pub downloaded_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
}

/// Current host update state, versions, and active-work counters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostUpdateStatus {
    /// Version of the running `agenthostd` binary (e.g. "0.2.0").
    pub current_version: String,
    /// Latest verified signed release version, once checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    /// True when `latest_version` is strictly newer than `current_version`.
    pub update_available: bool,
    /// Release page URL for `latest_version`, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_url: Option<String>,
    /// Whether this host build and install layout can self-update.
    pub can_update: bool,
    /// Human-readable reason when `can_update` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cannot_update_reason: Option<String>,
    /// Current phase of the updater.
    pub phase: UpdatePhase,
    /// Download progress while `phase == Downloading`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<UpdateProgress>,
    /// Most recent check or apply error, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Unix epoch milliseconds of the last completed release check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    /// Live agent sessions that would pause and resume across a host restart.
    pub active_sessions: u32,
    /// Open host terminals that would close across a host restart.
    pub active_terminals: u32,
    /// Open workspace browser tabs that would close across a host restart.
    pub active_browsers: u32,
    /// Version of the `agenthost` CLI next to `agenthostd`, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_version: Option<String>,
    /// Installed `tools.json` signed adapter manifest revision, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_revision: Option<u64>,
}
