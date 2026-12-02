//! Workspace memory (protocol 19): short facts about a project, each with
//! why it holds, that every session in the workspace can use, whatever the
//! agent. Agents save and search them through the host's MCP gateway, and a
//! new session starts with the most relevant ones. When a session ends, the
//! host asks its agent what was worth keeping; those suggestions wait for
//! the user ([`MemoryProposal`]).

use serde::{Deserialize, Serialize};

/// Longest `text` or `why`, in characters.
pub const MAX_MEMORY_TEXT: usize = 1_000;
/// Most memories (live or not) one workspace may hold.
pub const MAX_MEMORIES_PER_WORKSPACE: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// Something chosen, and why.
    Decision,
    /// How things are done here.
    Convention,
    /// A trap: what went wrong, and what to do instead.
    Gotcha,
    #[default]
    Fact,
}

impl MemoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryKind::Decision => "decision",
            MemoryKind::Convention => "convention",
            MemoryKind::Gotcha => "gotcha",
            MemoryKind::Fact => "fact",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "decision" => MemoryKind::Decision,
            "convention" => MemoryKind::Convention,
            "gotcha" => MemoryKind::Gotcha,
            "fact" => MemoryKind::Fact,
            _ => return None,
        })
    }

    pub const ALL: [MemoryKind; 4] = [MemoryKind::Decision, MemoryKind::Convention, MemoryKind::Gotcha, MemoryKind::Fact];
}

/// Where a memory came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySource {
    /// An agent saved it during a session.
    Agent,
    /// The user accepted it from a session's suggestions.
    Proposal,
    /// The user wrote it.
    User,
}

impl MemorySource {
    pub fn as_str(self) -> &'static str {
        match self {
            MemorySource::Agent => "agent",
            MemorySource::Proposal => "proposal",
            MemorySource::User => "user",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "agent" => MemorySource::Agent,
            "proposal" => MemorySource::Proposal,
            "user" => MemorySource::User,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Memory {
    pub memory_id: String,
    pub workspace_id: String,
    pub text: String,
    /// Why it holds; may be empty.
    #[serde(default)]
    pub why: String,
    pub kind: MemoryKind,
    /// Always given to new sessions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    pub source: MemorySource,
    /// The session it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The agent that saved or suggested it (`claude`, `codex`, …), as text so
    /// a memory from an agent this build doesn't know still reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The memory that replaced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    /// When it was marked no longer true, with nothing replacing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_at: Option<i64>,
    /// When a session last got it (at its start, or from a search).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
    #[serde(default)]
    pub use_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Memory {
    /// Neither replaced nor retired: what agents see.
    pub fn is_live(&self) -> bool {
        self.superseded_by.is_none() && self.retired_at.is_none()
    }
}

/// Which memory features a workspace has. Both are on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceMemory {
    /// Sessions get the memory tools and start with memories.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// When a session ends, its agent is asked what was worth keeping.
    #[serde(default = "yes")]
    pub suggest: bool,
}

fn yes() -> bool {
    true
}

impl Default for WorkspaceMemory {
    fn default() -> Self {
        Self { enabled: true, suggest: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalAction {
    /// A new memory.
    Add,
    /// A new memory that replaces `target_memory_id`.
    Supersede,
    /// `target_memory_id` is no longer true.
    Retire,
}

impl ProposalAction {
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalAction::Add => "add",
            ProposalAction::Supersede => "supersede",
            ProposalAction::Retire => "retire",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "add" => ProposalAction::Add,
            "supersede" => ProposalAction::Supersede,
            "retire" => ProposalAction::Retire,
            _ => return None,
        })
    }
}

/// A memory a session's agent suggested when the session ended. Nothing
/// changes until the user accepts it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryProposal {
    pub proposal_id: String,
    pub workspace_id: String,
    pub session_id: String,
    /// The session's title when it was suggested, for the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    pub action: ProposalAction,
    /// The memory it replaces or retires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_memory_id: Option<String>,
    /// For `add` and `supersede`: the new memory. For `retire`: why.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub kind: MemoryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub created_at: i64,
}

/// `memory.list`: a workspace's memories, newest first, or the best matches
/// for `query`. Live ones only unless `include_old`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MemoryListParams {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_old: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryCreateParams {
    pub workspace_id: String,
    pub text: String,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub kind: MemoryKind,
    #[serde(default)]
    pub pinned: bool,
}

/// `memory.update`: an edit in place (not a replacement).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryUpdateParams {
    pub memory_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MemoryKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
}

/// `memory.retire`: mark it no longer true (`retired`), or bring it back.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryRetireParams {
    pub memory_id: String,
    pub retired: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryRef {
    pub memory_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryProposalsParams {
    pub workspace_id: String,
}

/// `memory.resolve`: accept a suggestion (with the user's edits, if any) or
/// reject it. Returns the memory it made or changed, if any.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryResolveParams {
    pub proposal_id: String,
    pub accept: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MemoryKind>,
}

/// `memory.changed`: a memory was created or changed (`memory`), or deleted
/// (`removed`); or the workspace's open suggestions changed
/// (`proposals_changed`: fetch them again with `memory.proposals`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryChanged {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<Memory>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proposals_changed: bool,
}

/// What a session started with, in the `session.state` event that starts
/// its first turn (`memory`): how many of the workspace's live memories it
/// was given.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryUsed {
    pub included: usize,
    pub total: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_from_before_memory_has_it_on() {
        let w: WorkspaceMemory = serde_json::from_str("{}").unwrap();
        assert_eq!(w, WorkspaceMemory::default());
        assert!(w.enabled && w.suggest);
    }

    #[test]
    fn kinds_round_trip() {
        for k in MemoryKind::ALL {
            assert_eq!(MemoryKind::parse(k.as_str()), Some(k));
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str());
        }
    }
}
