//! Session message and section/block pins (protocol 39).
//!
//! Users can pin specific prompts, agent replies, rich cards, or individual
//! Markdown sections/blocks (headings, tables, code blocks, steps, diagrams,
//! etc.) within a session so they can jump back to them or keep them open
//! side-by-side while sending follow-up prompts. Persisted on the host and
//! synced live across desktop and mobile clients.

use serde::{Deserialize, Serialize};

/// Maximum pinned messages/sections per session.
pub const MAX_MESSAGE_PINS_PER_SESSION: usize = 64;
/// Maximum bytes of a pin's display title.
pub const MAX_MESSAGE_PIN_TITLE: usize = 160;
/// Maximum bytes of a pin's stored Markdown excerpt.
pub const MAX_MESSAGE_PIN_EXCERPT: usize = 16 * 1024;
/// Maximum bytes of a pin's `block_anchor`.
pub const MAX_BLOCK_ANCHOR_LEN: usize = 64;

/// What kind of transcript item is pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MessagePinKind {
    /// Whole user prompt (`prompt` event).
    Prompt,
    /// Whole agent reply (`agent.message` event).
    #[default]
    Reply,
    /// Specific section or block inside an agent reply (heading section,
    /// table, fenced code/steps/summary/compare/mermaid block, callout, details).
    Section,
    /// Resolved or pending structured agent choice card.
    Decision,
}

impl MessagePinKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MessagePinKind::Prompt => "prompt",
            MessagePinKind::Reply => "reply",
            MessagePinKind::Section => "section",
            MessagePinKind::Decision => "decision",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "prompt" => Some(MessagePinKind::Prompt),
            "reply" => Some(MessagePinKind::Reply),
            "section" => Some(MessagePinKind::Section),
            "decision" => Some(MessagePinKind::Decision),
            _ => None,
        }
    }
}

/// One pinned message or section/block inside a session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessagePin {
    pub pin_id: String,
    pub session_id: String,
    /// The `events.seq` of the pinned message in the session's append-only log.
    pub event_seq: i64,
    /// Optional stable anchor identifying a section/block inside the message
    /// (e.g. `"section:0"`, `"table:1"`, `"fence:0"`, `"callout:0"`, `"details:0"`).
    /// `None` means the entire message is pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_anchor: Option<String>,
    #[serde(default)]
    pub kind: MessagePinKind,
    /// Short display title (auto-derived or user-edited).
    pub title: String,
    /// Markdown excerpt for rendering the pinned item directly in the Pinned
    /// panel/sheet without scanning or re-parsing the full transcript.
    pub excerpt: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessagePinAddParams {
    pub session_id: String,
    pub event_seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_anchor: Option<String>,
    #[serde(default)]
    pub kind: MessagePinKind,
    /// Optional display title; when omitted/empty, derived from `excerpt` or the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional Markdown excerpt; when omitted/empty, derived from the referenced event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessagePinUpdateParams {
    pub pin_id: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessagePinRef {
    pub pin_id: String,
}

/// Notification (`message_pin.changed`): one session message pin was added,
/// renamed, or removed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessagePinChanged {
    pub session_id: String,
    pub pin_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<MessagePin>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// Validate an optional section/block anchor (e.g. `"section:0"`, `"fence:2"`, `"table:0"`).
pub fn validate_block_anchor(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("block_anchor must not be empty when provided");
    }
    if trimmed.len() > MAX_BLOCK_ANCHOR_LEN {
        return Err("block_anchor is too long");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_'))
    {
        return Err("block_anchor contains invalid characters");
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_block_anchors() {
        assert_eq!(validate_block_anchor("section:0").unwrap(), "section:0");
        assert_eq!(validate_block_anchor("fence:12").unwrap(), "fence:12");
        assert_eq!(validate_block_anchor("table:1").unwrap(), "table:1");
        assert!(validate_block_anchor("").is_err());
        assert!(validate_block_anchor("bad/path").is_err());
        assert!(validate_block_anchor("space here").is_err());
    }
}
