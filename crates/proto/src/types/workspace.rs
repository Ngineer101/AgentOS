//! Workspaces, network profiles, and project folder discovery.

use super::agent::AgentKind;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Workspaces
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceKind {
    Repo,
    Folder,
    /// The built-in "Quick tasks" workspace ([`QUICK_WORKSPACE_ID`]): no
    /// folder of yours. Each session gets a fresh empty folder of its own, so
    /// any number can run at once.
    Scratch,
}

/// The built-in workspace for tasks that need no project folder.
pub const QUICK_WORKSPACE_ID: &str = "ws_quick";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPreset {
    /// npm, PyPI, crates.io and Go module registries.
    Packages,
    /// github.com and its API and content hosts.
    Github,
    /// Any public website. Local and private addresses stay refused, and
    /// every connection still goes through (and is logged by) the egress proxy.
    Web,
}

/// Hosts a workspace adds on top of the agent's own hosts.
/// No presets and no custom hosts is the `agent-only` profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkProfile {
    #[serde(default)]
    pub presets: Vec<NetworkPreset>,
    #[serde(default)]
    pub custom_hosts: Vec<String>,
}

impl NetworkProfile {
    pub fn agent_only() -> Self {
        Self::default()
    }
    pub fn label(&self) -> String {
        if self.presets.is_empty() && self.custom_hosts.is_empty() {
            return "agent-only".into();
        }
        let mut parts: Vec<String> = self
            .presets
            .iter()
            .map(|p| match p {
                NetworkPreset::Packages => "packages".to_string(),
                NetworkPreset::Github => "github".to_string(),
                NetworkPreset::Web => "web".to_string(),
            })
            .collect();
        if !self.custom_hosts.is_empty() {
            parts.push(format!("custom({})", self.custom_hosts.len()));
        }
        parts.join("+")
    }
    /// Whether one of the custom hosts names `host:port` (see [`host_entry_matches`]).
    pub fn names(&self, host: &str, port: u16) -> bool {
        self.custom_hosts.iter().any(|e| host_entry_matches(e, host, port))
    }
}

/// Whether an allow-list entry names `host:port`. An entry is `name`, or `*.name` for every
/// subdomain of `name` however deep (but not `name` itself), either one with `:port` to
/// name that port alone. Case and a trailing dot on the host don't matter. This is the rule
/// the host's egress proxy enforces; apps use it to say what a workspace already allows.
pub fn host_entry_matches(entry: &str, host: &str, port: u16) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let entry = entry.trim().to_ascii_lowercase();
    let pat = match entry.rsplit_once(':') {
        Some((name, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) && !name.contains(':') => {
            // A port that isn't one names nothing, rather than every port.
            if p.parse::<u16>().ok() != Some(port) {
                return false;
            }
            name
        }
        _ => entry.as_str(),
    };
    match pat.strip_prefix("*.") {
        // The dot before the suffix must be there: `*.example.com` is not `badexample.com`.
        Some(suffix) => !suffix.is_empty() && host.len() > suffix.len() && host.ends_with(suffix) && host.as_bytes()[host.len() - suffix.len() - 1] == b'.',
        None => !pat.is_empty() && host == pat,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Workspace {
    pub workspace_id: String,
    pub name: String,
    pub path: String,
    pub kind: WorkspaceKind,
    pub network: NetworkProfile,
    /// Connector ids enabled for sessions in this workspace.
    #[serde(default)]
    pub connectors: Vec<String>,
    /// Which skills sessions here get.
    #[serde(default)]
    pub skills: crate::WorkspaceSkills,
    /// Whether sessions here use workspace memory (protocol 19).
    #[serde(default)]
    pub memory: crate::WorkspaceMemory,
    pub created_at: i64,
    /// The login new sessions here start with: set by the first session
    /// started in the workspace, changed with `workspace.set_default_agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent: Option<AgentKind>,
    /// With `default_agent`: its profile, `None` for the agent's default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_profile_id: Option<String>,
}


// ---------------------------------------------------------------------------
// Projects: new workspaces inside the folders the desktop allows
// ---------------------------------------------------------------------------

/// `project.browse`: the subfolders of `path`, which must be one of the
/// project folders or inside one. Without `path`: the project folders themselves.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ProjectBrowseParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectFolder {
    pub name: String,
    pub path: String,
    /// Set when the folder is already a workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectBrowse {
    /// The folders projects may be created in (absolute).
    pub roots: Vec<String>,
    /// The folder listed; `None` when listing the roots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// One level up, while that is still a root or inside one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Subfolders, by name; hidden folders are left out.
    pub folders: Vec<ProjectFolder>,
}

/// `project.create`: make `path` (inside a project folder) a workspace, or
/// first create the new folder `name` in `parent` (a project folder or inside one).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ProjectCreateParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// `project.set_roots`: the folders phones may create projects in.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectRootsParams {
    pub roots: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceAddParams {
    pub path: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Detected from the folder (a `.git` entry means `repo`) when omitted.
    #[serde(default)]
    pub kind: Option<WorkspaceKind>,
    #[serde(default)]
    pub network: Option<NetworkProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct WorkspaceUpdateParams {
    pub workspace_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub network: Option<NetworkProfile>,
    /// Replace the enabled connector list.
    #[serde(default)]
    pub connectors: Option<Vec<String>>,
    /// Replace the list of approved skills turned on here.
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    /// Whether sessions get the skills in the project's own folder.
    #[serde(default)]
    pub project_skills: Option<bool>,
    /// Workspace memory on or off for sessions here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<bool>,
    /// Whether substantive ended sessions auto-consolidate into workspace memory.
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "memory_suggest")]
    pub memory_auto_consolidate: Option<bool>,
    /// Convenience: add one host to the custom profile.
    #[serde(default)]
    pub add_custom_host: Option<String>,
}


/// `workspace.set_default_agent`: the login new sessions in the workspace
/// start with. `agent: null` clears it (the next session sets it again).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceDefaultAgentParams {
    pub workspace_id: String,
    #[serde(default)]
    pub agent: Option<AgentKind>,
    /// A profile of `agent`; omitted or the agent's own name for its default login.
    #[serde(default)]
    pub profile_id: Option<String>,
}

