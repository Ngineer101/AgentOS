//! Agent kinds, login status, and profiles.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Agents
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Codex,
    Claude,
    Opencode,
    Cursor,
    /// Google's Antigravity CLI (`agy`). Hosts before it offered Gemini CLI
    /// as `gemini`, which now names this agent.
    #[serde(alias = "gemini")]
    Antigravity,
    /// Scripted ACP agent used for tests. Only offered when the host enables it.
    Fake,
}

impl AgentKind {
    pub const REAL: [AgentKind; 5] = [
        AgentKind::Codex,
        AgentKind::Claude,
        AgentKind::Opencode,
        AgentKind::Cursor,
        AgentKind::Antigravity,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            AgentKind::Codex => "codex",
            AgentKind::Claude => "claude",
            AgentKind::Opencode => "opencode",
            AgentKind::Cursor => "cursor",
            AgentKind::Antigravity => "antigravity",
            AgentKind::Fake => "fake",
        }
    }

    pub fn parse(s: &str) -> Option<AgentKind> {
        Some(match s {
            "codex" => AgentKind::Codex,
            "claude" | "claude-code" | "claude_code" => AgentKind::Claude,
            "opencode" => AgentKind::Opencode,
            "cursor" | "cursor-agent" | "cursor_agent" => AgentKind::Cursor,
            "antigravity" | "antigravity-cli" | "antigravity_cli" | "agy" => AgentKind::Antigravity,
            // Gemini CLI, which Antigravity replaced (stored sessions and profiles).
            "gemini" | "gemini-cli" | "gemini_cli" => AgentKind::Antigravity,
            "fake" => AgentKind::Fake,
            _ => return None,
        })
    }

    /// The setting that points the agent at a profile's config folder, and
    /// what the folder becomes. `None`: profiles are not possible for this
    /// agent on this system.
    pub fn profile_env(&self) -> Option<&'static str> {
        Some(match self {
            AgentKind::Claude => "CLAUDE_CONFIG_DIR",
            AgentKind::Codex => "CODEX_HOME",
            // Antigravity's folder is set by a flag (`--gemini-dir`), not a
            // setting; not offered until a separate login there is checked.
            AgentKind::Antigravity => return None,
            // Login and history in `<folder>/opencode`.
            AgentKind::Opencode => "XDG_DATA_HOME",
            // Linux: login in `<folder>/cursor/auth.json`. On macOS Cursor
            // keeps its login under the home folder, which no setting moves.
            AgentKind::Cursor if cfg!(target_os = "macos") => return None,
            AgentKind::Cursor => "XDG_CONFIG_HOME",
            AgentKind::Fake => "FAKE_AGENT_HOME",
        })
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            AgentKind::Codex => "Codex",
            AgentKind::Claude => "Claude Code",
            AgentKind::Opencode => "OpenCode",
            AgentKind::Cursor => "Cursor",
            AgentKind::Antigravity => "Antigravity CLI",
            AgentKind::Fake => "Fake agent",
        }
    }
}

impl std::fmt::Display for AgentKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentStatus {
    pub agent: AgentKind,
    pub display_name: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub logged_in: bool,
    /// Installed and logged in.
    pub available: bool,
    /// What is wrong, when not available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The command that fixes `problem`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// This login can be signed in from the app (`agent.login_start`),
    /// whether or not it looks logged in: a login that expired still does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_in: bool,
    /// Which account of this agent the entry is about: the agent's name
    /// (`"claude"`) for its default login, or an [`AgentProfile`] id. Hosts
    /// before profiles leave it out (one entry per agent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    /// The profile's name ("Work"); `None` for the default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<String>,
    /// The profile's config folder; `None` for the default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
}

impl AgentStatus {
    /// "Claude Code" for the default login, "Claude Code · Work" for a profile.
    pub fn label(&self) -> String {
        match &self.profile_name {
            Some(n) => format!("{} · {n}", self.display_name),
            None => self.display_name.clone(),
        }
    }
}

/// A second (third, …) login of an agent: its own config folder, so each
/// subscription keeps its own credentials and history. The folder is what the
/// agent's own setting points at (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, …; see
/// [`AgentKind::profile_env`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentProfile {
    pub profile_id: String,
    pub agent: AgentKind,
    pub name: String,
    /// Absolute, symlinks resolved.
    pub config_dir: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentProfileAddParams {
    pub agent: AgentKind,
    pub name: String,
    /// The agent's config folder; `~/` is expanded. Must exist.
    pub config_dir: String,
}

