//! Suggesting memories when a session ends.
//!
//! Once a session's work is over (ended, archived, or an automation run
//! replaced by the next), the host shows its agent a condensed transcript
//! in a hidden conversation of its own, with the workspace's related
//! memories, and asks what a future session should know. The answer is
//! checked and stored as suggestions ([`MemoryProposal`]) for the user; it
//! changes nothing by itself.
//!
//! Here: deciding whether a session is worth asking about, the transcript,
//! the question, and reading the answer. The conversation itself is the
//! session actor's (`Actor::review_memory`).

use crate::ctx::Ctx;
use crate::memories;
use crate::util::{new_id, now_ms};
use agenthost_proto::*;
use serde_json::Value;

/// Ended sessions whose agent is still being asked what was worth keeping.
/// Their actor lives on meanwhile, so whoever waits for it to go (ending,
/// archiving) knows not to.
#[derive(Default)]
pub struct Reviews(std::sync::Mutex<std::collections::HashSet<String>>);

impl Reviews {
    /// Mark the session as being reviewed until the guard drops.
    pub fn begin<'a>(&'a self, session_id: &str) -> ReviewGuard<'a> {
        self.0.lock().unwrap().insert(session_id.to_string());
        ReviewGuard { reviews: self, session_id: session_id.to_string() }
    }

    pub fn running(&self, session_id: &str) -> bool {
        self.0.lock().unwrap().contains(session_id)
    }
}

pub struct ReviewGuard<'a> {
    reviews: &'a Reviews,
    session_id: String,
}

impl Drop for ReviewGuard<'_> {
    fn drop(&mut self) {
        self.reviews.0.lock().unwrap().remove(&self.session_id);
    }
}

/// Most suggestions taken from one session.
pub const MAX_PROPOSALS: usize = 5;
/// The transcript the agent is shown: its start and its end.
const HEAD: usize = 10_000;
const TAIL: usize = 20_000;
/// Longest single message or tool line in the transcript.
const ITEM: usize = 2_000;
/// Related memories and open suggestions shown with it.
const RELATED: usize = 30;

/// The start of the hidden conversation's message, which also marks it.
pub const ASK_PREFIX: &str = "Review this finished session for workspace memory.";

/// Whether a session did enough to be worth asking about: two messages, or
/// one and some tool calls.
pub fn worth_reviewing(events: &[Event]) -> bool {
    let prompts = events.iter().filter(|e| e.kind == EventType::Prompt).count();
    let tools = events.iter().filter(|e| e.kind == EventType::ToolCall).count();
    prompts >= 2 || (prompts == 1 && tools >= 1)
}

fn cut(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// What a session's log says happened, short: messages, each tool call's
/// name, failures, and the memory tools in full. Thoughts and tool output
/// are left out.
pub fn transcript(events: &[Event]) -> String {
    let mut lines: Vec<String> = vec![];
    for e in events {
        let p = &e.payload;
        match e.kind {
            EventType::Prompt => {
                let t = p["text"].as_str().unwrap_or_default();
                if !t.trim().is_empty() {
                    lines.push(format!("USER: {}", cut(t, ITEM)));
                }
            }
            EventType::AgentMessage => {
                let t = p["text"].as_str().unwrap_or_default();
                if !t.trim().is_empty() {
                    lines.push(format!("AGENT: {}", cut(t, ITEM)));
                }
            }
            EventType::ToolCall => {
                let exposed = p["exposed_name"].as_str().unwrap_or_default();
                let name = p["name"].as_str().unwrap_or_default();
                if exposed.starts_with("agenthost__memory_") {
                    lines.push(format!("TOOL {exposed}: {}", cut(&p["arguments"].to_string(), ITEM)));
                } else if p["parent_tool_call_id"].is_null() {
                    lines.push(format!("TOOL: {}", cut(name, 200)));
                }
            }
            EventType::ToolResult if p["status"] == "failed" => {
                let out = p["output"].as_str().unwrap_or_default();
                lines.push(format!("  FAILED: {}", cut(out, 300)));
            }
            _ => {}
        }
    }
    let all = lines.join("\n");
    let n = all.chars().count();
    if n <= HEAD + TAIL {
        return all;
    }
    let head: String = all.chars().take(HEAD).collect();
    let tail: String = all.chars().skip(n - TAIL).collect();
    format!("{head}\n[… {} characters left out …]\n{tail}", n - HEAD - TAIL)
}

/// Live memories related to the session, for the agent to replace or
/// retire rather than repeat; with the suggestions still waiting.
pub fn related(ctx: &Ctx, workspace_id: &str, events: &[Event]) -> (Vec<Memory>, Vec<MemoryProposal>) {
    let prompts: String = events
        .iter()
        .filter(|e| e.kind == EventType::Prompt)
        .filter_map(|e| e.payload["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut found = memories::search(ctx, workspace_id, &prompts, false, RELATED).unwrap_or_default();
    // Recent ones too: what the session was told at its start.
    for m in ctx.store.memory_list(workspace_id, false).unwrap_or_default() {
        if found.len() >= RELATED {
            break;
        }
        if !found.iter().any(|f| f.memory_id == m.memory_id) {
            found.push(m);
        }
    }
    let open = ctx
        .store
        .proposal_list(workspace_id, now_ms() - memories::PROPOSAL_MAX_AGE_MS)
        .unwrap_or_default()
        .into_iter()
        .take(RELATED)
        .collect();
    (found, open)
}

/// The message for the hidden conversation.
pub fn ask(transcript: &str, related: &[Memory], open: &[MemoryProposal], automation: bool) -> String {
    let mut s = format!(
        "{ASK_PREFIX} Don't use any tools; answer from what is below.\n\n\
         Workspace memory is shared by every future session and agent in this project. Decide whether this session \
         produced anything a future session should know that it could not easily work out from the code itself: a \
         decision and its reason, a convention, a gotcha (what failed and what works instead), or a fact about the \
         project's setup or outside services. Leave out what is only about this one task, what the code or git \
         history already makes plain, anything already in the memories or suggestions below, and anything secret.\n\n"
    );
    if automation {
        s.push_str(
            "This was a run of a scheduled automation that runs again and again. Most runs have nothing worth keeping: \
             suggest something only when this run found something new, such as a new failure, a changed outside fact \
             or a decision.\n\n",
        );
    }
    s.push_str(&format!(
        "Answer with only a JSON array of at most {MAX_PROPOSALS} items, most important first, and [] when there is \
         nothing worth keeping (that is a normal answer). Each item is one of:\n\
         {{\"action\": \"add\", \"kind\": \"decision\"|\"convention\"|\"gotcha\"|\"fact\", \"text\": \"the fact, one or two sentences\", \"why\": \"the reason or context\"}}\n\
         {{\"action\": \"supersede\", \"target\": \"mem_…\", \"kind\": …, \"text\": \"what is true now\", \"why\": \"why it changed\"}}\n\
         {{\"action\": \"retire\", \"target\": \"mem_…\", \"why\": \"why it is no longer true\"}}\n\
         Write each text so it makes sense on its own, months from now, to someone who never saw this session.\n\n"
    ));
    s.push_str("Current memories:\n");
    if related.is_empty() {
        s.push_str("(none)\n");
    }
    for m in related {
        s.push_str(&memories::line(m));
        s.push('\n');
    }
    if !open.is_empty() {
        s.push_str("\nSuggestions already waiting for the user (don't repeat them):\n");
        for p in open {
            s.push_str(&format!("- [{}] {}\n", p.action.as_str(), p.text));
        }
    }
    s.push_str("\nThe session:\n<transcript>\n");
    s.push_str(transcript);
    s.push_str("\n</transcript>");
    s
}

/// One checked suggestion from the answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub action: ProposalAction,
    pub target: Option<String>,
    pub text: String,
    pub why: String,
    pub kind: MemoryKind,
}

/// The suggestions in an answer: the JSON array in it, each item checked.
/// `live` says whether a memory id is a live memory of this workspace.
/// Items that don't check out are dropped.
pub fn parse(answer: &str, live: impl Fn(&str) -> bool) -> Vec<Draft> {
    let Some(start) = answer.find('[') else { return vec![] };
    let Some(end) = answer.rfind(']') else { return vec![] };
    if end < start {
        return vec![];
    }
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&answer[start..=end]) else {
        return vec![];
    };
    let mut out: Vec<Draft> = vec![];
    for it in items {
        let Some(action) = it["action"].as_str().and_then(ProposalAction::parse) else { continue };
        let kind = it["kind"].as_str().and_then(MemoryKind::parse).unwrap_or_default();
        let text = it["text"].as_str().unwrap_or_default();
        let why = it["why"].as_str().unwrap_or_default();
        let target = it["target"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
        let (Ok(text), Ok(why)) = (
            memories::clean("text", text, action != ProposalAction::Retire),
            memories::clean("why", why, false),
        ) else {
            continue;
        };
        match action {
            ProposalAction::Add if target.is_none() => {}
            ProposalAction::Add => continue,
            ProposalAction::Supersede | ProposalAction::Retire => match &target {
                Some(t) if live(t) => {}
                _ => continue,
            },
        }
        let d = Draft { action, target, text, why, kind };
        if out.iter().any(|o| o.text == d.text && o.target == d.target) {
            continue;
        }
        out.push(d);
        if out.len() == MAX_PROPOSALS {
            break;
        }
    }
    out
}

/// Store a session's suggestions and tell clients. Drops ones that repeat a
/// live memory or a waiting suggestion. Returns how many were kept.
pub fn store(ctx: &Ctx, session: &Session, agent: &str, drafts: Vec<Draft>) -> usize {
    let (_, open) = related(ctx, &session.workspace_id, &[]);
    let mut kept = 0;
    let title = session.title.clone();
    for d in drafts {
        if d.action != ProposalAction::Retire {
            if open.iter().any(|p| memories::overlap(&p.text, &d.text) >= memories::SIMILAR) {
                continue;
            }
            // Adding what is already known (replacing it is fine).
            if d.action == ProposalAction::Add
                && !memories::similar(ctx, &session.workspace_id, &d.text).unwrap_or_default().is_empty()
            {
                continue;
            }
        }
        let p = MemoryProposal {
            proposal_id: new_id("mprop"),
            workspace_id: session.workspace_id.clone(),
            session_id: session.session_id.clone(),
            session_title: title.clone(),
            action: d.action,
            target_memory_id: d.target,
            text: d.text,
            why: d.why,
            kind: d.kind,
            agent: Some(agent.to_string()),
            created_at: now_ms(),
        };
        match ctx.store.proposal_insert(&p) {
            Ok(()) => kept += 1,
            Err(e) => tracing::warn!(session = %session.session_id, "store a memory suggestion: {e:#}"),
        }
    }
    if kept > 0 {
        memories::publish_proposals(ctx, &session.workspace_id);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(seq: i64, kind: EventType, payload: Value) -> Event {
        Event { session_id: "s".into(), seq, kind, payload, ts: 0 }
    }

    #[test]
    fn small_sessions_are_not_reviewed() {
        let p = ev(1, EventType::Prompt, json!({"text": "hi"}));
        assert!(!worth_reviewing(std::slice::from_ref(&p)));
        assert!(worth_reviewing(&[p.clone(), ev(2, EventType::ToolCall, json!({"name": "Read"}))]));
        assert!(worth_reviewing(&[p.clone(), ev(2, EventType::Prompt, json!({"text": "more"}))]));
    }

    #[test]
    fn the_transcript_keeps_messages_calls_and_failures() {
        let t = transcript(&[
            ev(1, EventType::Prompt, json!({"text": "Fix the push"})),
            ev(2, EventType::AgentThought, json!({"text": "secret thinking"})),
            ev(3, EventType::ToolCall, json!({"name": "Bash: cargo test"})),
            ev(4, EventType::ToolResult, json!({"status": "failed", "output": "linker error"})),
            ev(5, EventType::ToolResult, json!({"status": "completed", "output": "lots of output"})),
            ev(6, EventType::ToolCall, json!({"name": "memory_save", "exposed_name": "agenthost__memory_save", "arguments": {"text": "x"}})),
            ev(7, EventType::AgentMessage, json!({"text": "Done"})),
        ]);
        assert!(t.contains("USER: Fix the push"));
        assert!(t.contains("TOOL: Bash: cargo test"));
        assert!(t.contains("FAILED: linker error"));
        assert!(t.contains("agenthost__memory_save"));
        assert!(t.contains("AGENT: Done"));
        assert!(!t.contains("secret thinking"));
        assert!(!t.contains("lots of output"));
    }

    #[test]
    fn a_long_transcript_keeps_its_start_and_end() {
        let evs: Vec<Event> = (0..200)
            .map(|i| ev(i, EventType::AgentMessage, json!({"text": format!("message {i} {}", "x".repeat(400))})))
            .collect();
        let t = transcript(&evs);
        assert!(t.contains("message 0 "));
        assert!(t.contains("message 199 "));
        assert!(t.contains("characters left out"));
        assert!(t.chars().count() < HEAD + TAIL + 100);
    }

    #[test]
    fn answers_are_checked() {
        let answer = r#"Here you go:
        [
          {"action": "add", "kind": "gotcha", "text": "cargo test needs --features voice for the voice tests", "why": "they are gated"},
          {"action": "supersede", "target": "mem_live", "kind": "decision", "text": "Use FTS5 first", "why": "simpler"},
          {"action": "supersede", "target": "mem_gone", "text": "x", "why": "y"},
          {"action": "retire", "target": "mem_live", "why": "no longer true"},
          {"action": "add", "text": "token ghp_abcdefghijklmnopqrstuvwxyz0123", "why": ""},
          {"action": "delete", "target": "mem_live"},
          {"action": "add", "text": "", "why": "empty"}
        ]"#;
        let d = parse(answer, |id| id == "mem_live");
        assert_eq!(d.len(), 3, "{d:?}");
        assert_eq!(d[0].kind, MemoryKind::Gotcha);
        assert_eq!(d[1].action, ProposalAction::Supersede);
        assert_eq!(d[2].action, ProposalAction::Retire);
        assert!(parse("[]", |_| true).is_empty());
        assert!(parse("nothing worth keeping", |_| true).is_empty());
        assert!(parse("[not json", |_| true).is_empty());
    }

    #[test]
    fn at_most_five() {
        let items: Vec<String> = (0..9)
            .map(|i| format!(r#"{{"action":"add","text":"fact number {i}","why":""}}"#))
            .collect();
        let d = parse(&format!("[{}]", items.join(",")), |_| true);
        assert_eq!(d.len(), MAX_PROPOSALS);
    }
}

#[cfg(test)]
mod dump {
    use super::*;
    use serde_json::json;

    /// Writes a realistic review message to $AGENTHOST_DUMP_REVIEW, to try it
    /// on a real agent by hand.
    #[test]
    #[ignore]
    fn dump_review_prompt() {
        let ev = |seq, kind, payload| Event { session_id: "s".into(), seq, kind, payload, ts: 0 };
        let events = vec![
            ev(1, EventType::Prompt, json!({"text": "The desktop pairing test keeps failing in CI, can you look?"})),
            ev(2, EventType::ToolCall, json!({"name": "Read crates/desktop/src/tests.rs"})),
            ev(3, EventType::ToolCall, json!({"name": "Bash: cargo test -p desktop pairing"})),
            ev(4, EventType::ToolResult, json!({"status": "failed", "output": "thread 'pairs_with_a_code' panicked: Operation not permitted (os error 1) binding /tmp/ah123/host.sock"})),
            ev(5, EventType::AgentMessage, json!({"text": "The test binds a Unix socket under /tmp. In this sandbox /tmp is read-only and sockets can't be bound, so it can only run in CI. In CI it fails about 1 in 10 runs because two tests share the same pairing code; I'll give each test its own code."})),
            ev(6, EventType::ToolCall, json!({"name": "Edit desktop/src/tests.rs"})),
            ev(7, EventType::Prompt, json!({"text": "ok. also we decided to keep macOS CI only on main or with the macos label, because it costs 10x"})),
            ev(8, EventType::AgentMessage, json!({"text": "Noted. I left the workflow as is: macOS jobs run on main or when the PR has the `macos` label."})),
            ev(9, EventType::Prompt, json!({"text": "thanks, push it"})),
            ev(10, EventType::ToolCall, json!({"name": "git_push", "exposed_name": "agenthost__git_push"})),
            ev(11, EventType::AgentMessage, json!({"text": "Pushed to agenthost/abc."})),
        ];
        let related = vec![Memory {
            memory_id: "mem_0001".into(),
            workspace_id: "ws".into(),
            text: "CI runs macOS jobs on every pull request".into(),
            why: "We want macOS coverage".into(),
            kind: MemoryKind::Decision,
            pinned: false,
            source: MemorySource::User,
            session_id: None,
            agent: None,
            superseded_by: None,
            retired_at: None,
            last_used_at: None,
            use_count: 0,
            created_at: 1_764_000_000_000,
            updated_at: 1_764_000_000_000,
        }];
        let text = ask(&transcript(&events), &related, &[], false);
        std::fs::write(std::env::var("AGENTHOST_DUMP_REVIEW").unwrap(), text).unwrap();
    }

    /// Reads a real agent's answer from $AGENTHOST_REVIEW_ANSWER and prints
    /// what the host would keep.
    #[test]
    #[ignore]
    fn parse_real_answer() {
        let a = std::fs::read_to_string(std::env::var("AGENTHOST_REVIEW_ANSWER").unwrap()).unwrap();
        for d in parse(&a, |id| id == "mem_0001") {
            println!("KEPT {d:?}");
        }
    }
}
