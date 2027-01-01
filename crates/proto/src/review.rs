//! Spatial review pins and structured agent decisions (protocol 37).
//!
//! Review pins attach human directives directly to files/line ranges in a
//! session's workspace, sync across desktop and phone while queued, and
//! compile into a single structured prompt turn when applied.
//!
//! Agent decisions (`agenthost__ask_decision`) are deliberately separate from
//! host security approvals (`PendingApproval`): a sandboxed agent can ask the
//! user to pick between approaches, never forge a host-verified credential or
//! egress approval.

use serde::{Deserialize, Serialize};

use crate::SessionPromptResult;

/// Maximum bytes of a review pin's directive note.
pub const MAX_REVIEW_PIN_NOTE: usize = 8 * 1024;
/// Maximum bytes of a review pin's captured code/text snippet.
pub const MAX_REVIEW_PIN_SNIPPET: usize = 2 * 1024;
/// Maximum active/stored review pins per session.
pub const MAX_REVIEW_PINS_PER_SESSION: usize = 64;
/// Maximum bytes of an agent decision's title.
pub const MAX_DECISION_TITLE: usize = 160;
/// Maximum bytes of an agent decision's summary.
pub const MAX_DECISION_SUMMARY: usize = 1200;
/// Maximum choices on one agent decision question.
pub const MAX_DECISION_OPTIONS: usize = 6;
/// Maximum structured sub-questions on one agent decision card (protocol 39).
pub const MAX_DECISION_QUESTIONS: usize = 4;

/// Lifecycle state of a spatial review pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReviewPinStatus {
    /// Drafted by the user; not yet sent to the agent.
    #[default]
    Queued,
    /// Included in an applied batch whose turn is currently running.
    Applying,
    /// The agent finished the turn that received this pin.
    Applied,
}

impl ReviewPinStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReviewPinStatus::Queued => "queued",
            ReviewPinStatus::Applying => "applying",
            ReviewPinStatus::Applied => "applied",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "queued" => Some(ReviewPinStatus::Queued),
            "applying" => Some(ReviewPinStatus::Applying),
            "applied" => Some(ReviewPinStatus::Applied),
            _ => None,
        }
    }
}

/// One spatial review annotation anchored to a file and optional line range.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReviewPin {
    pub pin_id: String,
    pub session_id: String,
    /// Workspace-relative `/` path (validated; never absolute or `..`).
    pub path: String,
    /// 1-indexed first line; `0` means whole-file annotation.
    #[serde(default)]
    pub start_line: u32,
    /// 1-indexed inclusive last line; `0` means whole-file annotation.
    #[serde(default)]
    pub end_line: u32,
    /// Optional short excerpt of the pinned lines for display and prompt context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    /// The human's directive (typed or transcribed voice note).
    pub note: String,
    #[serde(default)]
    pub status: ReviewPinStatus,
    /// Prompt event sequence when this pin was applied, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_seq: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReviewPinAddParams {
    pub session_id: String,
    pub path: String,
    #[serde(default)]
    pub start_line: u32,
    #[serde(default)]
    pub end_line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReviewPinUpdateParams {
    pub pin_id: String,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReviewPinRef {
    pub pin_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReviewPinApplyParams {
    pub session_id: String,
    /// Specific queued pin ids to apply, or omit/`None` for all queued pins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_ids: Option<Vec<String>>,
    /// Optional extra batch-level instruction appended after the pin list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReviewPinApplyResult {
    pub prompt: SessionPromptResult,
    pub pin_ids: Vec<String>,
}

/// Notification (`review_pin.changed`): one pin was added, updated, applied or removed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReviewPinChanged {
    pub session_id: String,
    pub pin_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<ReviewPin>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// One option offered by a sandboxed agent in [`AgentDecision`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DecisionOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub impact: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

/// One sub-question inside a multi-question [`AgentDecision`] (protocol 39).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DecisionQuestion {
    pub id: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_other: bool,
    pub options: Vec<DecisionOption>,
}

/// A structured choice surfaced by an agent (`agenthost__ask_decision`).
///
/// Untrusted prompt-reply data only: never executes a host command, never
/// carries credentials, and never substitutes for a [`crate::PendingApproval`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentDecision {
    pub decision_id: String,
    pub session_id: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub options: Vec<DecisionOption>,
    pub created_at: i64,
    /// Allow selecting multiple preset options in single-question mode (protocol 39).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
    /// Allow a custom free-form "Other" answer alongside preset options (protocol 39).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_other: bool,
    /// Multi-question mode: 2–4 structured sub-questions answered together in one card (protocol 39).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<DecisionQuestion>,
}

/// Answer to one sub-question in a multi-question [`AgentDecision`] (protocol 39).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DecisionQuestionAnswer {
    pub question_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DecisionListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DecisionAnswerParams {
    pub decision_id: String,
    /// Chosen single option id from `AgentDecision::options` (single-select mode),
    /// or `None` when answering with `option_ids`, `answers`, free-form `note`, or deferring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_id: Option<String>,
    /// Chosen option ids when `multi_select` is true in single-question mode (protocol 39).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_ids: Vec<String>,
    /// Per-question answers when `AgentDecision::questions` is non-empty (protocol 39).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<DecisionQuestionAnswer>,
    /// Optional steering note (or custom "Other" text in single-question mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Defer/dismiss this decision without choosing an option.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub defer: bool,
}

/// Notification (`decision.changed`): an agent decision opened or resolved.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DecisionChanged {
    pub session_id: String,
    pub decision_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<AgentDecision>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolved: bool,
}

/// Validate a workspace-relative path for a spatial review pin.
///
/// Rejects empty paths, NUL bytes, Windows drive/UNC prefixes, leading slashes,
/// and `.`/`..` traversal segments.
pub fn validate_review_pin_path(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err("path must not be empty");
    }
    if trimmed.len() > 1024 {
        return Err("path is too long");
    }
    if trimmed.contains('\0') {
        return Err("path contains invalid characters");
    }
    if trimmed.starts_with('/') || trimmed.contains(':') {
        return Err("path must be relative to the session workspace");
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err("path contains an invalid segment");
        }
        parts.push(seg);
    }
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_review_pin_paths() {
        assert_eq!(validate_review_pin_path("src/main.rs").unwrap(), "src/main.rs");
        assert_eq!(validate_review_pin_path("ios\\Sync\\EventStore.swift").unwrap(), "ios/Sync/EventStore.swift");
        assert!(validate_review_pin_path("").is_err());
        assert!(validate_review_pin_path("/etc/passwd").is_err());
        assert!(validate_review_pin_path("../secret").is_err());
        assert!(validate_review_pin_path("a/../b").is_err());
        assert!(validate_review_pin_path("C:/foo").is_err());
        assert!(validate_review_pin_path("a\0b").is_err());
    }
}
