//! Workspace memory (protocol 27): a living Markdown notebook of timeless
//! project knowledge shared by every session and agent in a workspace.
//!
//! Each workspace holds one short `brief` page (always injected at session
//! start) and up to [`MAX_TOPICS_PER_WORKSPACE`] topic pages (indexed at
//! session start and read on demand). Agents can update pages immediately
//! during a session, and the host periodically consolidates substantive ended
//! sessions into the notebook in the background. Every change is recorded as a
//! reversible [`MemoryRevision`].

use serde::{Deserialize, Serialize};

/// The reserved slug of a workspace's always-injected brief page.
pub const BRIEF_SLUG: &str = "brief";
/// Longest body of the `brief` page, in characters.
pub const MAX_BRIEF_TEXT: usize = 3_500;
/// Longest body of a topic page, in characters.
pub const MAX_TOPIC_TEXT: usize = 6_000;
/// Longest page title, in characters.
pub const MAX_PAGE_TITLE: usize = 120;
/// Longest one-line topic summary (shown in the index), in characters.
pub const MAX_PAGE_SUMMARY: usize = 160;
/// Longest page slug, in characters.
pub const MAX_PAGE_SLUG: usize = 64;
/// Most topic pages (excluding `brief`) one workspace may hold.
pub const MAX_TOPICS_PER_WORKSPACE: usize = 15;
/// Substantive ended sessions before auto-consolidation runs.
pub const CONSOLIDATE_THRESHOLD: usize = 5;

/// Who made a memory change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryActor {
    /// Edited directly by the user in an app or CLI.
    #[default]
    User,
    /// Updated by an agent during a session (`agenthost__memory_write`).
    Agent,
    /// Updated by a background consolidation pass across ended sessions.
    Consolidation,
}

impl MemoryActor {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryActor::User => "user",
            MemoryActor::Agent => "agent",
            MemoryActor::Consolidation => "consolidation",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "user" => MemoryActor::User,
            "agent" => MemoryActor::Agent,
            "consolidation" => MemoryActor::Consolidation,
            _ => return None,
        })
    }
}

/// One page of a workspace's memory notebook (`brief` or a topic page).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryPage {
    pub page_id: String,
    pub workspace_id: String,
    /// Unique within the workspace (`[a-z0-9-]`). `"brief"` is reserved.
    pub slug: String,
    pub title: String,
    /// One-line summary shown in the Topic Index at session start.
    #[serde(default)]
    pub summary: String,
    /// Markdown body.
    #[serde(default)]
    pub body: String,
    /// Monotonic version starting at 1, incremented on every save.
    #[serde(default = "one")]
    pub version: i64,
    #[serde(default)]
    pub updated_by: MemoryActor,
    /// The agent that last wrote this page (`claude`, `codex`, …), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

fn one() -> i64 {
    1
}

impl MemoryPage {
    pub fn is_brief(&self) -> bool {
        self.slug == BRIEF_SLUG
    }
}

/// Snapshot of a page's editable content before or after a revision.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryPageSnapshot {
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub body: String,
}

/// What happened to one page in a revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPageChangeKind {
    Created,
    Updated,
    Deleted,
}

/// One page's diff within a [`MemoryRevision`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryPageChange {
    pub slug: String,
    pub action: MemoryPageChangeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<MemoryPageSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<MemoryPageSnapshot>,
}

/// An immutable, reversible changelog entry for one or more page changes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryRevision {
    pub revision_id: String,
    pub workspace_id: String,
    pub actor: MemoryActor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default)]
    pub summary: String,
    /// Sessions that informed this revision (if any).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_session_ids: Vec<String>,
    #[serde(default)]
    pub changes: Vec<MemoryPageChange>,
    /// Set to the compensating revision's id once this revision is reverted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverted_by: Option<String>,
    /// Set on a compensating revision to the revision it undid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverts: Option<String>,
    pub created_at: i64,
}

/// Which memory features a workspace has. Both are on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceMemory {
    /// Sessions get the memory tools and start with the Brief + Topic Index.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Automatically consolidate substantive ended sessions into memory.
    #[serde(default = "yes", alias = "suggest")]
    pub auto_consolidate: bool,
}

fn yes() -> bool {
    true
}

impl Default for WorkspaceMemory {
    fn default() -> Self {
        Self { enabled: true, auto_consolidate: true }
    }
}

/// `memory.pages`: fetch a workspace's brief, topic pages, and consolidation status.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MemoryPagesParams {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MemoryPagesResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<MemoryPage>,
    #[serde(default)]
    pub topics: Vec<MemoryPage>,
    /// Substantive ended sessions waiting for the next consolidation pass.
    #[serde(default)]
    pub pending_sessions: usize,
    /// Whether a consolidation run is currently in progress.
    #[serde(default)]
    pub consolidating: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_consolidated_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// `memory.page_save`: create or update the brief or a topic page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryPageSaveParams {
    pub workspace_id: String,
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryPageSaveResult {
    pub page: MemoryPage,
    pub revision: MemoryRevision,
}

/// `memory.page_delete`: delete a topic page (or clear the brief).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryPageDeleteParams {
    pub workspace_id: String,
    pub slug: String,
}

/// `memory.revisions`: changelog for a workspace, newest first.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryRevisionsParams {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `memory.revert`: revert a revision (applying its inverse diff).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryRevertParams {
    pub revision_id: String,
}

/// `memory.consolidate`: trigger a consolidation pass now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryConsolidateParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryConsolidateResult {
    pub started: bool,
    pub pending_sessions: usize,
}

/// `memory.changed`: a workspace's memory pages, revisions, or consolidation
/// status changed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryChanged {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub consolidating: bool,
}

/// What a session started with, in the `session.state` event that begins its
/// first turn (`memory`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryUsed {
    /// Whether the workspace Brief was included.
    #[serde(default)]
    pub brief: bool,
    /// How many topic pages were listed in the Topic Index.
    #[serde(default)]
    pub topics: usize,
    /// Legacy fields retained for decoding older session event logs.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub included: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub total: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_memory_defaults_and_legacy_alias() {
        let w: WorkspaceMemory = serde_json::from_str("{}").unwrap();
        assert_eq!(w, WorkspaceMemory::default());
        assert!(w.enabled && w.auto_consolidate);
        let legacy: WorkspaceMemory = serde_json::from_str(r#"{"enabled":true,"suggest":false}"#).unwrap();
        assert!(legacy.enabled && !legacy.auto_consolidate);
    }

    #[test]
    fn memory_actor_round_trip() {
        for a in [MemoryActor::User, MemoryActor::Agent, MemoryActor::Consolidation] {
            assert_eq!(MemoryActor::parse(a.as_str()), Some(a));
            assert_eq!(serde_json::to_value(a).unwrap(), a.as_str());
        }
    }
}
