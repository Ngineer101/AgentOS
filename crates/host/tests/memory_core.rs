//! Workspace memory driven in process: Brief + Topic Pages, revisions and
//! one-click revert, progressive-disclosure session start, and automatic
//! consolidation after substantive sessions accumulate.

mod common;

use agenthost_host::bus::BusMsg;
use agenthost_host::memories;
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
                default_agent: Some(AgentKind::Fake),
                default_profile_id: None,
            })
            .unwrap();
    }
    host
}

fn save(
    host: &Host,
    ws: &str,
    slug: &str,
    title: &str,
    summary: &str,
    body: &str,
    expected_version: Option<i64>,
) -> Result<MemoryPageSaveResult, jsonrpc::RpcError> {
    memories::page_save(
        &host.ctx,
        MemoryPageSaveParams {
            workspace_id: ws.into(),
            slug: slug.into(),
            title: title.into(),
            summary: summary.into(),
            body: body.into(),
            expected_version,
        },
    )
}

fn pages(host: &Host, ws: &str, query: Option<&str>) -> MemoryPagesResult {
    memories::pages(&host.ctx, &MemoryPagesParams { workspace_id: ws.into(), query: query.map(str::to_string) }).unwrap()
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
async fn pages_search_limits_and_reversible_changelog() {
    let dir = tempdir();
    let host = open(dir.path());
    let mut rx = host.ctx.bus.subscribe();

    // Invalid slugs, empty body, oversized body, secrets, missing workspace: refused.
    assert!(save(&host, "ws_a", "   ", "T", "S", "body", None).is_err());
    assert!(save(&host, "ws_a", "brief", "Brief", "", "  ", None).is_err());
    assert!(save(&host, "ws_a", "brief", "Brief", "", &"x".repeat(MAX_BRIEF_TEXT + 1), None).is_err());
    assert!(save(&host, "ws_a", "ci", "CI", "", "body", None).is_err(), "topic needs a summary");
    assert!(save(&host, "ws_a", "ci", "CI", "CI notes", "token ghp_abcdefghijklmnopqrstuvwxyz0123", None).is_err());
    assert!(save(&host, "ws_nope", "brief", "Brief", "", "body", None).is_err());

    // Create brief + two topics; ws_b stays isolated.
    let b1 = save(&host, "ws_a", "brief", "Brief", "", "- Push goes through the relay", None).unwrap();
    let ci = save(&host, "ws_a", "testing-ci", "Testing & CI", "Sandbox and macOS CI rules", "macOS jobs run on main or with macos label.", None).unwrap();
    let arch = save(&host, "ws_a", "architecture", "Architecture", "Relay vs host split", "The relay holds the APNs key.", None).unwrap();
    let _other = save(&host, "ws_b", "releases", "Releases", "Release cadence", "Releases are cut on Fridays.", None).unwrap();

    assert_eq!(b1.page.version, 1);
    assert_eq!(b1.revision.actor, MemoryActor::User);
    assert!(changes(&mut rx).len() >= 4);

    // Topics are ordered alphabetically by slug for deterministic prompt caching.
    let res = pages(&host, "ws_a", None);
    assert_eq!(res.brief.as_ref().unwrap().slug, BRIEF_SLUG);
    let slugs: Vec<&str> = res.topics.iter().map(|t| t.slug.as_str()).collect();
    assert_eq!(slugs, ["architecture", "testing-ci"]);

    // FTS search finds matches across title, summary, and body, isolated per workspace.
    assert_eq!(pages(&host, "ws_a", Some("APNs")).topics.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>(), ["architecture"]);
    assert_eq!(pages(&host, "ws_a", Some("macOS")).topics.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>(), ["testing-ci"]);
    assert!(pages(&host, "ws_a", Some("Fridays")).topics.is_empty());
    assert!(pages(&host, "ws_a", Some("\"NEAR( OR *")).topics.is_empty());

    // Optimistic concurrency rejects stale expected_version, accepts matching version.
    assert!(save(&host, "ws_a", "testing-ci", "Testing & CI", "Sandbox and macOS CI rules", "updated", Some(99)).is_err());
    let ci2 = save(&host, "ws_a", "testing-ci", "Testing & CI", "Sandbox and macOS CI rules", "macOS jobs run on main, label, or desktop changes.", Some(ci.page.version)).unwrap();
    assert_eq!(ci2.page.version, 2);
    assert_eq!(ci2.revision.changes[0].action, MemoryPageChangeKind::Updated);

    // Reverting the update restores the previous body and marks the revision reverted.
    let rev_undo = memories::revert(&host.ctx, &MemoryRevertParams { revision_id: ci2.revision.revision_id.clone() }).unwrap();
    assert_eq!(rev_undo.reverts.as_deref(), Some(ci2.revision.revision_id.as_str()));
    let after_revert = pages(&host, "ws_a", None);
    let restored_ci = after_revert.topics.iter().find(|t| t.slug == "testing-ci").unwrap();
    assert_eq!(restored_ci.body, "macOS jobs run on main or with macos label.");
    assert_eq!(restored_ci.version, 3);
    // Double-reverting the same revision is refused.
    assert!(memories::revert(&host.ctx, &MemoryRevertParams { revision_id: ci2.revision.revision_id.clone() }).is_err());

    // Deleting a page records a revision, and reverting brings it back.
    let del_rev = memories::page_delete(&host.ctx, &MemoryPageDeleteParams { workspace_id: "ws_a".into(), slug: arch.page.slug.clone() }).unwrap();
    assert_eq!(pages(&host, "ws_a", None).topics.len(), 1);
    memories::revert(&host.ctx, &MemoryRevertParams { revision_id: del_rev.revision_id }).unwrap();
    assert_eq!(pages(&host, "ws_a", None).topics.len(), 2);

    // Reverting a creation deletes the page.
    memories::revert(&host.ctx, &MemoryRevertParams { revision_id: b1.revision.revision_id }).unwrap();
    assert!(pages(&host, "ws_a", None).brief.is_none());

    // Revision history lists newest first.
    let revs = memories::revisions(&host.ctx, &MemoryRevisionsParams { workspace_id: "ws_a".into(), limit: Some(20) }).unwrap();
    assert!(revs.len() >= 6);
    assert!(revs.iter().any(|r| r.reverted_by.is_some()));

    // Topic page cap is enforced.
    for i in 0..MAX_TOPICS_PER_WORKSPACE {
        let _ = save(&host, "ws_b", &format!("topic-{i}"), &format!("Topic {i}"), "summary", "body", None);
    }
    // ws_b already had `releases` + 14 more = 15 topics; creating another must fail.
    assert!(save(&host, "ws_b", "one-too-many", "Too many", "summary", "body", None).is_err());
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
async fn session_starts_with_brief_and_topic_index_only() {
    let dir = tempdir();
    let host = open(dir.path());
    save(&host, "ws_a", "brief", "Brief", "", "- Always run cargo test before pushing", None).unwrap();
    save(&host, "ws_a", "testing-ci", "Testing & CI", "Sandbox limits and CI rules", "SECRET_TOPIC_DETAIL_NOT_DUMPED_AT_START", None).unwrap();

    let sid = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &sid, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &sid, "p1", "hello");
    until(&host, &sid, "first turn", |_, ev| turns(ev) == 1).await;
    send(&host, &sid, "p2", "follow up");
    let ev = until(&host, &sid, "second turn", |_, ev| turns(ev) == 2).await;

    let r = replies(&ev);
    assert!(r[0].contains("<workspace-memory>"), "{r:?}");
    assert!(
        r[0].find("hello").unwrap() < r[0].find("<workspace-memory>").unwrap(),
        "user prompt should precede injected workspace memory: {:?}",
        r[0]
    );
    assert!(r[0].contains("Always run cargo test before pushing"), "{r:?}");
    assert!(r[0].contains("- testing-ci: Sandbox limits and CI rules"), "{r:?}");
    assert!(!r[0].contains("SECRET_TOPIC_DETAIL_NOT_DUMPED_AT_START"), "topic body is loaded on demand, not dumped at start");
    assert!(!r[1].contains("workspace-memory"), "only injected on first turn");

    let started: Vec<&Event> = ev.iter().filter(|e| e.kind == EventType::SessionState && e.payload["state"] == "running").collect();
    assert_eq!(started[0].payload["memory"], serde_json::json!({"brief": true, "topics": 1}));
    assert!(started[1].payload.get("memory").is_none());

    // With memory off, sessions start without it.
    let mut ws = host.ctx.store.workspace_get("ws_a").unwrap().unwrap();
    ws.memory.enabled = false;
    host.ctx.store.workspace_update(&ws).unwrap();
    let sid2 = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &sid2, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &sid2, "p1", "hello");
    let ev = until(&host, &sid2, "turn", |_, ev| turns(ev) == 1).await;
    assert!(!replies(&ev)[0].contains("workspace-memory"));
}

#[tokio::test]
async fn workspace_memory_prevents_agent_session_info_update_from_overwriting_title() {
    let dir = tempdir();
    let host = open(dir.path());
    save(&host, "ws_a", "brief", "Brief", "", "- Always run cargo test before pushing", None).unwrap();
    save(&host, "ws_a", "testing-ci", "Testing & CI", "Sandbox limits and CI rules", "Details", None).unwrap();

    let sid = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &sid, "idle", |s, _| s.state == SessionState::Idle).await;

    // Simulate an agent (like Antigravity's `agy acp`) whose built-in titler
    // sees `<workspace-memory>` on turn 1 and emits `session_info_update` with
    // "Review workspace memory brief and topics".
    send(&host, &sid, "p1", "retitle Review workspace memory brief and topics");
    until(&host, &sid, "first turn", |_, ev| turns(ev) == 1).await;

    // The host ignores the tainted `session_info_update` and uses `ask_title`
    // (which ran in a clean conversation on the raw first prompt alone).
    until(&host, &sid, "asked title", |s, _| {
        s.title.as_deref() == Some("About retitle Review workspace memory")
    })
    .await;

    // A later `session_info_update` on the same conversation stays ignored too.
    send(&host, &sid, "p2", "retitle Review workspace memory brief");
    until(&host, &sid, "second turn", |_, ev| turns(ev) == 2).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let s = host.ctx.store.session_get(&sid).unwrap().unwrap();
    assert_eq!(s.title.as_deref(), Some("About retitle Review workspace memory"));

    // Without workspace memory injected, the agent's own `session_info_update`
    // title is still accepted and wins over `ask_title`.
    let mut ws = host.ctx.store.workspace_get("ws_a").unwrap().unwrap();
    ws.memory.enabled = false;
    host.ctx.store.workspace_update(&ws).unwrap();
    let sid2 = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &sid2, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &sid2, "p1", "retitle Agent picked this");
    until(&host, &sid2, "agent title", |s, _| {
        s.title.as_deref() == Some("Agent picked this")
    })
    .await;
}

#[tokio::test]
async fn auto_consolidates_after_threshold_substantive_sessions_and_supports_revert() {
    let dir = tempdir();
    let host = open(dir.path());

    // A trivial 1-prompt session does not count toward pending sessions.
    let small = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &small, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &small, "p1", "remember: Trivial sessions should not count");
    until(&host, &small, "one turn", |_, ev| turns(ev) == 1).await;
    host.sessions.end(&small).await.unwrap();
    assert_eq!(pages(&host, "ws_a", None).pending_sessions, 0);

    // Run CONSOLIDATE_THRESHOLD substantive sessions (2 prompts each).
    for i in 1..=CONSOLIDATE_THRESHOLD {
        let sid = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
        until(&host, &sid, "idle", |s, _| s.state == SessionState::Idle).await;
        if i == 1 {
            send(&host, &sid, "p1", "remember: Staging DB resets at 02:00 UTC");
        } else if i == 2 {
            send(&host, &sid, "p1", "topic: testing-ci | Testing & CI | CI and sandbox rules | Run cargo test with nextest");
        } else {
            send(&host, &sid, "p1", &format!("working on task {i}"));
        }
        until(&host, &sid, "turn 1", |_, ev| turns(ev) == 1).await;
        send(&host, &sid, "p2", "looks good, thanks");
        until(&host, &sid, "turn 2", |_, ev| turns(ev) == 2).await;
        host.sessions.end(&sid).await.unwrap();
        if i < CONSOLIDATE_THRESHOLD {
            assert_eq!(pages(&host, "ws_a", None).pending_sessions, i);
        }
    }

    // Wait for auto-consolidation to finish.
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let res = pages(&host, "ws_a", None);
        if res.brief.is_some() && !res.consolidating && res.pending_sessions == 0 {
            assert!(res.brief.as_ref().unwrap().body.contains("Staging DB resets at 02:00 UTC"));
            assert_eq!(res.topics.len(), 1);
            assert_eq!(res.topics[0].slug, "testing-ci");
            assert!(res.last_consolidated_at.is_some());
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "consolidation did not finish: {res:#?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Consolidation recorded a revision linking all 5 sessions, and reverting undoes both pages.
    let revs = memories::revisions(&host.ctx, &MemoryRevisionsParams { workspace_id: "ws_a".into(), limit: Some(10) }).unwrap();
    assert_eq!(revs.len(), 1);
    assert_eq!(revs[0].actor, MemoryActor::Consolidation);
    assert_eq!(revs[0].source_session_ids.len(), CONSOLIDATE_THRESHOLD);

    memories::revert(&host.ctx, &MemoryRevertParams { revision_id: revs[0].revision_id.clone() }).unwrap();
    let after = pages(&host, "ws_a", None);
    assert!(after.brief.is_none());
    assert!(after.topics.is_empty());
}

#[tokio::test]
async fn consolidation_handles_tool_permissions_and_retries_prose_reply() {
    let dir = tempdir();
    let host = open(dir.path());

    let sid = host.sessions.create(start("ws_a"), None).await.unwrap().session_id;
    until(&host, &sid, "idle", |s, _| s.state == SessionState::Idle).await;
    send(&host, &sid, "p1", "consolidate-test: prose-then-json");
    until(&host, &sid, "turn 1", |_, ev| turns(ev) == 1).await;
    send(&host, &sid, "p2", "thanks");
    until(&host, &sid, "turn 2", |_, ev| turns(ev) == 2).await;
    host.sessions.end(&sid).await.unwrap();
    assert_eq!(pages(&host, "ws_a", None).pending_sessions, 1);

    let triggered = memories::consolidate(
        &host.ctx,
        &MemoryConsolidateParams { workspace_id: "ws_a".into() },
    )
    .unwrap();
    assert!(triggered.started);

    let deadline = tokio::time::Instant::now() + T;
    loop {
        let res = pages(&host, "ws_a", None);
        if res.brief.is_some() && !res.consolidating && res.pending_sessions == 0 {
            assert!(res.last_error.is_none(), "unexpected error: {:?}", res.last_error);
            assert!(res.brief.as_ref().unwrap().body.contains("Retried after prose and permissions"));
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "consolidation did not succeed: {res:#?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
