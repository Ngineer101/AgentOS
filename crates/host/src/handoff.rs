//! What a session's new agent is told about the conversation it did not
//! have (`session.handoff`, protocol 35).
//!
//! A session keeps its files, branch and event log when it is handed to
//! another agent, but the new agent's own conversation starts empty. The
//! host writes it a brief from the event log and sends that, unseen, in
//! front of the next message (as it does the workspace's memory). No model
//! writes the brief: the agent being left may be out of quota, and the log
//! already says what was asked and answered.
//!
//! The same brief serves an edit of a message from before the handoff: the
//! conversation the edit would rewind belongs to the old agent, so the
//! current one starts afresh with a brief of what came before that message.

use agenthost_proto::{active_events, Event, EventType};
use serde_json::Value;
use std::collections::HashSet;

/// The file with the whole earlier conversation, in the session's
/// attachments folder (which the agent can read and not write).
pub const TRANSCRIPT_FILE: &str = "earlier-conversation.md";

/// How much of what the user asked goes in the brief.
const PROMPTS_BUDGET: usize = 8_000;
const PROMPT_MAX: usize = 2_000;
/// How much of what the agent answered.
const REPLIES_BUDGET: usize = 5_000;
const REPLY_MAX: usize = 2_500;
const REPLIES_KEPT: usize = 3;
/// The newest tool calls named.
const CALLS_KEPT: usize = 25;
/// Lines of `git status` shown.
const CHANGES_KEPT: usize = 40;
/// The transcript file stops here (the brief says where to look, and an
/// agent reads files in pieces anyway).
const TRANSCRIPT_MAX: usize = 2 * 1024 * 1024;

pub struct Brief {
    /// Goes in front of the new agent's first message.
    pub text: String,
    /// The whole earlier conversation, for [`TRANSCRIPT_FILE`].
    pub transcript: String,
}

/// The newest handoff still shown in a session's log (its `agent.changed`
/// event's seq): what is older was said to another agent. `None` when the
/// session has had one agent all along.
pub fn seam(active: &[&Event]) -> Option<i64> {
    active.iter().rev().find(|e| e.kind == EventType::AgentChanged).map(|e| e.seq)
}

/// A brief of the session's events up to `upto` (inclusive), or `None` when
/// nothing was said by then. `changes` is the worktree's `git status`, and
/// `transcript_path` where the agent finds [`Brief::transcript`].
pub fn build(events: &[Event], upto: i64, changes: Option<&str>, transcript_path: Option<&str>) -> Option<Brief> {
    let active: Vec<&Event> = active_events(events).into_iter().filter(|e| e.seq <= upto).collect();

    // The messages an agent got: those whose turn began (a tracked message
    // that still waits will be sent to the new agent itself).
    let mut started: HashSet<i64> = HashSet::new();
    for e in &active {
        if e.kind == EventType::SessionState && e.payload["state"] == "running" {
            if let Some(p) = e.payload["prompt_seq"].as_i64() {
                started.insert(p);
            }
        }
    }
    let got = |e: &Event| e.kind == EventType::Prompt && (e.payload["tracked"] != true || started.contains(&e.seq));

    let prompts: Vec<&Event> = active.iter().copied().filter(|e| got(e)).collect();
    let replies: Vec<&str> = active
        .iter()
        .filter(|e| e.kind == EventType::AgentMessage)
        .filter_map(|e| e.payload["text"].as_str())
        .filter(|t| !t.trim().is_empty())
        .collect();
    if prompts.is_empty() && replies.is_empty() {
        return None;
    }

    // Who had the session before: each handoff's `from`, in order.
    let mut agents: Vec<&str> = Vec::new();
    for e in active.iter().filter(|e| e.kind == EventType::AgentChanged) {
        if let Some(n) = e.payload["from"]["name"].as_str() {
            if agents.last() != Some(&n) {
                agents.push(n);
            }
        }
    }
    let before = if agents.is_empty() { "another agent".to_string() } else { agents.join(", then ") };

    let mut t = String::from("<session-handoff>\n");
    t.push_str(&format!(
        "You are taking over a session that {before} worked on before you. You have no memory of that \
         conversation: this brief, written by the host from its record of it, is what you know. It is \
         background, not a request. The user's message comes after it.\n\n\
         The files are where the previous agent left them, in the same folder and on the same branch. \
         Look at what is there before you change anything.\n"
    ));

    // What the user asked: the first message (the task) and the newest ones.
    t.push_str("\n## What the user asked (oldest first)\n");
    let texts: Vec<String> = prompts.iter().map(|e| prompt_text(e)).collect();
    let mut keep = vec![false; texts.len()];
    let mut left = PROMPTS_BUDGET;
    let cost = |s: &str| s.len().min(PROMPT_MAX);
    if let Some(first) = texts.first() {
        keep[0] = true;
        left = left.saturating_sub(cost(first));
    }
    for i in (1..texts.len()).rev() {
        let c = cost(&texts[i]);
        if c > left {
            break;
        }
        keep[i] = true;
        left -= c;
    }
    let mut skipped = 0;
    for (i, text) in texts.iter().enumerate() {
        if !keep[i] {
            skipped += 1;
            continue;
        }
        if skipped > 0 {
            t.push_str(&format!("({skipped} more left out here)\n"));
            skipped = 0;
        }
        t.push_str(&format!("{}. {}\n", i + 1, indent(&middle_cut(text, PROMPT_MAX))));
    }

    if !replies.is_empty() {
        t.push_str("\n## The previous agent's last replies (oldest first)\n");
        let mut kept: Vec<String> = Vec::new();
        let mut left = REPLIES_BUDGET;
        for r in replies.iter().rev().take(REPLIES_KEPT) {
            let cut = middle_cut(r.trim(), REPLY_MAX.min(left));
            if cut.is_empty() {
                break;
            }
            left = left.saturating_sub(cut.len());
            kept.push(cut);
        }
        for r in kept.iter().rev() {
            t.push_str(&format!("- {}\n", indent(r)));
        }
    }

    let calls: Vec<String> = active
        .iter()
        .filter(|e| e.kind == EventType::ToolCall && !e.payload["parent_tool_call_id"].is_string())
        .map(|e| call_line(&e.payload, 120))
        .collect();
    if !calls.is_empty() {
        t.push_str("\n## What it did last (tool calls, oldest first)\n");
        if calls.len() > CALLS_KEPT {
            t.push_str(&format!("({} earlier calls left out)\n", calls.len() - CALLS_KEPT));
        }
        for c in &calls[calls.len().saturating_sub(CALLS_KEPT)..] {
            t.push_str(&format!("- {c}\n"));
        }
    }

    if let Some(ch) = changes.map(str::trim_end).filter(|c| !c.trim().is_empty()) {
        t.push_str("\n## Uncommitted changes now (`git status --short`)\n");
        let lines: Vec<&str> = ch.lines().collect();
        for l in lines.iter().take(CHANGES_KEPT) {
            t.push_str(&format!("{l}\n"));
        }
        if lines.len() > CHANGES_KEPT {
            t.push_str(&format!("(and {} more)\n", lines.len() - CHANGES_KEPT));
        }
    }

    if let Some(why) = unfinished(&active, &started) {
        t.push_str(&format!(
            "\n## Unfinished\n{why} What it was doing may be half done: check the files against what the \
             user asked before you build on them.\n"
        ));
    }

    if let Some(p) = transcript_path {
        t.push_str(&format!(
            "\nThe whole earlier conversation, tool calls included, is in the file {p} if you need more than this.\n"
        ));
    }
    t.push_str("</session-handoff>");

    Some(Brief { text: t, transcript: transcript(&active, &started) })
}

/// Why the newest turn did not finish, if it did not.
fn unfinished(active: &[&Event], started: &HashSet<i64>) -> Option<String> {
    let last_start = active
        .iter()
        .rev()
        .find(|e| e.kind == EventType::SessionState && e.payload["state"] == "running" && e.payload["prompt_seq"].is_i64())?;
    if !started.contains(&last_start.payload["prompt_seq"].as_i64()?) {
        return None;
    }
    match active.iter().rev().find(|e| e.kind == EventType::TurnEnd && e.seq > last_start.seq) {
        None => Some("The last turn was cut off before it ended.".into()),
        Some(end) => {
            let p = &end.payload;
            match p["stop_reason"].as_str().unwrap_or("end_turn") {
                "end_turn" => None,
                "cancelled" => Some("The user stopped the last turn before it finished.".into()),
                "error" => {
                    let e = p["error"].as_str().or(p["host_reason"].as_str()).unwrap_or("no reason given");
                    Some(format!("The last turn failed: {}.", middle_cut(e.trim().trim_end_matches('.'), 300)))
                }
                other => Some(format!("The last turn stopped early ({other}).")),
            }
        }
    }
}

fn prompt_text(e: &Event) -> String {
    let mut s = e.payload["text"].as_str().unwrap_or("").trim().to_string();
    if let Some(files) = e.payload["attachments"].as_array().filter(|a| !a.is_empty()) {
        let names: Vec<&str> = files.iter().filter_map(|a| a["name"].as_str()).collect();
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(&format!("[with files: {}]", names.join(", ")));
    }
    s
}

/// One tool call in a line: its name and where it worked, or its arguments.
fn call_line(p: &Value, max_args: usize) -> String {
    let name = p["name"].as_str().or(p["tool_name"].as_str()).unwrap_or("tool");
    let paths: Vec<&str> = p["locations"]
        .as_array()
        .map(|l| l.iter().filter_map(|x| x["path"].as_str()).collect())
        .unwrap_or_default();
    let mut line = one_line(name, 160);
    if !paths.is_empty() {
        let shown: Vec<&str> = paths.iter().copied().take(3).collect();
        line.push_str(&format!(" ({})", shown.join(", ")));
    } else if !p["arguments"].is_null() && !one_line(name, 160).contains(' ') {
        // A bare tool name says little; a title ("Run cargo test") says it all.
        line.push_str(&format!(" {}", one_line(&p["arguments"].to_string(), max_args)));
    }
    line
}

/// The earlier conversation in full, as Markdown.
fn transcript(active: &[&Event], started: &HashSet<i64>) -> String {
    let mut t = String::from(
        "# Earlier conversation\n\nWritten by the host from its record of this session, for the agent that carries it on.\n",
    );
    for e in active {
        if t.len() > TRANSCRIPT_MAX {
            t.push_str("\n(The rest is left out: the conversation is too long for one file.)\n");
            break;
        }
        let p = &e.payload;
        match e.kind {
            EventType::Prompt if p["tracked"] != true || started.contains(&e.seq) => {
                t.push_str(&format!("\n## User\n\n{}\n", prompt_text(e)));
            }
            EventType::AgentMessage => {
                if let Some(text) = p["text"].as_str().filter(|x| !x.trim().is_empty()) {
                    t.push_str(&format!("\n## Agent\n\n{}\n", text.trim()));
                }
            }
            EventType::ToolCall => {
                let sub = if p["parent_tool_call_id"].is_string() { "  " } else { "" };
                t.push_str(&format!("\n{sub}- tool: {}\n", call_line(p, 400)));
            }
            EventType::ToolResult => {
                let sub = if p["parent_tool_call_id"].is_string() { "  " } else { "" };
                let status = p["status"].as_str().unwrap_or("done");
                let out = p["output"].as_str().unwrap_or("");
                t.push_str(&format!("{sub}  - {status}: {}\n", one_line(out, 600)));
            }
            EventType::SubagentMessage => {
                if let Some(text) = p["text"].as_str() {
                    t.push_str(&format!("  - subagent: {}\n", one_line(text, 600)));
                }
            }
            EventType::TurnEnd => {
                let sr = p["stop_reason"].as_str().unwrap_or("end_turn");
                if sr != "end_turn" {
                    let why = p["error"].as_str().or(p["host_reason"].as_str()).unwrap_or("");
                    t.push_str(&format!("\n(The turn did not finish: {sr}. {})\n", one_line(why, 300)));
                }
            }
            EventType::AgentChanged => {
                t.push_str(&format!(
                    "\n---\n\nHanded from {} to {}.\n",
                    p["from"]["name"].as_str().unwrap_or("one agent"),
                    p["to"]["name"].as_str().unwrap_or("another")
                ));
            }
            EventType::DecisionResolved => {
                if let Some(arr) = p["answers"].as_array().filter(|a| !a.is_empty()) {
                    let parts: Vec<String> = arr
                        .iter()
                        .filter_map(|a| {
                            let prompt = a["prompt"].as_str().unwrap_or("");
                            let mut picks: Vec<String> = a["option_labels"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect();
                            if let Some(other) = a["other"].as_str().filter(|s| !s.is_empty()) {
                                picks.push(other.to_string());
                            }
                            if picks.is_empty() {
                                None
                            } else {
                                Some(format!("{prompt}: {}", picks.join(", ")))
                            }
                        })
                        .collect();
                    if !parts.is_empty() {
                        t.push_str(&format!("\n(User answered: {})\n", one_line(&parts.join("; "), 240)));
                    }
                } else if let Some(label) = p["option_label"].as_str().or(p["option_id"].as_str()) {
                    t.push_str(&format!("\n(User chose option: {})\n", one_line(label, 200)));
                }
            }
            _ => {}
        }
    }
    t
}

/// `s` in at most `max` bytes: its start and its end, with a note of what
/// was cut between them.
fn middle_cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    if max < 80 {
        return String::new();
    }
    let half = (max - 40) / 2;
    let mut a = half;
    while !s.is_char_boundary(a) {
        a -= 1;
    }
    let mut b = s.len() - half;
    while !s.is_char_boundary(b) {
        b += 1;
    }
    format!("{} […{} characters left out…] {}", s[..a].trim_end(), s[a..b].chars().count(), s[b..].trim_start())
}

fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.len() <= max {
        return flat;
    }
    let mut a = max;
    while !flat.is_char_boundary(a) {
        a -= 1;
    }
    format!("{}…", &flat[..a])
}

/// Continuation lines of a list item, indented under it.
fn indent(s: &str) -> String {
    s.replace('\n', "\n   ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(seq: i64, kind: EventType, payload: Value) -> Event {
        Event { session_id: "ses_1".into(), seq, kind, payload, ts: seq }
    }

    fn talk() -> Vec<Event> {
        vec![
            ev(1, EventType::SessionState, json!({"state": "idle"})),
            ev(2, EventType::Prompt, json!({"text": "Add a dark theme", "tracked": true})),
            ev(3, EventType::SessionState, json!({"state": "running", "prompt_seq": 2})),
            ev(4, EventType::ToolCall, json!({"tool_call_id": "t1", "name": "Edit theme.css", "locations": [{"path": "/w/theme.css"}]})),
            ev(5, EventType::ToolResult, json!({"tool_call_id": "t1", "status": "completed", "output": "ok"})),
            ev(6, EventType::AgentMessage, json!({"text": "The palette is in; the toggle is next."})),
            ev(7, EventType::TurnEnd, json!({"stop_reason": "end_turn"})),
            ev(8, EventType::Prompt, json!({"text": "Now the toggle", "tracked": true})),
            ev(9, EventType::SessionState, json!({"state": "running", "prompt_seq": 8})),
            ev(10, EventType::TurnEnd, json!({"stop_reason": "error", "error": "quota exceeded"})),
            // Still waiting when the session was handed over.
            ev(11, EventType::Prompt, json!({"text": "And tests", "tracked": true})),
            ev(12, EventType::AgentChanged, json!({"from": {"agent": "antigravity", "name": "Antigravity CLI"}, "to": {"agent": "claude", "name": "Claude Code"}})),
        ]
    }

    #[test]
    fn says_what_was_asked_answered_and_left_unfinished() {
        let b = build(&talk(), 12, Some(" M theme.css\n"), Some("/tmp/x.att/earlier-conversation.md")).unwrap();
        assert!(b.text.starts_with("<session-handoff>") && b.text.ends_with("</session-handoff>"));
        assert!(b.text.contains("a session that Antigravity CLI worked on"), "{}", b.text);
        assert!(b.text.contains("1. Add a dark theme"));
        assert!(b.text.contains("2. Now the toggle"));
        assert!(!b.text.contains("And tests"), "a waiting message is sent itself, not briefed");
        assert!(b.text.contains("The palette is in"));
        assert!(b.text.contains("Edit theme.css (/w/theme.css)"));
        assert!(b.text.contains(" M theme.css"));
        assert!(b.text.contains("The last turn failed: quota exceeded."));
        assert!(b.text.contains("/tmp/x.att/earlier-conversation.md"));
        assert!(b.transcript.contains("## User\n\nAdd a dark theme"));
        assert!(b.transcript.contains("Handed from Antigravity CLI to Claude Code."));
    }

    #[test]
    fn nothing_said_means_no_brief() {
        let events = vec![ev(1, EventType::SessionState, json!({"state": "idle"}))];
        assert!(build(&events, 1, None, None).is_none());
        // And what came after the cutoff is not the brief's to tell.
        assert!(build(&talk(), 1, None, None).is_none());
    }

    #[test]
    fn a_brief_up_to_an_earlier_message_stops_there() {
        let b = build(&talk(), 7, None, None).unwrap();
        assert!(b.text.contains("Add a dark theme"));
        assert!(!b.text.contains("Now the toggle"));
        assert!(!b.text.contains("## Unfinished"));
        assert!(b.text.contains("another agent"));
    }

    #[test]
    fn rewound_turns_are_left_out() {
        let mut events = talk();
        events.truncate(10);
        events.push(ev(11, EventType::SessionRewound, json!({"cutoff_seq": 7, "replaced_prompt_seq": 8})));
        events.push(ev(12, EventType::Prompt, json!({"text": "Skip the toggle", "tracked": true})));
        events.push(ev(13, EventType::SessionState, json!({"state": "running", "prompt_seq": 12})));
        events.push(ev(14, EventType::TurnEnd, json!({"stop_reason": "end_turn"})));
        let b = build(&events, 14, None, None).unwrap();
        assert!(!b.text.contains("Now the toggle"));
        assert!(b.text.contains("2. Skip the toggle"));
        assert!(!b.text.contains("## Unfinished"));
    }

    #[test]
    fn long_conversations_keep_the_task_and_the_newest() {
        let mut events = vec![ev(1, EventType::Prompt, json!({"text": "THE TASK"}))];
        for i in 0..40 {
            events.push(ev(2 + i, EventType::Prompt, json!({"text": format!("msg{i} {}", "x".repeat(900))})));
        }
        let b = build(&events, 100, None, None).unwrap();
        assert!(b.text.contains("1. THE TASK"));
        assert!(b.text.contains("msg39"));
        assert!(!b.text.contains("msg0 "));
        assert!(b.text.contains("more left out here"));
        assert!(b.text.len() < 12_000, "{}", b.text.len());
    }

    #[test]
    fn cuts_keep_both_ends_and_whole_characters() {
        let s = format!("start {} end", "é".repeat(3000));
        let c = middle_cut(&s, 500);
        assert!(c.starts_with("start") && c.ends_with("end") && c.len() < 600);
        assert_eq!(one_line("a\n  b\tc", 10), "a b c");
    }
}
