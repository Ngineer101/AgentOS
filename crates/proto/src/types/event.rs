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
    /// `removed` (its sender took it back), `ended` (the session ended or
    /// failed) or `rewound` (an edit rewound the conversation to before the
    /// turn that answered it). When a rewind hides a drop of a message that
    /// is still shown, the drop is said again after it, with its reason.
    /// Protocol 15; older clients skip it.
    #[serde(rename = "prompt.dropped")]
    PromptDropped,
    /// `{cursor_id, cutoff_seq, can_fork, has_checkpoint?, prompt_seq?}`: a
    /// forkable point in the conversation reported by the agent (ACP
    /// `cursor_update`, protocol 28). Older clients skip it.
    #[serde(rename = "session.cursor")]
    SessionCursor,
    /// `{cutoff_seq, replaced_prompt_seq, restored_files}`: the session was
    /// rewound in-place to edit an earlier prompt (protocol 30). Events with
    /// `cutoff_seq < seq < this.seq`, plus the prompt at `replaced_prompt_seq`,
    /// are superseded. Older clients skip it.
    #[serde(rename = "session.rewound")]
    SessionRewound,
    /// `{from: {agent, profile_id?, name}, to: {agent, profile_id?, name},
    /// device}`: the session was handed to another agent or login
    /// (`session.handoff`, protocol 35). What follows is the new agent's, in
    /// a conversation of its own that began with the host's brief of what
    /// came before. `name` is how each login is shown ("Claude Code",
    /// "Claude Code (work)"). Older clients skip it.
    #[serde(rename = "agent.changed")]
    AgentChanged,
    /// `{decision_id, title, summary, options}`: a sandboxed agent paused to
    /// ask the user to choose between structured approaches (`agenthost__ask_decision`,
    /// protocol 37). Untrusted prompt-reply data only; never a host approval.
    #[serde(rename = "decision.requested")]
    DecisionRequested,
    /// `{decision_id, option_id?, option_label?, note?, deferred?, timed_out?, withdrawn?, device}`:
    /// how an agent decision ended (protocol 37).
    #[serde(rename = "decision.resolved")]
    DecisionResolved,
    /// `{pin_ids, count, prompt_seq, device}`: a batch of spatial review pins
    /// was compiled and sent as a structured prompt turn (protocol 37).
    #[serde(rename = "review_pin.applied")]
    PinBatchApplied,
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
            EventType::SessionRewound => "session.rewound",
            EventType::AgentChanged => "agent.changed",
            EventType::DecisionRequested => "decision.requested",
            EventType::DecisionResolved => "decision.resolved",
            EventType::PinBatchApplied => "review_pin.applied",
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

/// For an ascending-`seq` slice of session events, return a mask of the same
/// length where `true` marks events hidden by a `session.rewound` event
/// (including the `session.rewound` marker events themselves).
pub fn rewound_mask(events: &[Event]) -> Vec<bool> {
    use std::collections::HashSet;
    let mut hidden = vec![false; events.len()];
    let mut min_cutoff = i64::MAX;
    let mut replaced_prompts: HashSet<i64> = HashSet::new();
    for (idx, e) in events.iter().enumerate().rev() {
        if e.kind == EventType::SessionRewound {
            hidden[idx] = true;
            if e.seq <= min_cutoff {
                if let Some(cutoff) = e.payload["cutoff_seq"].as_i64() {
                    min_cutoff = min_cutoff.min(cutoff);
                }
                if let Some(pseq) = e.payload["replaced_prompt_seq"].as_i64() {
                    replaced_prompts.insert(pseq);
                }
            }
        } else if e.kind == EventType::SessionCursor {
            let c_cutoff = e.payload["cutoff_seq"].as_i64().unwrap_or(e.seq);
            if c_cutoff > min_cutoff {
                hidden[idx] = true;
            }
        } else if e.seq > min_cutoff
            || (e.kind == EventType::Prompt && replaced_prompts.contains(&e.seq))
        {
            hidden[idx] = true;
        }
    }
    hidden
}

/// Return references to the events that remain active after applying any
/// `session.rewound` events.
pub fn active_events(events: &[Event]) -> Vec<&Event> {
    let mask = rewound_mask(events);
    events
        .iter()
        .zip(mask)
        .filter_map(|(e, h)| (!h).then_some(e))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(seq: i64, kind: EventType, payload: Value) -> Event {
        Event {
            session_id: "ses_1".into(),
            seq,
            kind,
            payload,
            ts: seq * 1000,
        }
    }

    #[test]
    fn active_events_handles_nested_and_queued_rewinds() {
        let events = vec![
            ev(1, EventType::SessionState, json!({"state": "idle"})),
            ev(2, EventType::Prompt, json!({"text": "t1", "tracked": true})),
            ev(3, EventType::SessionState, json!({"state": "running", "prompt_seq": 2})),
            // Queued during turn 1
            ev(4, EventType::Prompt, json!({"text": "t2_bad", "tracked": true})),
            ev(5, EventType::AgentMessage, json!({"text": "r1"})),
            ev(6, EventType::TurnEnd, json!({"stop_reason": "end_turn"})),
            ev(7, EventType::SessionState, json!({"state": "running", "prompt_seq": 4})),
            ev(8, EventType::AgentMessage, json!({"text": "r2_bad"})),
            ev(9, EventType::SessionRewound, json!({"cutoff_seq": 6, "replaced_prompt_seq": 4, "restored_files": false})),
            ev(10, EventType::Prompt, json!({"text": "t2_good", "tracked": true})),
            ev(11, EventType::SessionState, json!({"state": "running", "prompt_seq": 10})),
            ev(12, EventType::AgentMessage, json!({"text": "r2_good"})),
            ev(13, EventType::Prompt, json!({"text": "t3_bad", "tracked": true})),
            ev(14, EventType::SessionCursor, json!({"cursor_id": "cur_before_t3", "cutoff_seq": 12, "can_fork": true})),
            ev(15, EventType::SessionRewound, json!({"cutoff_seq": 12, "replaced_prompt_seq": 13, "restored_files": false})),
            ev(16, EventType::Prompt, json!({"text": "t3_good", "tracked": true})),
        ];
        let seqs: Vec<i64> = active_events(&events).into_iter().map(|e| e.seq).collect();
        // Pre-turn cursor at seq 14 anchors cutoff_seq 12, so it survives rewind to 12.
        assert_eq!(seqs, vec![1, 2, 3, 5, 6, 10, 11, 12, 14, 16]);
    }

    #[test]
    fn active_events_deeper_rewind_supersedes_shallower_rewind() {
        let events = vec![
            ev(1, EventType::SessionState, json!({"state": "idle"})),
            ev(2, EventType::Prompt, json!({"text": "t1"})),
            ev(3, EventType::AgentMessage, json!({"text": "r1"})),
            ev(4, EventType::Prompt, json!({"text": "t2a"})),
            ev(5, EventType::SessionRewound, json!({"cutoff_seq": 3, "replaced_prompt_seq": 4})),
            ev(6, EventType::Prompt, json!({"text": "t2b"})),
            ev(7, EventType::SessionRewound, json!({"cutoff_seq": 1, "replaced_prompt_seq": 2})),
            ev(8, EventType::Prompt, json!({"text": "t1_fixed"})),
        ];
        let seqs: Vec<i64> = active_events(&events).into_iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![1, 8]);
    }
}

