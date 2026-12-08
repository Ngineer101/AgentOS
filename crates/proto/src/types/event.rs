//! Session event log types and live delta notifications.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EventType {
    #[serde(rename = "session.state")]
    SessionState,
    /// `{text, prompt_id, device, attachments?, tracked?}`. With `tracked`
    /// (protocol 15) the log says what became of the message: it waits for
    /// the agent until a `session.state` event to `running` names it in
    /// `prompt_seq` (its turn began) or a `prompt.dropped` event does (it
    /// will not be sent).
    #[serde(rename = "prompt")]
    Prompt,
    #[serde(rename = "agent.message")]
    AgentMessage,
    #[serde(rename = "agent.thought")]
    AgentThought,
    /// `{tool_call_id, name, kind, arguments, source, locations}`, and
    /// optionally `tool_name` (the agent's own name: `Agent`, `Bash`, …),
    /// `parent_tool_call_id` (the subagent call it was made inside) and
    /// `subagent` `{description, agent_type, prompt}` on a call that starts
    /// a subagent.
    #[serde(rename = "tool.call")]
    ToolCall,
    #[serde(rename = "tool.result")]
    ToolResult,
    #[serde(rename = "approval.requested")]
    ApprovalRequested,
    #[serde(rename = "approval.resolved")]
    ApprovalResolved,
    #[serde(rename = "net.denied")]
    NetDenied,
    #[serde(rename = "turn.end")]
    TurnEnd,
    /// `{side_id, text}`: a side question was asked.
    #[serde(rename = "side.question")]
    SideQuestion,
    /// `{side_id, text}`: the answer (streamed as `session.delta` with `side_id`).
    #[serde(rename = "side.message")]
    SideMessage,
    /// `{side_id, stop_reason, error?}`: the side answer is complete.
    #[serde(rename = "side.end")]
    SideEnd,
    /// `{parent_tool_call_id, text}`: what a subagent said, kept out of the
    /// main reply. Its tool calls are ordinary `tool.call` / `tool.result`
    /// events whose `parent_tool_call_id` names the subagent's call.
    #[serde(rename = "subagent.message")]
    SubagentMessage,
    /// A file the agent sent you ([`AgentFile`]): a screenshot, a report, a
    /// recording of its browser tab. Read its bytes with `attachment.read`.
    /// Clients older than protocol 13 skip it.
    #[serde(rename = "agent.file")]
    AgentFile,
    /// `{prompt_seq, prompt_id, reason}`: a message that was waiting for the
    /// agent will not be sent. `reason` is `stopped` (the turn was stopped),
    /// `removed` (its sender took it back) or `ended` (the session ended or
    /// failed). Protocol 15; older clients skip it.
    #[serde(rename = "prompt.dropped")]
    PromptDropped,
    /// `{cursor_id, cutoff_seq, can_fork, has_checkpoint?, prompt_seq?}`: a
    /// forkable point in the conversation reported by the agent (ACP
    /// `cursor_update`, protocol 28). Older clients skip it.
    #[serde(rename = "session.cursor")]
    SessionCursor,
}


impl EventType {
    pub fn as_str(&self) -> &'static str {
        match self {
            EventType::SessionState => "session.state",
            EventType::Prompt => "prompt",
            EventType::AgentMessage => "agent.message",
            EventType::AgentThought => "agent.thought",
            EventType::ToolCall => "tool.call",
            EventType::ToolResult => "tool.result",
            EventType::ApprovalRequested => "approval.requested",
            EventType::ApprovalResolved => "approval.resolved",
            EventType::NetDenied => "net.denied",
            EventType::TurnEnd => "turn.end",
            EventType::SideQuestion => "side.question",
            EventType::SideMessage => "side.message",
            EventType::SideEnd => "side.end",
            EventType::SubagentMessage => "subagent.message",
            EventType::AgentFile => "agent.file",
            EventType::PromptDropped => "prompt.dropped",
            EventType::SessionCursor => "session.cursor",
        }
    }

    pub fn parse(s: &str) -> Option<EventType> {
        serde_json::from_value(Value::String(s.to_string())).ok()
    }
}

/// One immutable fact about a session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub session_id: String,
    pub seq: i64,
    #[serde(rename = "type")]
    pub kind: EventType,
    pub payload: Value,
    /// Milliseconds since the Unix epoch.
    pub ts: i64,
}

/// Ephemeral streaming chunk (`session.delta`), superseded by the coalesced event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionDelta {
    pub session_id: String,
    /// `agent.message`, `agent.thought` or `side.message`.
    pub kind: EventType,
    pub text: String,
    /// The side conversation a `side.message` chunk belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_id: Option<String>,
}


#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventsSubscribeParams {
    pub session_id: String,
    /// Send events with `seq` greater than this, then stream live.
    #[serde(default)]
    pub after_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventsSubscribeResult {
    pub subscription_id: String,
    /// Number of stored events sent as replay before live streaming.
    pub replayed: usize,
}

