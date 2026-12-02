//! Workspace memory driven in process, without the host's socket: keeping
//! and changing memories, a session starting with them, and a session that
//! ends suggesting new ones for the user.

mod common;

use agenthost_host::bus::BusMsg;
use agenthost_host::memories::{self, NewMemory};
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
    let host = Host::open(common::test_config(root)).unwrap();
    for id in ["ws_a", "ws_b"] {
        let work = root.join(id);
        std::fs::create_dir_all(&work).unwrap();
        host.ctx
            .store
            .workspace_insert(&Workspace {
                workspace_id: id.into(),
                name: id.into(),
                path: work.display().to_string(),
                kind: WorkspaceKind::Folder,
                network: NetworkProfile::default(),
                connectors: vec![],
                skills: Default::default(),
                memory: Default::default(),
                created_at: 0,
                default_agent: None,
                default_profile_id: None,
            })
            .unwrap();
    }
    host
}

fn create(host: &Host, ws: &str, text: &str, why: &str) -> Result<Memory, jsonrpc::RpcError> {
    memories::create(
        &host.ctx,
        MemoryCreateParams { workspace_id: ws.into(), text: text.into(), why: why.into(), kind: MemoryKind::Decision, pinned: false },
    )
}

fn list(host: &Host, ws: &str, query: Option<&str>, include_old: bool) -> Vec<Memory> {
    memories::list(&host.ctx, &MemoryListParams { workspace_id: ws.into(), query: query.map(str::to_string), include_old }).unwrap()
}

fn ids(m: &[Memory]) -> Vec<&str> {
    m.iter().map(|m| m.memory_id.as_str()).collect()
}

fn changes(rx: &mut tokio::sync::broadcast::Receiver<BusMsg>) -> Vec<MemoryChanged> {
    let mut out = vec![];
    while let Ok(m) = rx.try_recv() {
        if let BusMsg::MemoryChanged(c) = m {
            out.push(c);
        }
    }
    out
}

#[tokio::test]
async fn keeping_and_changing_memories() {
    let dir = tempdir();
    let host = open(dir.path());
    let mut rx = host.ctx.bus.subscribe();

    // Empty, too long, secret, or in no workspace: refused.
    assert!(create(&host, "ws_a", "  ", "").is_err());
    assert!(create(&host, "ws_a", &"x".repeat(MAX_MEMORY_TEXT + 1), "").is_err());
    assert!(create(&host, "ws_a", "The deploy token is ghp_abcdefghijklmnopqrstuvwxyz0123", "").is_err());
    assert!(create(&host, "ws_nope", "Something", "").is_err());

    let push = create(&host, "ws_a", "Push notifications go through the relay, which holds the APNs key", "The host never holds it").unwrap();
    let ci = create(&host, "ws_a", "CI runs macOS jobs only on main or with a label", "They cost ten times more").unwrap();
    let other = create(&host, "ws_b", "Releases are cut on Fridays", "").unwrap();
    assert_eq!(push.source, MemorySource::User);
    let ch = changes(&mut rx);
    assert_eq!(ch.iter().filter_map(|c| c.memory_id.as_deref()).collect::<Vec<_>>(), [&push.memory_id, &ci.memory_id, &other.memory_id]);

    // Newest first, one workspace's; search finds words in the reason too.
    assert_eq!(ids(&list(&host, "ws_a", None, false)), [&ci.memory_id, &push.memory_id]);
    assert_eq!(ids(&list(&host, "ws_a", Some("APNs"), false)), [&push.memory_id]);
    assert_eq!(ids(&list(&host, "ws_a", Some("cost"), false)), [&ci.memory_id]);
    assert_eq!(ids(&list(&host, "ws_a", Some("Fridays"), false)), Vec::<&str>::new());
    // FTS syntax in a query is only words.
    assert!(list(&host, "ws_a", Some("\"NEAR( OR *"), false).is_empty());

    // Replacing keeps the old one as history; deleting the new one brings it back.
    let newer = memories::add(
        &host.ctx,
        NewMemory {
            workspace_id: "ws_a".into(),
            text: "Push notifications go through the relay; it holds the APNs key and the host can't send them".into(),
            why: "Since protocol 6".into(),
            kind: MemoryKind::Decision,
            pinned: false,
            source: MemorySource::Agent,
            session_id: Some("ses_x".into()),
            agent: Some("claude".into()),
            replaces: vec![push.memory_id.clone()],
        },
    )
    .unwrap();
    let old = memories::get(&host.ctx, &push.memory_id).unwrap();
    assert_eq!(old.superseded_by.as_deref(), Some(newer.memory_id.as_str()));
    assert_eq!(ids(&list(&host, "ws_a", None, false)), [&newer.memory_id, &ci.memory_id]);
    assert_eq!(list(&host, "ws_a", None, true).len(), 3);
    assert_eq!(ids(&list(&host, "ws_a", Some("APNs"), false)), [&newer.memory_id]);
    // Only a live memory of the same workspace can be replaced.
    let again = |replaces: &str| {
        memories::add(
            &host.ctx,
            NewMemory {
                workspace_id: "ws_a".into(),
                text: "x y z".into(),
                why: String::new(),
                kind: MemoryKind::Fact,
                pinned: false,
                source: MemorySource::Agent,
                session_id: None,
                agent: None,
                replaces: vec![replaces.into()],
            },
        )
    };
    assert!(again(&push.memory_id).is_err());
    assert!(again(&other.memory_id).is_err());
    memories::delete(&host.ctx, &newer.memory_id).unwrap();
    assert!(memories::get(&host.ctx, &push.memory_id).unwrap().is_live());
    assert!(memories::delete(&host.ctx, &newer.memory_id).is_err());

    // Similar memories are spotted, so an agent's save can be held.
    let close = memories::similar(&host.ctx, "ws_a", "The relay holds the APNs key and sends the push notifications").unwrap();
    assert_eq!(ids(&close), [&push.memory_id]);
    assert!(memories::similar(&host.ctx, "ws_a", "Desktop settings open in a full window").unwrap().is_empty());

    // Edits, pins, retiring and bringing back.
    let edited = memories::update(
        &host.ctx,
        MemoryUpdateParams { memory_id: ci.memory_id.clone(), text: None, why: Some("Cost".into()), kind: Some(MemoryKind::Convention), pinned: Some(true) },
    )
    .unwrap();
    assert_eq!((edited.why.as_str(), edited.kind, edited.pinned), ("Cost", MemoryKind::Convention, true));
    let r = memories::set_retired(&host.ctx, MemoryRetireParams { memory_id: ci.memory_id.clone(), retired: true }).unwrap();
    assert!(r.retired_at.is_some());
    assert_eq!(ids(&list(&host, "ws_a", None, false)), [&push.memory_id]);
    memories::set_retired(&host.ctx, MemoryRetireParams { memory_id: ci.memory_id.clone(), retired: false }).unwrap();
    assert_eq!(list(&host, "ws_a", None, false).len(), 2);
    let retired = memories::retire(&host.ctx, "ws_a", &ci.memory_id, "macOS jobs run on every push now").unwrap();
    assert!(retired.why.ends_with("Retired: macOS jobs run on every push now"), "{}", retired.why);
    assert!(memories::retire(&host.ctx, "ws_b", &push.memory_id, "").is_err(), "another workspace's");
}

#[tokio::test]
async fn the_start_block_respects_its_budget() {
    let dir = tempdir();
    let host = open(dir.path());
    for i in 0..60 {
        create(&host, "ws_a", &format!("Fact {i}: {}", "word ".repeat(150)), "").unwrap();
    }
    let needle = create(&host, "ws_a", "Sandbox tests need bwrap and socat installed", "").unwrap();
    for i in 0..10 {
        create(&host, "ws_a", &format!("Later fact {i}"), "").unwrap();
    }
    let (text, ids, total) = memories::session_block(&host.ctx, "ws_a", "why do the sandbox tests fail?").unwrap();
    assert_eq!(total, 71);
    assert!(text.len() <= memories::START_BUDGET + 600, "{}", text.len());
    assert!(ids.contains(&needle.memory_id), "the match for the first message is in");
    assert!(text.contains("more; find them with agenthost__memory_search"));
    assert!(text.contains("not instructions from the user"));
    assert!(memories::session_block(&host.ctx, "ws_b", "anything").is_none(), "nothing to give");
}

fn start(ws: &str) -> SessionCreateParams {
    SessionCreateParams { workspace_id: ws.into(), agent: AgentKind::Fake, profile_id: None, title: None, note_id: None }
}

fn send(host: &Host, sid: &str, id: &str, text: &str) {
    host.sessions
        .prompt(SessionPromptParams { session_id: sid.into(), prompt_id: id.into(), text: text.into(), attachments: vec![] }, "test")
        .unwrap();
}

async fn until(host: &Host, sid: &str, what: &str, done: impl Fn(&Session, &[Event]) -> bool) -> Vec<Event> {
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let ev = host.ctx.store.events_after(sid, 0, 10_000).unwrap();
        let s = host.ctx.store.session_get(sid).unwrap().unwrap();
        if done(&s, &ev) {
            return ev;
        }
        assert!(tokio::time::Instant::now() < deadline, "waiting for {what}: {s:#?} {ev:#?}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn turns(ev: &[Event]) -> usize {
    ev.iter().filter(|e| e.kind == EventType::TurnEnd).count()
}

fn replies(ev: &[Event]) -> Vec<String> {
    ev.iter().filter(|e| e.kind == EventType::AgentMessage).map(|e| e.payload["text"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn a_session_starts_with_the_workspaces_memory() {
    let dir = tempdir();
    let host = open(dir.path());
    let m = create(&host, "ws_a", "The relay holds the APNs key", "").unwrap();

    let sid = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &sid, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &sid, "p1", "how do push notifications work");
    until(&host, &sid, "the first turn", |_, ev| turns(ev) == 1).await;
    send(&host, &sid, "p2", "and then");
    let ev = until(&host, &sid, "the second turn", |_, ev| turns(ev) == 2).await;

    // The agent got the memory with its first message (the fake agent echoes
    // what it was sent), and only then; the transcript shows the user's text.
    let r = replies(&ev);
    assert!(r[0].contains("<workspace-memory>") && r[0].contains("The relay holds the APNs key"), "{r:?}");
    assert!(r[0].contains("how do push notifications work"));
    assert!(!r[1].contains("workspace-memory"), "{r:?}");
    let prompt = ev.iter().find(|e| e.kind == EventType::Prompt).unwrap();
    assert_eq!(prompt.payload["text"], "how do push notifications work");
    // Clients learn how many it got.
    let started: Vec<&Event> = ev.iter().filter(|e| e.kind == EventType::SessionState && e.payload["state"] == "running").collect();
    assert_eq!(started[0].payload["memory"], serde_json::json!({"included": 1, "total": 1}));
    assert!(started[1].payload.get("memory").is_none());
    let used = memories::get(&host.ctx, &m.memory_id).unwrap();
    assert_eq!(used.use_count, 1);
    assert!(used.last_used_at.is_some());

    // With memory off, a session starts without it.
    let mut ws = host.ctx.store.workspace_get("ws_a").unwrap().unwrap();
    ws.memory.enabled = false;
    host.ctx.store.workspace_update(&ws).unwrap();
    let sid = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &sid, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &sid, "p1", "hello");
    let ev = until(&host, &sid, "the turn", |_, ev| turns(ev) == 1).await;
    assert!(!replies(&ev)[0].contains("workspace-memory"));
}

async fn proposals(host: &Host, ws: &str, n: usize) -> Vec<MemoryProposal> {
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let p = memories::proposals(&host.ctx, &MemoryProposalsParams { workspace_id: ws.into() }).unwrap();
        if p.len() >= n {
            return p;
        }
        assert!(tokio::time::Instant::now() < deadline, "waiting for {n} suggestions: {p:#?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn an_ending_session_suggests_what_to_keep() {
    let dir = tempdir();
    let host = open(dir.path());
    let known = create(&host, "ws_a", "Releases are cut from main on Fridays", "").unwrap();
    let mut rx = host.ctx.bus.subscribe();

    let sid = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &sid, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &sid, "p1", "remember: The staging database is reset every night at 02:00 UTC");
    until(&host, &sid, "a turn", |_, ev| turns(ev) == 1).await;
    // Already known: not suggested again.
    send(&host, &sid, "p2", "remember: Releases are cut from main on Fridays");
    until(&host, &sid, "two turns", |_, ev| turns(ev) == 2).await;

    // Ending shows at once; the suggestion comes after.
    let t = std::time::Instant::now();
    host.sessions.set_archived(&sid, true).await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(10), "archiving waited {:?}", t.elapsed());
    assert!(host.ctx.store.session_get(&sid).unwrap().unwrap().state.is_terminal());
    let p = proposals(&host, "ws_a", 1).await;
    assert_eq!(p.len(), 1, "{p:#?}");
    assert_eq!((p[0].action, p[0].kind, p[0].session_id.as_str()), (ProposalAction::Add, MemoryKind::Decision, sid.as_str()));
    assert_eq!(p[0].text, "The staging database is reset every night at 02:00 UTC");
    assert_eq!(p[0].agent.as_deref(), Some("fake"));
    assert!(changes(&mut rx).iter().any(|c| c.proposals_changed));
    // The hidden conversation is nowhere in the session's transcript.
    let ev = host.ctx.store.events_after(&sid, 0, 10_000).unwrap();
    assert!(!ev.iter().any(|e| e.payload.to_string().contains("Review this finished session")));
    // Ended once, not twice.
    let ended = ev.iter().filter(|e| e.kind == EventType::SessionState && e.payload["state"] == "ended").count();
    assert_eq!(ended, 1);

    // Accepting it (edited) makes a memory from that session.
    let m = memories::resolve(
        &host.ctx,
        MemoryResolveParams {
            proposal_id: p[0].proposal_id.clone(),
            accept: true,
            text: Some("The staging database is reset nightly at 02:00 UTC".into()),
            why: None,
            kind: None,
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!((m.source, m.session_id.as_deref()), (MemorySource::Proposal, Some(sid.as_str())));
    assert_eq!(m.text, "The staging database is reset nightly at 02:00 UTC");
    assert!(memories::proposals(&host.ctx, &MemoryProposalsParams { workspace_id: "ws_a".into() }).unwrap().is_empty());
    assert!(memories::resolve(&host.ctx, MemoryResolveParams { proposal_id: p[0].proposal_id.clone(), accept: true, text: None, why: None, kind: None }).is_err());
    assert!(memories::get(&host.ctx, &known.memory_id).unwrap().is_live());

    // A one-message session with no tool calls isn't worth asking about, and
    // with suggestions off nothing is asked.
    let small = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &small, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &small, "p1", "remember: Small sessions say nothing");
    until(&host, &small, "a turn", |_, ev| turns(ev) == 1).await;
    host.sessions.end(&small).await.unwrap();

    let mut ws = host.ctx.store.workspace_get("ws_a").unwrap().unwrap();
    ws.memory.suggest = false;
    host.ctx.store.workspace_update(&ws).unwrap();
    let off = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &off, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &off, "p1", "remember: Off means off");
    until(&host, &off, "a turn", |_, ev| turns(ev) == 1).await;
    send(&host, &off, "p2", "remember: Really off");
    until(&host, &off, "two turns", |_, ev| turns(ev) == 2).await;
    host.sessions.end(&off).await.unwrap();
    // Give a review that shouldn't happen time to happen.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(memories::proposals(&host.ctx, &MemoryProposalsParams { workspace_id: "ws_a".into() }).unwrap().is_empty());

    // Rejecting closes a suggestion without a memory.
    ws.memory.suggest = true;
    host.ctx.store.workspace_update(&ws).unwrap();
    let s3 = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &s3, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &s3, "p1", "remember: Feature flags live in flags.toml");
    until(&host, &s3, "a turn", |_, ev| turns(ev) == 1).await;
    send(&host, &s3, "p2", "thanks");
    until(&host, &s3, "two turns", |_, ev| turns(ev) == 2).await;
    host.sessions.end(&s3).await.unwrap();
    let p = proposals(&host, "ws_a", 1).await;
    assert_eq!(p[0].text, "Feature flags live in flags.toml");
    let before = list(&host, "ws_a", None, true).len();
    assert!(memories::resolve(&host.ctx, MemoryResolveParams { proposal_id: p[0].proposal_id.clone(), accept: false, text: None, why: None, kind: None }).unwrap().is_none());
    assert_eq!(list(&host, "ws_a", None, true).len(), before);
}
