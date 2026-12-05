//! A session asks before reaching a host that is not allowed: the
//! connection waits for your answer. Yes lets that session reach it from
//! then on; no refuses it, and it is not asked about again.

mod common;

use agenthost_proto::methods as m;
use agenthost_proto::*;
use common::*;
use serde_json::json;
use std::time::Duration;

const T: Duration = Duration::from_secs(30);

/// curl through the session's proxy; .invalid never resolves, so a host you
/// allowed is still refused, but for its name rather than the list.
fn curl(host: &str) -> String {
    format!("sh curl -sS -m 20 -o /dev/null https://{host} ; echo done")
}

fn reasons(ev: &[Event], host: &str) -> Vec<String> {
    ev.iter()
        .filter(|e| e.kind == EventType::NetDenied && e.payload["host"] == host)
        .map(|e| e.payload["reason"].as_str().unwrap_or("").to_string())
        .collect()
}

#[tokio::test]
async fn a_host_that_is_not_allowed_is_asked_about() {
    let th = TestHost::start().await;
    let (c, mut n) = th.client().await;
    let ws = th.workspace_id(&c).await;
    let sid = c.create_session(&ws, AgentKind::Fake).await.unwrap().session_id;
    wait_state(&c, &sid, SessionState::Idle, T).await;
    c.subscribe(&sid, 0).await.unwrap();

    // Yes: the connection goes on, and the session keeps the host.
    c.prompt(&sid, &curl("yes.invalid")).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, |e| e.kind == EventType::ApprovalRequested).await;
    let req = ev.last().unwrap().payload.clone();
    assert_eq!(req["tool"], "network");
    assert_eq!(req["arguments"], json!({"host": "yes.invalid", "port": 443}));
    assert_eq!(req["summary"], "Reach yes.invalid from the sandbox");
    wait_state(&c, &sid, SessionState::WaitingApproval, T).await;
    c.request(m::APPROVAL_RESPOND, json!({"approval_id": req["approval_id"], "decision": "approve"})).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert_eq!(reasons(&ev, "yes.invalid"), vec!["name does not resolve"]);
    assert_eq!(c.get_session(&sid).await.unwrap().allowed_hosts, vec!["yes.invalid:443"]);

    // No: refused, and not asked about again in this session.
    c.prompt(&sid, &curl("no.invalid")).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, |e| e.kind == EventType::ApprovalRequested).await;
    let id = ev.last().unwrap().payload["approval_id"].clone();
    c.request(m::APPROVAL_RESPOND, json!({"approval_id": id, "decision": "deny"})).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert_eq!(reasons(&ev, "no.invalid"), vec!["you denied it"]);
    tokio::time::sleep(Duration::from_millis(2100)).await; // past the proxy's repeat filter
    c.prompt(&sid, &curl("no.invalid")).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(!ev.iter().any(|e| e.kind == EventType::ApprovalRequested));
    assert_eq!(reasons(&ev, "no.invalid"), vec!["you denied it earlier in this session"]);
    assert!(c.get_session(&sid).await.unwrap().allowed_hosts == vec!["yes.invalid:443"]);

    // A client that gives up withdraws the question.
    c.prompt(&sid, "sh curl -sS -m 2 -o /dev/null https://late.invalid ; echo done").await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(ev.iter().any(|e| e.kind == EventType::ApprovalResolved && e.payload["withdrawn"] == true), "{ev:#?}");
    assert_eq!(reasons(&ev, "late.invalid"), vec!["the agent stopped waiting for your answer"]);
    assert!(c.request(m::APPROVAL_LIST, json!({})).await.unwrap().as_array().unwrap().is_empty());
}
