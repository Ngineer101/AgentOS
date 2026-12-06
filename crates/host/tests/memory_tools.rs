//! The memory tools agents get through the gateway (`agenthost__memory_read`,
//! `_search`, `_write`): writes apply immediately with a reversible revision,
//! updating an existing page requires `expected_version`, secrets are refused,
//! and a workspace with memory off has no memory tools.

mod common;

use agenthost_proto::methods as m;
use agenthost_proto::*;
use common::*;
use serde_json::{json, Value};
use std::time::Duration;

const T: Duration = Duration::from_secs(20);

fn result<'a>(ev: &'a [Event], name: &str) -> &'a Event {
    ev.iter()
        .find(|e| e.kind == EventType::ToolResult && e.payload["name"] == name)
        .unwrap_or_else(|| panic!("no {name} result in {ev:#?}"))
}

/// What the agent was told: the fake agent repeats the tool's text.
fn said(ev: &[Event]) -> String {
    ev.iter()
        .filter(|e| e.kind == EventType::AgentMessage)
        .filter_map(|e| e.payload["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn agents_read_search_and_write_memory_pages() {
    let th = TestHost::start().await;
    let (c, mut n) = th.client().await;
    let ws = th.workspace_id(&c).await;
    let sid = c.create_session(&ws, AgentKind::Fake).await.unwrap().session_id;
    wait_state(&c, &sid, SessionState::Idle, T).await;
    c.subscribe(&sid, 0).await.unwrap();

    let write = |args: Value| format!("mcp agenthost__memory_write {args}");

    // Create a topic page immediately.
    c.prompt(
        &sid,
        &write(json!({
            "slug": "relay-push",
            "title": "Relay & Push",
            "summary": "Push notifications go through the relay",
            "body": "Push notifications go through the relay, which holds the APNs key.",
            "reason": "Documented APNs ownership"
        })),
    )
    .await
    .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let r = result(&ev, "memory_write");
    assert_eq!(r.payload["status"], "completed", "{r:?}");
    let rev_id = r.payload["revision_id"].as_str().expect("revision_id for Undo").to_string();

    let res: MemoryPagesResult = c.call(m::MEMORY_PAGES, json!({"workspace_id": ws})).await.unwrap();
    assert_eq!(res.topics.len(), 1);
    assert_eq!(res.topics[0].slug, "relay-push");
    assert_eq!(res.topics[0].version, 1);
    assert_eq!(res.topics[0].updated_by, MemoryActor::Agent);
    assert_eq!(res.topics[0].agent.as_deref(), Some("fake"));

    // Updating an existing page without expected_version is refused.
    c.prompt(
        &sid,
        &write(json!({
            "slug": "relay-push",
            "body": "Overwritten blindly",
            "reason": "Forgot to read first"
        })),
    )
    .await
    .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert_eq!(result(&ev, "memory_write").payload["status"], "failed");

    // Read the page, then update with matching expected_version.
    c.prompt(&sid, r#"mcp agenthost__memory_read {"slug":"relay-push"}"#).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(said(&ev).contains("APNs key") && said(&ev).contains("v1"), "{}", said(&ev));

    c.prompt(
        &sid,
        &write(json!({
            "slug": "relay-push",
            "body": "Push notifications go through the relay (protocol 6); the host never holds the APNs key.",
            "reason": "Clarified protocol 6",
            "expected_version": 1
        })),
    )
    .await
    .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert_eq!(result(&ev, "memory_write").payload["status"], "completed");

    // Search finds the page.
    c.prompt(&sid, r#"mcp agenthost__memory_search {"query":"APNs relay"}"#).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(said(&ev).contains("relay-push"), "{}", said(&ev));

    // A secret is refused.
    c.prompt(
        &sid,
        &write(json!({
            "slug": "brief",
            "body": "Deploy with ghp_abcdefghijklmnopqrstuvwxyz0123",
            "reason": "bad"
        })),
    )
    .await
    .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert_eq!(result(&ev, "memory_write").payload["status"], "failed");

    // Undo via memory.revert removes the first creation's revision cleanly (after reverting the update or directly).
    let revs: Vec<MemoryRevision> = c.call(m::MEMORY_REVISIONS, json!({"workspace_id": ws})).await.unwrap();
    assert_eq!(revs.len(), 2);
    assert_eq!(revs[1].revision_id, rev_id);
    let _: MemoryRevision = c.call(m::MEMORY_REVERT, json!({"revision_id": revs[0].revision_id})).await.unwrap();
    let res: MemoryPagesResult = c.call(m::MEMORY_PAGES, json!({"workspace_id": ws})).await.unwrap();
    assert!(res.topics[0].body.contains("Push notifications go through the relay, which holds the APNs key."));

    // With memory off, sessions here don't get the memory tools.
    let _: Workspace = c.call(m::WORKSPACE_UPDATE, json!({"workspace_id": ws, "memory": false})).await.unwrap();
    let sid2 = c.create_session(&ws, AgentKind::Fake).await.unwrap().session_id;
    wait_state(&c, &sid2, SessionState::Idle, T).await;
    c.subscribe(&sid2, 0).await.unwrap();
    c.prompt(&sid2, "mcp-list").await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let tools = said(&ev);
    assert!(tools.contains("agenthost__git_fetch"), "{tools}");
    assert!(!tools.contains("agenthost__memory_"), "{tools}");
}
