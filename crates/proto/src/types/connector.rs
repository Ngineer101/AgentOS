//! MCP connectors, built-in tools, and approval policies.

use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------
// Connectors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorAuth {
    None,
    /// A static bearer token, stored in the keychain.
    Bearer,
    /// OAuth 2.1 per the MCP authorization spec; tokens in the keychain.
    Oauth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolPolicy {
    Auto,
    Ask,
    Disabled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConnectorTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub kind: ToolKind,
    /// Effective policy after per-tool and per-connector overrides.
    pub policy: ToolPolicy,
    /// Per-tool override, if one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_override: Option<ToolPolicy>,
    /// Serialized MCP schema size in bytes (protocol 31).
    #[serde(default)]
    pub schema_bytes: u64,
    /// Tokenized MCP schema size (`tiktoken o200k_base`, protocol 31).
    #[serde(default)]
    pub schema_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Connector {
    pub connector_id: String,
    pub name: String,
    pub url: String,
    pub auth: ConnectorAuth,
    pub enabled: bool,
    /// `ok`, `needs_sign_in`, `error`, `unknown`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_detail: Option<String>,
    /// Policy for write tools without a per-tool override (`ask` by default).
    pub write_policy: ToolPolicy,
    /// Policy for read tools without a per-tool override (`auto` by default).
    pub read_policy: ToolPolicy,
    pub tools: Vec<ConnectorTool>,
    pub created_at: i64,
    /// The service's icon as a `data:image/png;base64,…` URL, fetched by
    /// the host when the connector was added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// How this connector's tool schemas are delivered across harnesses (protocol 31).
    #[serde(default)]
    pub delivery_mode: crate::McpDeliveryMode,
    /// Combined enabled-tool schema bytes (protocol 31).
    #[serde(default)]
    pub schema_bytes: u64,
    /// Combined enabled-tool schema tokens (`tiktoken o200k_base`, protocol 31).
    #[serde(default)]
    pub schema_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConnectorSearchParams {
    pub query: String,
}

/// An MCP server found in the integrations.sh catalog.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConnectorSuggestion {
    /// "linear.app".
    pub domain: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The MCP endpoint, for `connector.add`.
    pub url: String,
    /// How it signs in: `oauth`, `none`, or what integrations.sh says
    /// (`api_key`, …; those can't be added here yet).
    pub auth: String,
    /// The icon as a `data:` URL, when the host could fetch it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}



pub fn connector_slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('_') {
            s.push('_');
        }
    }
    let s: String = s.trim_matches('_').chars().take(24).collect();
    let s = s.trim_end_matches('_').to_string();
    if s.is_empty() {
        "mcp".into()
    } else {
        s
    }
}

/// A name for a new connector at `host`: the service's name ("Sentry" for
/// `mcp.sentry.dev`), numbered when one by that name exists ("Sentry 2").
pub fn default_connector_name(host: &str, existing: &[&str]) -> String {
    let part = host
        .split('.')
        .find(|p| !matches!(*p, "mcp" | "www" | "api" | "app"))
        .unwrap_or("mcp");
    let mut base: String = part.to_string();
    if let Some(f) = base.get_mut(0..1) {
        f.make_ascii_uppercase();
    }
    let taken = |n: &str| existing.iter().any(|e| e.eq_ignore_ascii_case(n));
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|i| format!("{base} {i}"))
        .find(|n| !taken(n))
        .unwrap()
}


#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approve,
    Deny,
}


#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApprovalRespondParams {
    pub approval_id: String,
    pub decision: ApprovalDecision,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PendingApproval {
    pub approval_id: String,
    pub session_id: String,
    pub connector_id: String,
    pub connector_name: String,
    pub tool: String,
    pub arguments: Value,
    pub requested_at: i64,
    pub expires_at: i64,
    /// One line for the approval card, when the host has a clearer one than
    /// connector + tool ("Install agent-desktop 1.3.1 with npm, on this computer").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// One of the host's own tools (pushing, pull requests, installing,
/// running commands), and
/// whether it asks before it runs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BuiltinTool {
    /// "create_pull_request", "git_push", "install_tool", "run_command".
    pub name: String,
    pub title: String,
    pub description: String,
    /// `ask` or `auto`.
    pub policy: ToolPolicy,
    /// False for a tool that always asks (installing; a force-push always
    /// asks whatever this says).
    pub can_auto: bool,
    /// `run_command` only: the command prefixes that run without asking
    /// (`["gh", "pr", "edit"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed: Vec<Vec<String>>,
}

/// `builtin.set_policy`. For `run_command`, `command` names a prefix
/// (`["gh", "pr", "edit"]`, as an approval's `allow_rule` offers it):
/// `auto` lets it run without asking, `ask` asks again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BuiltinPolicyParams {
    pub name: String,
    pub policy: ToolPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
}

/// The `connector_id` of approvals for the host's own tools (installing a
/// command-line tool on the user's computer), not a configured connector.
pub const BUILTIN_CONNECTOR_ID: &str = "agenthost";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConnectorAddParams {
    pub url: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub auth: Option<ConnectorAuth>,
    /// For `bearer` auth. Goes straight to the keychain.
    #[serde(default)]
    pub token: Option<String>,
    /// Update harness-aware delivery mode (`auto`, `force_lazy`, `always_eager`, protocol 31).
    #[serde(default)]
    pub delivery_mode: Option<crate::McpDeliveryMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ConnectorUpdateParams {
    pub connector_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub write_policy: Option<ToolPolicy>,
    #[serde(default)]
    pub read_policy: Option<ToolPolicy>,
    /// Per-tool overrides; `null` clears an override.
    #[serde(default)]
    pub tool_policies: Option<std::collections::BTreeMap<String, Option<ToolPolicy>>>,
    #[serde(default)]
    pub token: Option<String>,
    /// Update harness-aware delivery mode (`auto`, `force_lazy`, `always_eager`, protocol 31).
    #[serde(default)]
    pub delivery_mode: Option<crate::McpDeliveryMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConnectorSignInResult {
    /// Open this in a browser to finish OAuth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorize_url: Option<String>,
    pub status: String,
}

