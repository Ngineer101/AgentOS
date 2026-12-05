//! Letting one session reach a host it was refused (`session.allow_host`),
//! in process, without the host's socket. With no gateway there is nobody to
//! ask, so a host that is not allowed is refused at once, as before.

mod common;

use agenthost_host::api::{serve_connection, Principal};
use agenthost_host::Host;
use agenthost_proto::jsonrpc::{Message, Request};
use agenthost_proto::methods::{self as m, Capability};
use agenthost_proto::*;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

const T: Duration = Duration::from_secs(30);

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

fn open(root: &std::path::Path) -> Arc<Host> {
    let host = Host::open(common::test_config(root)).unwrap();
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    host.ctx
        .store
        .workspace_insert(&Workspace {
            workspace_id: "ws_a".into(),
            name: "a".into(),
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
    host
}

/// One request on a fresh connection as `who`.
async fn call(host: &Arc<Host>, who: Principal, method: &str, params: Value) -> Result<Value, RpcError> {
    let (tx, in_rx) = mpsc::channel(16);
    let (out_tx, mut rx) = mpsc::channel(256);
    tokio::spawn(serve_connection(host.clone(), who, in_rx, out_tx));
    let hello = json!({"protocol_version": PROTOCOL_VERSION, "client_name": "test", "client_version": "0"});
    tx.send(Message::Request(Request::new(json!(1), m::HELLO, hello)).to_json()).await.unwrap();
    tx.send(Message::Request(Request::new(json!(2), method, params)).to_json()).await.unwrap();
    loop {
        let line = tokio::time::timeout(T, rx.recv()).await.unwrap().unwrap();
        if let Message::Response(r) = Message::parse(&line).unwrap() {
            if r.id == json!(2) {
                return match r.error {
                    Some(e) => Err(e),
                    None => Ok(r.result.unwrap_or(Value::Null)),
                };
            }
        }
    }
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

fn denials(ev: &[Event], host: &str) -> Vec<String> {
    ev.iter()
        .filter(|e| e.kind == EventType::NetDenied && e.payload["host"] == host)
        .map(|e| e.payload["reason"].as_str().unwrap_or("").to_string())
        .collect()
}

fn turns(ev: &[Event]) -> usize {
    ev.iter().filter(|e| e.kind == EventType::TurnEnd).count()
}

#[tokio::test]
async fn a_phone_lets_one_session_reach_a_host_it_was_refused() {
    let dir = tempdir();
    let host = open(dir.path());
    let start = SessionCreateParams { workspace_id: "ws_a".into(), agent: AgentKind::Fake, profile_id: None, title: None, note_id: None };
    let sid = host.sessions.create(start, None).await.unwrap().session_id;
    until(&host, &sid, "idle", |s, _| s.state == SessionState::Idle).await;

    // .invalid never resolves: once allowed, the refusal is for the name, not the list.
    let curl = "sh curl -sS -m 10 -o /dev/null https://reach.invalid ; echo done";
    let send = |id: &str| {
        host.sessions
            .prompt(SessionPromptParams { session_id: sid.clone(), prompt_id: id.into(), text: curl.into(), attachments: vec![] }, "test")
            .unwrap();
    };
    send("p1");
    let ev = until(&host, &sid, "the first turn", |_, ev| turns(ev) == 1).await;
    assert_eq!(denials(&ev, "reach.invalid"), vec!["host is not on the allow list"], "nobody to ask: refused at once");

    let phone = Principal { device_id: None, capabilities: Capability::phone(), label: "phone".into() };
    // One name only: a phone answers questions, it does not write policy.
    for bad in ["*.invalid", "1.2.3.4", "reach.invalid:8443"] {
        let e = call(&host, phone.clone(), m::SESSION_ALLOW_HOST, json!({"session_id": sid, "host": bad})).await.unwrap_err();
        assert_eq!(e.code, agenthost_proto::jsonrpc::codes::INVALID_PARAMS, "{bad}");
    }
    let s: Session = serde_json::from_value(
        call(&host, phone, m::SESSION_ALLOW_HOST, json!({"session_id": sid, "host": "Reach.invalid"})).await.unwrap(),
    )
    .unwrap();
    assert_eq!(s.allowed_hosts, vec!["reach.invalid:443"]);
    // The workspace is unchanged.
    let ws = host.ctx.store.workspace_get("ws_a").unwrap().unwrap();
    assert!(ws.network.custom_hosts.is_empty());

    tokio::time::sleep(Duration::from_millis(2100)).await; // past the proxy's repeat filter
    send("p2");
    let ev = until(&host, &sid, "the second turn", |_, ev| turns(ev) == 2).await;
    let reasons = denials(&ev, "reach.invalid");
    assert_eq!(reasons.last().map(String::as_str), Some("name does not resolve"), "{reasons:?}");
}
