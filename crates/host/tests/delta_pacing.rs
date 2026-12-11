//! Protocol 33: a client that acknowledges `session.delta` gets streaming
//! text one batch at a time, merged while it waits; other clients get every
//! chunk as before. In process, without the host's socket.

mod common;

use agenthost_client::Client;
use agenthost_host::api::{serve_connection, Principal};
use agenthost_host::bus::BusMsg;
use agenthost_host::Host;
use std::sync::Arc;
use agenthost_proto::methods::{self as m, Capability};
use agenthost_proto::*;
use common::*;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc;

const T: Duration = Duration::from_secs(20);

fn delta(sid: &str, text: &str) -> BusMsg {
    BusMsg::Delta(SessionDelta {
        session_id: sid.into(),
        kind: EventType::AgentMessage,
        text: text.into(),
        side_id: None,
    })
}

/// The next `session.delta` text, or `None` if none comes within `wait`.
async fn next_delta(rx: &mut mpsc::Receiver<String>, wait: Duration) -> Option<String> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let line = tokio::time::timeout_at(deadline, rx.recv()).await.ok()??;
        let v: Value = serde_json::from_str(&line).unwrap();
        if v["method"] == m::N_SESSION_DELTA {
            return Some(v["params"]["text"].as_str().unwrap().to_string());
        }
    }
}

/// A phone connection driven by hand: `hello` (with or without `delta_ack`)
/// and a subscription to `sid`, answers read off before returning.
async fn phone(th: &Th, sid: &str, delta_ack: bool) -> (mpsc::Sender<String>, mpsc::Receiver<String>) {
    let (tx, rx) = mpsc::channel(64);
    let (otx, mut orx) = mpsc::channel(256);
    let host = th.host.clone();
    let principal = Principal {
        device_id: Some("dev_test".into()),
        capabilities: Capability::phone(),
        label: "test phone".into(),
    };
    tokio::spawn(async move { serve_connection(host, principal, rx, otx).await });
    let last: i64 = th.host.ctx.store.session_get(sid).unwrap().unwrap().last_seq;
    for req in [
        json!({"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol_version":PROTOCOL_VERSION,"delta_ack":delta_ack}}),
        json!({"jsonrpc":"2.0","id":2,"method":m::EVENTS_SUBSCRIBE,"params":{"session_id":sid,"after_seq":last}}),
    ] {
        tx.send(req.to_string()).await.unwrap();
    }
    let mut answered = 0;
    while answered < 2 {
        let v: Value = serde_json::from_str(&orx.recv().await.unwrap()).unwrap();
        if v.get("id").is_some_and(|i| !i.is_null()) {
            assert!(v.get("error").is_none(), "{v}");
            answered += 1;
        }
    }
    // The subscription starts just after its answer: give it a moment to
    // be listening before the test publishes.
    tokio::time::sleep(Duration::from_millis(200)).await;
    (tx, orx)
}

/// A host that isn't serving on its socket.
struct Th {
    host: Arc<Host>,
    dir: tempfile::TempDir,
}

fn open() -> Th {
    let dir = short_tempdir();
    let host = Host::open(test_config(dir.path())).unwrap();
    Th { host, dir }
}

async fn session(th: &Th) -> String {
    let (tx, rx) = mpsc::channel(64);
    let (otx, orx) = mpsc::channel(256);
    tokio::spawn(serve_connection(th.host.clone(), Principal::local(), rx, otx));
    let (c, _n) = Client::over(tx, orx, "test").await.unwrap();
    let work = th.dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let ws = c.add_workspace(work.to_str().unwrap(), None).await.unwrap();
    let s = c.create_session(&ws.workspace_id, AgentKind::Fake).await.unwrap();
    wait_state(&c, &s.session_id, SessionState::Idle, T).await;
    s.session_id
}

#[tokio::test]
async fn acknowledged_text_goes_one_merged_batch_at_a_time() {
    let th = open();
    let sid = session(&th).await;
    let (tx, mut rx) = phone(&th, &sid, true).await;
    let bus = &th.host.ctx.bus;

    bus.publish(delta(&sid, "a"));
    assert_eq!(next_delta(&mut rx, T).await.as_deref(), Some("a"));
    // Unacknowledged: what follows waits on the host, merged.
    for t in ["b", "c", "d"] {
        bus.publish(delta(&sid, t));
    }
    assert_eq!(next_delta(&mut rx, Duration::from_millis(500)).await, None);

    // An ack for another session releases nothing.
    tx.send(json!({"jsonrpc":"2.0","method":m::N_SESSION_DELTA_ACK,"params":{"session_id":"ses_other"}}).to_string())
        .await
        .unwrap();
    assert_eq!(next_delta(&mut rx, Duration::from_millis(300)).await, None);

    tx.send(json!({"jsonrpc":"2.0","method":m::N_SESSION_DELTA_ACK,"params":{"session_id":sid}}).to_string())
        .await
        .unwrap();
    assert_eq!(next_delta(&mut rx, T).await.as_deref(), Some("bcd"));
}

#[tokio::test]
async fn a_client_that_stops_acknowledging_still_gets_text() {
    let th = open();
    let sid = session(&th).await;
    let (_tx, mut rx) = phone(&th, &sid, true).await;
    th.host.ctx.bus.publish(delta(&sid, "a"));
    assert_eq!(next_delta(&mut rx, T).await.as_deref(), Some("a"));
    th.host.ctx.bus.publish(delta(&sid, "b"));
    th.host.ctx.bus.publish(delta(&sid, "c"));
    // No ack ever: the host sends the merged text after its fallback wait.
    assert_eq!(next_delta(&mut rx, Duration::from_secs(2)).await, None);
    assert_eq!(next_delta(&mut rx, Duration::from_secs(8)).await.as_deref(), Some("bc"));
}

#[tokio::test]
async fn clients_without_delta_ack_get_every_chunk() {
    let th = open();
    let sid = session(&th).await;
    let (_tx, mut rx) = phone(&th, &sid, false).await;
    for t in ["a", "b", "c"] {
        th.host.ctx.bus.publish(delta(&sid, t));
    }
    for t in ["a", "b", "c"] {
        assert_eq!(next_delta(&mut rx, T).await.as_deref(), Some(t));
    }
}
