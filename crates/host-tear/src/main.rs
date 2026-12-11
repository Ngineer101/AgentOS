//! Tear model test of a session's message queue, against the real host and
//! the fake agent.
//!
//! Each trial opens a fresh host in its own folder, starts one session and
//! then lets Tear choose what a user does next: say something, start a long
//! turn, start a turn the host stops itself, send a message a second time,
//! stop the turn, take a waiting message back, resume a held queue. After
//! every step, once the session is at rest, the event log and the session
//! are checked against rules that hold whatever the order was.
//!
//! Run it from the repository root (the fake agent must be built first):
//!
//! ```sh
//! cargo build -p agenthost-fake-agent
//! tear test crates/host-tear/Cargo.toml --runs 100
//! ```

use agenthost_host::{Host as AgentHost, HostConfig};
use agenthost_proto::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tear_host::{serve_tests, Choice, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World};

/// How long one wait may take before the session counts as stuck.
const WAIT: Duration = Duration::from_secs(20);
/// The text of a turn that lasts until it is stopped.
const HOLD: &str = "sleep 600";
/// The text of a turn the host stops itself (the same call failing over and over).
const FAIL_LOOP: &str = "fail-loop";

/// The text of a turn in which the agent dies.
const CRASH: &str = "crash";
/// The text of a turn in which the agent lists every message it remembers.
const RECALL: &str = "recall";

/// What the user may do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// A message the agent answers at once with `echo: m<n>`.
    Say { n: u32 },
    /// A message whose turn lasts until it is stopped.
    Hold { n: u32 },
    /// A message whose turn the host stops, holding the queue back.
    FailLoop { n: u32 },
    /// A message sent a second time (a retry of the same prompt id).
    Resend { n: u32 },
    /// Stop the turn.
    Cancel,
    /// Take back the message with this seq.
    Remove { seq: i64 },
    /// Send the messages a held queue is keeping.
    ResumeQueue,
    /// A message that asks the agent which messages it remembers.
    Recall { n: u32 },
    /// A message whose turn kills the agent.
    Crash { n: u32 },
    /// Replace the sent message with this seq by `m<n>`, rewinding to before it.
    Edit { seq: i64, n: u32 },
    /// Stop the host and start it again on the same data.
    Restart,
    /// Bring a failed session back.
    Resume,
}

fn text_of(a: &Action) -> Option<(u32, String)> {
    match a {
        Action::Say { n } => Some((*n, format!("m{n}"))),
        Action::Hold { n } => Some((*n, HOLD.to_string())),
        Action::FailLoop { n } => Some((*n, FAIL_LOOP.to_string())),
        Action::Recall { n } => Some((*n, RECALL.to_string())),
        Action::Crash { n } => Some((*n, CRASH.to_string())),
        _ => None,
    }
}

/// What the test keeps: only what the host cannot tell it.
#[derive(Clone, Debug, Default, Serialize)]
pub struct State {
    /// The next message number.
    next: u32,
}

/// One real host with one session, for one trial.
pub struct App {
    rt: tokio::runtime::Runtime,
    host: Arc<AgentHost>,
    cfg: HostConfig,
    sid: String,
    dir: PathBuf,
    /// The log as it was before the last action: it may only have grown since.
    prior: Mutex<Vec<Event>>,
    /// Message number → (seq, text) of every message the host took.
    sent: Mutex<BTreeMap<u32, (i64, String)>>,
}

/// The session and its log at one moment.
struct View {
    session: Session,
    events: Vec<Event>,
    waiting: Vec<i64>,
}

impl View {
    fn started(&self) -> Vec<(i64, usize)> {
        self.events
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == EventType::SessionState && e.payload["state"] == "running")
            .filter_map(|(i, e)| e.payload["prompt_seq"].as_i64().map(|p| (p, i)))
            .collect()
    }

    /// The seqs of the events a rewind has not hidden.
    fn visible(&self) -> BTreeSet<i64> {
        active_events(&self.events).into_iter().map(|e| e.seq).collect()
    }

    /// The visible messages whose turns began, in the order they began.
    fn visible_started(&self) -> Vec<i64> {
        let vis = self.visible();
        self.started().into_iter().filter(|(p, i)| vis.contains(p) && vis.contains(&self.events[*i].seq)).map(|(p, _)| p).collect()
    }

    /// The visible messages, in order.
    fn visible_prompts(&self) -> Vec<i64> {
        let vis = self.visible();
        self.events.iter().filter(|e| e.kind == EventType::Prompt && vis.contains(&e.seq)).map(|e| e.seq).collect()
    }

    fn turn_ends(&self) -> usize {
        self.events.iter().filter(|e| e.kind == EventType::TurnEnd).count()
    }

    fn dropped(&self) -> Vec<(i64, String)> {
        self.events
            .iter()
            .filter(|e| e.kind == EventType::PromptDropped)
            .map(|e| (e.payload["prompt_seq"].as_i64().unwrap_or(-1), e.payload["reason"].as_str().unwrap_or("").to_string()))
            .collect()
    }

    fn prompt_text(&self, seq: i64) -> Option<&str> {
        self.events.iter().find(|e| e.seq == seq && e.kind == EventType::Prompt).and_then(|e| e.payload["text"].as_str())
    }

    /// The prompt whose turn is open (began and has not ended), if any.
    fn open_turn(&self) -> Option<i64> {
        let started = self.started();
        (started.len() > self.turn_ends()).then(|| started.last().unwrap().0)
    }

    fn running(&self) -> bool {
        matches!(self.session.state, SessionState::Running | SessionState::WaitingApproval)
    }

    /// At rest: nothing more will happen until the user does something.
    fn quiet(&self) -> bool {
        let s = &self.session;
        if s.state.is_terminal() {
            // A session that stopped says of each waiting message that it was not sent.
            return self.waiting.is_empty();
        }
        match self.open_turn() {
            // Only a turn that lasts until stopped is a resting place.
            Some(p) => s.state == SessionState::Running && self.prompt_text(p) == Some(HOLD),
            None => s.state == SessionState::Idle && (self.waiting.is_empty() || s.queue_paused),
        }
    }

    fn summary(&self) -> Value {
        let vis = self.visible();
        let log: Vec<String> = self
            .events
            .iter()
            .map(|e| {
                let p = &e.payload;
                let detail = match e.kind {
                    EventType::Prompt => format!("{:?}", p["text"].as_str().unwrap_or("")),
                    EventType::SessionState => format!("{} prompt={} {}", p["state"].as_str().unwrap_or(""), p["prompt_seq"], p["reason"].as_str().unwrap_or("")),
                    EventType::TurnEnd => format!("{} prompt={}", p["stop_reason"].as_str().unwrap_or(""), p["prompt_seq"]),
                    EventType::PromptDropped => format!("prompt={} {}", p["prompt_seq"], p["reason"].as_str().unwrap_or("")),
                    EventType::AgentMessage => format!("{:?}", p["text"].as_str().unwrap_or("")),
                    EventType::SessionCursor => format!("{}", p),
                    EventType::SessionRewound => format!("cutoff={} replaced={}", p["cutoff_seq"], p["replaced_prompt_seq"]),
                    _ => String::new(),
                };
                format!("{}{} {} {}", if vis.contains(&e.seq) { "" } else { "~" }, e.seq, serde_json::to_value(e.kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(), detail)
            })
            .collect();
        json!({
            "state": self.session.state.as_str(),
            "queue_paused": self.session.queue_paused,
            "waiting": self.waiting,
            "log": log,
        })
    }
}

fn fail(name: &str, message: impl Into<String>) -> Failure {
    Failure::assert(name, message)
}

impl App {
    fn view(&self) -> View {
        let store = &self.host.ctx.store;
        View {
            session: store.session_get(&self.sid).expect("session_get").expect("the session exists"),
            events: store.events_after(&self.sid, 0, 100_000).expect("events_after"),
            waiting: store.queued_prompts(&self.sid).expect("queued_prompts").iter().map(|e| e.seq).collect(),
        }
    }

    /// Wait until `done` says so; the view it said so of.
    fn until(&self, name: &str, what: &str, done: impl Fn(&View) -> bool) -> Result<View, Failure> {
        let deadline = Instant::now() + WAIT;
        loop {
            let v = self.view();
            if done(&v) {
                return Ok(v);
            }
            if Instant::now() > deadline {
                return Err(fail(name, format!("waited {}s for {what}: {}", WAIT.as_secs(), v.summary())));
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// Wait until the session is at rest, and still at rest a moment later.
    fn rest(&self) -> Result<View, String> {
        let deadline = Instant::now() + WAIT;
        let mut last: Option<i64> = None;
        loop {
            let v = self.view();
            let seq = v.events.last().map(|e| e.seq).unwrap_or(0);
            if v.quiet() {
                if last == Some(seq) {
                    return Ok(v);
                }
                last = Some(seq);
            } else {
                last = None;
            }
            if Instant::now() > deadline {
                return Err(format!("the session did not come to rest in {}s: {}", WAIT.as_secs(), v.summary()));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn send_prompt(&self, id: &str, text: &str) -> Result<SessionPromptResult, jsonrpc::RpcError> {
        let _g = self.rt.enter();
        self.host.sessions.prompt(
            SessionPromptParams { session_id: self.sid.clone(), prompt_id: id.into(), text: text.into(), attachments: vec![] },
            "tear",
        )
    }

    fn apply(&self, action: Action) -> Result<Value, Failure> {
        let before = self.view();
        *self.prior.lock().unwrap() = before.events.clone();
        match &action {
            Action::Say { .. } | Action::Hold { .. } | Action::FailLoop { .. } | Action::Recall { .. } | Action::Crash { .. } => {
                let (n, text) = text_of(&action).unwrap();
                let r = match self.send_prompt(&format!("p{n}"), &text) {
                    Ok(r) if before.session.state.is_terminal() => {
                        return Err(fail("stopped-session-takes-nothing", format!("a {} session took {text:?} (seq {})", before.session.state, r.seq)));
                    }
                    Ok(r) => r,
                    Err(_) if before.session.state.is_terminal() => {
                        let after = self.view();
                        if after.events.len() != before.events.len() {
                            return Err(fail("refused-records-nothing", format!("a refused message changed the log: {}", after.summary())));
                        }
                        return Ok(json!({"refused": "stopped"}));
                    }
                    Err(e) => {
                        // Only a full queue may refuse a message of a live session.
                        if before.waiting.len() >= MAX_QUEUED_PROMPTS && e.message.contains("already waiting") {
                            let after = self.view();
                            if after.events.len() != before.events.len() {
                                return Err(fail("refused-records-nothing", format!("a refused message changed the log: {}", after.summary())));
                            }
                            return Ok(json!({"refused": "full"}));
                        }
                        return Err(fail("prompt-accepted", format!("{text:?} was refused: {}", e.message)));
                    }
                };
                if !r.accepted {
                    return Err(fail("prompt-accepted", format!("a new message {text:?} was not accepted (seq {})", r.seq)));
                }
                self.sent.lock().unwrap().insert(n, (r.seq, text.clone()));
                if !before.running() {
                    // Said to a session that is not working: it is answered next,
                    // also ahead of what a held queue keeps.
                    let seq = r.seq;
                    self.until("prompt-starts", "the message's turn to begin", |v| v.started().iter().any(|(p, _)| *p == seq))?;
                    if text == RECALL {
                        // The agent remembers what the user can see: every visible
                        // message it was given, and none a rewind took away.
                        let want: Vec<String> = before.visible_started().iter().filter_map(|p| before.prompt_text(*p)).filter(|t| *t != RECALL).map(str::to_string).collect();
                        let after = self.until("recall-answered", "the agent to say what it remembers", |v| {
                            v.events.iter().any(|e| e.kind == EventType::TurnEnd && e.payload["prompt_seq"].as_i64() == Some(seq))
                        })?;
                        let said = after.events.iter().filter(|e| e.seq > seq && e.kind == EventType::AgentMessage).filter_map(|e| e.payload["text"].as_str()).find(|t| t.starts_with("recalled:")).unwrap_or("").to_string();
                        let got: Vec<String> = said.trim_start_matches("recalled:").trim().split(" | ").filter(|t| !t.is_empty()).map(str::to_string).collect();
                        if got != want {
                            return Err(Failure::mismatch("agent-remembers-what-is-visible", json!(want), json!({"agent": got, "log": after.summary()})));
                        }
                    }
                }
                Ok(json!({"seq": r.seq}))
            }
            Action::Resend { n } => {
                let (seq, text) = self.sent.lock().unwrap().get(n).cloned().ok_or_else(|| fail("harness", "resend of an unknown message"))?;
                let r = self.send_prompt(&format!("p{n}"), &text).map_err(|e| fail("resend-is-known", format!("a retried message was refused: {}", e.message)))?;
                if r.accepted || r.seq != seq {
                    return Err(Failure::mismatch("resend-is-known", json!({"seq": seq, "accepted": false}), json!({"seq": r.seq, "accepted": r.accepted})));
                }
                Ok(json!({"seq": r.seq}))
            }
            Action::Cancel => {
                let _g = self.rt.enter();
                let open = before.open_turn();
                self.host.sessions.cancel(&self.sid).map_err(|e| fail("cancel-accepted", e.message))?;
                if open.is_none() {
                    return Ok(json!({"stopped": false}));
                }
                let ends = before.turn_ends();
                let after = self.until("cancel-stops", "the stopped turn to end", |v| v.turn_ends() > ends)?;
                let end = after.events.iter().rfind(|e| e.kind == EventType::TurnEnd).unwrap();
                if end.payload["stop_reason"] != "cancelled" {
                    return Err(Failure::mismatch("cancel-stop-reason", "cancelled", end.payload["stop_reason"].clone()));
                }
                // What was waiting is not sent, and the log already says so of
                // each one: they are dropped before the agent is told to stop.
                for w in &before.waiting {
                    let reason = after.dropped().into_iter().find(|(p, _)| p == w).map(|(_, r)| r).unwrap_or_default();
                    if reason != "stopped" {
                        return Err(Failure::mismatch("cancel-drops-waiting", "stopped", reason));
                    }
                }
                Ok(json!({"stopped": true, "dropped": before.waiting}))
            }
            Action::Remove { seq } => {
                let was_waiting = before.waiting.contains(seq);
                let r = self.rt.block_on(self.host.sessions.remove_prompt(SessionPromptRemoveParams { session_id: self.sid.clone(), prompt_seq: *seq }));
                match (was_waiting, r) {
                    (true, Ok(())) => {
                        let after = self.until("remove-drops", "the removed message to be dropped", |v| v.dropped().iter().any(|(p, _)| p == seq))?;
                        let reason = after.dropped().into_iter().find(|(p, _)| p == seq).map(|(_, r)| r).unwrap_or_default();
                        if reason != "removed" {
                            return Err(Failure::mismatch("remove-drops", "removed", reason));
                        }
                        Ok(json!({"removed": true}))
                    }
                    (true, Err(e)) => Err(fail("remove-waiting", format!("a waiting message could not be taken back: {}", e.message))),
                    (false, Ok(())) => Err(fail("remove-only-waiting", format!("message {seq} was not waiting, yet removing it succeeded"))),
                    (false, Err(_)) => Ok(json!({"removed": false})),
                }
            }
            Action::Edit { seq, n } => {
                let text = format!("m{n}");
                let can = !before.session.state.is_terminal() && before.visible_started().contains(seq);
                let r = self.rt.block_on(async {
                    tokio::time::timeout(
                        WAIT,
                        self.host.sessions.edit_prompt(
                            SessionEditPromptParams { session_id: self.sid.clone(), prompt_seq: *seq, prompt_id: format!("p{n}"), text: text.clone(), attachments: vec![], restore_files: false },
                            "tear",
                        ),
                    )
                    .await
                });
                let r = r.map_err(|_| fail("edit-answers", format!("editing message {seq} got no answer in {}s: {}", WAIT.as_secs(), self.view().summary())))?;
                match (can, r) {
                    (true, Ok(r)) => {
                        if !r.accepted {
                            return Err(fail("edit-accepted", format!("the replacement of {seq} was not accepted")));
                        }
                        let new = r.seq;
                        self.sent.lock().unwrap().insert(*n, (new, text));
                        let after = self.until("edit-starts", "the replacement's turn to begin", |v| v.started().iter().any(|(p, _)| *p == new))?;
                        // What the user sees: what they saw when the edited
                        // message's turn began, then the replacement. (A held
                        // message's turn can begin after one that was said
                        // later; and a message edited away in the part of the
                        // log this rewind takes out is back as it was then.)
                        let began = before.started().iter().find(|(p, _)| p == seq).map(|(_, i)| before.events[*i].seq).unwrap_or(0);
                        let then: Vec<Event> = before.events.iter().filter(|e| e.seq < began).cloned().collect();
                        let mut want: Vec<i64> = active_events(&then).into_iter().filter(|e| e.kind == EventType::Prompt && e.seq != *seq).map(|e| e.seq).collect();
                        want.push(new);
                        let got = after.visible_prompts();
                        if got != want {
                            return Err(Failure::mismatch("edit-rewinds-to-the-message", json!(want), json!({"visible": got, "log": after.summary()})));
                        }
                        Ok(json!({"seq": new}))
                    }
                    (true, Err(e)) => Err(fail("edit-accepted", format!("message {seq} could not be edited: {}: {}", e.message, before.summary()))),
                    (false, Ok(r)) => Err(fail("edit-only-sent-messages", format!("message {seq} is not a sent, visible message, yet editing it succeeded (seq {})", r.seq))),
                    (false, Err(_)) => {
                        let after = self.view();
                        if after.events.len() != before.events.len() {
                            return Err(fail("refused-records-nothing", format!("a refused edit changed the log: {}", after.summary())));
                        }
                        Ok(json!({"refused": true}))
                    }
                }
            }
            Action::Restart => Err(fail("harness", "restart is handled by the host wrapper")),
            Action::Resume => {
                let r = self.rt.block_on(self.host.sessions.resume(&self.sid));
                r.map_err(|e| fail("resume-accepted", format!("{}: {}", e.message, before.summary())))?;
                self.until("resume-comes-back", "the resumed session to be idle", |v| v.session.state == SessionState::Idle)?;
                Ok(json!({"resumed": true}))
            }
            Action::ResumeQueue => {
                let _g = self.rt.enter();
                self.host.sessions.resume_queue(&self.sid).map_err(|e| fail("resume-accepted", e.message))?;
                if before.session.queue_paused {
                    self.until("resume-ends-hold", "the hold to end", |v| !v.session.queue_paused)?;
                }
                Ok(json!({"resumed": before.session.queue_paused}))
            }
        }
    }

    /// Stop the host as a restart does and open it again on the same data.
    fn restart(&mut self) -> Result<Value, Failure> {
        let before = self.view();
        *self.prior.lock().unwrap() = before.events.clone();
        self.host.ctx.set_stopping();
        self.rt.block_on(self.host.sessions.shutdown_and_wait(Duration::from_secs(10)));
        let host = self.rt.block_on(async { AgentHost::open(self.cfg.clone()) }).map_err(|e| fail("restart-opens", format!("{e:#}")))?;
        self.host = host;
        {
            let _g = self.rt.enter();
            self.host.sessions.resume_all().map_err(|e| fail("restart-resumes", format!("{e:#}")))?;
        }
        let was_live = !before.session.state.is_terminal();
        let after = self.until("restart-comes-back", "the session to be back after a restart", |v| {
            if was_live { v.session.state == SessionState::Idle && v.open_turn().is_none() } else { v.session.state.is_terminal() }
        })?;
        if was_live {
            if let Some(p) = before.open_turn() {
                let end = after.events.iter().find(|e| e.kind == EventType::TurnEnd && e.seq > before.events.last().map(|e| e.seq).unwrap_or(0));
                let reason = end.map(|e| e.payload["stop_reason"].clone()).unwrap_or(Value::Null);
                if reason != "interrupted" {
                    return Err(Failure::mismatch("restart-interrupts-the-turn", "interrupted", json!({"stop_reason": reason, "prompt": p, "log": after.summary()})));
                }
            }
            // What was waiting still is: a restart sends nothing by itself.
            if after.waiting != before.waiting {
                return Err(Failure::mismatch("restart-keeps-waiting", json!(before.waiting), json!({"waiting": after.waiting, "log": after.summary()})));
            }
        }
        Ok(json!({"restarted": true}))
    }

    /// The rules that hold of a session at rest, whatever happened before.
    fn check(&self) -> Result<(), Failure> {
        let v = self.view();
        let s = &v.session;
        let ev = &v.events;
        let show = || v.summary().to_string();

        // The log only grows: what was there before the last action still is.
        let prior = self.prior.lock().unwrap();
        if ev.len() < prior.len() || ev[..prior.len()] != prior[..] {
            return Err(fail("log-append-only", format!("events recorded before the last action changed: {}", show())));
        }
        drop(prior);

        // Seqs rise, and the session knows its last one.
        if let Some(w) = ev.windows(2).find(|w| w[1].seq <= w[0].seq) {
            return Err(fail("seq-rises", format!("seq {} follows {}", w[1].seq, w[0].seq)));
        }
        let last = ev.last().map(|e| e.seq).unwrap_or(0);
        if s.last_seq != last {
            return Err(Failure::mismatch("last-seq", last, s.last_seq));
        }

        // Each message has one fate: its turn began, it was dropped, or it waits.
        let started = v.started();
        let dropped = v.dropped();
        let mut seen = BTreeSet::new();
        for (p, _) in &started {
            if !seen.insert(*p) {
                return Err(fail("turn-begins-once", format!("the turn of message {p} began twice: {}", show())));
            }
        }
        // Said once where the apps can see it. (A drop a rewind hid is said
        // again after it, for a message that is still shown.)
        let vis_now = v.visible();
        let mut seen = BTreeSet::new();
        for e in ev.iter().filter(|e| e.kind == EventType::PromptDropped && vis_now.contains(&e.seq)) {
            let p = e.payload["prompt_seq"].as_i64().unwrap_or(-1);
            if !seen.insert(p) {
                return Err(fail("dropped-once", format!("message {p} is shown as dropped twice: {}", show())));
            }
        }
        let reasons: Vec<&str> = dropped.iter().map(|(_, r)| r.as_str()).collect();
        if let Some(r) = reasons.iter().find(|r| !["stopped", "removed", "ended", "rewound"].contains(r)) {
            return Err(fail("drop-reason-known", format!("unknown drop reason {r:?}: {}", show())));
        }
        let mut waits = vec![];
        for e in ev.iter().filter(|e| e.kind == EventType::Prompt) {
            let began = started.iter().any(|(p, _)| *p == e.seq);
            // (`rewound` is said of a message whose turn an edit took away:
            // it began, in a part of the log that is hidden now.)
            let gone = dropped.iter().any(|(p, r)| *p == e.seq && r != "rewound");
            let rewound = dropped.iter().any(|(p, r)| *p == e.seq && r == "rewound");
            if rewound && !began {
                return Err(fail("rewound-had-a-turn", format!("message {} is said to have lost its turn to a rewind, but never had one: {}", e.seq, show())));
            }
            match (began, gone || rewound) {
                (true, true) if !gone => {}
                (true, true) => return Err(fail("one-fate", format!("message {} both began and was dropped: {}", e.seq, show()))),
                (false, false) => waits.push(e.seq),
                _ => {}
            }
        }
        if waits != v.waiting {
            return Err(Failure::mismatch("waiting-agrees", json!({"log": waits}), json!({"store": v.waiting, "log_was": show()})));
        }

        // Turns do not overlap: each one ends before the next begins.
        let mut open: Option<i64> = None;
        for e in ev {
            if e.kind == EventType::SessionState && e.payload["state"] == "running" && e.payload["prompt_seq"].is_i64() {
                if let Some(o) = open {
                    return Err(fail("turns-do-not-overlap", format!("message {}'s turn began while {o}'s was open: {}", e.payload["prompt_seq"], show())));
                }
                open = e.payload["prompt_seq"].as_i64();
            } else if e.kind == EventType::TurnEnd {
                if open.is_none() {
                    return Err(fail("turn-ends-once", format!("a turn ended at seq {} with none open: {}", e.seq, show())));
                }
                if e.payload["prompt_seq"].is_i64() && e.payload["prompt_seq"].as_i64() != open {
                    return Err(fail("turn-end-names-its-prompt", format!("the turn end at seq {} names {} but {open:?} was open: {}", e.seq, e.payload["prompt_seq"], show())));
                }
                open = None;
            }
        }
        // The session's state agrees with the log.
        match (open, s.state) {
            (Some(_), SessionState::Running) | (None, SessionState::Idle) => {}
            (_, st) if st.is_terminal() => {}
            (o, st) => return Err(fail("state-agrees", format!("state {st} with open turn {o:?}: {}", show()))),
        }
        // A hold means something is held.
        if s.queue_paused && v.waiting.is_empty() {
            return Err(fail("hold-holds-something", format!("the queue is held back with nothing waiting: {}", show())));
        }
        // What waits is something the user can see.
        let vis = v.visible();
        if let Some(w) = v.waiting.iter().find(|w| !vis.contains(w)) {
            return Err(fail("waiting-is-visible", format!("message {w} waits to be sent, but a rewind hid it: {}", show())));
        }
        // Every message the user sees has a fate they can see: its turn began,
        // it was dropped, or it waits.
        for p in v.visible_prompts() {
            let began = started.iter().any(|(q, i)| *q == p && vis.contains(&ev[*i].seq));
            let gone = ev.iter().any(|e| e.kind == EventType::PromptDropped && e.payload["prompt_seq"].as_i64() == Some(p) && vis.contains(&e.seq));
            if began && gone {
                return Err(fail("visible-one-fate", format!("message {p} is shown both as answered and as not sent: {}", show())));
            }
            if !began && !gone && !v.waiting.contains(&p) {
                // (An edit's rewind once hid what became of an older message,
                // which the apps then showed as waiting for ever.)
                return Err(fail("visible-message-has-a-fate", format!("message {p} is shown, but its turn is hidden and it neither waits nor was dropped where the apps can see it: {}", show())));
            }
        }
        if open.is_none() && !s.queue_paused && !v.waiting.is_empty() {
            return Err(fail("nothing-left-waiting", format!("an idle session with no hold keeps messages waiting: {}", show())));
        }

        // Every plain message whose turn ended normally was answered once, and
        // nothing that was not sent was answered.
        let answers: Vec<&str> = ev.iter().filter(|e| e.kind == EventType::AgentMessage).filter_map(|e| e.payload["text"].as_str()).collect();
        for e in ev.iter().filter(|e| e.kind == EventType::Prompt) {
            let text = e.payload["text"].as_str().unwrap_or("");
            if !text.starts_with('m') {
                continue;
            }
            let want = format!("echo: {text}");
            let got = answers.iter().filter(|a| **a == want).count();
            let ended_normally = ev.iter().any(|t| t.kind == EventType::TurnEnd && t.payload["prompt_seq"].as_i64() == Some(e.seq) && t.payload["stop_reason"] == "end_turn");
            let expect = usize::from(ended_normally);
            if got != expect {
                return Err(fail("answered-once", format!("message {} ({text}) was answered {got} times, expected {expect}: {}", e.seq, show())));
            }
        }
        Ok(())
    }
}

fn fake_agent() -> PathBuf {
    std::env::var_os("AGENTHOST_FAKE_AGENT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/debug/agenthost-fake-agent")))
}

static TRIAL: AtomicU64 = AtomicU64::new(0);

/// A fresh folder for one trial: under `AGENTHOST_TEST_TMP` when set (agent
/// sandboxes have no writable `/tmp`), else where Tear says.
fn trial_dir(ctx: &HostCtx) -> PathBuf {
    let n = TRIAL.fetch_add(1, Ordering::SeqCst);
    let root = match std::env::var_os("AGENTHOST_TEST_TMP") {
        Some(r) => PathBuf::from(r),
        None if !ctx.data_dir.is_empty() => PathBuf::from(&ctx.data_dir),
        None => std::env::temp_dir(),
    };
    root.join(format!("tear-{}-{n}", std::process::id()))
}

pub struct SessionHost;

impl Host for SessionHost {
    type App = App;
    type Action = Action;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, ctx: &HostCtx) -> Result<App, Failure> {
        let agent = fake_agent();
        if !agent.exists() {
            return Err(fail("harness", format!("no fake agent at {}: run `cargo build -p agenthost-fake-agent`", agent.display())));
        }
        let dir = trial_dir(ctx);
        let _ = std::fs::remove_dir_all(&dir);
        let work = dir.join("work");
        std::fs::create_dir_all(&work).map_err(|e| fail("harness", format!("{}: {e}", work.display())))?;

        let mut cfg = HostConfig::in_dir(&dir);
        cfg.enable_fake_agent = true;
        cfg.fake_agent_unsandboxed = true;
        cfg.fake_agent_path = Some(agent);
        cfg.home_dir = dir.join("home");
        std::fs::create_dir_all(&cfg.home_dir).ok();
        let none = dir.join("no-package-managers");
        std::fs::create_dir_all(&none).ok();
        cfg.install_bin_dir = Some(none);
        cfg.integrations_url = None;
        cfg.favicon_url = None;

        let cfg_keep = cfg.clone();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| fail("harness", e.to_string()))?;
        let (host, sid) = rt.block_on(async {
            let host = AgentHost::open(cfg).map_err(|e| fail("harness", format!("open: {e:#}")))?;
            let ws = Workspace {
                workspace_id: "ws_test".into(),
                name: "work".into(),
                path: work.display().to_string(),
                kind: WorkspaceKind::Folder,
                network: NetworkProfile::default(),
                connectors: vec![],
                skills: Default::default(),
                memory: Default::default(),
                created_at: 0,
                default_agent: None,
                default_profile_id: None,
            };
            host.ctx.store.workspace_insert(&ws).map_err(|e| fail("harness", format!("workspace: {e:#}")))?;
            let s = host
                .sessions
                .create(SessionCreateParams { workspace_id: "ws_test".into(), agent: AgentKind::Fake, profile_id: None, title: None, note_id: None }, None)
                .await
                .map_err(|e| fail("session-created", e.message))?;
            Ok::<_, Failure>((host, s.session_id))
        })?;
        let app = App { rt, host, cfg: cfg_keep, sid, dir, prior: Mutex::new(vec![]), sent: Mutex::new(BTreeMap::new()) };
        app.until("session-becomes-idle", "the new session to be idle", |v| v.session.state == SessionState::Idle)?;
        Ok(app)
    }

    fn act(&self, app: &mut App, action: Action, _ctx: &HostCtx) -> Result<Value, Failure> {
        let r = if action == Action::Restart { app.restart() } else { app.apply(action.clone()) };
        // `TEAR_ACTION_LOG=<file>`: one line per action and what came of it,
        // to see what a batch of trials really did.
        if let Some(path) = std::env::var_os("TEAR_ACTION_LOG") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let tag = format!("{action:?}");
                let tag = tag.split([' ', '{']).next().unwrap_or("").to_string();
                let out = match &r {
                    Ok(v) => v.as_object().and_then(|o| o.iter().next().map(|(k, v)| if v.is_i64() { k.clone() } else { format!("{k}={v}") })).unwrap_or_default(),
                    Err(e) => format!("FAIL {}", e.name.clone().unwrap_or_default()),
                };
                let _ = writeln!(f, "{tag} {out}");
            }
        }
        r
    }

    fn settle(&self, app: &mut App, _ctx: &HostCtx) -> Result<(), String> {
        app.rest().map(|_| ())
    }

    fn observe(&self, app: &App, _ctx: &HostCtx) -> Option<Value> {
        Some(app.view().summary())
    }

    fn close(&self, app: App, _ctx: &HostCtx) {
        let App { rt, host, dir, .. } = app;
        host.ctx.set_stopping();
        rt.block_on(host.sessions.shutdown_and_wait(Duration::from_secs(10)));
        drop(host);
        rt.shutdown_timeout(Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub struct QueueTest;

impl Test for QueueTest {
    type State = State;
    type Action = Action;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "session-queue".to_owned(),
            description: Some("One session's messages: said, queued, retried, stopped, taken back, held, edited, and kept across a crash and a restart".to_owned()),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec!["host".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("host", SessionHost)
    }

    fn state(&self) -> State {
        State::default()
    }

    fn choices(&self, w: &World<'_, State>) -> Vec<Choice<Action>> {
        let app = w.app::<App>("host");
        let v = app.view();
        let n = w.state.next;
        let mut c = vec![
            Choice::exact(Action::Say { n }).weight(4),
            Choice::exact(Action::Hold { n }).weight(2),
            Choice::exact(Action::FailLoop { n }),
        ];
        if v.session.state.is_terminal() {
            // A stopped session takes nothing; it can be brought back.
            let mut c = vec![Choice::exact(Action::Say { n }), Choice::exact(Action::Restart)];
            if v.session.state == SessionState::Failed {
                c.push(Choice::exact(Action::Resume).weight(4));
            }
            return c;
        }
        c.push(Choice::exact(Action::Crash { n }));
        c.push(Choice::exact(Action::Restart));
        if v.open_turn().is_none() {
            c.push(Choice::exact(Action::Recall { n }).weight(2));
        }
        // Edit one of the last sent messages; and one that still waits, which must be refused.
        for p in v.visible_started().iter().rev().take(3) {
            c.push(Choice::exact(Action::Edit { seq: *p, n }));
        }
        if let Some(wq) = v.waiting.first() {
            c.push(Choice::exact(Action::Edit { seq: *wq, n }));
        }
        // A retry of the latest message the host took.
        if let Some((last, _)) = app.sent.lock().unwrap().iter().next_back() {
            c.push(Choice::exact(Action::Resend { n: *last }));
        }
        if v.open_turn().is_some() {
            c.push(Choice::exact(Action::Cancel).weight(2));
        }
        for seq in &v.waiting {
            c.push(Choice::exact(Action::Remove { seq: *seq }));
        }
        // And one the agent already has, which must be refused.
        if let Some((p, _)) = v.started().last() {
            c.push(Choice::exact(Action::Remove { seq: *p }));
        }
        if v.session.queue_paused {
            c.push(Choice::exact(Action::ResumeQueue).weight(2));
        }
        c
    }

    fn act(&self, w: &mut World<'_, State>, action: Action) -> Result<(), Failure> {
        if text_of(&action).is_some() || matches!(action, Action::Edit { .. }) {
            w.state.next += 1;
        }
        w.send("host", action);
        Ok(())
    }

    fn reply(&self, _w: &mut World<'_, State>, _sent: &Sent, _reply: Value) -> Result<(), Failure> {
        Ok(())
    }

    fn check(&self, w: &World<'_, State>) -> Result<(), Failure> {
        w.app::<App>("host").check()
    }
}

fn main() {
    let tests: Vec<Box<dyn tear_host::ErasedTest>> = vec![Box::new(QueueTest)];
    if let Err(err) = serve_tests(tests) {
        eprintln!("agenthost-host-tear: {err}");
        std::process::exit(1);
    }
}
