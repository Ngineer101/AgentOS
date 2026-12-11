//! Messages sent while the agent works, driven in process with the fake
//! agent: they are answered in order, survive a restart, and the log says
//! what became of each one.

mod common;

use agenthost_host::Host;
use agenthost_proto::*;
use std::sync::Arc;
use std::time::Duration;

const T: Duration = Duration::from_secs(30);

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

fn open(root: &std::path::Path) -> Arc<Host> {
    let cfg = common::test_config(root);
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let host = Host::open(cfg).unwrap();
    if host.ctx.store.workspace_get("ws_test").unwrap().is_none() {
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
        host.ctx.store.workspace_insert(&ws).unwrap();
    }
    host
}

async fn session(host: &Arc<Host>) -> String {
    let s = host
        .sessions
        .create(SessionCreateParams { workspace_id: "ws_test".into(), agent: AgentKind::Fake, profile_id: None, title: None, note_id: None }, None)
        .await
        .unwrap();
    s.session_id
}

/// Send a message; its `prompt` event's seq.
fn send(host: &Host, sid: &str, id: &str, text: &str) -> i64 {
    try_send(host, sid, id, text).unwrap().seq
}

fn try_send(host: &Host, sid: &str, id: &str, text: &str) -> Result<SessionPromptResult, jsonrpc::RpcError> {
    host.sessions.prompt(SessionPromptParams { session_id: sid.into(), prompt_id: id.into(), text: text.into(), attachments: vec![] }, "test")
}

fn events(host: &Host, sid: &str) -> Vec<Event> {
    host.ctx.store.events_after(sid, 0, 10_000).unwrap()
}

fn get(host: &Host, sid: &str) -> Session {
    host.ctx.store.session_get(sid).unwrap().unwrap()
}

/// Wait until `done` says so of the session and its events.
async fn until(host: &Host, sid: &str, what: &str, done: impl Fn(&Session, &[Event]) -> bool) -> Vec<Event> {
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let ev = events(host, sid);
        let s = get(host, sid);
        if done(&s, &ev) {
            return ev;
        }
        assert!(tokio::time::Instant::now() < deadline, "waiting for {what}: {s:#?} {ev:#?}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn running(s: &Session) -> bool {
    s.state == SessionState::Running
}

fn idle(s: &Session) -> bool {
    s.state == SessionState::Idle
}

fn turn_ends(ev: &[Event]) -> usize {
    ev.iter().filter(|e| e.kind == EventType::TurnEnd).count()
}

/// The seqs of the prompts whose turns began, in the order they began.
fn started(ev: &[Event]) -> Vec<i64> {
    ev.iter()
        .filter(|e| e.kind == EventType::SessionState && e.payload["state"] == "running")
        .filter_map(|e| e.payload["prompt_seq"].as_i64())
        .collect()
}

/// `(prompt_seq, reason)` of each message that was not sent.
fn dropped(ev: &[Event]) -> Vec<(i64, String)> {
    ev.iter()
        .filter(|e| e.kind == EventType::PromptDropped)
        .map(|e| (e.payload["prompt_seq"].as_i64().unwrap(), e.payload["reason"].as_str().unwrap().to_string()))
        .collect()
}

fn replies(ev: &[Event]) -> Vec<String> {
    ev.iter().filter(|e| e.kind == EventType::AgentMessage).map(|e| e.payload["text"].as_str().unwrap().to_string()).collect()
}

fn waiting(host: &Host, sid: &str) -> Vec<i64> {
    host.ctx.store.queued_prompts(sid).unwrap().iter().map(|e| e.seq).collect()
}

#[tokio::test]
async fn messages_sent_during_a_turn_are_answered_in_order() {
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    let first = send(&host, &sid, "p0", "sleep 0.6");
    until(&host, &sid, "the first turn", |s, _| running(s)).await;
    let a = send(&host, &sid, "pa", "one");
    let b = send(&host, &sid, "pb", "two");
    let c = send(&host, &sid, "pc", "three");
    assert_eq!(waiting(&host, &sid), vec![a, b, c], "they wait while the agent works");
    // The same message sent twice (a retry) waits once.
    let again = try_send(&host, &sid, "pb", "two").unwrap();
    assert_eq!((again.seq, again.accepted), (b, false));
    assert_eq!(waiting(&host, &sid), vec![a, b, c]);

    let ev = until(&host, &sid, "four turns", |s, ev| idle(s) && turn_ends(ev) == 4).await;
    assert_eq!(started(&ev), vec![first, a, b, c]);
    assert_eq!(replies(&ev), ["slept 0.6s", "echo: one", "echo: two", "echo: three"]);
    assert!(dropped(&ev).is_empty() && waiting(&host, &sid).is_empty());
    assert!(!get(&host, &sid).queue_paused);
    // Every message says the log tracks it, and each began after the turn before it ended.
    let prompts: Vec<&Event> = ev.iter().filter(|e| e.kind == EventType::Prompt).collect();
    assert!(prompts.iter().all(|e| e.payload["tracked"] == true), "{prompts:#?}");
    let pos = |pred: &dyn Fn(&Event) -> bool| ev.iter().position(pred).unwrap();
    let a_began = pos(&|e| e.kind == EventType::SessionState && e.payload["prompt_seq"] == a);
    let first_ended = pos(&|e| e.kind == EventType::TurnEnd && e.payload["prompt_seq"] == first);
    assert!(a_began > first_ended);
}

#[tokio::test]
async fn stop_does_not_send_what_was_waiting_and_says_so() {
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    send(&host, &sid, "p0", "sleep 30");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    let a = send(&host, &sid, "pa", "one");
    let b = send(&host, &sid, "pb", "two");
    host.sessions.cancel(&sid).unwrap();
    let ev = until(&host, &sid, "the stop", |s, ev| idle(s) && turn_ends(ev) == 1).await;
    assert_eq!(dropped(&ev), vec![(a, "stopped".to_string()), (b, "stopped".to_string())]);
    assert_eq!(ev.iter().find(|e| e.kind == EventType::TurnEnd).unwrap().payload["stop_reason"], "cancelled");
    assert!(waiting(&host, &sid).is_empty() && !get(&host, &sid).queue_paused);
    // Nothing more runs by itself; the message sent again does.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(started(&events(&host, &sid)).len(), 1);
    let again = send(&host, &sid, "pa2", "one");
    let ev = until(&host, &sid, "the message sent again", |s, ev| idle(s) && turn_ends(ev) == 2).await;
    assert_eq!(started(&ev).last(), Some(&again));
    assert_eq!(replies(&ev), ["echo: one"]);
}

#[tokio::test]
async fn what_is_said_right_after_stop_is_answered() {
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    send(&host, &sid, "p0", "sleep 30");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    let a = send(&host, &sid, "pa", "one");
    // Stop, and the next message before the agent has stopped.
    host.sessions.cancel(&sid).unwrap();
    let next = send(&host, &sid, "pn", "instead");
    let ev = until(&host, &sid, "the next turn", |s, ev| idle(s) && turn_ends(ev) == 2).await;
    assert_eq!(dropped(&ev), vec![(a, "stopped".to_string())]);
    assert_eq!(started(&ev).last(), Some(&next));
    assert_eq!(replies(&ev), ["echo: instead"]);
    assert!(!get(&host, &sid).queue_paused, "not held back: the user stopped the turn themselves");
}

#[tokio::test]
async fn a_waiting_message_can_be_taken_back_but_not_one_the_agent_has() {
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    let first = send(&host, &sid, "p0", "sleep 0.8");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    let a = send(&host, &sid, "pa", "one");
    let b = send(&host, &sid, "pb", "two");
    let remove = |seq: i64| host.sessions.remove_prompt(SessionPromptRemoveParams { session_id: sid.clone(), prompt_seq: seq });
    remove(a).await.unwrap();
    let e = remove(a).await.unwrap_err();
    assert!(e.message.contains("already has this message"), "{e:?}");
    let e = remove(first).await.unwrap_err();
    assert!(e.message.contains("already has this message"), "{e:?}");
    let ev = until(&host, &sid, "two turns", |s, ev| idle(s) && turn_ends(ev) == 2).await;
    assert_eq!(dropped(&ev), vec![(a, "removed".to_string())]);
    assert_eq!(started(&ev), vec![first, b]);
    assert_eq!(replies(&ev), ["slept 0.8s", "echo: two"]);
}

#[tokio::test]
async fn a_turn_that_does_not_finish_holds_the_queue_until_resumed() {
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    // The host stops this turn itself (the same call failing over and over).
    let first = send(&host, &sid, "p0", "fail-loop");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    let a = send(&host, &sid, "pa", "one");
    let b = send(&host, &sid, "pb", "two");
    let ev = until(&host, &sid, "the turn stopped by the host", |s, ev| idle(s) && turn_ends(ev) == 1).await;
    assert!(ev.iter().any(|e| e.kind == EventType::TurnEnd && e.payload["stop_reason"] == "cancelled" && e.payload["host_reason"].is_string()), "{ev:#?}");
    assert!(get(&host, &sid).queue_paused, "held back");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(started(&events(&host, &sid)), vec![first], "nothing is sent by itself");
    assert_eq!(waiting(&host, &sid), vec![a, b]);

    // What is said next is answered first; the others keep waiting.
    let now = send(&host, &sid, "pn", "now");
    let ev = until(&host, &sid, "the new message's turn", |s, ev| idle(s) && turn_ends(ev) == 2).await;
    assert_eq!(started(&ev), vec![first, now]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(waiting(&host, &sid), vec![a, b]);
    assert!(get(&host, &sid).queue_paused);

    host.sessions.resume_queue(&sid).unwrap();
    let ev = until(&host, &sid, "the resumed queue", |s, ev| idle(s) && turn_ends(ev) == 4).await;
    assert_eq!(started(&ev), vec![first, now, a, b]);
    assert!(dropped(&ev).is_empty());
    assert!(!get(&host, &sid).queue_paused);
    assert_eq!(replies(&ev)[replies(&ev).len() - 3..], ["echo: now", "echo: one", "echo: two"]);
}

#[tokio::test]
async fn taking_back_the_last_held_message_ends_the_hold() {
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    send(&host, &sid, "p0", "fail-loop");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    let a = send(&host, &sid, "pa", "one");
    until(&host, &sid, "the hold", |s, _| idle(s) && s.queue_paused).await;
    host.sessions.remove_prompt(SessionPromptRemoveParams { session_id: sid.clone(), prompt_seq: a }).await.unwrap();
    until(&host, &sid, "the hold to end", |s, _| !s.queue_paused).await;
    // And the next message is an ordinary one.
    let next = send(&host, &sid, "pn", "next");
    let ev = until(&host, &sid, "the next turn", |s, ev| idle(s) && turn_ends(ev) == 2).await;
    assert_eq!(started(&ev).last(), Some(&next));
    assert!(!get(&host, &sid).queue_paused);
}

#[tokio::test]
async fn waiting_messages_survive_a_restart_held_back() {
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    let first = send(&host, &sid, "p0", "sleep 30");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    let a = send(&host, &sid, "pa", "one");
    let b = send(&host, &sid, "pb", "two");
    host.ctx.set_stopping();
    host.sessions.shutdown_and_wait(Duration::from_secs(10)).await;
    drop(host);

    let host = open(dir.path());
    assert_eq!(waiting(&host, &sid), vec![a, b], "still in the store");
    assert_eq!(host.sessions.resume_all().unwrap(), 1);
    let ev = until(&host, &sid, "the session back", |s, _| idle(s) && s.queue_paused).await;
    assert!(ev.iter().any(|e| e.kind == EventType::TurnEnd && e.payload["stop_reason"] == "interrupted"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(started(&events(&host, &sid)), vec![first], "nothing is sent until the user says so");

    host.sessions.resume_queue(&sid).unwrap();
    let ev = until(&host, &sid, "both messages answered", |s, ev| idle(s) && started(ev).len() == 3 && turn_ends(ev) == 3).await;
    assert_eq!(started(&ev), vec![first, a, b]);
    assert_eq!(replies(&ev), ["echo: one", "echo: two"]);
    assert!(!get(&host, &sid).queue_paused && waiting(&host, &sid).is_empty());
}

#[tokio::test]
async fn a_session_that_fails_or_ends_says_its_waiting_messages_were_not_sent() {
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    send(&host, &sid, "p0", "sleep 0.3");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    let crash = send(&host, &sid, "pc", "crash");
    let a = send(&host, &sid, "pa", "one");
    let ev = until(&host, &sid, "the failure", |s, _| s.state == SessionState::Failed).await;
    assert_eq!(started(&ev).last(), Some(&crash));
    let ev = until(&host, &sid, "the drop", |_, ev| !dropped(ev).is_empty()).await;
    assert_eq!(dropped(&ev), vec![(a, "ended".to_string())]);
    assert!(waiting(&host, &sid).is_empty());
    // A failed session takes no more, and records nothing for the attempt.
    let n = events(&host, &sid).len();
    assert!(try_send(&host, &sid, "pz", "late").is_err());
    assert_eq!(events(&host, &sid).len(), n);

    let sid = session(&host).await;
    send(&host, &sid, "p0", "sleep 30");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    let a = send(&host, &sid, "pa", "one");
    host.sessions.end(&sid).await.unwrap();
    let ev = until(&host, &sid, "the end", |s, ev| s.state == SessionState::Ended && !dropped(ev).is_empty()).await;
    assert_eq!(dropped(&ev), vec![(a, "ended".to_string())]);
}

#[tokio::test]
async fn only_so_many_messages_wait() {
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    send(&host, &sid, "p0", "sleep 30");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    for i in 0..MAX_QUEUED_PROMPTS {
        send(&host, &sid, &format!("p{}", i + 1), "more");
    }
    let n = events(&host, &sid).len();
    let e = try_send(&host, &sid, "over", "one too many").unwrap_err();
    assert!(e.message.contains("already waiting"), "{e:?}");
    assert_eq!(events(&host, &sid).len(), n, "nothing recorded for it");
    // Taking one back makes room.
    let last = *waiting(&host, &sid).last().unwrap();
    host.sessions.remove_prompt(SessionPromptRemoveParams { session_id: sid.clone(), prompt_seq: last }).await.unwrap();
    send(&host, &sid, "room", "fits");
    host.sessions.end(&sid).await.unwrap();
}

/// After a restart a session with nothing to do keeps no agent running: it
/// is idle as before, and its agent starts (picking the conversation up)
/// with the first thing asked of it.
#[tokio::test]
async fn an_idle_session_starts_its_agent_again_only_when_needed() {
    let resumings = |ev: &[Event]| ev.iter().filter(|e| e.kind == EventType::SessionState && e.payload["reason"] == "resuming").count();
    let dir = tempdir();
    let host = open(dir.path());
    let sid = session(&host).await;
    send(&host, &sid, "p0", "hello");
    until(&host, &sid, "the first turn", |s, ev| idle(s) && turn_ends(ev) == 1).await;
    host.ctx.set_stopping();
    host.sessions.shutdown_and_wait(Duration::from_secs(10)).await;
    drop(host);

    let host = open(dir.path());
    assert_eq!(host.sessions.resume_all().unwrap(), 1);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let before = events(&host, &sid);
    assert!(idle(&get(&host, &sid)), "idle, as it was left");
    assert_eq!(resumings(&before), 0, "its agent was started with nothing to do");
    assert!(host.sessions.handle(&sid).is_some(), "it takes messages");

    send(&host, &sid, "p1", "again");
    let ev = until(&host, &sid, "the next turn", |s, ev| idle(s) && turn_ends(ev) == 2).await;
    assert_eq!(resumings(&ev), 1);
    assert_eq!(replies(&ev).last().map(String::as_str), Some("echo: again"));
    // Its first turn is not in the log a second time.
    assert_eq!(replies(&ev).iter().filter(|r| *r == "echo: hello").count(), 1);

    // Waiting again after another restart, it stops with the host without ever starting.
    host.ctx.set_stopping();
    host.sessions.shutdown_and_wait(Duration::from_secs(10)).await;
    drop(host);
    let host = open(dir.path());
    assert_eq!(host.sessions.resume_all().unwrap(), 1);
    tokio::time::sleep(Duration::from_millis(200)).await;
    host.ctx.set_stopping();
    host.sessions.shutdown_and_wait(Duration::from_secs(10)).await;
    assert_eq!(host.sessions.live_count(), 0, "a waiting session did not stop with the host");
    assert!(idle(&get(&host, &sid)));
    assert_eq!(resumings(&events(&host, &sid)), 1);
}

/// A session whose queue is held back after a restart, with one message
/// waiting in it: the host, the session and that message's seq.
async fn held(root: &std::path::Path) -> (Arc<Host>, String, i64) {
    let host = open(root);
    let sid = session(&host).await;
    send(&host, &sid, "p0", "sleep 30");
    until(&host, &sid, "the turn", |s, _| running(s)).await;
    let a = send(&host, &sid, "pa", "held");
    host.ctx.set_stopping();
    host.sessions.shutdown_and_wait(Duration::from_secs(10)).await;
    drop(host);
    let host = open(root);
    assert_eq!(host.sessions.resume_all().unwrap(), 1);
    until(&host, &sid, "the hold", |s, _| idle(s) && s.queue_paused).await;
    (host, sid, a)
}

async fn edit(host: &Host, sid: &str, seq: i64, id: &str, text: &str) -> i64 {
    let r = host
        .sessions
        .edit_prompt(SessionEditPromptParams { session_id: sid.into(), prompt_seq: seq, prompt_id: id.into(), text: text.into(), attachments: vec![], restore_files: false }, "test")
        .await
        .unwrap();
    assert!(r.accepted);
    r.seq
}

/// The messages an app shows as waiting: those it can see whose turn it
/// cannot see beginning and that it cannot see dropped (what the desktop's
/// `PromptFates::waiting` and the phone's transcript work out).
fn shown_waiting(ev: &[Event]) -> Vec<i64> {
    let vis = active_events(ev);
    let fated: Vec<i64> = vis
        .iter()
        .filter(|e| e.kind == EventType::PromptDropped || (e.kind == EventType::SessionState && e.payload["state"] == "running"))
        .filter_map(|e| e.payload["prompt_seq"].as_i64())
        .collect();
    vis.iter().filter(|e| e.kind == EventType::Prompt && e.payload["tracked"] == true && !fated.contains(&e.seq)).map(|e| e.seq).collect()
}

/// `(prompt_seq, reason)` of each drop an app can see.
fn shown_dropped(ev: &[Event]) -> Vec<(i64, String)> {
    let vis: Vec<Event> = active_events(ev).into_iter().cloned().collect();
    dropped(&vis)
}

fn shown_replies(ev: &[Event]) -> Vec<String> {
    let vis: Vec<Event> = active_events(ev).into_iter().cloned().collect();
    replies(&vis)
}

/// Editing a message drops what was held back from before it, and the apps
/// can see that: the drop is not hidden by the rewind.
#[tokio::test]
async fn an_edit_says_a_held_message_was_not_sent_where_the_apps_can_see_it() {
    let dir = tempdir();
    let (host, sid, a) = held(dir.path()).await;
    let now = send(&host, &sid, "pn", "now");
    until(&host, &sid, "the new message's turn", |s, ev| idle(s) && replies(ev).contains(&"echo: now".to_string())).await;
    assert_eq!(waiting(&host, &sid), vec![a]);

    edit(&host, &sid, now, "pe", "instead").await;
    let ev = until(&host, &sid, "the replacement's turn", |s, ev| idle(s) && replies(ev).contains(&"echo: instead".to_string())).await;
    assert_eq!(shown_dropped(&ev), vec![(a, "stopped".to_string())]);
    assert!(shown_waiting(&ev).is_empty(), "nothing shows as waiting: {ev:#?}");
    assert!(waiting(&host, &sid).is_empty() && !get(&host, &sid).queue_paused);
    assert_eq!(shown_replies(&ev), ["echo: instead"]);
    assert_eq!(dropped(&ev).len(), 1, "said once");
}

/// A held message answered after a later one loses its turn when that later
/// one is edited. It is then said not to have been sent, not left waiting.
#[tokio::test]
async fn an_edit_that_hides_a_held_message_s_turn_says_it_was_not_sent() {
    let dir = tempdir();
    let (host, sid, a) = held(dir.path()).await;
    let now = send(&host, &sid, "pn", "now");
    until(&host, &sid, "the new message's turn", |s, ev| idle(s) && replies(ev).contains(&"echo: now".to_string())).await;
    host.sessions.resume_queue(&sid).unwrap();
    until(&host, &sid, "the held message's turn", |s, ev| idle(s) && replies(ev).contains(&"echo: held".to_string())).await;

    edit(&host, &sid, now, "pe", "instead").await;
    let ev = until(&host, &sid, "the replacement's turn", |s, ev| idle(s) && replies(ev).contains(&"echo: instead".to_string())).await;
    assert_eq!(shown_dropped(&ev), vec![(a, "rewound".to_string())]);
    assert!(shown_waiting(&ev).is_empty(), "nothing shows as waiting: {ev:#?}");
    assert_eq!(shown_replies(&ev), ["echo: instead"]);
    assert!(waiting(&host, &sid).is_empty() && !get(&host, &sid).queue_paused);
}

/// The same while the edited message's turn is still going: the turn is
/// stopped for the edit, and what was held is dropped after the rewind.
#[tokio::test]
async fn an_edit_of_a_running_turn_drops_what_was_held_where_the_apps_can_see_it() {
    let dir = tempdir();
    let (host, sid, a) = held(dir.path()).await;
    let long = send(&host, &sid, "pl", "sleep 30");
    until(&host, &sid, "the long turn", |s, ev| running(s) && started(ev).last() == Some(&long)).await;

    edit(&host, &sid, long, "pe", "instead").await;
    let ev = until(&host, &sid, "the replacement's turn", |s, ev| idle(s) && replies(ev).contains(&"echo: instead".to_string())).await;
    assert_eq!(shown_dropped(&ev), vec![(a, "stopped".to_string())]);
    assert!(shown_waiting(&ev).is_empty(), "nothing shows as waiting: {ev:#?}");
    assert_eq!(dropped(&ev).len(), 1, "said once");
    assert_eq!(shown_replies(&ev), ["echo: instead"]);
    assert!(waiting(&host, &sid).is_empty() && !get(&host, &sid).queue_paused);
}

/// A log an older host wrote, where the rewind hides the drop of a held
/// message, is mended when the session comes back.
#[tokio::test]
async fn a_log_whose_rewind_hid_a_drop_is_mended_on_resume() {
    let dir = tempdir();
    let (host, sid, a) = held(dir.path()).await;
    let now = send(&host, &sid, "pn", "now");
    let ev = until(&host, &sid, "the new message's turn", |s, ev| idle(s) && replies(ev).contains(&"echo: now".to_string())).await;
    let began = ev.iter().find(|e| e.kind == EventType::SessionState && e.payload["prompt_seq"] == now).unwrap().seq;
    host.ctx.set_stopping();
    host.sessions.shutdown_and_wait(Duration::from_secs(10)).await;
    // As the older host left it: the drop first, then the marker that hides it.
    host.ctx.drop_queued(&sid, "stopped");
    host.ctx.append(&sid, EventType::SessionRewound, serde_json::json!({"cutoff_seq": began - 1, "replaced_prompt_seq": now, "restored_files": false})).unwrap();
    assert_eq!(shown_waiting(&events(&host, &sid)), vec![a], "the fault: it shows as waiting");
    drop(host);

    let host = open(dir.path());
    assert_eq!(host.sessions.resume_all().unwrap(), 1);
    let ev = until(&host, &sid, "the mended log", |_, ev| shown_waiting(ev).is_empty()).await;
    assert_eq!(shown_dropped(&ev), vec![(a, "stopped".to_string())], "said again, with the reason the rewind hid");
    // Once: coming back again adds nothing.
    let n = ev.len();
    host.ctx.set_stopping();
    host.sessions.shutdown_and_wait(Duration::from_secs(10)).await;
    drop(host);
    let host = open(dir.path());
    host.sessions.resume_all().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(events(&host, &sid).iter().filter(|e| e.kind == EventType::PromptDropped).count(), 2, "{n}");
}

/// A held message its sender took back stays taken back when an edit hides
/// that: it is not shown again as a message that was not sent.
#[tokio::test]
async fn an_edit_does_not_bring_back_a_message_that_was_taken_back() {
    let dir = tempdir();
    let (host, sid, a) = held(dir.path()).await;
    let now = send(&host, &sid, "pn", "now");
    until(&host, &sid, "the new message's turn", |s, ev| idle(s) && replies(ev).contains(&"echo: now".to_string())).await;
    host.sessions.remove_prompt(SessionPromptRemoveParams { session_id: sid.clone(), prompt_seq: a }).await.unwrap();

    edit(&host, &sid, now, "pe", "instead").await;
    let ev = until(&host, &sid, "the replacement's turn", |s, ev| idle(s) && replies(ev).contains(&"echo: instead".to_string())).await;
    assert_eq!(shown_dropped(&ev), vec![(a, "removed".to_string())]);
    assert!(shown_waiting(&ev).is_empty(), "nothing shows as waiting: {ev:#?}");
}
