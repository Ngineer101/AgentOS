//! Host status, handshake, and shared identifier parameters.

use super::agent::AgentStatus;
use crate::methods::Capability;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Host
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Prerequisite {
    pub name: String,
    pub present: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SandboxHealth {
    /// `bubblewrap` or `seatbelt`.
    pub backend: String,
    pub ok: bool,
    pub prerequisites: Vec<Prerequisite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct RelayStatus {
    pub configured: bool,
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostInfo {
    pub host_id: String,
    pub version: String,
    pub os: String,
    pub protocol_version: u32,
    pub agents: Vec<AgentStatus>,
    pub sandbox: SandboxHealth,
    pub relay: RelayStatus,
}


// ---------------------------------------------------------------------------
// Method params and results
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HelloParams {
    pub protocol_version: u32,
    #[serde(default)]
    pub client_name: Option<String>,
    #[serde(default)]
    pub client_version: Option<String>,
    /// The client acknowledges every `session.delta` with a
    /// `session.delta_ack` notification (protocol 33). The host then keeps at
    /// most one batch of streaming text in flight per session and merges
    /// what arrives meanwhile, so a slow link shows current text instead of
    /// falling behind.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delta_ack: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HelloResult {
    pub host_id: String,
    pub host_version: String,
    pub protocol_version: u32,
    pub capabilities: Vec<Capability>,
    /// Set when the connection comes from a paired device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
}


#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IdParams {
    #[serde(
        alias = "workspace_id",
        alias = "session_id",
        alias = "connector_id",
        alias = "skill_id",
        alias = "device_id",
        alias = "profile_id"
    )]
    pub id: String,
}

