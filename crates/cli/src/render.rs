//! Live event stream renderer for `run`, `chat`, and `session attach`.

use crate::util::{first_lines, truncate_str};
use agenthost_client::{as_event, Client};
use agenthost_proto::jsonrpc::Notification;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::io::Write;
use std::time::Duration;
use tokio::sync::mpsc;

pub async fn wait_ready(
    c: &Client,
    notes: &mut mpsc::Receiver<Notification>,
    sid: &str,
    _quiet: bool,
) -> Result<Session> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        let s = c.get_session(sid).await?;
        match s.state {
            SessionState::Idle | SessionState::Running | SessionState::WaitingApproval => {
                return Ok(s)
            }
            SessionState::Failed => {
                // The last event is the failure; show its fix and stderr.
                let mut extra = String::new();
                if c.subscribe(sid, s.last_seq - 1).await.is_ok() {
                    if let Ok(Some(n)) =
                        tokio::time::timeout(Duration::from_secs(2), notes.recv()).await
                    {
                        if let Some(e) = as_event(&n) {
                            if let Some(fix) = e.payload["fix"].as_str() {
                                extra.push_str(&format!("\n  fix: {fix}"));
                            }
                            if let Some(se) = e.payload["stderr"].as_str().filter(|s| !s.is_empty())
                            {
                                extra.push_str(&format!(
                                    "\n  agent output:\n    {}",
                                    first_lines(se, 15).replace('\n', "\n    ")
                                ));
                            }
                        }
                    }
                }
                bail!(
                    "session failed: {}{extra}",
                    s.state_reason.unwrap_or_default()
                );
            }
            SessionState::Ended => bail!("session ended"),
            _ => {}
        }
        if tokio::time::Instant::now() > deadline {
            bail!("session did not start within 120s");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Print notifications until the turn started by `prompt_seq` ends.
pub async fn follow_turn(notes: &mut mpsc::Receiver<Notification>, rd: &mut Renderer, prompt_seq: i64) {
    while let Some(n) = notes.recv().await {
        rd.note(&n);
        if let Some(e) = as_event(&n) {
            if e.kind == EventType::TurnEnd
                && e.payload["prompt_seq"]
                    .as_i64()
                    .map(|s| s >= prompt_seq)
                    .unwrap_or(true)
            {
                break;
            }
            if e.kind == EventType::SessionState
                && matches!(e.payload["state"].as_str(), Some("failed") | Some("ended"))
            {
                break;
            }
        }
    }
}

/// Turns events into a readable transcript.
pub struct Renderer {
    json: bool,
    streamed: String,
    pub last_seq: i64,
    pub skip_prompt_seq: Option<i64>,
}

impl Renderer {
    pub fn new(json: bool) -> Self {
        Self {
            json,
            streamed: String::new(),
            last_seq: 0,
            skip_prompt_seq: None,
        }
    }

    /// Returns true when a turn ended.
    pub fn note(&mut self, n: &Notification) -> bool {
        if self.json {
            println!(
                "{}",
                serde_json::to_string(&json!({"method": n.method, "params": n.params})).unwrap()
            );
            if let Some(e) = as_event(n) {
                self.last_seq = e.seq;
                return e.kind == EventType::TurnEnd;
            }
            return false;
        }
        if n.method == m::N_SESSION_DELTA {
            if let Ok(d) = serde_json::from_value::<SessionDelta>(n.params.clone()) {
                if d.kind == EventType::AgentMessage {
                    print!("{}", d.text);
                    self.streamed.push_str(&d.text);
                    let _ = std::io::stdout().flush();
                }
            }
            return false;
        }
        if n.method == m::N_DEVICE_REVOKED {
            println!("This device was removed.");
            return false;
        }
        let Some(e) = as_event(n) else { return false };
        self.last_seq = e.seq;
        let p = &e.payload;
        match e.kind {
            EventType::Prompt => {
                if self.skip_prompt_seq != Some(e.seq) {
                    println!("\n> {}", p["text"].as_str().unwrap_or(""));
                }
            }
            EventType::AgentMessage => {
                let text = p["text"].as_str().unwrap_or("");
                if !self.streamed.is_empty() && text.starts_with(self.streamed.as_str()) {
                    print!("{}", &text[self.streamed.len()..]);
                    println!();
                } else {
                    if !self.streamed.is_empty() {
                        println!();
                    }
                    println!("{text}");
                }
                self.streamed.clear();
            }
            EventType::SideQuestion => {
                println!("\n> /btw {}", p["text"].as_str().unwrap_or(""));
            }
            EventType::SideMessage => {
                println!("\x1b[2m(btw) {}\x1b[0m", p["text"].as_str().unwrap_or(""));
            }
            EventType::SideEnd => {}
            EventType::PromptDropped => {
                let why = match p["reason"].as_str().unwrap_or("") {
                    "stopped" => "the turn was stopped",
                    "removed" => "it was taken back",
                    _ => "the session ended",
                };
                println!("[a waiting message was not sent: {why}]");
            }
            EventType::AgentFile => {
                if let Ok(f) = serde_json::from_value::<AgentFile>(p.clone()) {
                    let what = if f.kind == AgentFileKind::Recording { "a recording" } else { "a file" };
                    let kb = f.attachment.size.div_ceil(1024);
                    println!("[sent you {what}] {} ({kb} KB, {})", f.attachment.name, f.attachment.attachment_id);
                    if let Some(c) = f.caption.filter(|c| !c.is_empty()) {
                        println!("  {}", first_lines(&c, 3));
                    }
                }
            }
            EventType::SubagentMessage => {
                // A subagent's words, under its call (one level: subagents
                // don't start subagents).
                let t = first_lines(p["text"].as_str().unwrap_or(""), 3);
                println!("\x1b[2m    │ {}\x1b[0m", t.replace('\n', "\n    │ "));
            }
            EventType::AgentThought => {
                let t = p["text"].as_str().unwrap_or("");
                println!("\x1b[2m(thinking) {}\x1b[0m", first_lines(t, 3));
            }
            EventType::ToolCall => {
                let args = match &p["arguments"] {
                    Value::Null => String::new(),
                    v => first_lines(&v.to_string(), 1),
                };
                let src = if p["source"] == "mcp" { " [mcp]" } else { "" };
                let indent = if p["parent_tool_call_id"].is_string() { "    " } else { "" };
                if let Some(sub) = p["subagent"].as_object() {
                    let what = sub
                        .get("description")
                        .and_then(Value::as_str)
                        .or(p["name"].as_str())
                        .unwrap_or("subagent");
                    let kind = sub
                        .get("agent_type")
                        .and_then(Value::as_str)
                        .map(|t| format!(" ({t})"))
                        .unwrap_or_default();
                    println!("{indent}\x1b[35m⤷ subagent: {what}{kind}\x1b[0m");
                } else {
                    println!(
                        "{indent}\x1b[36m⚙ {}{src}\x1b[0m {}",
                        p["name"].as_str().unwrap_or("tool"),
                        truncate_str(&args, 160)
                    );
                }
            }
            EventType::ToolResult => {
                let out = p["output"].as_str().unwrap_or("");
                let mark = if p["status"] == "completed" {
                    "✓"
                } else {
                    "✗"
                };
                let denied = if p["sandbox_denied"] == true {
                    " (blocked by the sandbox)"
                } else {
                    ""
                };
                let indent = if p["parent_tool_call_id"].is_string() { "    " } else { "" };
                println!(
                    "{indent}  {mark} {}{denied}",
                    truncate_str(&first_lines(out, 4), 400).replace('\n', &format!("\n{indent}    "))
                );
            }
            EventType::NetDenied => {
                let host = p["host"].as_str().unwrap_or("?");
                println!(
                    "\x1b[33m⛔ network: {host}:{} denied — {}\x1b[0m\n   allow it with: agenthost workspace set {} --add-host {host}",
                    p["port"],
                    p["reason"].as_str().unwrap_or(""),
                    p["workspace_id"].as_str().unwrap_or("<workspace>")
                );
            }
            EventType::ApprovalRequested => {
                println!(
                    "\x1b[35m⏸ approval needed: {} / {}  {}\x1b[0m\n   agenthost approve {}   |   agenthost deny {}",
                    p["connector_name"].as_str().unwrap_or(""),
                    p["tool"].as_str().unwrap_or(""),
                    truncate_str(&p["arguments"].to_string(), 200),
                    p["approval_id"].as_str().unwrap_or(""),
                    p["approval_id"].as_str().unwrap_or("")
                );
            }
            EventType::ApprovalResolved if p["withdrawn"] == true => {
                println!("  approval withdrawn: the agent stopped waiting");
            }
            EventType::ApprovalResolved => {
                println!(
                    "  approval {} by {}",
                    p["decision"].as_str().unwrap_or(""),
                    p["device"].as_str().unwrap_or("host")
                );
            }
            EventType::SessionState => {
                let state = p["state"].as_str().unwrap_or("");
                let reason = p["reason"]
                    .as_str()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default();
                if let Some(origin) = p.get("forked_from") {
                    let from = origin["title"]
                        .as_str()
                        .or_else(|| origin["session_id"].as_str())
                        .unwrap_or("previous session");
                    println!("\x1b[2m[forked from {from}]\x1b[0m");
                }
                if matches!(state, "failed" | "ended" | "starting" | "waiting_approval") {
                    println!("\x1b[2m[{state}{reason}]\x1b[0m");
                    if let Some(fix) = p["fix"].as_str() {
                        println!("   fix: {fix}");
                    }
                    if let Some(se) = p["stderr"].as_str().filter(|s| !s.is_empty()) {
                        println!("\x1b[2m{}\x1b[0m", first_lines(se, 12));
                    }
                }
            }
            EventType::TurnEnd => {
                if !self.streamed.is_empty() {
                    println!();
                    self.streamed.clear();
                }
                let sr = p["stop_reason"].as_str().unwrap_or("");
                if sr != "end_turn" {
                    let hr = p["host_reason"]
                        .as_str()
                        .map(|r| format!(" — {r}"))
                        .unwrap_or_default();
                    println!("\x1b[2m[turn {sr}{hr}]\x1b[0m");
                }
                return true;
            }
            EventType::SessionCursor => {}
            EventType::AgentChanged => {
                println!(
                    "\x1b[2m[handed from {} to {}]\x1b[0m",
                    p["from"]["name"].as_str().unwrap_or("one agent"),
                    p["to"]["name"].as_str().unwrap_or("another")
                );
            }
            EventType::SessionRewound => {
                let files = if p["restored_files"] == true {
                    " (files restored)"
                } else {
                    ""
                };
                println!("\x1b[2m[conversation rewound{files}]\x1b[0m");
            }
            EventType::DecisionRequested => {
                let title = p["title"].as_str().unwrap_or("decision");
                println!("\x1b[36m[decision requested: {title}]\x1b[0m");
            }
            EventType::DecisionResolved => {
                let label = p["option_label"]
                    .as_str()
                    .or(p["option_id"].as_str())
                    .or(p["note"].as_str())
                    .unwrap_or(if p["deferred"] == true { "deferred" } else { "answered" });
                println!("\x1b[2m[decision resolved: {label}]\x1b[0m");
            }
            EventType::PinBatchApplied => {
                let n = p["count"].as_u64().unwrap_or(0);
                println!("\x1b[2m[applied {n} review pin{}]\x1b[0m", if n == 1 { "" } else { "s" });
            }
        }
        false
    }
}

