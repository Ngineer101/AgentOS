//! The memory tools agents get through the gateway
//! (`agenthost__memory_save`, `_search`, `_retire`): saves go live, a save
//! like an existing memory is held, and a workspace with memory off has no
//! tools.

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
async fn agents_save_search_and_retire_memories() {
    let th = TestHost::start().await;
    let (c, mut n) = th.client().await;
    let ws = th.workspace_id(&c).await;
    let sid = c.create_session(&ws, AgentKind::Fake).await.unwrap().session_id;
    wait_state(&c, &sid, SessionState::Idle, T).await;
    c.subscribe(&sid, 0).await.unwrap();

    let save = |args: Value| format!("mcp agenthost__memory_save {args}");
    c.prompt(&sid, &save(json!({"text": "Push notifications go through the relay, which holds the APNs key", "why": "The host never holds it", "kind": "decision"})))
        .await
        .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let r = result(&ev, "memory_save");
    assert_eq!(r.payload["status"], "completed", "{r:?}");
    let id = r.payload["memory_id"].as_str().expect("the saved id, for Undo").to_string();
    let saved: Vec<Memory> = c.call(m::MEMORY_LIST, json!({"workspace_id": ws})).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!((saved[0].memory_id.as_str(), saved[0].source, saved[0].agent.as_deref()), (id.as_str(), MemorySource::Agent, Some("fake")));
    assert_eq!(saved[0].session_id.as_deref(), Some(sid.as_str()));

    // Saying it again is held, with the similar one shown.
    c.prompt(&sid, &save(json!({"text": "The relay holds the APNs key and sends push notifications", "why": "", "kind": "fact"})))
        .await
        .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(result(&ev, "memory_save").payload.get("memory_id").is_none());
    assert!(said(&ev).contains(&id), "{}", said(&ev));
    let list: Vec<Memory> = c.call(m::MEMORY_LIST, json!({"workspace_id": ws})).await.unwrap();
    assert_eq!(list.len(), 1);

    // Replacing it works.
    c.prompt(&sid, &save(json!({"text": "Push goes through the relay; it holds the APNs key", "why": "Protocol 6", "kind": "decision", "replaces": [id]})))
        .await
        .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let newer = result(&ev, "memory_save").payload["memory_id"].as_str().unwrap().to_string();
    let all: Vec<Memory> = c.call(m::MEMORY_LIST, json!({"workspace_id": ws, "include_old": true})).await.unwrap();
    let old = all.iter().find(|m| m.memory_id == id).unwrap();
    assert_eq!(old.superseded_by.as_deref(), Some(newer.as_str()));

    // A secret is refused.
    c.prompt(&sid, &save(json!({"text": "Deploy with ghp_abcdefghijklmnopqrstuvwxyz0123", "why": "", "kind": "fact"})))
        .await
        .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert_eq!(result(&ev, "memory_save").payload["status"], "failed");

    // Search, then retire.
    c.prompt(&sid, r#"mcp agenthost__memory_search {"query":"APNs relay"}"#).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(said(&ev).contains(&newer), "{}", said(&ev));
    c.prompt(&sid, &format!("mcp agenthost__memory_retire {}", json!({"memory_id": newer, "reason": "push moved"}))).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert_eq!(result(&ev, "memory_retire").payload["status"], "completed");
    let live: Vec<Memory> = c.call(m::MEMORY_LIST, json!({"workspace_id": ws})).await.unwrap();
    assert!(live.is_empty(), "{live:#?}");

    // With memory off, sessions here don't get the tools.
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
